//! Bounded spreadsheet windows over the runtime's opaque workbook handle.
//!
//! The runtime may reduce a reply below the requested row count to keep JSON
//! under 1 MiB. This module completes that rectangle with later requests while
//! retaining only one assembled display window in the native client.

use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde_json::json;
use threadterm_client::Client;

pub(super) const MAX_ROWS: u64 = 300;
pub(super) const MAX_COLUMNS: u64 = 200;

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub(super) enum Cell {
    Empty,
    Text(String),
    Typed((String, String)),
}

impl Cell {
    pub(super) fn text(&self) -> &str {
        match self {
            Self::Empty => "",
            Self::Text(text) | Self::Typed((text, _)) => text,
        }
    }

    pub(super) fn numeric(&self) -> bool {
        matches!(self, Self::Typed((_, kind)) if matches!(kind.as_str(), "n" | "d" | "b"))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Range {
    pub(super) start: u64,
    pub(super) count: u64,
    pub(super) column_start: u64,
    pub(super) column_count: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    Loading,
    Ready,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Rows {
    pub(super) state: State,
    pub(super) progress: Option<f64>,
    pub(super) total_rows: u64,
    pub(super) total_columns: u64,
    pub(super) start: u64,
    pub(super) column_start: u64,
    pub(super) rows: Vec<Vec<Cell>>,
    pub(super) clipped: bool,
}

impl Rows {
    fn loading(reply: Reply) -> Result<Self> {
        ensure!(reply.rows.is_empty(), "invalid_sheet_reply");
        Ok(Self {
            state: State::Loading,
            progress: reply.progress,
            total_rows: reply.total_rows,
            total_columns: reply.total_columns,
            start: reply.start,
            column_start: reply.column_start,
            rows: Vec::new(),
            clipped: false,
        })
    }
}

#[derive(Deserialize)]
struct Reply {
    state: String,
    #[serde(default)]
    progress: Option<f64>,
    #[serde(rename = "totalRows")]
    total_rows: u64,
    #[serde(rename = "totalColumns")]
    total_columns: u64,
    start: u64,
    #[serde(rename = "columnStart")]
    column_start: u64,
    #[serde(default)]
    rows: Vec<Vec<Cell>>,
    #[serde(default)]
    clipped: bool,
}

impl Reply {
    fn state(&self) -> Result<State> {
        match self.state.as_str() {
            "loading" => Ok(State::Loading),
            "ready" => Ok(State::Ready),
            _ => bail!("invalid_sheet_reply"),
        }
    }
}

/// Read a complete bounded rectangle. The runtime's `clipped` field describes
/// cell text, not response pagination. Pagination is inferred from a ready
/// reply returning fewer rows than requested.
pub(super) async fn read_window(
    client: &Client,
    handle: &str,
    sheet: usize,
    range: Range,
) -> Result<Rows> {
    ensure!(
        range.count > 0 && range.column_count > 0,
        "invalid_sheet_window"
    );
    let first = request(
        client,
        handle,
        sheet,
        range.start,
        range.count.min(MAX_ROWS),
        range.column_start,
        range.column_count.min(MAX_COLUMNS),
    )
    .await?;
    if first.state()? == State::Loading {
        return Rows::loading(first);
    }

    let total_rows = first.total_rows;
    let total_columns = first.total_columns;
    let visible_rows = range.count.min(total_rows.saturating_sub(range.start));
    let visible_columns = range
        .column_count
        .min(total_columns.saturating_sub(range.column_start));
    let mut assembled = vec![vec![Cell::Empty; visible_columns as usize]; visible_rows as usize];
    let mut clipped = false;

    // A requested window may be wider than the wire maximum. This also keeps a
    // malformed cap-trimmed column reply from moving the row cursor backwards.
    let mut column_start = range.column_start;
    while column_start < range.column_start.saturating_add(visible_columns) {
        let width = (range.column_start + visible_columns - column_start).min(MAX_COLUMNS);
        let mut row_start = range.start;
        while row_start < range.start.saturating_add(visible_rows) {
            let wanted_rows = (range.start + visible_rows - row_start).min(MAX_ROWS);
            let reply = if row_start == range.start && column_start == range.column_start {
                first.clone_for_reuse()
            } else {
                request(
                    client,
                    handle,
                    sheet,
                    row_start,
                    wanted_rows,
                    column_start,
                    width,
                )
                .await?
            };
            if reply.state()? == State::Loading {
                return Rows::loading(reply);
            }
            ensure!(
                reply.total_rows == total_rows && reply.total_columns == total_columns,
                "file_changed"
            );
            ensure!(
                reply.start == row_start && reply.column_start == column_start,
                "invalid_sheet_reply"
            );
            clipped |= reply.clipped;
            let advanced = merge_reply(
                &mut assembled,
                range,
                visible_rows,
                visible_columns,
                column_start,
                width,
                &reply,
            )?;
            if advanced == 0 {
                // A request after the used range has no rows. Within the used range,
                // a zero-length ready reply can only cause an infinite retry loop.
                if row_start < range.start + visible_rows {
                    bail!("sheet_window_no_progress");
                }
                break;
            }
            row_start = row_start
                .checked_add(advanced)
                .ok_or_else(|| anyhow::anyhow!("invalid_sheet_reply"))?;
        }
        column_start = column_start
            .checked_add(width)
            .ok_or_else(|| anyhow::anyhow!("invalid_sheet_reply"))?;
    }

    Ok(Rows {
        state: State::Ready,
        progress: None,
        total_rows,
        total_columns,
        start: range.start,
        column_start: range.column_start,
        rows: assembled,
        clipped,
    })
}

async fn request(
    client: &Client,
    handle: &str,
    sheet: usize,
    start: u64,
    count: u64,
    column_start: u64,
    column_count: u64,
) -> Result<Reply> {
    client
        .call(
            "filesystem.sheet.rows",
            json!({
                "handle": handle,
                "sheet": sheet,
                "start": start,
                "count": count,
                "columnStart": column_start,
                "columnCount": column_count,
            }),
        )
        .await
}

impl Reply {
    // The first reply has already been validated by serde. We need it once for
    // the initial request and once to merge it, without requiring Client: Clone.
    fn clone_for_reuse(&self) -> Self {
        Self {
            state: self.state.clone(),
            progress: self.progress,
            total_rows: self.total_rows,
            total_columns: self.total_columns,
            start: self.start,
            column_start: self.column_start,
            rows: self.rows.clone(),
            clipped: self.clipped,
        }
    }
}

fn merge_reply(
    assembled: &mut [Vec<Cell>],
    range: Range,
    visible_rows: u64,
    visible_columns: u64,
    column_start: u64,
    width: u64,
    reply: &Reply,
) -> Result<u64> {
    let rows = reply.rows.len() as u64;
    ensure!(
        rows <= visible_rows.saturating_sub(reply.start.saturating_sub(range.start)),
        "invalid_sheet_reply"
    );
    for (row_offset, row) in reply.rows.iter().enumerate() {
        let destination_row = reply.start.saturating_sub(range.start) as usize + row_offset;
        let destination_column = column_start.saturating_sub(range.column_start) as usize;
        ensure!(destination_row < assembled.len(), "invalid_sheet_reply");
        // Omitted trailing cells are semantically empty per SheetRows. Retain their
        // pre-filled Empty cells. Values beyond the requested wire slice are rejected.
        ensure!(row.len() <= width as usize, "invalid_sheet_reply");
        ensure!(
            destination_column + row.len() <= visible_columns as usize,
            "invalid_sheet_reply"
        );
        assembled[destination_row][destination_column..destination_column + row.len()]
            .clone_from_slice(row);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(start: u64, column_start: u64, rows: Vec<Vec<Cell>>) -> Reply {
        Reply {
            state: "ready".into(),
            progress: None,
            total_rows: 9,
            total_columns: 6,
            start,
            column_start,
            rows,
            clipped: false,
        }
    }

    #[test]
    fn merges_a_response_cap_continuation_and_pads_trailing_cells() {
        let range = Range {
            start: 2,
            count: 4,
            column_start: 1,
            column_count: 3,
        };
        let mut cells = vec![vec![Cell::Empty; 3]; 4];
        let first = ready(
            2,
            1,
            vec![
                vec![Cell::Text("a".into())],
                vec![Cell::Text("b".into()), Cell::Text("c".into())],
            ],
        );
        assert_eq!(
            merge_reply(&mut cells, range, 4, 3, 1, 3, &first).unwrap(),
            2
        );
        let rest = ready(
            4,
            1,
            vec![vec![Cell::Text("d".into())], vec![Cell::Text("e".into())]],
        );
        assert_eq!(
            merge_reply(&mut cells, range, 4, 3, 1, 3, &rest).unwrap(),
            2
        );
        assert_eq!(
            cells[0],
            vec![Cell::Text("a".into()), Cell::Empty, Cell::Empty]
        );
        assert_eq!(
            cells[1],
            vec![Cell::Text("b".into()), Cell::Text("c".into()), Cell::Empty]
        );
        assert_eq!(cells[3][0], Cell::Text("e".into()));
    }

    #[test]
    fn merges_column_windows_without_losing_absolute_coordinates() {
        let range = Range {
            start: 4,
            count: 2,
            column_start: 3,
            column_count: 4,
        };
        let mut cells = vec![vec![Cell::Empty; 4]; 2];
        let left = ready(
            4,
            3,
            vec![
                vec![Cell::Text("D5".into()), Cell::Text("E5".into())],
                vec![Cell::Text("D6".into()), Cell::Text("E6".into())],
            ],
        );
        let right = ready(
            4,
            5,
            vec![
                vec![Cell::Text("F5".into()), Cell::Text("G5".into())],
                vec![Cell::Text("F6".into()), Cell::Text("G6".into())],
            ],
        );
        merge_reply(&mut cells, range, 2, 4, 3, 2, &left).unwrap();
        merge_reply(&mut cells, range, 2, 4, 5, 2, &right).unwrap();
        assert_eq!(
            cells[1],
            vec![
                Cell::Text("D6".into()),
                Cell::Text("E6".into()),
                Cell::Text("F6".into()),
                Cell::Text("G6".into())
            ]
        );
    }

    #[test]
    fn rejects_no_progress_and_inconsistent_coordinates() {
        let range = Range {
            start: 0,
            count: 1,
            column_start: 0,
            column_count: 1,
        };
        let mut cells = vec![vec![Cell::Empty]];
        let empty = ready(0, 0, vec![]);
        assert_eq!(
            merge_reply(&mut cells, range, 1, 1, 0, 1, &empty).unwrap(),
            0
        );
        let misplaced = ready(1, 0, vec![vec![Cell::Text("x".into())]]);
        assert!(merge_reply(&mut cells, range, 1, 1, 0, 1, &misplaced).is_err());
    }

    #[test]
    fn decodes_runtime_cell_shapes() {
        let reply: Reply = serde_json::from_value(json!({
            "state":"ready", "totalRows":1, "totalColumns":3, "start":0, "columnStart":0,
            "rows":[[null,"value",["42","n"]]]
        }))
        .unwrap();
        assert_eq!(reply.rows[0][0], Cell::Empty);
        assert_eq!(reply.rows[0][2].text(), "42");
        assert!(reply.rows[0][2].numeric());
    }
}
