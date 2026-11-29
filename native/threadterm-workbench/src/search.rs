use super::*;
use crate::ui::{column, glyph, line, toggle};
use gpui_kit::{
    assets::IconName as Glyph,
    component::{Selectable, Sizable, input::Input},
    prelude::FluentBuilder,
};

#[derive(Default)]
pub(super) struct SearchState {
    revision: u64,
    scroll: ScrollHandle, // ux-w1: retained across sidebar view switches
    phase: SearchPhase,
    selected: Option<SearchRow>,
}

/// A stable identity for a keyboard-addressable result row. Search results may
/// be folded by file, so a match only participates while its file is visible.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SearchRow {
    File(String),
    Match { path: String, index: usize },
}

#[derive(Default)]
enum SearchPhase {
    #[default]
    Idle,
    Pending(String),
    Results(SearchResult),
    Error(String),
}

impl SearchState {
    pub(super) fn clear(&mut self) {
        self.begin("");
    }

    fn begin(&mut self, query: &str) -> u64 {
        self.revision += 1;
        self.selected = None;
        self.phase = if query.trim().is_empty() {
            SearchPhase::Idle
        } else {
            SearchPhase::Pending(query.to_owned())
        };
        self.revision
    }

    fn finish(&mut self, revision: u64, result: Result<SearchResult, String>) -> bool {
        if revision != self.revision {
            return false;
        }
        self.phase = match result {
            Ok(result) => SearchPhase::Results(result),
            Err(error) => SearchPhase::Error(error),
        };
        true
    }
}

pub(super) struct ResultMenu {
    row: String,
    pointer: Option<Point<Pixels>>,
    focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
}

impl Workbench {
    pub(super) fn queue_search(&mut self, cx: &mut Context<Self>) {
        self.debounce = None;
        self.search_menu = None;
        let query = self.query.read(cx).value().to_string();
        let revision = self.search.begin(&query);
        cx.notify();
        if query.trim().is_empty() {
            return;
        }
        let mut args = json!({"query":query,"caseSensitive":self.options[0],"wholeWord":self.options[1],"regex":self.options[2]});
        for (key, field) in [("include", &self.include), ("exclude", &self.exclude)] {
            let value = field.read(cx).value();
            if !value.trim().is_empty() {
                args[key] = json!(value.to_string());
            }
        }
        let params = self.scope.params(args);
        let client = self.client.clone();
        self.debounce = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let result = client
                .call("filesystem.search", params)
                .await
                .map_err(|e| e.to_string());
            let _ = weak.update(cx, |this, cx| {
                if this.search.finish(revision, result) {
                    this.closed_files.clear();
                    cx.notify();
                }
            });
        }));
    }

    fn result_context(
        &mut self,
        row: String,
        pointer: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous_focus = window.focused(cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.search_menu = Some(ResultMenu {
            row,
            pointer,
            focus,
            previous_focus,
        });
        cx.notify();
    }

    fn close_result_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self.search_menu.take().and_then(|m| m.previous_focus) {
            window.focus(&previous, cx);
        }
        cx.notify();
    }

    fn reveal_result(
        &mut self,
        path: &str,
        system: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_result_menu(window, cx);
        if system {
            let root = self
                .scope
                .worktree_path
                .as_deref()
                .map(std::path::Path::new)
                .or(self.project_root.as_deref());
            if let Some(location) = root.and_then(|root| scoped_location(root, path)) {
                cx.reveal_path(&location);
            } else {
                self.issue = Some(
                    self.t("Could not locate this file.", "无法定位此文件。")
                        .into(),
                );
            }
        } else if self.sidebar_list {
            cx.emit(crate::sidebar::RevealInFiles {
                path: path.to_owned(),
            });
        } else {
            self.reveal_tree_path(path, cx);
        }
        cx.notify();
    }

    fn visible_search_rows(&self, result: &SearchResult) -> Vec<SearchRow> {
        result
            .files
            .iter()
            .flat_map(|file| {
                let path = file.path.clone();
                let file_row = SearchRow::File(path.clone());
                let matches = (!self.closed_files.contains(&path)).then(|| {
                    let match_path = path.clone();
                    (0..file.matches.len()).map(move |index| SearchRow::Match {
                        path: match_path.clone(),
                        index,
                    })
                });
                std::iter::once(file_row).chain(matches.into_iter().flatten())
            })
            .collect()
    }

    fn move_search_selection(
        &mut self,
        direction: i32,
        activate: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.sidebar_list {
            return false;
        }
        let SearchPhase::Results(result) = &self.search.phase else {
            return false;
        };
        let rows = self.visible_search_rows(result);
        let Some(next) = next_search_row_index(&rows, self.search.selected.as_ref(), direction)
        else {
            return false;
        };
        let selected = rows[next].clone();
        let match_location = if activate {
            match &selected {
                SearchRow::File(_) => None,
                SearchRow::Match { path, index } => result
                    .files
                    .iter()
                    .find(|file| file.path == *path)
                    .and_then(|file| file.matches.get(*index))
                    .map(|hit| (path.clone(), (hit.line, hit.column))),
            }
        } else {
            None
        };
        self.search.selected = Some(selected.clone());
        self.search.scroll.scroll_to_item(next);
        if activate {
            match selected {
                SearchRow::File(path) => toggle(&mut self.closed_files, &path),
                SearchRow::Match { .. } => {
                    let Some((path, location)) = match_location else {
                        return false;
                    };
                    self.open_file(path, Some(location), cx);
                }
            }
        }
        cx.notify();
        true
    }

    fn result_row(
        &self,
        id: String,
        path: &str,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key_id = id.clone();
        let mut row = self
            .row(id.clone())
            .relative()
            .role(Role::TreeItem)
            .aria_selected(selected)
            .when(selected, |row| row.bg(self.theme.selected))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, w, cx| {
                    this.result_context(key_id.clone(), Some(e.position), w, cx);
                    cx.stop_propagation();
                }),
            );
        let key_id = id.clone();
        row = row.on_key_down(cx.listener(move |this, e: &KeyDownEvent, w, cx| {
            let k = &e.keystroke;
            if k.key == "contextmenu"
                || k.key == "menu"
                || k.key == "apps"
                || (k.key.eq_ignore_ascii_case("f10") && k.modifiers.shift)
            {
                this.result_context(key_id.clone(), None, w, cx);
                cx.stop_propagation();
            }
        }));
        if let Some(menu) = self.search_menu.as_ref().filter(|m| m.row == id) {
            let first = path.to_string();
            let second = path.to_string();
            let tokens = (&self.theme).into();
            let action = |id: &'static str, label: &'static str| {
                threadterm_mac::menu_item(id, label, tokens, false, false)
                    .accessibility_id(id)
                    .child(label)
            };
            let panel = threadterm_mac::menu(tokens)
                .id("result-context-menu")
                .accessibility_id("result-context-menu")
                .aria_label(self.t("Search result actions", "搜索结果操作"))
                .role(Role::Menu)
                .track_focus(&menu.focus)
                .w(px(188.))
                .on_mouse_down_out(cx.listener(|this, _, w, cx| this.close_result_menu(w, cx)))
                .on_click(|_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                    if e.keystroke.key == "escape" {
                        this.close_result_menu(w, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    action(
                        "result-show-files",
                        self.t("Reveal in Files", "在文件中显示"),
                    )
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.reveal_result(&first, false, w, cx)),
                    ),
                )
                .child(
                    action(
                        "result-show-system",
                        self.t("Reveal in Explorer", "在资源管理器中显示"),
                    )
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.reveal_result(&second, true, w, cx)),
                    ),
                );
            let overlay = anchored()
                .snap_to_window_with_margin(px(6.))
                .when_some(menu.pointer, |anchor, pos| anchor.position(pos))
                .child(panel);
            row = row.child(
                div()
                    .absolute()
                    .left(px(16.))
                    .top(px(16.))
                    .child(deferred(overlay)),
            );
        }
        row
    }

    pub(super) fn search_ui(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let mut toggles = line().flex_none().gap(px(1.));
        for (i, (label, tip)) in [
            ("Aa", self.t("Match case", "区分大小写")),
            ("ab", self.t("Match whole word", "全字匹配")),
            (".*", self.t("Use regular expression", "使用正则表达式")),
        ]
        .into_iter()
        .enumerate()
        {
            toggles = toggles.child(
                self.text_button(("search-option", i), label)
                    .accessibility_label(tip)
                    .tooltip(tip)
                    .selected(self.options[i])
                    .w(px(24.))
                    .h(px(22.))
                    .p_0()
                    .rounded(px(5.))
                    .when(self.options[i], |b| {
                        b.bg(self.theme.selected).text_color(self.theme.accent)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.options[i] = !this.options[i];
                        this.queue_search(cx);
                    })),
            );
        }
        let frame = |state: &Entity<InputState>, label: &'static str, height: f32| {
            let focused = state.focus_handle(cx).is_focused(window);
            line()
                .w_full()
                .h(px(height))
                .flex_none()
                .pl(px(10.))
                .pr(px(4.))
                .rounded(px(9.))
                .bg(self.theme.background)
                .border_1()
                .when(focused, |field| field.border_2())
                .border_color(if focused {
                    self.theme.accent
                } else {
                    self.theme.border
                })
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(state)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .px_0()
                            .text_size(px(13.))
                            .aria_label(label)
                            .small(),
                    ),
                )
        };
        let field = frame(
            &self.query,
            self.t("Search current worktree", "搜索当前工作树的文件内容"),
            32.,
        )
        .child(toggles);
        let mut controls = column()
            .flex_none()
            .px(px(10.))
            .pt(px(10.))
            .pb(px(6.))
            .gap(px(6.))
            .child(field)
            .child(
                line().h(px(15.)).flex_none().child(
                    self.text_button(
                        "filters",
                        self.t("Files to include / exclude", "包含 / 排除的文件"),
                    )
                    .h(px(15.))
                    .p_0()
                    .aria_expanded(self.filters)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.filters = !this.filters;
                        cx.notify();
                    })),
                ),
            );
        if self.filters {
            for (input, label) in [
                (&self.include, self.t("Files to include", "包含的文件")),
                (&self.exclude, self.t("Files to exclude", "排除的文件")),
            ] {
                controls = controls.child(frame(input, label, 30.));
            }
        }
        let mut content = column()
            .size_full()
            .pr(px(11.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if !this.query.read(cx).focus_handle(cx).is_focused(window) {
                    return;
                }
                let (direction, activate) = match event.keystroke.key.as_str() {
                    "up" => (-1, false),
                    "down" => (1, false),
                    "enter" => (0, true),
                    _ => return,
                };
                if this.move_search_selection(direction, activate, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(controls);
        let result = match &self.search.phase {
            SearchPhase::Idle => {
                return content
                    .child(self.note(self.t(
                        "Search is gitignore-aware and skips binary files and files over 1 MB.",
                        "搜索会遵循 .gitignore，并跳过二进制文件和超过 1 MB 的文件。",
                    )))
                    .into_any_element();
            }
            SearchPhase::Pending(q) => {
                let label = if self.lang == Language::Chinese {
                    format!("正在搜索『{q}』")
                } else {
                    format!("Searching for “{q}”…")
                };
                return content.child(self.note(label)).into_any_element();
            }
            SearchPhase::Error(msg) => {
                return content
                    .child(self.note(msg.clone()).text_color(self.theme.danger))
                    .into_any_element();
            }
            SearchPhase::Results(result) => result,
        };
        let total = result.count();
        let files = result.files.len();
        let mut summary = if total == 0 {
            self.t("No results.", "没有结果。").to_owned()
        } else if self.lang == Language::Chinese {
            format!("{total} 处 · {files} 个文件")
        } else {
            format!(
                "{total} {} · {files} {}",
                if total == 1 { "match" } else { "matches" },
                if files == 1 { "file" } else { "files" },
            )
        };
        if result.truncated {
            summary += self.t(
                " · Results truncated; refine the search.",
                " · 结果已截断，请缩小搜索范围。",
            );
        }
        content = content.child(
            self.note(summary)
                .flex_none()
                .h(px(16.))
                .line_height(px(16.))
                .my(px(6.))
                .mx(px(14.)),
        );
        let mut tree = column()
            .id("search-results")
            .track_scroll(&self.search.scroll) // ux-w1
            .role(Role::Tree)
            .aria_label(self.t("Search results", "搜索结果"))
            .flex_1()
            .px(px(6.))
            .pt(px(2.))
            .pb(px(16.))
            .overflow_y_scroll();
        for file in &result.files {
            let path = file.path.clone();
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", &path));
            let count = file.matches.len();
            let closed = self.closed_files.contains(&path);
            let file_selection = SearchRow::File(path.clone());
            tree = tree.child(
                self.result_row(
                    format!("result/{path}"),
                    &path,
                    self.search.selected.as_ref() == Some(&file_selection),
                    cx,
                )
                .aria_label(format!("{path} ({count})"))
                .aria_level(1)
                .aria_expanded(!closed)
                .gap(px(9.))
                .pl(px(2.))
                .pr(px(6.))
                .child(glyph(if closed {
                    Glyph::ChevronRight
                } else {
                    Glyph::ChevronDown
                }))
                .child(crate::icons::optical::file_row_icon(
                    &path,
                    name,
                    &self.theme,
                    px(-1.),
                    window,
                ))
                .child(div().min_w_0().truncate().child(name.to_owned()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(self.theme.muted)
                        .child(parent.to_owned()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(self.theme.muted)
                        .rounded(px(8.))
                        .px(px(6.))
                        .bg(self.theme.hover)
                        .child(count.to_string()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.search.selected = Some(SearchRow::File(path.clone()));
                    toggle(&mut this.closed_files, &path);
                    cx.notify();
                })),
            );
            if closed {
                continue;
            }
            for (i, hit) in file.matches.iter().enumerate() {
                let path = file.path.clone();
                let match_selection = SearchRow::Match {
                    path: path.clone(),
                    index: i,
                };
                let pos = (hit.line, hit.column);
                let (before, matched, after) = hit.fragments();
                let preview = format!("{before}{matched}{after}");
                let label = format!("{path}:{}:{} {preview}", pos.0, pos.1);
                let text = StyledText::new(preview).with_highlights([(
                    before.len()..before.len() + matched.len(),
                    HighlightStyle {
                        background_color: Some(self.theme.warning.opacity(0.26)),
                        ..Default::default()
                    },
                )]);
                tree = tree.child(
                    self.result_row(
                        format!("hit/{path}/{i}"),
                        &path,
                        self.search.selected.as_ref() == Some(&match_selection),
                        cx,
                    )
                    .aria_label(label)
                    .aria_level(2)
                    .h(px(24.))
                    .pl(px(24.))
                    .pr(px(6.))
                    .font_family(self.theme.mono_font.clone())
                    .text_size(px(11.5))
                    .child(
                        div()
                            .flex_none()
                            .w(px(24.))
                            .text_right()
                            .text_color(self.theme.faint)
                            .child(pos.0.to_string()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(self.theme.muted)
                            .child(text),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.search.selected = Some(SearchRow::Match {
                            path: path.clone(),
                            index: i,
                        });
                        this.open_file(path.clone(), Some(pos), cx)
                    })),
                );
            }
        }
        content.child(tree).into_any_element()
    }
}

fn next_search_row_index(
    rows: &[SearchRow],
    selected: Option<&SearchRow>,
    direction: i32,
) -> Option<usize> {
    let last = rows.len().checked_sub(1)?;
    let current = selected.and_then(|selected| rows.iter().position(|row| row == selected));
    Some(match (current, direction.cmp(&0)) {
        (Some(index), std::cmp::Ordering::Less) => index.saturating_sub(1),
        (Some(index), std::cmp::Ordering::Greater) => (index + 1).min(last),
        (Some(index), std::cmp::Ordering::Equal) => index,
        (None, std::cmp::Ordering::Less) => last,
        (None, _) => 0,
    })
}

fn scoped_location(root: &std::path::Path, relative: &str) -> Option<std::path::PathBuf> {
    let root = root.canonicalize().ok()?;
    let file = root.join(relative).canonicalize().ok()?;
    file.starts_with(&root).then_some(file)
}

#[cfg(test)]
mod tests {
    use super::{SearchPhase, SearchResult, SearchRow, SearchState, next_search_row_index};

    #[test]
    fn sidebar_search_selection_moves_over_visible_rows() {
        let rows = vec![
            SearchRow::File("src/search.rs".into()),
            SearchRow::Match {
                path: "src/search.rs".into(),
                index: 0,
            },
            SearchRow::File("src/sidebar.rs".into()),
        ];
        assert_eq!(next_search_row_index(&rows, None, 1), Some(0));
        assert_eq!(next_search_row_index(&rows, Some(&rows[0]), 1), Some(1));
        assert_eq!(next_search_row_index(&rows, Some(&rows[1]), 1), Some(2));
        assert_eq!(next_search_row_index(&rows, Some(&rows[2]), 1), Some(2));
        assert_eq!(next_search_row_index(&rows, Some(&rows[1]), -1), Some(0));
        assert_eq!(next_search_row_index(&rows, None, -1), Some(2));
    }

    #[test]
    fn corrected_expression_supersedes_error_and_late_replies() {
        let mut state = SearchState::default();
        let invalid = state.begin("(");
        assert!(state.finish(invalid, Err("invalid regex".into())));
        let corrected = state.begin("(a)");
        assert!(matches!(&state.phase, SearchPhase::Pending(q) if q == "(a)"));
        assert!(!state.finish(invalid, Err("late error".into())));
        assert!(state.finish(
            corrected,
            Ok(SearchResult {
                files: vec![],
                truncated: false
            })
        ));
        assert!(matches!(state.phase, SearchPhase::Results(_)));
        let same_query_different_filter = state.begin("(a)");
        state.clear();
        assert!(!state.finish(
            same_query_different_filter,
            Ok(SearchResult {
                files: vec![],
                truncated: false
            })
        ));
        assert!(matches!(state.phase, SearchPhase::Idle));
    }
}
