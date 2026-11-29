use super::catalogue_preferences::{MachinePreference, Preferences};
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SidebarMode {
    #[default]
    Worktree,
    Sessions,
}

impl SidebarMode {
    pub(super) fn index(self) -> usize {
        match self {
            Self::Worktree => 0,
            Self::Sessions => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LocatorEdge {
    Above,
    Below,
}

pub(super) fn locator_edge(
    viewport: Bounds<Pixels>,
    row: Bounds<Pixels>,
    scroll_offset: Pixels,
) -> Option<LocatorEdge> {
    if row.bottom() + scroll_offset <= viewport.top() {
        Some(LocatorEdge::Above)
    } else if row.top() + scroll_offset >= viewport.bottom() {
        Some(LocatorEdge::Below)
    } else {
        None
    }
}

#[derive(Default)]
pub(super) struct ModeCursor {
    pub(super) selected_row: Option<String>,
    pub(super) tree_scroll: ScrollHandle,
    // One entry per direct child of the scroll container, including headings.
    pub(super) layout: Vec<Option<String>>,
    pub(super) locator: Option<LocatorEdge>,
    pub(super) scroll_target: std::cell::Cell<Option<String>>,
}

impl ModeCursor {
    pub(super) fn child_index(&self, key: &str) -> Option<usize> {
        self.layout
            .iter()
            .position(|row| row.as_deref() == Some(key))
    }

    /// Align keyboard navigation with a visible selection. A hidden selection
    /// is represented by its folded row's fill and leaves the cursor in place.
    pub(super) fn select_conversation(&mut self, id: &str) {
        let key = match id.strip_prefix("group:") {
            Some(room) => format!("group-row-{room}"),
            None => format!("session-{id}"),
        };
        if self.child_index(&key).is_some() {
            self.selected_row = Some(key);
        }
    }

    fn neighbour<'a>(&self, old_index: usize, new: &'a [Option<String>]) -> Option<&'a str> {
        // Prefer the following row when an archived identity and its neighbour
        // were equally close. The key, not the former row's index, survives a sort.
        let surviving: HashSet<&str> = new.iter().flatten().map(String::as_str).collect();
        self.layout
            .iter()
            .enumerate()
            .filter_map(|(i, key)| Some((i, key.as_deref()?)))
            .filter_map(|(i, key)| {
                Some(((i.abs_diff(old_index), i < old_index), *surviving.get(key)?))
            })
            .min_by_key(|(distance, _)| *distance)
            .map(|(_, key)| key)
    }
}

impl Shell {
    pub fn set_sidebar_mode(
        &mut self,
        mode: SidebarMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.catalogue_state.mode != mode {
            self.catalogue_state.scope_open = false;
            self.catalogue_state.cards.reset_order();
            self.catalogue_state.mode = mode;
            self.persist_catalogue_view();
        }
        self.catalogue_state.segment_focus[mode.index()].focus(window, cx);
        cx.notify();
    }

    pub(super) fn open_task_progress(
        &mut self,
        parent: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_session(parent.to_owned(), window, cx);
        if let Some(chat) = self.active_chat() {
            chat.update(cx, |chat, cx| chat.show_catalogue_progress(cx));
        }
    }

    pub(crate) fn load_peer_sidebar_mode(&mut self) {
        let preferences = Preferences::load(self.catalogue_preferences_root.as_deref());
        let machine = self.machine.as_ref().map_or("local", |m| m.id.as_str());
        let MachinePreference { mode, project } = preferences.machine(machine);
        self.catalogue_state.mode = mode;
        self.catalogue_state.rooms = Default::default();
        self.catalogue_state.scope_project = project;
    }

    pub(super) fn set_catalogue_scope_project(
        &mut self,
        project: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.catalogue_state.scope_project != project {
            self.catalogue_state.cards.reset_order();
            self.catalogue_state.scope_project = project;
            self.catalogue_state
                .tree_scroll
                .set_offset(Point::default());
            self.catalogue_state.layout.clear();
            self.persist_catalogue_scope();
        }
        self.catalogue_state.scope_open = false;
        cx.notify();
    }

    /// Child bounds are supplied in prepaint. Reattach a scrolled list to its
    /// old top identity after new bounds exist, including its intra-row offset.
    pub(super) fn reconcile_sidebar_layout(
        &mut self,
        layout: Vec<Option<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = self.catalogue_state.mode;
        let active_key = self
            .active
            .as_ref()
            .map(|id| match id.strip_prefix("group:") {
                Some(room) => format!("group-row-{room}"),
                None => format!("session-{id}"),
            });
        let state = &mut self.catalogue_state;
        let requested = state.scroll_target.take();
        let changed = state.layout != layout;
        if changed {
            let (anchor, displacement) = state.tree_scroll.logical_scroll_top();
            let preserve = requested.is_none() && state.tree_scroll.offset().y < px(0.);
            let survivor = preserve
                .then(|| state.neighbour(anchor, &layout))
                .flatten()
                .map(str::to_owned);
            let old_selected = state
                .selected_row
                .as_ref()
                .and_then(|row| state.child_index(row));
            let selected = state
                .selected_row
                .as_ref()
                .filter(|key| layout.iter().flatten().any(|k| k == *key))
                .cloned()
                .or_else(|| {
                    old_selected
                        .and_then(|i| state.neighbour(i, &layout))
                        .map(str::to_owned)
                })
                .or_else(|| active_key.filter(|key| layout.iter().flatten().any(|k| k == key)))
                .or_else(|| layout.iter().flatten().next().cloned());
            let fresh = state.layout.is_empty();
            state.selected_row = selected;
            state.layout = layout;
            if let Some(key) = survivor {
                cx.on_next_frame(window, move |shell, _, cx| {
                    if shell.catalogue_state.mode != mode {
                        return;
                    }
                    let cursor = &shell.catalogue_state;
                    let scroll = &cursor.tree_scroll;
                    if let Some(b) = cursor
                        .child_index(&key)
                        .and_then(|i| scroll.bounds_for_item(i))
                    {
                        let mut at = scroll.offset();
                        at.y = (scroll.bounds().top() - b.top() + displacement)
                            .clamp(-scroll.max_offset().y, px(0.));
                        if scroll.offset() != at {
                            scroll.set_offset(at);
                            cx.notify();
                        }
                    }
                });
            } else if fresh
                && requested.is_none()
                && let Some(i) = state
                    .selected_row
                    .as_deref()
                    .and_then(|id| state.child_index(id))
            {
                state.tree_scroll.scroll_to_item(i);
            }
        }
        if let Some(key) = requested {
            if let Some(i) = state.child_index(&key) {
                state.tree_scroll.scroll_to_item(i);
            } else if let Some(i) = key
                .strip_suffix(":reveal")
                .and_then(|k| state.child_index(k))
            {
                state.tree_scroll.scroll_to_top_of_item(i);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LocatorEdge, ModeCursor, SidebarMode, locator_edge};
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn lost_anchor_follows_closest_surviving_identity_in_new_order() {
        let mut cursor = ModeCursor::default();
        cursor.layout = [None, Some("a"), Some("b"), Some("c")]
            .map(|s| s.map(str::to_owned))
            .to_vec();
        let after = [Some("c".to_owned()), None, Some("a".to_owned())];
        assert_eq!(cursor.neighbour(2, &after), Some("c"));
        assert_eq!(cursor.neighbour(1, &after), Some("a"));
    }

    #[test]
    fn session_activation_keeps_scroll_and_a_visible_keyboard_cursor() {
        let mut cursor = ModeCursor::default();
        cursor.layout = ["project-p", "session-visible", "group-row-room"]
            .map(|s| Some(s.to_owned()))
            .to_vec();
        cursor.tree_scroll.set_offset(point(px(0.), px(-82.)));

        for (conversation, expected) in [
            ("visible", "session-visible"),
            ("hidden", "session-visible"),
            ("group:room", "group-row-room"),
        ] {
            cursor.select_conversation(conversation);
            assert_eq!(cursor.selected_row.as_deref(), Some(expected));
            assert_eq!(cursor.tree_scroll.offset().y, px(-82.));
            assert!(cursor.scroll_target.take().is_none());
        }
    }

    #[test]
    fn locator_only_appears_when_the_selected_row_is_outside_the_viewport() {
        let viewport = Bounds::new(point(px(0.), px(180.)), size(px(224.), px(300.)));
        let row = Bounds::new(point(px(0.), px(510.)), size(px(224.), px(28.)));
        assert_eq!(locator_edge(viewport, row, px(0.)), Some(LocatorEdge::Below));
        assert_eq!(locator_edge(viewport, row, px(-31.)), None);
        assert_eq!(locator_edge(viewport, row, px(-357.)), None);
        assert_eq!(locator_edge(viewport, row, px(-358.)), Some(LocatorEdge::Above));
    }

    #[test]
    fn switching_mode_restores_each_cursor_and_scroll_handle() {
        let mut cursors = [ModeCursor::default(), ModeCursor::default()];
        for (mode, row, y) in [
            (SidebarMode::Worktree, "branch-main", -28.),
            (SidebarMode::Sessions, "session-pty", -82.),
        ] {
            let cursor = &mut cursors[mode.index()];
            cursor.selected_row = Some(row.into());
            cursor.tree_scroll.set_offset(point(px(0.), px(y)));
        }
        assert_eq!(cursors[0].selected_row.as_deref(), Some("branch-main"));
        assert_eq!(cursors[0].tree_scroll.offset().y, px(-28.));
        assert_eq!(cursors[1].selected_row.as_deref(), Some("session-pty"));
        assert_eq!(cursors[1].tree_scroll.offset().y, px(-82.));
    }
}
