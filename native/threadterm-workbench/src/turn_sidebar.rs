//! A compact, read-only file list for a captured chat-turn review range. // ux-stub: W1 may replace this host.
use crate::{Language, Scope, WorkbenchTheme, model::ReviewFiles};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::json;
use threadterm_client::Client;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnReviewSidebarEvent {
    OpenDiff {
        path: String,
        from: String,
        to: String,
    },
}

pub struct TurnReviewSidebar {
    client: Client,
    scope: Scope,
    session: String,
    from: String,
    to: String,
    language: Language,
    theme: WorkbenchTheme,
    files: Option<ReviewFiles>,
    error: Option<String>,
    ticket: u64,
    focus: FocusHandle,
    scroll: ScrollHandle,
    active: usize,
}

impl EventEmitter<TurnReviewSidebarEvent> for TurnReviewSidebar {}

impl TurnReviewSidebar {
    pub fn new(
        client: Client,
        scope: Scope,
        session: String,
        from: String,
        to: String,
        language: Language,
        theme: WorkbenchTheme,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            client,
            scope,
            session,
            from,
            to,
            language,
            theme,
            files: None,
            error: None,
            ticket: 0,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            active: 0,
        };
        view.refresh(cx);
        view
    }

    pub fn set_theme(&mut self, theme: WorkbenchTheme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn matches_range(&self, session: &str, from: &str, to: &str) -> bool {
        self.session == session && self.from == from && self.to == to
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.ticket += 1;
        let ticket = self.ticket;
        let client = self.client.clone();
        let params = self
            .scope
            .params(json!({"sessionId": self.session, "from": self.from, "to": self.to}));
        self.files = None;
        self.error = None;
        self.active = 0;
        cx.spawn(async move |weak, cx| {
            let result = client.call::<ReviewFiles>("review.changes", params).await;
            let _ = weak.update(cx, |this, cx| {
                if this.ticket != ticket {
                    return;
                }
                match result {
                    Ok(files) => this.files = Some(files),
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn t(&self, english: &'static str, chinese: &'static str) -> &'static str {
        match self.language {
            Language::English => english,
            Language::Chinese => chinese,
        }
    }
}

impl Render for TurnReviewSidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        let title = match self.files.as_ref() {
            Some(files) => format!(
                "{} {} {}",
                self.t("This turn changed", "本轮改了"),
                files.files.len(),
                self.t("files", "个文件")
            ),
            None => self.t("Changes in this turn", "本轮改动").to_owned(),
        };
        let focus = self.focus.clone();
        let mut body = div()
            .id("turn-review-sidebar")
            .h_full()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme.panel)
            .font_family(theme.ui_font.clone())
            .track_focus(&focus)
            .focusable()
            .tab_stop(true)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let count = this.files.as_ref().map_or(0, |files| files.files.len());
                if count == 0 {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "up" => this.active = this.active.checked_sub(1).unwrap_or(count - 1),
                    "down" => this.active = (this.active + 1) % count,
                    "enter" | "space" => {
                        let file =
                            &this.files.as_ref().expect("count was nonzero").files[this.active];
                        cx.emit(TurnReviewSidebarEvent::OpenDiff {
                            path: file.path.clone(),
                            from: this.from.clone(),
                            to: this.to.clone(),
                        });
                        cx.stop_propagation();
                        return;
                    }
                    _ => return,
                }
                this.scroll.scroll_to_item(this.active);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                div()
                    .flex_none()
                    .px(px(12.))
                    .py(px(10.))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().text_color(theme.text).child(title)),
            );
        let list = match (&self.files, &self.error) {
            (_, Some(error)) => div()
                .p(px(8.))
                .text_size(px(12.))
                .text_color(theme.danger)
                .child(error.clone())
                .into_any_element(),
            (None, None) => div()
                .p(px(8.))
                .text_size(px(12.))
                .text_color(theme.muted)
                .child(self.t("Loading changed files…", "正在读取改动文件…"))
                .into_any_element(),
            (Some(files), None) if files.files.is_empty() => div()
                .p(px(8.))
                .text_size(px(12.))
                .text_color(theme.muted)
                .child(self.t("No file changes.", "没有文件改动。"))
                .into_any_element(),
            (Some(files), None) => files
                .files
                .iter()
                .enumerate()
                .fold(div().flex().flex_col(), |list, (index, file)| {
                    let path = file.path.clone();
                    let from = self.from.clone();
                    let to = self.to.clone();
                    let key_path = path.clone();
                    let key_from = from.clone();
                    let key_to = to.clone();
                    let counts = if file.binary == Some(true) {
                        self.t("Binary", "二进制").to_owned()
                    } else {
                        format!(
                            "+{} −{}",
                            file.added.unwrap_or(0),
                            file.removed.unwrap_or(0)
                        )
                    };
                    let selected = theme.selected;
                    let active = index == self.active;
                    list.child(
                        div()
                            .id(SharedString::from(format!("turn-review-file/{path}")))
                            .accessibility_id(SharedString::from(format!(
                                "turn-review-file/{path}"
                            )))
                            .role(Role::Button)
                            .aria_label(file.path.clone())
                            .focusable()
                            .tab_stop(true)
                            .cursor_pointer()
                            .rounded(px(5.))
                            .px(px(7.))
                            .py(px(6.))
                            .when(active, |row| row.bg(selected))
                            .hover(move |row| row.bg(selected))
                            .active(move |row| row.bg(theme.accent.opacity(0.2)))
                            .focus_visible(move |row| row.border_2().border_color(theme.accent))
                            .on_key_down(cx.listener(move |_, event: &KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "space" | "enter") {
                                    cx.emit(TurnReviewSidebarEvent::OpenDiff {
                                        path: key_path.clone(),
                                        from: key_from.clone(),
                                        to: key_to.clone(),
                                    });
                                    cx.stop_propagation();
                                }
                            }))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(TurnReviewSidebarEvent::OpenDiff {
                                    path: path.clone(),
                                    from: from.clone(),
                                    to: to.clone(),
                                })
                            }))
                            .child(
                                div()
                                    .truncate()
                                    .text_color(theme.text)
                                    .child(file.path.clone()),
                            )
                            .child(
                                div()
                                    .mt(px(2.))
                                    .flex()
                                    .justify_between()
                                    .text_size(px(11.))
                                    .text_color(theme.muted)
                                    .child(file.status.clone())
                                    .child(counts),
                            ),
                    )
                })
                .into_any_element(),
        };
        body = body.child(
            div()
                .id("turn-review-file-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .p(px(6.))
                .child(list),
        );
        body
    }
}
