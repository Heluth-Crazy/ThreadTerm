//! Sheet toolbar, selection and keyboard helpers.
//!
//! Rendering the cell canvas stays in `sheet.rs`. This module contains the
//! bounded interactions that turn that canvas into a read-only spreadsheet.

use super::*;
use gpui_kit::{
    component::{Sizable, input::Input},
    prelude::FluentBuilder,
    *,
};
use threadterm_mac as mac;

const COPY_MAX_CELLS: u64 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Selection {
    pub anchor: (u64, u64),
    pub focus: (u64, u64),
}

impl Selection {
    pub(super) fn contains(self, row: u64, column: u64) -> bool {
        row >= self.anchor.0.min(self.focus.0)
            && row <= self.anchor.0.max(self.focus.0)
            && column >= self.anchor.1.min(self.focus.1)
            && column <= self.anchor.1.max(self.focus.1)
    }

    fn bounds(self) -> (u64, u64, u64, u64) {
        (
            self.anchor.0.min(self.focus.0),
            self.anchor.0.max(self.focus.0),
            self.anchor.1.min(self.focus.1),
            self.anchor.1.max(self.focus.1),
        )
    }

    fn cells(self) -> u64 {
        let (top, bottom, left, right) = self.bounds();
        bottom.saturating_sub(top).saturating_add(1) * right.saturating_sub(left).saturating_add(1)
    }
}

impl SheetPreview {
    pub(super) fn toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t: mac::Tokens = (&self.theme).into();
        let zh = self.lang == Language::Chinese;
        let goto = self
            .goto
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder("A1")))
            .clone();
        let available = self.total_rows > 0 && self.total_columns > 0;
        let selection = self.selection;
        let copy_owner = cx.entity();
        let go_owner = copy_owner.clone();
        let status = if let Some(notice) = &self.notice {
            notice.clone()
        } else if self.loading {
            let loading = tr(self.lang, "Loading worksheet…", "正在加载工作表…");
            self.progress
                .map(|p| format!("{loading} {}%", (p.clamp(0., 1.) * 100.).round() as u64))
                .unwrap_or_else(|| loading.into())
        } else if self.total_rows == 0 {
            if zh { "空工作表" } else { "Empty sheet" }.into()
        } else {
            format!(
                "{} · {} × {} · {}",
                if zh { "只读" } else { "Read-only" },
                self.total_rows,
                self.total_columns,
                file_size(self.workbook.as_ref().map(|book| book.size).unwrap_or(0)),
            )
        };
        let status_tip = status.clone();
        div()
            .id("sheet-toolbar")
            .h(px(32.))
            .flex_shrink_0()
            .px(px(8.))
            .gap(px(4.))
            .flex()
            .items_center()
            .overflow_x_scroll()
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .id("sheet-status")
                    .role(Role::Status)
                    .aria_label(status.clone())
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.))
                    .text_color(t.muted)
                    .truncate()
                    .child(status)
                    .tooltip(move |_, cx| cx.new(|_| SheetTip(t, status_tip.clone())).into()),
            )
            .when(available, |bar| {
                bar.child(
                    mac::field(t)
                        .w(px(72.))
                        .flex_none()
                        .track_focus(&goto.read(cx).focus_handle(cx))
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "return") {
                                this.goto_cell(cx);
                                cx.stop_propagation();
                            }
                        }))
                        .child(
                            Input::new(&goto)
                                .small()
                                .appearance(false)
                                .bordered(false)
                                .focus_bordered(false)
                                .px_0()
                                .accessibility_id("sheet-goto")
                                .aria_label(tr(self.lang, "Go to cell", "转到单元格")),
                        ),
                )
                .child(
                    mac::button(
                        "sheet-go",
                        if zh { "转到" } else { "Go" },
                        t,
                        mac::ButtonKind::Ghost,
                    )
                    .accessibility_id("sheet-go")
                    .on_click(move |_, _, cx| {
                        go_owner.update(cx, |sheet, cx| sheet.goto_cell(cx));
                    }),
                )
                .child(
                    mac::button(
                        "sheet-copy",
                        if zh { "复制" } else { "Copy" },
                        t,
                        mac::ButtonKind::Ghost,
                    )
                    .accessibility_id("sheet-copy")
                    .disabled(selection.is_none() || self.loading)
                    .on_click(move |_, _, cx| {
                        copy_owner.update(cx, |sheet, cx| sheet.copy_selection(cx));
                    }),
                )
            })
            .into_any_element()
    }

    pub(super) fn detail_line(&self) -> AnyElement {
        let t: mac::Tokens = (&self.theme).into();
        let shown = self
            .selection
            .map(|selection| {
                let (top, bottom, left, right) = selection.bounds();
                if top == bottom && left == right {
                    cell_address(top, left)
                } else {
                    format!(
                        "{}:{}",
                        cell_address(top, left),
                        cell_address(bottom, right)
                    )
                }
            })
            .unwrap_or_default();
        let value = self
            .selection
            .and_then(|selection| self.cell(selection.focus.0, selection.focus.1))
            .map(Cell::text)
            .unwrap_or("")
            .to_owned();
        div()
            .id("sheet-detail")
            .h(px(22.))
            .flex_shrink_0()
            .px(px(8.))
            .gap(px(8.))
            .flex()
            .items_center()
            .border_t_1()
            .border_color(t.border)
            .bg(t.surface)
            .text_size(px(12.))
            .child(div().text_color(t.muted).child(shown))
            .child(div().min_w_0().truncate().child(value))
            .into_any_element()
    }

    pub(super) fn select_cell(
        &mut self,
        row: u64,
        column: u64,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        if self.total_rows == 0 || self.total_columns == 0 {
            return;
        }
        let row = row.min(self.total_rows.saturating_sub(1));
        let column = column.min(self.total_columns.saturating_sub(1));
        self.selection = Some(match (extend, self.selection) {
            (true, Some(selection)) => Selection {
                focus: (row, column),
                ..selection
            },
            _ => Selection {
                anchor: (row, column),
                focus: (row, column),
            },
        });
        self.reveal_cell(row, column, false);
        cx.notify();
    }

    pub(super) fn grid_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.control && event.keystroke.key == "c" {
            self.copy_selection(cx);
            cx.stop_propagation();
            return;
        }
        let (row_delta, column_delta) = match event.keystroke.key.as_str() {
            "up" => (-1, 0),
            "down" => (1, 0),
            "left" => (0, -1),
            "right" => (0, 1),
            "home" => (0, -(self.total_columns as i64)),
            "end" => (0, self.total_columns as i64),
            _ => return,
        };
        let (row, column) = self.selection.map(|s| s.focus).unwrap_or((0, 0));
        let row =
            (row as i64 + row_delta).clamp(0, self.total_rows.saturating_sub(1) as i64) as u64;
        let column = (column as i64 + column_delta)
            .clamp(0, self.total_columns.saturating_sub(1) as i64) as u64;
        self.select_cell(row, column, event.keystroke.modifiers.shift, cx);
        cx.stop_propagation();
    }

    fn goto_cell(&mut self, cx: &mut Context<Self>) {
        let Some(input) = &self.goto else {
            return;
        };
        let Some((row, column)) = parse_a1(&input.read(cx).value()) else {
            self.set_notice(
                if self.lang == Language::Chinese {
                    "请输入有效单元格，例如 A1。"
                } else {
                    "Enter a cell such as A1."
                },
                cx,
            );
            return;
        };
        if row >= self.total_rows || column >= self.total_columns {
            self.set_notice(
                if self.lang == Language::Chinese {
                    "单元格不在此工作表范围内。"
                } else {
                    "That cell is outside this sheet."
                },
                cx,
            );
            return;
        }
        self.select_cell(row, column, false, cx);
        self.reveal_cell(row, column, true);
    }

    fn reveal_cell(&self, row: u64, column: u64, force: bool) {
        let offset = self.grid_scroll.offset();
        let viewport = self.viewport;
        let left = -f32::from(offset.x);
        let top = -f32::from(offset.y);
        let right = left + f32::from(viewport.size.width);
        let bottom = top + f32::from(viewport.size.height);
        let cell_left = column as f32 * COLUMN_WIDTH;
        let cell_top = row as f32 * ROW_HEIGHT;
        let x = if force || cell_left < left || cell_left + COLUMN_WIDTH > right {
            -cell_left
        } else {
            -left
        };
        let y = if force || cell_top < top || cell_top + ROW_HEIGHT > bottom {
            -cell_top
        } else {
            -top
        };
        self.grid_scroll.set_offset(point(px(x), px(y)));
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let Some(selection) = self.selection else {
            return;
        };
        if self.loading {
            self.set_notice(
                if self.lang == Language::Chinese {
                    "工作表仍在加载，暂时无法复制。"
                } else {
                    "The sheet is still loading."
                },
                cx,
            );
            return;
        }
        if selection.cells() > COPY_MAX_CELLS {
            self.set_notice(
                if self.lang == Language::Chinese {
                    "选择的单元格过多，无法复制。"
                } else {
                    "Too many cells selected to copy."
                },
                cx,
            );
            return;
        }
        let (top, bottom, left, right) = selection.bounds();
        if resident_range(self.range, top, bottom, left, right) {
            let text = tsv(
                &self.rows,
                top - self.range.start,
                left - self.range.column_start,
                bottom - self.range.start,
                right - self.range.column_start,
            );
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.set_notice(
                if self.lang == Language::Chinese {
                    "已复制。"
                } else {
                    "Copied."
                },
                cx,
            );
            return;
        }
        let generation = self.generation;
        let sheet = self.sheet;
        let Some(workbook) = &self.workbook else {
            return;
        };
        let client = self.client.clone();
        let handle = workbook.handle.clone();
        let expected_selection = selection;
        let range = Range {
            start: top,
            count: bottom - top + 1,
            column_start: left,
            column_count: right - left + 1,
        };
        cx.spawn(async move |weak, cx| {
            let result = super::read_window(&client, &handle, sheet, range).await;
            let _ = weak.update(cx, |this, cx| {
                if this.generation != generation
                    || this.sheet != sheet
                    || this.selection != Some(expected_selection)
                    || this.workbook.as_ref().map(|book| book.handle.as_str())
                        != Some(handle.as_str())
                {
                    return;
                }
                match result {
                    Ok(rows) if rows.state == State::Ready => {
                        cx.write_to_clipboard(ClipboardItem::new_string(tsv(
                            &rows.rows,
                            0,
                            0,
                            rows.rows.len().saturating_sub(1) as u64,
                            right - left,
                        )));
                        this.set_notice(
                            if this.lang == Language::Chinese {
                                "已复制。"
                            } else {
                                "Copied."
                            },
                            cx,
                        );
                    }
                    Err(_) => this.set_notice(
                        if this.lang == Language::Chinese {
                            "无法复制所选单元格。"
                        } else {
                            "Unable to copy the selected cells."
                        },
                        cx,
                    ),
                    _ => this.set_notice(
                        if this.lang == Language::Chinese {
                            "工作表仍在加载，暂时无法复制。"
                        } else {
                            "The sheet is still loading."
                        },
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    fn set_notice(&mut self, notice: &'static str, cx: &mut Context<Self>) {
        self.notice = Some(notice.into());
        let generation = self.generation;
        cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(4))
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.generation == generation {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

fn cell_address(row: u64, column: u64) -> String {
    format!("{}{}", super::column_label(column), row + 1)
}

fn file_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{:.2} MiB", bytes as f64 / (1024. * 1024.))
    }
}

fn resident_range(range: Range, top: u64, bottom: u64, left: u64, right: u64) -> bool {
    top >= range.start
        && bottom < range.start.saturating_add(range.count)
        && left >= range.column_start
        && right < range.column_start.saturating_add(range.column_count)
}

fn tsv(rows: &[Vec<Cell>], top: u64, left: u64, bottom: u64, right: u64) -> String {
    (top..=bottom)
        .map(|row| {
            let mut cells = (left..=right)
                .map(|column| {
                    rows.get(row as usize)
                        .and_then(|row| row.get(column as usize))
                        .map(Cell::text)
                        .unwrap_or("")
                })
                .collect::<Vec<_>>();
            while cells.last().is_some_and(|cell| cell.is_empty()) {
                cells.pop();
            }
            cells
                .into_iter()
                .map(|cell| cell.replace(['\t', '\r', '\n'], " "))
                .collect::<Vec<_>>()
                .join("\t")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_a1(value: &str) -> Option<(u64, u64)> {
    let value = value.trim();
    if value.is_empty() || value.len() > 15 {
        return None;
    }
    if value.bytes().all(|byte| byte.is_ascii_digit()) {
        return (value.len() <= 9)
            .then(|| value.parse::<u64>().ok()?.checked_sub(1))
            .flatten()
            .map(|row| (row, 0));
    }
    let value = value.strip_prefix('$').unwrap_or(value);
    let split = value.find(|ch: char| ch.is_ascii_digit())?;
    let (letters, number) = value.split_at(split);
    let letters = letters.strip_suffix('$').unwrap_or(letters);
    if number.starts_with('$') {
        return None;
    }
    if number.len() > 9 {
        return None;
    }
    let row = number
        .trim_start_matches('$')
        .parse::<u64>()
        .ok()?
        .checked_sub(1)?;
    if letters.is_empty() || !letters.bytes().all(|ch| ch.is_ascii_alphabetic()) {
        return None;
    }
    if letters.len() > 5 {
        return None;
    }
    let column = letters
        .bytes()
        .try_fold(0u64, |total, ch| {
            total
                .checked_mul(26)
                .and_then(|total| total.checked_add((ch.to_ascii_uppercase() - b'A' + 1) as u64))
        })?
        .checked_sub(1)?;
    Some((row, column))
}

#[cfg(test)]
mod tests {
    use super::{Selection, parse_a1};
    #[test]
    fn parses_a1_and_absolute_a1() {
        assert_eq!(parse_a1("A1"), Some((0, 0)));
        assert_eq!(parse_a1("$AA$12"), Some((11, 26)));
        assert_eq!(parse_a1("12"), Some((11, 0)));
        assert_eq!(parse_a1("0"), None);
        assert_eq!(parse_a1("A1234567890"), None);
    }
    #[test]
    fn selection_is_inclusive() {
        let s = Selection {
            anchor: (4, 3),
            focus: (2, 5),
        };
        assert!(s.contains(3, 4));
        assert!(!s.contains(1, 4));
        assert_eq!(s.cells(), 9);
    }
}
