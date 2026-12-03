//! Public entry points shared by the session menu, turn footer and command palette.
use super::*;
pub use threadterm_workbench::review::ReviewScope;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Surface {
    Browser { service: Option<u16> },
    Terminal { session_id: Option<String> },
    Files,
    File { path: String, line: Option<u32> },
    Search,
    Review { scope: ReviewScope },
    Details,
}

const TOOLS: [(&str, &str, &str, &str); 5] = [
    ("b", "globe", "打开浏览器…", "Open browser…"),
    ("t", "square-terminal", "终端", "Terminal"),
    ("f", "files", "文件", "Files"),
    ("d", "file-diff", "审查", "Review"),
    ("s", "search", "搜索", "Search"),
];

/// Width of the tool menu's key column: the widest key (M-sized) at 12 px, centred.
const SHORTCUT_COLUMN: f32 = 14.;

pub(super) fn sheet_width(viewport: f32) -> f32 {
    if viewport < 760. {
        (viewport * 0.88).min(384.)
    } else {
        (viewport * 0.42).clamp(320., 448.)
    }
}

pub(super) fn inline_width(preferred: f32, viewport: f32, workspace: f32) -> f32 {
    let maximum = (viewport * 0.7)
        .floor()
        .min(workspace.floor() - 360.)
        .max(360.);
    preferred.clamp(360., maximum)
}

fn move_tool(index: usize, forward: bool, enabled: &[bool; 5]) -> usize {
    (1..=TOOLS.len())
        .map(|step| (index + if forward { step } else { TOOLS.len() - step }) % TOOLS.len())
        .find(|i| enabled[*i])
        .unwrap_or(index)
}

impl Shell {
    pub fn open_surface(&mut self, surface: Surface, window: &mut Window, cx: &mut Context<Self>) {
        let content = match surface {
            Surface::Browser { service } => {
                let service =
                    service.or_else(|| self.session_content().and_then(|s| s.recent_browser));
                Content::Browser { service }
            }
            Surface::Terminal { session_id } => Content::Terminal {
                session_id: session_id.or_else(|| self.resolve_panel_terminal()),
            },
            Surface::Files => Content::Files,
            Surface::Search => Content::Search,
            Surface::Review { scope } => {
                self.open_content(Content::Review, window, cx);
                self.choose_review_scope(scope, window, cx);
                return;
            }
            Surface::File { path, line } => {
                self.open_document_at(path, line.map(|n| (n, 1)), window, cx);
                return;
            }
            Surface::Details => {
                self.open_session_details(window.focused(cx), window, cx);
                return;
            }
        };
        self.open_content(content, window, cx);
    }

    pub fn toggle_right_panel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self
            .active
            .clone()
            .filter(|_| self.page == Page::Session && self.catalogue_scope.is_none())
        else {
            return;
        };
        self.dismiss_overview_popover();
        if self.panel_open() && !self.fullscreen {
            let local = self.computers.as_ref().map(|hub| hub.read(cx).local_settings_store())
                .unwrap_or_else(|| self.store.clone());
            let motion = crate::settings::motion::preference(&local.read(cx).settings);
            let duration = motion.duration_ms(cx.reduce_motion());
            if duration > 0 {
                let viewport = f32::from(w.viewport_size().width);
                let width = self.panel_width(viewport, (viewport - self.catalog_sidebar_width()).max(1.));
                let sheet = viewport <= 980. && !self.session_content().is_some_and(|state| state.maximized);
                let start = std::time::Instant::now();
                self.tool_panel_closing = Some((start, width, sheet, duration));
                cx.spawn(async move |shell, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(duration)).await;
                    let _ = shell.update(cx, |shell, cx| {
                        if shell.tool_panel_closing.is_some_and(|(closing, ..)| closing == start) {
                            shell.tool_panel_closing = None;
                            cx.notify();
                        }
                    });
                }).detach();
            }
        } else {
            self.tool_panel_closing = None;
        }
        let state = self.content.sessions.entry(id).or_default();
        state.open = !state.open;
        self.content.menu_open = false;
        if state.open {
            self.activate_content(None, w, cx);
            if self.selected_content().is_none() {
                self.content.chooser.focus(w, cx);
            }
        } else {
            state.maximized = false;
            self.browser_open = false;
            self.details_open = false;
            self.focus_session(w, cx);
        }
        self.persist_panel();
        cx.notify();
    }

    pub(super) fn maximize_panel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.panel_open() {
            self.toggle_right_panel(w, cx);
        }
        if let Some(state) = self
            .active
            .as_ref()
            .and_then(|id| self.content.sessions.get_mut(id))
        {
            state.maximized = !state.maximized;
            self.persist_panel();
            cx.notify();
        }
    }

    fn tool_reason(&self, i: usize, cx: &App) -> Option<&'static str> {
        let scope = self.panel_scope(cx);
        if i != 0 && scope.is_none() {
            return Some(if self.zh {
                "先选择文件夹"
            } else {
                "Choose a folder first"
            });
        }
        if i == 3
            && !self
                .projects
                .iter()
                .any(|p| p.git && Some(&p.id) == scope.as_ref().map(|s| &s.project_id))
        {
            return Some(if self.zh {
                "需要可审查的 Git 仓库"
            } else {
                "Requires a Git repository"
            });
        }
        None
    }

    fn choose_tool(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.tool_reason(i, cx).is_some() {
            return;
        }
        self.open_surface(
            match i {
                0 => Surface::Browser { service: None },
                1 => Surface::Terminal { session_id: None },
                2 => Surface::Files,
                3 => Surface::Review {
                    scope: ReviewScope::WorkingTree,
                },
                _ => Surface::Search,
            },
            w,
            cx,
        );
    }

    pub(super) fn choose_panel_folder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_overview_popover();
        self.choosing_folder = true;
        self.open_surface(Surface::Files, w, cx);
    }

    pub(super) fn toggle_tool_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.content.menu_open {
            self.dismiss_tool_menu(w, cx);
            cx.notify();
            return;
        }
        self.content.menu_open = self.selected_content().is_some();
        self.content.tool_index = 0;
        self.content.chooser.focus(w, cx);
        cx.notify();
    }

    fn dismiss_tool_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.content.menu_open = false;
        self.previous_focus = Some(self.content.add_button.downgrade());
        self.restore_focus(w, cx);
    }

    pub(super) fn tool_chooser(&self, popup: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let tokens: mac::Tokens = p.into();
        let tool_backing = if popup {
            tokens.menu_fill()
        } else {
            p.bg
        };
        let mut rows = div()
            .id("tool-chooser")
            .role(Role::Menu)
            .accessibility_id("tool-chooser")
            .track_focus(&self.content.chooser)
            .w_full()
            .max_w(px(320.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.modifiers != Modifiers::default() {
                    return;
                }
                let key = e.keystroke.key.as_str();
                let enabled = std::array::from_fn(|i| s.tool_reason(i, cx).is_none());
                match key {
                    "up" | "left" => {
                        s.content.tool_index = move_tool(s.content.tool_index, false, &enabled)
                    }
                    "down" | "right" => {
                        s.content.tool_index = move_tool(s.content.tool_index, true, &enabled)
                    }
                    "enter" | "space" => s.choose_tool(s.content.tool_index, w, cx),
                    "escape" if popup => s.dismiss_tool_menu(w, cx),
                    key => {
                        if let Some(i) = TOOLS.iter().position(|(k, ..)| *k == key) {
                            s.choose_tool(i, w, cx);
                        } else {
                            return;
                        }
                    }
                }
                cx.stop_propagation();
                cx.notify();
            }));
        if !popup {
            rows = rows.child(
                div()
                    .w_full()
                    .mb(px(10.))
                    .text_center()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(14.))
                    .child(if zh { "打开工具" } else { "Open a tool" }),
            );
        }
        for (i, (key, glyph, cn, en)) in TOOLS.iter().enumerate() {
            let label = if zh { *cn } else { *en };
            let reason = self.tool_reason(i, cx);
            let selected = i == self.content.tool_index && reason.is_none();
            let optical_offset = match (zh, *glyph) {
                (true, "globe" | "square-terminal" | "search") => 0.5,
                (true, "file-diff") => -0.5,
                _ => 0.,
            };
            let description = if zh {
                [
                    "打开本会话的网页",
                    "查看本会话关联的终端",
                    "浏览当前工作树的文件",
                    "审查当前工作区的改动",
                    "搜索当前工作树的文件内容",
                ][i]
            } else {
                [
                    "Open a page for this session",
                    "Choose a terminal in this worktree",
                    "Browse files in this worktree",
                    "Review working tree changes",
                    "Search file contents in this worktree",
                ][i]
            };
            rows = rows.child(
                threadterm_mac::menu_item(("choose-tool", i), label, tokens, selected, reason.is_some())
                    .accessibility_id(format!("choose-tool-{key}"))
                    .aria_description(reason.unwrap_or(description)).aria_keyshortcuts(key.to_uppercase())
                    .focusable(false)
                    // One neutral fill for the keyboard's row, as for the pointer's (menu standard): no bold, so the
                    // label and its key keep their place when the selection moves.
                    .when(selected, |row| row.bg(tokens.selected).text_color(tokens.text))
                    .hover(move |row| row.bg(if selected { tokens.selected } else { tokens.hover }).text_color(tokens.text))
                    .active(move |row| row.bg(tokens.selected).text_color(tokens.text))
                    .when(!popup, |row| row.h(px(threadterm_mac::BUTTON_HEIGHT)))
                    .tooltip(move |w, cx| crate::tooltip(reason.unwrap_or(description), w, cx))
                    .on_click(cx.listener(move |s, _, w, cx| s.choose_tool(i, w, cx)))
                    .child(
                        div().size(px(16.)).flex_none().relative().top(px(optical_offset)).child(if reason.is_some() {
                            crate::icons::tool_icon_with_ink(glyph, 16., p.muted)
                        } else {
                            crate::icons::tool_icon(glyph, 16., p, tool_backing)
                        }),
                    )
                    .child(div().flex_1().text_size(px(13.)).child(label))
                    // Single keys of different widths (B, T, F, D, S) share one centred column.
                    .child(
                        div()
                            .flex_none()
                            .w(px(SHORTCUT_COLUMN))
                            .text_center()
                            .text_size(px(12.))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(tokens.muted)
                            .child(key.to_uppercase()),
                    ),
            );
        }
        if self.panel_scope(cx).is_none() {
            rows = rows.child(
                gpui_kit::base::Button::new("chooser-assign-folder")
                    .h(px(28.))
                    .px(px(10.))
                    .accessibility_label(if zh {
                        "选择文件夹"
                    } else {
                        "Choose folder"
                    })
                    .text_size(px(12.))
                    .text_color(p.primary)
                    .cursor_pointer()
                    .child(if zh {
                        "选择文件夹…"
                    } else {
                        "Choose folder…"
                    })
                    .on_click(cx.listener(|s, _, w, cx| s.choose_panel_folder(w, cx))),
            );
        }
        if popup {
            let Some(bounds) = self.content.tool_menu_trigger.bounds() else {
                return div().into_any_element();
            };
            return deferred(
                mac::menu_below(bounds, mac::MenuAlignment::Trailing).child(
                    mac::menu(p.into()).w(px(242.))
                    .on_mouse_down_out(cx.listener(|s, event: &MouseDownEvent, _, cx| {
                        if !s.content.tool_menu_trigger.bounds().is_some_and(|bounds| bounds.contains(&event.position)) {
                            s.content.menu_open = false;
                            cx.notify();
                        }
                    }))
                    .child(rows),
                ),
            )
            .into_any_element();
        }
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .px(px(24.))
            .child(
                rows.child(
                    div()
                        .w_full()
                        .mt(px(10.))
                        .text_center()
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child(if zh {
                            "↑↓ 选择 · Enter 打开 · 单键直达"
                        } else {
                            "↑↓ Select · Enter to open · Letter shortcuts"
                        }),
                ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{TOOLS, inline_width, move_tool, sheet_width, worth_opening_review};

    #[test]
    fn automatic_review_threshold_counts_files_or_changed_lines() {
        assert!(!worth_opening_review(2, 49));
        assert!(worth_opening_review(2, 50));
        assert!(worth_opening_review(3, 0));
    }
    #[test]
    fn widths_use_viewport_for_sheet_and_reserve_chat_inline() {
        assert_eq!(inline_width(540., 1440., 1196.), 540.);
        assert_eq!(inline_width(800., 1000., 756.), 396.);
        assert_eq!(inline_width(2000., 1440., 1440.), 1008.);
        assert_eq!(sheet_width(900.), 378.);
        assert_eq!(sheet_width(320.), 281.6);
    }
    #[test]
    fn launcher_keys_match_the_rows_and_arrows_skip_disabled_tools() {
        assert_eq!(TOOLS.map(|t| t.0), ["b", "t", "f", "d", "s"]);
        let available = [true, false, true, false, true];
        assert_eq!(move_tool(0, true, &available), 2);
        assert_eq!(move_tool(0, false, &available), 4);
    }
}

impl Shell {
    pub(super) fn panel_layout_shortcut(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.page != Page::Session || self.active.is_none() || self.catalogue_scope.is_some() {
            return false;
        }
        let m = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        if key == "escape"
            && !e.is_held
            && (self.content.tab_menu.is_some() || self.content.dirty_close.is_some())
        {
            self.content.tab_menu = None;
            self.content.tab_menu_position = None;
            self.content.dirty_close = None;
            self.content.panel_save_error = None;
            self.content.panel_save_pending.clear();
            self.focus_panel_area(w, cx);
            cx.notify();
            cx.stop_propagation();
            return true;
        }
        if self.content.menu_open {
            return false;
        }
        if key == "f6" && !m.alt && !m.platform && !self.covered() {
            self.cycle_workspace_area(m.shift, w, cx);
            cx.stop_propagation();
            return true;
        }
        if key == "tab"
            && !m.control
            && !m.alt
            && !m.platform
            && self.panel_open()
            && f32::from(w.viewport_size().width) <= 980.
            && !self.covered()
        {
            if m.shift {
                w.focus_prev(cx);
            } else {
                w.focus_next(cx);
            }
            if !self.content.panel_focus.contains_focused(w, cx) {
                self.focus_panel_area(w, cx);
            }
            cx.stop_propagation();
            return true;
        }
        if !m.control && key == "escape" && !e.is_held {
            if !self.overview_overlay_open()
                || self.menu.is_some() || self.runs.covered() || self.header_branch.is_some()
            {
                return false;
            }
            self.dismiss_overview_popover();
            self.focus_session(w, cx);
        } else if m.control && !m.function && !m.platform && !e.is_held {
            let overlay = self.overview_overlay_open();
            if self.covered() && !overlay {
                return false;
            }
            let in_terminal = w.context_stack().iter().any(|c| c.contains("Terminal"));
            if self.panel_open()
                && self.content.panel_focus.contains_focused(w, cx)
                && !in_terminal
                && self.handle_panel_tab_key(e, w, cx)
            {
                cx.stop_propagation();
                return true;
            }
            match (key, m.alt, m.shift) {
                ("b", true, false) => self.toggle_right_panel(w, cx),
                ("b", false, true) if !in_terminal => self.toggle_overview(w, cx),
                ("j", false, false) => self.toggle_terminal_drawer(w, cx),
                ("e", true, false) => self.maximize_panel(w, cx),
                ("e", false, true) if !self.shortcut_belongs_to_control(w, cx) => {
                    self.open_surface(Surface::Files, w, cx)
                }
                ("f", false, true) if !self.shortcut_belongs_to_control(w, cx) => {
                    self.open_surface(Surface::Search, w, cx)
                }
                ("g", false, true) if !self.shortcut_belongs_to_control(w, cx) => self
                    .open_surface(
                        Surface::Review {
                            scope: ReviewScope::WorkingTree,
                        },
                        w,
                        cx,
                    ),
                ("p", false, false) if !self.shortcut_belongs_to_control(w, cx) => {
                    self.open_surface(Surface::Files, w, cx);
                    if let Some(wb) = self.content_workbench(w, cx) {
                        wb.update(cx, |wb, cx| wb.focus_file_finder(w, cx));
                    }
                }
                ("t", false, false)
                    if self.panel_open()
                        && self.content.panel_focus.contains_focused(w, cx)
                        && !in_terminal =>
                {
                    self.toggle_tool_menu(w, cx)
                }
                _ => return false,
            }
        } else {
            return false;
        }
        cx.notify();
        cx.stop_propagation();
        true
    }

    pub(super) fn dismiss_panel_layer(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.page != Page::Session || self.catalogue_scope.is_some() || !self.panel_open() || self.covered()
        {
            return false;
        }
        if self.dismiss_details_intent(w, cx) {
            return true;
        }
        if f32::from(w.viewport_size().width) > 980. || navigation::input_context(&w.context_stack()) {
            return false;
        }
        self.toggle_right_panel(w, cx);
        true
    }
}

fn worth_opening_review(files: u64, lines: u64) -> bool {
    files >= 3 || lines >= 50
}

impl Shell {
    fn can_reveal_turn(&self, owner: &str, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.active.as_deref() == Some(owner)
            && self.page == Page::Session
            && self.catalogue_scope.is_none()
            && !self.covered()
            && !self.panel_open()
            && !self.fullscreen
            && !self.window_hidden
            && !self.shortcut_belongs_to_control(w, cx)
            && !self.drawer_visible()
            && gpui_kit::base::TextSelection::selected_text(w, cx).is_empty()
    }

    pub(super) fn consider_turn_review(
        &mut self,
        event: &threadterm_client::protocol::RuntimeEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.event != "chat.item" {
            return;
        }
        let data = &event.data;
        let (Some(owner), Some(range)) =
            (data["sessionId"].as_str(), data["item"].get("turnReview"))
        else {
            return;
        };
        let Ok(range) =
            serde_json::from_value::<threadterm_client::protocol::ChatTurnReview>(range.clone())
        else {
            return;
        };
        if range.file_count == 0 || self.active.as_deref() != Some(owner) {
            return;
        }
        let state = self.content.sessions.entry(owner.to_owned()).or_default();
        if state.last_auto_review.as_ref() == Some(&range.to) {
            return;
        }
        state.last_auto_review = Some(range.to.clone());
        self.persist_panel();
        if !self.can_reveal_turn(owner, w, cx) {
            return;
        }
        if worth_opening_review(range.file_count, 0) {
            self.reveal_turn(&range, w, cx);
            return;
        }
        let read = self.store.read(cx).request(
            "review.changes",
            serde_json::json!({"sessionId":owner,"from":range.from,"to":range.to}),
        );
        let owner = owner.to_owned();
        cx.spawn_in(w, async move |shell, cx| {
            let Ok(response) = read.await else { return };
            let lines = response["files"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|f| f["added"].as_u64().unwrap_or(0) + f["removed"].as_u64().unwrap_or(0))
                .sum();
            if worth_opening_review(range.file_count, lines) {
                let _ = shell.update_in(cx, |s, w, cx| {
                    if s.session_content()
                        .and_then(|st| st.last_auto_review.as_ref())
                        == Some(&range.to)
                        && s.can_reveal_turn(&owner, w, cx)
                    {
                        s.reveal_turn(&range, w, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn reveal_turn(
        &mut self,
        range: &threadterm_client::protocol::ChatTurnReview,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = w.focused(cx);
        self.open_content(Content::Review, w, cx);
        self.choose_turn_range(range, w, cx);
        if let Some(focus) = focus {
            focus.focus(w, cx);
        }
    }
}

impl Shell {
    fn focus_panel_area(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.selected_content().is_none() {
            self.content.chooser.focus(w, cx);
        } else {
            self.content.add_button.focus(w, cx);
        }
    }

    fn cycle_workspace_area(&mut self, reverse: bool, w: &mut Window, cx: &mut Context<Self>) {
        let panel = self.panel_open();
        if panel && f32::from(w.viewport_size().width) <= 980. {
            self.focus_panel_area(w, cx);
            return;
        }
        let maximized = panel && self.session_content().is_some_and(|s| s.maximized);
        let regions = [
            &self.sidebar_area,
            &self.chat_area,
            &self.content.panel_focus,
            &self.drawer_area,
        ];
        let visible = [
            !self.fullscreen,
            !maximized,
            panel && !self.fullscreen,
            self.drawer_visible() && !maximized,
        ];
        let current = regions
            .iter()
            .position(|h| h.contains_focused(w, cx))
            .unwrap_or(1);
        self.area_history[current] = w.focused(cx).map(|h| h.downgrade());
        let next = (1..=4)
            .map(|step| (current + (if reverse { 4 - step } else { step })) % 4)
            .find(|i| visible[*i])
            .unwrap_or(current);
        if let Some(h) = self.area_history[next].as_ref().and_then(|h| h.upgrade()) {
            h.focus(w, cx);
            if regions[next].contains_focused(w, cx) {
                return;
            }
        }
        match next {
            1 => self.focus_session(w, cx),
            2 => self.focus_panel_area(w, cx),
            n => regions[n].focus(w, cx),
        }
    }
}
