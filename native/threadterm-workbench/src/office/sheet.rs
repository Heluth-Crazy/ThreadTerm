//! A virtual, read-only sheet. Only the selected workbook's bounded viewport is resident.
#[path = "sheet_controls.rs"]
mod controls;

use super::sheet_window::{Cell, Range, State, read_window};
use super::{failure_panel, tr};
use crate::{Language, WorkbenchTheme};
use gpui_kit::{base::Scrollbar, component::input::InputState, prelude::FluentBuilder as _, *};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{ops::Deref, time::Duration};
use threadterm_client::Client;
use threadterm_mac as mac;

const ROW_HEIGHT: f32 = 24.;
const COLUMN_WIDTH: f32 = 108.;
const ROW_HEADER_WIDTH: f32 = 60.;
const HEADER_HEIGHT: f32 = 26.;
const FIRST_WINDOW: Range = Range {
    start: 0,
    count: 60,
    column_start: 0,
    column_count: 24,
};

#[derive(Deserialize)]
struct SheetInfo {
    name: String,
    visible: bool,
}

#[derive(Deserialize)]
struct Workbook {
    handle: String,
    size: u64,
    sheets: Vec<SheetInfo>,
}

// The lease is created before updating the weak UI owner. A late open reply therefore
// releases exactly like an accepted workbook, including when its tab has already gone away.
struct Lease {
    book: Workbook,
    client: Client,
}
impl Deref for Lease {
    type Target = Workbook;
    fn deref(&self) -> &Workbook {
        &self.book
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        // Client::request enqueues synchronously. A close needs no response payload.
        drop(
            self.client
                .request("filesystem.sheet.close", json!({"handle": self.handle})),
        );
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
struct Viewport {
    offset: Point<Pixels>,
    size: Size<Pixels>,
}
impl Viewport {
    fn range(self, rows: u64, columns: u64, overscan: bool) -> Range {
        fn axis(
            offset: Pixels,
            size: Pixels,
            cell: f32,
            total: u64,
            pad: u64,
            cap: u64,
        ) -> (u64, u64) {
            let first = ((-f32::from(offset)).max(0.) / cell).floor() as u64;
            let visible = (f32::from(size) / cell).ceil().max(1.) as u64 + 1;
            let start = first.saturating_sub(pad).min(total.saturating_sub(1));
            let end = (first + visible + pad).min(total);
            (start, end.saturating_sub(start).min(cap))
        }
        let (start, count) = axis(
            self.offset.y,
            self.size.height,
            ROW_HEIGHT,
            rows,
            if overscan { 12 } else { 0 },
            300,
        );
        let (column_start, column_count) = axis(
            self.offset.x,
            self.size.width,
            COLUMN_WIDTH,
            columns,
            if overscan { 2 } else { 0 },
            200,
        );
        Range {
            start,
            count,
            column_start,
            column_count,
        }
    }
}

fn covers(resident: Range, wanted: Range) -> bool {
    wanted.start >= resident.start
        && wanted.column_start >= resident.column_start
        && wanted.start + wanted.count <= resident.start + resident.count
        && wanted.column_start + wanted.column_count
            <= resident.column_start + resident.column_count
}

pub(super) struct SheetPreview {
    client: Client,
    open_method: &'static str,
    open_params: Value,
    workbook: Option<Lease>,
    sheet: usize,
    generation: u64,
    reopened: bool,
    range: Range,
    rows: Vec<Vec<Cell>>,
    total_rows: u64,
    total_columns: u64,
    loading: bool,
    progress: Option<f64>,
    error: Option<String>,
    details: bool,
    pending: Option<(Range, Task<()>)>,
    theme: WorkbenchTheme,
    lang: Language,
    focus: FocusHandle,
    viewport: Viewport,
    grid_scroll: ScrollHandle,
    selection: Option<controls::Selection>,
    goto: Option<Entity<InputState>>,
    notice: Option<String>,
}

impl SheetPreview {
    pub(super) fn new(
        client: Client,
        method: &'static str,
        params: Value,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            client,
            open_method: method,
            open_params: params,
            workbook: None,
            sheet: 0,
            generation: 0,
            reopened: false,
            range: Range::default(),
            rows: Vec::new(),
            total_rows: 0,
            total_columns: 0,
            loading: true,
            progress: None,
            error: None,
            details: false,
            pending: None,
            theme: WorkbenchTheme::default(),
            lang: Language::English,
            focus: cx.focus_handle(),
            viewport: Viewport::default(),
            grid_scroll: ScrollHandle::new(),
            selection: None,
            goto: None,
            notice: None,
        };
        this.open(cx);
        this
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let read = client.call::<Workbook>(self.open_method, self.open_params.clone());
        let generation = self.generation;
        self.loading = true;
        cx.spawn(async move |weak, cx| {
            let reply = read.await.map(|book| Lease { book, client });
            let _ = weak.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match reply {
                    Ok(lease) if !lease.sheets.is_empty() => {
                        if this.sheet >= lease.sheets.len()
                            || !this.reopened && !lease.sheets[this.sheet].visible
                        {
                            this.sheet = lease.sheets.iter().position(|s| s.visible).unwrap_or(0);
                        }
                        this.workbook = Some(lease);
                        this.read_rows(FIRST_WINDOW, cx);
                    }
                    Ok(_) => {
                        this.loading = false;
                        this.error = Some("unsupported_document".into());
                    }
                    Err(e) => {
                        this.loading = false;
                        this.error = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reset(&mut self) {
        self.generation += 1;
        self.pending = None;
        self.rows.clear();
        self.range = Range::default();
        self.total_rows = 0;
        self.total_columns = 0;
        self.error = None;
        self.details = false;
        self.selection = None;
        self.notice = None;
        self.loading = true;
        self.progress = None;
        self.reopened = false;
        self.grid_scroll.set_offset(Point::default());
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.reset();
        self.workbook = None;
        self.open(cx);
    }

    fn select_sheet(&mut self, sheet: usize, cx: &mut Context<Self>) {
        if self.sheet == sheet {
            return;
        }
        self.reset();
        self.sheet = sheet;
        self.read_rows(FIRST_WINDOW, cx);
        cx.notify();
    }

    fn read_rows(&mut self, requested: Range, cx: &mut Context<Self>) {
        let Some(book) = &self.workbook else {
            return;
        };
        let handle = book.handle.clone();
        let client = self.client.clone();
        let sheet = self.sheet;
        self.loading = true;
        let task = cx.spawn(async move |weak, cx| {
            let mut delay = Duration::from_millis(300);
            loop {
                let reply = read_window(&client, &handle, sheet, requested).await;
                match reply {
                    Ok(reply) if reply.state == State::Loading => {
                        if weak
                            .update(cx, |this, cx| {
                                this.progress = reply.progress;
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                        cx.background_executor().timer(delay).await;
                        delay = (delay * 2).min(Duration::from_secs(1));
                    }
                    result => {
                        let _ = weak.update(cx, |this, cx| {
                            this.pending = None;
                            this.loading = false;
                            this.progress = None;
                            match result {
                                Ok(reply) => {
                                    this.range = requested;
                                    this.rows = reply.rows;
                                    this.total_rows = reply.total_rows;
                                    this.total_columns = reply.total_columns;
                                    this.sync_window(cx);
                                }
                                Err(e)
                                    if !this.reopened
                                        && e.to_string().contains("sheet_not_found") =>
                                {
                                    this.workbook = None;
                                    this.reopened = true;
                                    this.open(cx);
                                }
                                Err(e) => {
                                    this.rows.clear();
                                    this.error = Some(e.to_string());
                                }
                            }
                            cx.notify();
                        });
                        break;
                    }
                }
            }
        });
        self.pending = Some((requested, task));
    }

    fn sync_window(&mut self, cx: &mut Context<Self>) {
        let visible = self
            .viewport
            .range(self.total_rows, self.total_columns, false);
        if visible.count == 0 || visible.column_count == 0 || self.error.is_some() {
            return;
        }
        if covers(self.range, visible) {
            return;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|(wanted, _)| covers(*wanted, visible))
        {
            return;
        }
        self.read_rows(
            self.viewport
                .range(self.total_rows, self.total_columns, true),
            cx,
        );
    }

    fn cell(&self, row: u64, col: u64) -> Option<&Cell> {
        self.rows
            .get(row.checked_sub(self.range.start)? as usize)?
            .get(col.checked_sub(self.range.column_start)? as usize)
    }

    pub(super) fn view(
        entity: &Entity<Self>,
        theme: &WorkbenchTheme,
        lang: Language,
        cx: &mut App,
    ) -> AnyElement {
        entity.update(cx, |this, _| {
            this.theme = theme.clone();
            this.lang = lang;
        });
        entity.clone().into_any_element()
    }

    fn tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sheets = &self.workbook.as_ref()?.sheets;
        if sheets.len() < 2 {
            return None;
        }
        let t = (&self.theme).into();
        let visible_first = sheets
            .iter()
            .enumerate()
            .filter(|(_, s)| s.visible)
            .chain(sheets.iter().enumerate().filter(|(_, s)| !s.visible));
        Some(
            mac::segment_track(t)
                .id("sheet-tabs")
                .role(Role::TabList)
                .aria_label(tr(self.lang, "Worksheets", "工作表"))
                .flex_none()
                .min_w_0()
                .overflow_x_scroll()
                .children(visible_first.map(|(i, sheet)| {
                    let label = if sheet.visible {
                        sheet.name.clone()
                    } else {
                        format!("{} · {}", sheet.name, tr(self.lang, "Hidden", "已隐藏"))
                    };
                    let tip = label.clone();
                    mac::segment(("sheet-tab", i), label, t, i == self.sheet)
                        .role(Role::Tab)
                        .accessibility_id(format!("sheet-tab-{i}"))
                        .tooltip(move |_, cx| cx.new(|_| SheetTip(t, tip.clone())).into())
                        .on_click(cx.listener(move |this, _, _, cx| this.select_sheet(i, cx)))
                }))
                .into_any_element(),
        )
    }

    fn header_row(&self, visible: Range) -> AnyElement {
        let theme = &self.theme;
        let header = div()
            .h(px(HEADER_HEIGHT))
            .flex_none()
            .flex()
            .bg(theme.panel)
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .w(px(ROW_HEADER_WIDTH))
                    .flex_none()
                    .border_r_1()
                    .border_color(theme.border),
            );
        header
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .children(
                        (visible.column_start..visible.column_start + visible.column_count).map(
                            |col| {
                                let label = column_label(col);
                                div()
                                    .id(("sheet-column", col))
                                    .accessibility_id(format!("sheet-column-{col}"))
                                    .role(Role::ColumnHeader)
                                    .aria_label(label.clone())
                                    .absolute()
                                    .left(self.viewport.offset.x + px(col as f32 * COLUMN_WIDTH))
                                    .w(px(COLUMN_WIDTH))
                                    .h_full()
                                    .px(px(6.))
                                    .flex()
                                    .items_center()
                                    // Column letters centred over their cells, as in a spreadsheet.
                                    .justify_center()
                                    .text_size(px(11.))
                                    .text_color(theme.muted)
                                    .border_r_1()
                                    .border_color(theme.border)
                                    .child(label)
                            },
                        ),
                    ),
            )
            .into_any_element()
    }

    fn grid(&self, visible: Range, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let gutter = div()
            .w(px(ROW_HEADER_WIDTH))
            .flex_none()
            .relative()
            .overflow_hidden()
            .bg(theme.panel)
            .border_r_1()
            .border_color(theme.border)
            .children((visible.start..visible.start + visible.count).map(|row| {
                let label = (row + 1).to_string();
                div()
                    .id(("sheet-row", row))
                    .accessibility_id(format!("sheet-row-{row}"))
                    .role(Role::RowHeader)
                    .aria_label(label.clone())
                    .absolute()
                    .top(self.viewport.offset.y + px(row as f32 * ROW_HEIGHT))
                    .w_full()
                    .h(px(ROW_HEIGHT))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .text_size(px(11.))
                    .text_color(theme.muted)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(label)
            }));
        let mut cells = div()
            .relative()
            .flex_none()
            .w(px(self.total_columns as f32 * COLUMN_WIDTH))
            .h(px(self.total_rows as f32 * ROW_HEIGHT));
        for row in visible.start..visible.start + visible.count {
            for col in visible.column_start..visible.column_start + visible.column_count {
                let value = self.cell(row, col);
                let text = value.map_or("", Cell::text);
                let label = format!(
                    "{}{row_number} {text}",
                    column_label(col),
                    row_number = row + 1
                );
                let selected = self
                    .selection
                    .as_ref()
                    .is_some_and(|s| s.contains(row, col));
                let current = self
                    .selection
                    .as_ref()
                    .is_some_and(|s| s.focus == (row, col));
                cells = cells.child(
                    div()
                        .id(("sheet-cell", row * self.total_columns + col))
                        .accessibility_id(format!("sheet-cell-{row}-{col}"))
                        .role(Role::Cell)
                        .aria_label(label)
                        .absolute()
                        .top(px(row as f32 * ROW_HEIGHT))
                        .left(px(col as f32 * COLUMN_WIDTH))
                        .w(px(COLUMN_WIDTH))
                        .h(px(ROW_HEIGHT))
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .text_size(px(12.))
                        .border_r_1()
                        .border_b_1()
                        .border_color(theme.border)
                        .when(selected, |cell| cell.bg(theme.selected))
                        .when(current, |cell| cell.border_1().border_color(theme.accent))
                        .when(value.is_some_and(Cell::numeric), |cell| cell.justify_end())
                        .child(div().min_w_0().truncate().child(text.to_owned()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                this.focus.focus(window, cx);
                                this.select_cell(row, col, event.modifiers.shift, cx);
                            }),
                        )
                        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                            if event.pressed_button == Some(MouseButton::Left)
                                && this
                                    .selection
                                    .as_ref()
                                    .is_some_and(|s| s.focus != (row, col))
                            {
                                this.select_cell(row, col, true, cx);
                            }
                        })),
                );
            }
        }
        let handle = self.grid_scroll.clone();
        let measure = handle.clone();
        let owner = cx.weak_entity();
        let previous = self.viewport;
        let viewport = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(
                div()
                    .id("sheet-grid")
                    .role(Role::Grid)
                    .aria_label(tr(self.lang, "Spreadsheet grid", "工作表网格"))
                    .size_full()
                    .overflow_scroll()
                    .track_scroll(&handle)
                    .track_focus(&self.focus)
                    .tab_stop(true)
                    .on_key_down(
                        cx.listener(|this, event: &KeyDownEvent, _, cx| this.grid_key(event, cx)),
                    )
                    .child(cells),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::new(&handle).viewport_from_layout()),
            )
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let next = Viewport {
                            size: bounds.size,
                            offset: measure.offset(),
                        };
                        if previous != next {
                            let owner = owner.clone();
                            cx.defer(move |cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    if this.viewport != next {
                                        this.viewport = next;
                                        this.sync_window(cx);
                                        cx.notify();
                                    }
                                });
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            );
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(gutter)
            .child(viewport)
            .into_any_element()
    }
}

impl Render for SheetPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(error) = &self.error {
            return failure_panel(
                error,
                self.details,
                &self.theme,
                self.lang,
                cx,
                Self::reload,
                |this, _| this.details = !this.details,
            );
        }
        let visible = self
            .viewport
            .range(self.total_rows, self.total_columns, false);
        let tabs = self.tabs(cx);
        let bar = self.toolbar(window, cx);
        div()
            .id("sheet-preview")
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .bg(self.theme.background)
            .aria_label(tr(self.lang, "Read-only spreadsheet", "只读工作表"))
            .children(tabs)
            .child(bar)
            .child(self.header_row(visible))
            .child(self.grid(visible, cx))
            .child(self.detail_line())
            .into_any_element()
    }
}

struct SheetTip(mac::Tokens, String);
impl Render for SheetTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        mac::tooltip(self.0).child(self.1.clone())
    }
}

fn column_label(mut value: u64) -> String {
    let mut label = Vec::new();
    loop {
        label.push(b'A' + (value % 26) as u8);
        if value < 26 {
            break;
        }
        value = value / 26 - 1;
    }
    label.reverse();
    String::from_utf8(label).expect("ASCII column label")
}

#[cfg(test)]
mod tests {
    use super::{FIRST_WINDOW, Viewport, column_label, covers};
    use gpui_kit::{point, px, size};
    #[test]
    fn viewport_reaches_a_distant_cell_and_clamps_to_the_sheet() {
        let viewport = Viewport {
            offset: point(px(-5400.), px(-2400.)),
            size: size(px(300.), px(100.)),
        };
        let visible = viewport.range(180, 60, false);
        assert_eq!((visible.start, visible.column_start), (100, 50));
        let wanted = viewport.range(180, 60, true);
        assert!(covers(wanted, visible));
        assert!(wanted.column_start + wanted.column_count <= 60);
        assert!(!covers(FIRST_WINDOW, visible));
        assert_eq!(column_label(59), "BH");
    }
}
