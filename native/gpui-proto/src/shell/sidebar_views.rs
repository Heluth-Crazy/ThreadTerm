//! Sidebar navigation, mode controls and shortcuts to the session tool panel.
use super::*;
use threadterm_mac as mac;
use crate::new_session::DraftScope;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarView {
    #[default]
    Sessions,
    Files,
    Search,
    Git,
}

impl SidebarView {
    fn shortcut(key: &str) -> Option<Self> {
        match key.to_ascii_lowercase().as_str() {
            "1" | "!" => Some(Self::Sessions),
            "e" => Some(Self::Files),
            "f" => Some(Self::Search),
            "g" => Some(Self::Git),
            _ => None,
        }
    }
}

impl Shell {
    pub fn show_sidebar_view(
        &mut self,
        view: SidebarView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use super::right_panel::{ReviewScope, Surface};
        match view {
            SidebarView::Sessions => {
                self.show_sidebar_by_user();
                self.catalogue_state.tree_focus.focus(window, cx);
                cx.notify();
            }
            SidebarView::Files => self.open_surface(Surface::Files, window, cx),
            SidebarView::Search => self.open_surface(Surface::Search, window, cx),
            SidebarView::Git => self.open_surface(
                Surface::Review {
                    scope: ReviewScope::WorkingTree,
                },
                window,
                cx,
            ),
        }
    }

    pub(super) fn sidebar_shortcut(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = e.keystroke.modifiers;
        if !m.control || !m.shift || m.alt || m.platform || self.covered() {
            return false;
        }
        let Some(view) = SidebarView::shortcut(&e.keystroke.key) else {
            return false;
        };
        self.show_sidebar_view(view, window, cx);
        cx.stop_propagation();
        true
    }

    pub(super) fn active_draft_scope(&self, cx: &App) -> DraftScope {
        let folder = self.panel_scope(cx);
        let scoped_project = self.catalogue_state.scope_project.as_deref();
        let scope_matches_open_session = scoped_project.is_none_or(|project_id| {
            folder
                .as_ref()
                .is_some_and(|folder| folder.project_id == project_id)
        });
        DraftScope {
            machine: Some(self.machine.as_ref().map_or("local", |m| &m.id).to_owned()),
            project_id: scoped_project
                .map(str::to_owned)
                .or_else(|| folder.as_ref().map(|folder| folder.project_id.clone())),
            // A named list scope has priority over a chat in another project.
            // Retain the current worktree only when it belongs to that scope.
            worktree_path: scope_matches_open_session
                .then(|| folder.and_then(|folder| folder.worktree_path))
                .flatten(),
            agent: self
                .active
                .as_ref()
                .and_then(|id| self.sessions.iter().find(|s| &s.id == id))
                .map(|s| s.provider.clone()),
        }
    }

    pub(super) fn sidebar_jump(&self, picture: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let t = p.into();
        let muted = if picture {
            self.chrome_muted.unwrap_or(p.muted)
        } else {
            p.muted
        };
        let label = if self.zh {
            "搜索会话和命令"
        } else {
            "Search sessions and commands"
        };
        mac::field(t)
            .id("sidebar-jump")
            .accessibility_id("command-search")
            .role(Role::Button)
            .aria_label(label)
            .focusable()
            .tab_stop(true)
            .flex_none()
            .h(px(28.))
            .mx(px(10.))
            .mt(px(6.))
            .mb(px(8.))
            .px(px(8.))
            .border_0()
            // Over a window picture the sidebar is frost of varying tone, so the field keeps the translucent fill
            // (as the segment track does) instead of one pre-blended with the plain sidebar colour.
            .bg(if picture {
                p.fill_selected
            } else {
                p.sidebar.blend(p.fill_selected)
            })
            .flex()
            .items_center()
            .gap(px(7.))
            .cursor_pointer()
            // Over a picture hover and press deepen the translucent fill instead of lightening it.
            .hover(move |s| {
                s.bg(if picture {
                    p.fill_selected.opacity(1.5)
                } else {
                    p.fill_hover
                })
            })
            .active(move |s| {
                s.bg(if picture {
                    p.fill_selected.opacity(2.)
                } else {
                    p.fill_selected
                })
            })
            .on_click(cx.listener(|shell, _, window, cx| shell.open_command(window, cx)))
            .child(crate::icon("search", 14., muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(p.text)
                    .child(label),
            )
            .child(div().text_size(px(11.)).text_color(muted).child("Ctrl K"))
    }

    /// The two equal 24 px segments replace the legacy left-side surface
    /// switch and the tree's old 项目 / 最近 toggle. Mode persistence, list
    /// selection, and scroll restoration belong to `set_sidebar_mode`.
    pub(super) fn sidebar_segments(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let selected_mode = self.catalogue_state.mode;
        div()
            .id("sidebar-mode")
            .accessibility_id("sidebar-mode")
            .role(Role::Group)
            .aria_label(if zh { "侧栏模式" } else { "Sidebar mode" })
            .flex()
            .flex_none()
            .mx(px(10.))
            .mb(px(6.))
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(8.))
            .bg(p.fill_selected)
            .children(
                [
                    (
                        super::sidebar_modes::SidebarMode::Worktree,
                        "sidebar-mode-worktree",
                        "工作树",
                        "Worktree",
                    ),
                    (
                        super::sidebar_modes::SidebarMode::Sessions,
                        "sidebar-mode-sessions",
                        "会话",
                        "Sessions",
                    ),
                ]
                .into_iter()
                .map(|(mode, id, cn, en)| {
                    let selected = mode == selected_mode;
                    let label = if zh { cn } else { en };
                    div()
                        .id(id)
                        .accessibility_id(id)
                        .role(Role::Tab)
                        .aria_label(label)
                        .aria_selected(selected)
                        .track_focus(&self.catalogue_state.segment_focus[mode.index()].clone().tab_stop(selected))
                        .focusable()
                        .tab_stop(selected)
                        .flex_1()
                        .min_w_0()
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(3.))
                        .rounded(px(6.))
                        .text_size(px(13.))
                        .text_color(p.muted)
                        .cursor_pointer()
                        .when(selected, |b| {
                            b.bg(p.control)
                                .text_color(p.text)
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .hover(move |s| s.bg(p.fill_hover))
                        .active(move |s| s.bg(p.fill_selected))
                        .focus_visible(move |s| threadterm_mac::focus_ring(s, p.into()))
                        .on_key_down(cx.listener(move |shell, event: &KeyDownEvent, window, cx| {
                            let key = event.keystroke.key.to_ascii_lowercase();
                            match key.as_str() {
                                "left" => shell.catalogue_state.segment_focus
                                    [super::sidebar_modes::SidebarMode::Worktree.index()]
                                .focus(window, cx),
                                "right" => shell.catalogue_state.segment_focus
                                    [super::sidebar_modes::SidebarMode::Sessions.index()]
                                .focus(window, cx),
                                "space" | "enter" => shell.set_sidebar_mode(mode, window, cx),
                                _ => return,
                            }
                            cx.stop_propagation();
                        }))
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            shell.set_sidebar_mode(mode, window, cx)
                        }))
                        .child(label)
                }),
            )
    }


}

pub(super) fn pending_badge(n: usize, p: Palette) -> Div {
    div()
        .flex_none()
        .h(px(16.))
        .px(px(5.))
        .rounded(px(8.))
        .flex()
        .items_center()
        .bg(rgba(0xff9f0a29))
        .text_color(rgb(if p.dark { 0xffcb7d } else { 0x8a5300 }))
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .child(pending_badge_label(n))
}

pub(super) fn pending_badge_label(n: usize) -> String {
    match n {
        0 => String::new(),
        100.. => "99+".into(),
        _ => n.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{SidebarView, pending_badge_label};
    #[test]
    fn shortcuts_route_the_catalogue_and_workbench_tools() {
        for (key, view) in [
            ("!", SidebarView::Sessions),
            ("1", SidebarView::Sessions),
            ("E", SidebarView::Files),
            ("f", SidebarView::Search),
            ("g", SidebarView::Git),
        ] {
            assert_eq!(SidebarView::shortcut(key), Some(view));
        }
        assert_eq!(SidebarView::shortcut("k"), None);
    }
    #[test]
    fn shortcuts_select_the_four_sidebar_views() {
        assert_eq!(SidebarView::shortcut("1"), Some(SidebarView::Sessions));
        assert_eq!(SidebarView::shortcut("e"), Some(SidebarView::Files));
        assert_eq!(SidebarView::shortcut("F"), Some(SidebarView::Search));
        assert_eq!(SidebarView::shortcut("g"), Some(SidebarView::Git));
        assert_eq!(SidebarView::shortcut("s"), None);
    }

    #[test]
    fn attention_badges_hide_zero_and_cap_large_counts() {
        assert_eq!(pending_badge_label(0), "");
        assert_eq!(pending_badge_label(7), "7");
        assert_eq!(pending_badge_label(99), "99");
        assert_eq!(pending_badge_label(100), "99+");
    }
}
