//! Flat session cards for the sidebar's 会话 projection.
//!
//! The tree projection deliberately keeps its branch hierarchy in
//! `catalogue.rs`.  This module uses the same identities and actions while
//! presenting one card for each direct session or group room.

use std::cell::RefCell;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use threadterm_client::protocol::{Session, group::GroupSummary};

use super::catalogue_checkout::resolve_checkout;
use super::*;
use crate::sidebar::ActivationRanks;
use crate::tile;
use crate::widgets_status::{StatusWord, status_word};

/// Ordering state retained while a pointer, keyboard cursor, or menu owns a
/// card identity.
#[derive(Default)]
pub(super) struct CardsState {
    order: RefCell<CardOrder>,
    pub(super) pointer_over: std::cell::Cell<bool>,
    row_focus: RefCell<std::collections::HashMap<String, FocusHandle>>,
}

impl CardsState {
    fn focus_for(&self, row: &str, cx: &mut Context<Shell>) -> FocusHandle {
        self.row_focus
            .borrow_mut()
            .entry(row.to_owned())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    fn retain_focuses(&self, rows: &[CardIdentity<'_>]) {
        let keys: HashSet<_> = rows.iter().map(CardIdentity::key).collect();
        self.row_focus
            .borrow_mut()
            .retain(|row, _| keys.contains(row));
    }

    pub(super) fn reset_order(&self) {
        self.pointer_over.set(false);
        *self.order.borrow_mut() = CardOrder::default();
    }
}

#[derive(Clone)]
enum CardIdentity<'a> {
    Session(&'a Session),
    Group(&'a GroupSummary),
}

impl CardIdentity<'_> {
    fn key(&self) -> String {
        match self {
            Self::Session(session) => format!("session-{}", session.id),
            Self::Group(group) => format!("group-row-{}", group.id),
        }
    }

    fn updated_at<'a>(&'a self, ranks: &'a ActivationRanks) -> &'a str {
        match self {
            Self::Session(session) => ranks.updated_at(session),
            Self::Group(group) => &group.updated_at,
        }
    }

    fn created_at(&self) -> Option<&str> {
        match self {
            Self::Session(session) => Some(&session.created_at),
            Self::Group(_) => None,
        }
    }

    fn activity_time(&self, ranks: &ActivationRanks) -> Option<chrono::DateTime<chrono::Utc>> {
        parse_activity_time(self.updated_at(ranks)).or_else(|| {
            self.created_at()
                .filter(|created| !created.is_empty())
                .and_then(parse_activity_time)
        })
    }

    fn is_pinned(&self) -> bool {
        matches!(self, Self::Session(session) if session.pinned)
    }
}

fn parse_activity_time(value: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.with_timezone(&chrono::Utc))
}

fn relative_time(value: &str, zh: bool) -> String {
    let Some(at) = parse_activity_time(value) else {
        return "—".into();
    };
    let minutes = chrono::Utc::now()
        .signed_duration_since(at)
        .num_minutes()
        .max(0) as u64;
    let hours = minutes / 60;
    let days = hours / 24;
    if days > 0 {
        if zh {
            format!("{days} 天前")
        } else {
            format!("{days} d ago")
        }
    } else if hours > 0 {
        if zh {
            format!("{hours} 小时前")
        } else {
            format!("{hours} h ago")
        }
    } else if minutes == 0 {
        if zh {
            "刚刚".into()
        } else {
            "Just now".into()
        }
    } else if zh {
        format!("{minutes} 分钟前")
    } else {
        format!("{minutes} min ago")
    }
}

fn session_activity_timestamp<'a>(session: &'a Session, ranks: &'a ActivationRanks) -> &'a str {
    let updated_at = ranks.updated_at(session);
    parse_activity_time(updated_at)
        .is_some()
        .then_some(updated_at)
        .or_else(|| {
            (!session.created_at.is_empty() && parse_activity_time(&session.created_at).is_some())
                .then_some(session.created_at.as_str())
        })
        .unwrap_or("")
}

fn project_colour(project: &str, dark: bool) -> Hsla {
    // Stable project identity colour.  These values retain enough saturation
    // beside the muted title line in both native palettes.
    const DARK: [u32; 6] = [0x74b3ff, 0x5adacc, 0xbba3ff, 0xff9292, 0xffaa85, 0xa6a3fe];
    const LIGHT: [u32; 6] = [0x1677ff, 0x0d9488, 0x7c3aed, 0xdc2626, 0xc2410c, 0x4f46e5];
    let hash = project.bytes().fold(0_u32, |value, byte| {
        value.wrapping_mul(33).wrapping_add(u32::from(byte))
    });
    let palette = if dark { DARK } else { LIGHT };
    rgb(palette[hash as usize % palette.len()]).into()
}

fn project_initials(name: &str) -> String {
    let mut words = name
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty());
    let Some(first) = words.next() else {
        return "PR".into();
    };
    let mut glyphs = first.chars();
    let initial = glyphs.next().unwrap_or('P');
    if matches!(initial as u32, 0x3040..=0x30ff | 0x3400..=0x9fff | 0xac00..=0xd7af | 0x20000..=0x323af)
    {
        return initial.to_string();
    }
    let second = words
        .next_back()
        .and_then(|last| last.chars().next())
        .or_else(|| glyphs.clone().find(|ch| ch.is_uppercase()))
        .or_else(|| glyphs.next());
    let mut result = initial.to_string();
    result.extend(second);
    result.to_uppercase()
}

/// Pin membership and positions as last displayed. While a pointer, menu
/// or keyboard cursor owns the list, refresh content in those slots.
#[derive(Default)]
struct CardOrder {
    positions: HashMap<String, (usize, bool)>,
    visible_pins: usize,
}

impl CardOrder {
    fn arrange(&mut self, entries: &mut Vec<CardIdentity<'_>>, locked: bool, ranks: &ActivationRanks) {
        if locked && !self.positions.is_empty() {
            entries.retain(|row| self.positions.contains_key(&row.key()));
            entries.sort_by_cached_key(|row| self.positions[&row.key()].0);
            self.visible_pins = entries
                .iter()
                .take_while(|row| self.positions[&row.key()].1)
                .count();
        } else {
            use std::cmp::Reverse;
            entries.sort_by_cached_key(|row| {
                (
                    Reverse(row.is_pinned()),
                    Reverse(row.activity_time(ranks)),
                    row.key(),
                )
            });
            self.positions = entries
                .iter()
                .enumerate()
                .map(|(i, row)| (row.key(), (i, row.is_pinned())))
                .collect();
            self.visible_pins = entries.iter().take_while(|row| row.is_pinned()).count();
        }
    }
}

const CARD_MARGIN_Y: f32 = 2.;

fn card_height(has_lineage: bool) -> Pixels {
    // The fourth line adds its 18px text box and 2px separation.
    px(if has_lineage { 98. } else { 78. })
}

impl Shell {
    fn card_members(&self, cx: &App) -> Vec<CardIdentity<'_>> {
        let selected_scope = self.catalogue_state.scope_project.as_deref();
        let store = self.store.read(cx);
        self.sessions
            .iter()
            .filter(|session| {
                store.catalogue_session(session)
                    && selected_scope
                        .is_none_or(|project| session.project_id.as_deref() == Some(project))
            })
            .map(CardIdentity::Session)
            .chain(
                self.groups
                    .iter()
                    .filter(|group| {
                        store.catalogue_group(group)
                            && selected_scope
                                .is_none_or(|project| group.project_id.as_deref() == Some(project))
                    })
                    .map(CardIdentity::Group),
            )
            .collect()
    }

    /// Draw the session-mode cards.  `None` marks nonselectable headings and
    /// empty states so the caller can keep its keyboard row list exact.
    pub(super) fn session_cards(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<(Option<String>, AnyElement)> {
        let freeze = self.menu.is_some()
            || self.catalogue_state.room_menu.is_some()
            || self.catalogue_state.cards.pointer_over.get()
            || (self.catalogue_state.selected_row.is_some()
                && self.catalogue_state.tree_focus.contains_focused(window, cx));
        let mut entries = self.card_members(cx);
        self.catalogue_state
            .cards
            .order
            .borrow_mut()
            .arrange(&mut entries, freeze, &self.catalogue_state.activation_ranks);
        self.catalogue_state.cards.retain_focuses(&entries);
        let cursor_focused = self.catalogue_state.tree_focus.is_focused(window);
        let p = self.p;
        let zh = self.zh;
        if entries.is_empty() {
            let loaded = self.store.read(cx).loaded;
            let scoped = self.catalogue_state.scope_project.is_some();
            let text = if !loaded {
                if zh {
                    "正在加载会话…"
                } else {
                    "Loading sessions…"
                }
            } else if scoped {
                if zh {
                    "此项目没有会话"
                } else {
                    "No sessions in this project"
                }
            } else if self.projects.is_empty() {
                if zh {
                    "还没有项目或会话"
                } else {
                    "No projects or sessions yet"
                }
            } else if self.catalogue_archived_count(cx) > 0 {
                if zh {
                    "会话都已收尾"
                } else {
                    "All sessions are settled"
                }
            } else {
                if zh {
                    "还没有会话"
                } else {
                    "No sessions yet"
                }
            };
            let mut empty = div()
                .px(px(18.))
                .py(px(24.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(p.muted)
                .child(text);
            let choice = |id: &'static str, label: &'static str| {
                div()
                    .id(id)
                    .accessibility_id(id)
                    .role(Role::Button)
                    .aria_label(label)
                    .focusable()
                    .tab_stop(true)
                    .px(px(7.))
                    .py(px(4.))
                    .rounded(px(5.))
                    .text_color(p.primary)
                    .cursor_pointer()
                    .focus_visible(move |s| s.border_2().border_color(p.primary))
                    .hover(move |s| s.bg(p.fill_hover))
                    .child(label)
            };
            if loaded && scoped {
                empty = empty.child(
                    choice(
                        "catalog-empty-show-all",
                        if zh {
                            "显示全部项目"
                        } else {
                            "Show all projects"
                        },
                    )
                    .on_click(
                        cx.listener(|shell, _, _, cx| shell.set_catalogue_scope_project(None, cx)),
                    ),
                );
            }
            if loaded && self.catalogue_archived_count(cx) == 0 {
                if self.projects.is_empty() {
                    empty = empty.child(
                        choice(
                            "catalog-empty-add",
                            if zh { "添加项目" } else { "Add project" },
                        )
                        .on_click(cx.listener(|shell, _, w, cx| shell.add_project(w, cx))),
                    );
                }
                empty = empty.child(
                    choice(
                        "catalog-empty-draft",
                        if zh { "新建会话" } else { "New session" },
                    )
                    .on_click(cx.listener(|shell, _, w, cx| {
                        shell.open_new_draft(shell.active_draft_scope(cx), w, cx)
                    })),
                );
            }
            return vec![(None, empty.into_any_element())];
        }

        let pinned_count = self.catalogue_state.cards.order.borrow().visible_pins;
        let mut out = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            if pinned_count > 0 && index == pinned_count {
                out.push((
                    None,
                    self.session_card_heading(if zh {
                        "最近会话"
                    } else {
                        "Recent sessions"
                    }),
                ));
            }
            let key = entry.key();
            let focus = self.catalogue_state.cards.focus_for(&key, cx);
            let directly_focused = focus.contains_focused(window, cx);
            out.push((
                Some(key),
                self.session_card(entry, cursor_focused, directly_focused, focus, cx),
            ));
        }
        out
    }

    /// The common list heading.  Scope belongs to the machine's catalogue and
    /// applies equally to 工作树 and 会话, while the label identifies the active
    /// mode's projection without introducing the retired inner toggle.
    pub(super) fn catalogue_heading(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let mode_label = match self.catalogue_state.mode {
            super::sidebar_modes::SidebarMode::Worktree => {
                if zh {
                    "项目"
                } else {
                    "Projects"
                }
            }
            super::sidebar_modes::SidebarMode::Sessions => {
                let pinned = self.catalogue_state.cards.order.borrow().visible_pins > 0;
                if pinned {
                    if zh { "已固定" } else { "Pinned" }
                } else if zh {
                    "最近会话"
                } else {
                    "Recent sessions"
                }
            }
        };
        let tree = self.catalogue_state.mode == super::sidebar_modes::SidebarMode::Worktree;
        let project_name = self
            .catalogue_state
            .scope_project
            .as_ref()
            .and_then(|id| self.projects.iter().find(|project| project.id == *id))
            .map(|project| project.name.as_str());
        let scope_label = project_name.unwrap_or(if tree {
            mode_label
        } else if zh {
            "全部项目"
        } else {
            "All projects"
        });
        let anchor = self.catalogue_state.scope_anchor.clone();
        div()
            .mx(px(10.))
            .mt(px(8.))
            .mb(px(2.))
            .h(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .when(!tree, |row| {
                row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child(mode_label),
                )
            })
            .child(
                div()
                    .id("catalog-scope")
                    .accessibility_id("catalog-scope")
                    .role(Role::Button)
                    .aria_label(if zh { "项目范围" } else { "Project scope" })
                    .aria_expanded(self.catalogue_state.scope_open)
                    .h(px(24.))
                    .max_w(px(142.))
                    .when(!tree, |button| button.px(px(6.)))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .cursor_pointer()
                    .hover(move |button| button.bg(p.fill_hover))
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(move |button| button.border_2().border_color(p.primary))
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.catalogue_state.scope_open = !shell.catalogue_state.scope_open;
                        cx.notify();
                    }))
                    .relative()
                    .child(
                        canvas(
                            move |bounds, _, _| anchor.set(Some(bounds)),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .when(!tree, |button| {
                        button.child(crate::icon("folder", 14., p.muted))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(if tree { 11. } else { 12. }))
                            .text_color(if tree { p.muted } else { p.text })
                            .child(scope_label.to_owned()),
                    )
                    .when(!tree || project_name.is_some(), |button| {
                        button.child(crate::icon(
                            "chevron-down",
                            12.,
                            p.faint,
                        ))
                    })
                    .when(self.catalogue_state.scope_open, |button| {
                        button.child(self.catalogue_scope_menu(window.viewport_size(), cx))
                    }),
            )
            .when(tree, |row| {
                let label = if zh { "添加项目" } else { "Add project" };
                row.child(div().flex_1()).child(crate::tip(
                    div()
                        .id("catalog-add-project-button")
                        .accessibility_id("catalog-add-project-button")
                        .role(Role::Button)
                        .aria_label(label)
                        .size(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.))
                        .cursor_pointer()
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(move |button| button.border_2().border_color(p.primary))
                        .hover(move |button| button.bg(p.fill_hover))
                        .active(move |button| button.bg(p.fill_selected))
                        .on_click(cx.listener(|shell, _, window, cx| shell.add_project(window, cx)))
                        .child(crate::icon("plus", 14., p.muted)),
                    label,
                ))
            })
            .into_any_element()
    }

    fn session_card_heading(&self, label: &'static str) -> AnyElement {
        div()
            .mx(px(10.))
            .mt(px(10.))
            .mb(px(2.))
            .h(px(20.))
            .flex()
            .items_center()
            .text_size(px(11.))
            .text_color(self.p.muted)
            .child(label)
            .into_any_element()
    }

    fn session_card(
        &self,
        entry: &CardIdentity<'_>,
        cursor_focused: bool,
        directly_focused: bool,
        focus: FocusHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match entry {
            CardIdentity::Session(session) => {
                self.session_card_session(session, cursor_focused, directly_focused, focus, cx)
            }
            CardIdentity::Group(group) => {
                self.session_card_group(group, cursor_focused, directly_focused, focus, cx)
            }
        }
    }

    fn session_card_session(
        &self,
        session: &Session,
        cursor_focused: bool,
        directly_focused: bool,
        focus: FocusHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let row_id = format!("session-{}", session.id);
        let selected = self.catalogue_state.selected_row.as_deref() == Some(row_id.as_str());
        let active = self.active.as_deref() == Some(session.id.as_str());
        let project = session
            .project_id
            .as_ref()
            .and_then(|id| self.projects.iter().find(|project| project.id == *id));
        let (project_name, project_key) = project.map_or_else(
            || {
                (
                    if self.zh {
                        "未归属项目".to_owned()
                    } else {
                        "Unassigned".to_owned()
                    },
                    String::from("unassigned"),
                )
            },
            |project| (project.name.clone(), project.id.clone()),
        );
        let checkout = resolve_checkout(
            session.project_id.as_deref(),
            session.worktree_path.as_deref(),
            &self.projects,
            &self.trees,
            self.zh,
        );
        let branch = checkout.display.clone();
        let status = StatusWord::for_session(session, self.store.read(cx));
        let is_running = crate::sidebar::activity_state(session) == "running";
        let provider = if session.mode == "terminal" {
            session.terminal_agent.as_deref().unwrap_or("shell")
        } else {
            &session.provider
        };
        let lineage = self.card_child_summary(session, cx);
        let session_id = session.id.clone();
        let archive_id = session.id.clone();
        let title = session.title.clone();
        let timestamp = session_activity_timestamp(session, &self.catalogue_state.activation_ranks).to_owned();
        let path = checkout.tooltip;
        let kind = match (session.mode.as_str(), self.zh) {
            ("terminal", true) => "终端",
            ("terminal", false) => "Terminal",
            (_, true) => "聊天",
            (_, false) => "Chat",
        };
        let state = status
            .map(|word| word.label(self.zh))
            .unwrap_or(if is_running {
                if self.zh { "运行中" } else { "Running" }
            } else {
                ""
            });
        let description = [
            title.as_str(),
            kind,
            provider,
            &project_name,
            &branch,
            &path,
            state,
            &timestamp,
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        let cursor_selected = selected && cursor_focused;
        let action_visible = cursor_selected || directly_focused;
        div()
            .id(SharedString::from(row_id.clone()))
            .accessibility_id(row_id.clone())
            .role(Role::Button)
            .aria_label(description.clone())
            .tooltip(move |window, cx| crate::tooltip(description.clone(), window, cx))
            .group("session-card")
            .track_focus(&focus)
            .focusable()
            .tab_stop(true)
            .focus_visible(move |card| card.border_2().border_color(p.primary))
            .on_key_down({
                let details_id = session.id.clone();
                let row = row_id.clone();
                let focus = focus.clone();
                cx.listener(move |shell, event: &KeyDownEvent, window, cx| {
                    let arrow = matches!(event.keystroke.key.as_str(), "up" | "down");
                    if (focus.is_focused(window) || arrow)
                        && shell.sidebar_row_key(&row, event, window, cx)
                    {
                        return;
                    }
                    if event.keystroke.key == "enter"
                        && event.keystroke.modifiers == Modifiers::alt()
                    {
                        if shell.active.as_deref() != Some(details_id.as_str()) {
                            shell.open_session(details_id.clone(), window, cx);
                        }
                        shell.open_session_details(window.focused(cx), window, cx);
                        cx.stop_propagation();
                    }
                })
            })
            .mx(px(8.))
            .my(px(CARD_MARGIN_Y))
            .px(px(10.))
            .py(px(8.))
            .min_h(card_height(lineage.is_some()))
            .flex_none()
            .rounded(px(6.))
            .relative()
            .flex()
            .flex_col()
            .cursor_pointer()
            .when(active, |card| card.bg(p.fill_selected))
            .when(cursor_selected, |card| {
                card.border_2().border_color(p.primary)
            })
            .when(!(active || cursor_selected), |card| {
                card.hover(move |hover| hover.bg(p.fill_hover))
            })
            .active(move |card| card.bg(p.fill_selected))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.catalogue_state.selected_row = Some(row_id.clone());
                shell.open_session(session_id.clone(), window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let id = session.id.clone();
                    let row = format!("session-{}", session.id);
                    move |shell, event: &MouseDownEvent, window, cx| {
                        shell.catalogue_state.selected_row = Some(row.clone());
                        shell.catalogue_state.tree_focus.focus(window, cx);
                        shell.open_session_menu(&id, event.position, cx);
                    }
                }),
            )
            .child(self.card_identity_line(
                &project_name,
                &project_key,
                status,
                is_running,
                session_activity_timestamp(session, &self.catalogue_state.activation_ranks),
                session.pinned,
            ))
            .child(
                div()
                    .mt(px(4.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .min_w_0()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text)
                    .truncate()
                    .child(title),
            )
            .child(
                div()
                    .mt(px(2.))
                    .h(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .min_w_0()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(crate::icon(
                        checkout.icon,
                        14.,
                        p.muted,
                    ))
                    .child(div().flex_1().min_w_0().truncate().child(branch))
                    .child(self.card_trailing(
                        &archive_id,
                        false,
                        action_visible,
                        mac::status_ring(
                            SharedString::from(format!("session-card-ring-{}", session.id)),
                            tile(provider, 16., &p),
                            16.,
                            (status.is_none() && is_running).then(|| mac::ring_ink(p.dark, p.running)),
                        )
                        .m(px(-3.))
                        .into_any_element(),
                        cx,
                    )),
            )
            .when_some(lineage, |card, (summary, parent)| {
                let parent_or_self = parent.unwrap_or_else(|| session.id.clone());
                let opens_parent = session.delegation.is_some();
                card.child(
                    div()
                        .id(SharedString::from(format!("card-lineage-{}", session.id)))
                        .mt(px(2.))
                        .h(px(18.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .truncate()
                        .focusable()
                        .tab_stop(true)
                        .role(Role::Button)
                        .aria_label(summary.clone())
                        .cursor_pointer()
                        .hover(move |line| line.text_color(p.text))
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            cx.stop_propagation();
                            if opens_parent {
                                shell.open_session(parent_or_self.clone(), window, cx);
                            } else {
                                shell.open_task_progress(&parent_or_self, window, cx);
                            }
                        }))
                        .child(summary),
                )
            })
            .into_any_element()
    }

    fn session_card_group(
        &self,
        group: &GroupSummary,
        cursor_focused: bool,
        directly_focused: bool,
        focus: FocusHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let row_id = format!("group-row-{}", group.id);
        let selected = self.catalogue_state.selected_row.as_deref() == Some(row_id.as_str());
        let project = group
            .project_id
            .as_ref()
            .and_then(|id| self.projects.iter().find(|project| project.id == *id));
        let (project_name, project_key) = project.map_or_else(
            || {
                (
                    if self.zh {
                        "未归属项目".to_owned()
                    } else {
                        "Unassigned".to_owned()
                    },
                    String::from("unassigned"),
                )
            },
            |project| (project.name.clone(), project.id.clone()),
        );
        let checkout = resolve_checkout(
            group.project_id.as_deref(),
            group.worktree_path.as_deref(),
            &self.projects,
            &self.trees,
            self.zh,
        );
        let branch = checkout.display.clone();
        let id = group.id.clone();
        let archive_id = group.id.clone();
        let title = group.title.clone();
        let active = self.active.as_deref() == Some(crate::group::tab_key(&group.id).as_str());
        let cursor = cursor_focused && selected;
        let kind = if self.zh { "群聊" } else { "Group chat" };
        let description = format!(
            "{title} · {kind} · {project_name} · {branch} · {} · {}",
            checkout.tooltip, group.updated_at
        );
        div()
            .id(SharedString::from(row_id.clone()))
            .accessibility_id(row_id.clone())
            .role(Role::Button)
            .aria_label(description.clone())
            .tooltip(move |window, cx| crate::tooltip(description.clone(), window, cx))
            .group("session-card")
            .track_focus(&focus)
            .focusable()
            .tab_stop(true)
            .focus_visible(move |card| card.border_2().border_color(p.primary))
            .mx(px(8.))
            .my(px(CARD_MARGIN_Y))
            .px(px(10.))
            .py(px(8.))
            .min_h(card_height(true))
            .flex_none()
            .rounded(px(6.))
            .relative()
            .flex()
            .flex_col()
            .cursor_pointer()
            .when(active, |card| card.bg(p.fill_selected))
            .when(cursor, |card| card.border_2().border_color(p.primary))
            .when(!active, |card| {
                card.hover(move |hover| hover.bg(p.fill_hover))
            })
            .active(move |card| card.bg(p.fill_selected))
            .on_key_down({
                let row = row_id.clone();
                let focus = focus.clone();
                cx.listener(move |shell, event: &KeyDownEvent, window, cx| {
                    let arrow = matches!(event.keystroke.key.as_str(), "up" | "down");
                    if (focus.is_focused(window) || arrow)
                        && shell.sidebar_row_key(&row, event, window, cx)
                    {
                        return;
                    }
                })
            })
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.catalogue_state.selected_row = Some(row_id.clone());
                shell.open_group(&id, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let group_id = group.id.clone();
                    let row = format!("group-row-{}", group.id);
                    move |shell, event: &MouseDownEvent, window, cx| {
                        shell.catalogue_state.selected_row = Some(row.clone());
                        shell.catalogue_state.tree_focus.focus(window, cx);
                        shell.open_group_menu(&group_id, event.position, cx);
                    }
                }),
            )
            .child(self.card_identity_line(
                &project_name,
                &project_key,
                None,
                false,
                &group.updated_at,
                false,
            ))
            .child(
                div()
                    .mt(px(4.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .min_w_0()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text)
                    .truncate()
                    .child(title),
            )
            .child(
                div()
                    .mt(px(2.))
                    .h(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .min_w_0()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(crate::icon(
                        checkout.icon,
                        14.,
                        p.muted,
                    ))
                    .child(div().flex_1().min_w_0().truncate().child(branch))
                    .child(
                        self.card_trailing(
                            &archive_id,
                            true,
                            (selected && cursor_focused) || directly_focused,
                            crate::icon("users", 16., p.muted)
                                .into_any_element(),
                            cx,
                        ),
                    ),
            )
            .child(
                div()
                    .mt(px(2.))
                    .h(px(18.))
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(if self.zh {
                        format!("群聊 · {} 位成员", group.members.len())
                    } else {
                        format!("Group · {} members", group.members.len())
                    }),
            )
            .into_any_element()
    }

    fn card_identity_line(
        &self,
        project_name: &str,
        project_key: &str,
        status: Option<StatusWord>,
        running: bool,
        updated_at: &str,
        pinned: bool,
    ) -> AnyElement {
        let p = self.p;
        div()
            .h(px(20.))
            .flex()
            .items_center()
            .gap(px(9.))
            .min_w_0()
            .child(if project_key == "unassigned" {
                crate::icon("folder", 16., p.muted).into_any_element()
            } else {
                div()
                    .size(px(16.))
                    .flex_none()
                    .rounded(px(4.))
                    .bg(project_colour(project_key, p.dark).opacity(if p.dark {
                        0.30
                    } else {
                        0.16
                    }))
                    .text_color(project_colour(project_key, p.dark))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(8.25))
                    .font_family(crate::MONO_FONT)
                    .font_weight(FontWeight::BOLD)
                    .child(project_initials(project_name))
                    .into_any_element()
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(project_name.to_owned()),
            )
            .when(pinned, |line| {
                line.child(crate::icon("pin", 12., p.muted))
            })
            .when_some(status, |line, status| {
                line.child(status_word(status, self.zh, p))
            })
            .when(status.is_none() && !running, |line| {
                line.child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(relative_time(updated_at, self.zh)),
                )
            })
            .into_any_element()
    }

    fn card_child_summary(&self, session: &Session, cx: &App) -> Option<(String, Option<String>)> {
        if let Some(delegate) = &session.delegation {
            let parent = self
                .sessions
                .iter()
                .find(|candidate| candidate.id == delegate.parent_session_id);
            return Some((
                if self.zh {
                    format!(
                        "子任务 · {}",
                        parent
                            .map(|session| session.title.as_str())
                            .unwrap_or("父会话")
                    )
                } else {
                    format!(
                        "Subtask · {}",
                        parent
                            .map(|session| session.title.as_str())
                            .unwrap_or("Parent session")
                    )
                },
                Some(delegate.parent_session_id.clone()),
            ));
        }
        let children: Vec<_> = self
            .sessions
            .iter()
            .filter(|candidate| {
                self.store.read(cx).catalogue_session(candidate)
                    && candidate
                        .delegation
                        .as_ref()
                        .is_some_and(|delegate| delegate.parent_session_id == session.id)
            })
            .collect();
        if children.is_empty() {
            return None;
        }
        let statuses: Vec<_> = children
            .iter()
            .filter_map(|child| StatusWord::for_session(child, self.store.read(cx)))
            .collect();
        Some((
            if let Some(status) = statuses.first() {
                if statuses.iter().all(|word| word == status) {
                    format!(
                        "{} · {} {}",
                        if self.zh { "子任务" } else { "Subtasks" },
                        statuses.len(),
                        status.label(self.zh)
                    )
                } else if self.zh {
                    format!("子任务 · {} 待处理", statuses.len())
                } else {
                    format!("Subtasks · {} pending", statuses.len())
                }
            } else if self.zh {
                format!("子任务 · {} 个", children.len())
            } else {
                format!("Subtasks · {}", children.len())
            },
            None,
        ))
    }

    fn card_trailing(
        &self,
        id: &str,
        room: bool,
        focused: bool,
        mark: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let target = if room {
            format!("group-{id}")
        } else {
            id.to_owned()
        };
        let button = |action: &'static str, label: &'static str, glyph: &'static str| {
            let key = SharedString::from(format!("card-{action}-{target}"));
            div()
                .id(key.clone())
                .accessibility_id(key)
                .role(Role::Button)
                .aria_label(label)
                .tooltip(move |w, cx| crate::tooltip(label, w, cx))
                .focusable()
                .tab_stop(true)
                .size(px(22.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(p.raised))
                .focus_visible(move |s| s.border_2().border_color(p.primary))
                .child(crate::icon(glyph, 14., p.muted))
        };
        let archive = id.to_owned();
        let can_settle = room || self.sessions.iter().find(|session| session.id == id)
            .is_some_and(|session| !super::settle::working(session));
        let more = id.to_owned();
        let menu_open = if room {
            self.catalogue_state
                .room_menu
                .as_ref()
                .is_some_and(|menu| menu.id == more)
        } else {
            self.menu.as_ref().is_some_and(|(target, _)| {
                matches!(target, MenuTarget::Session(session_id) if session_id == &more)
            })
        };
        let menu_trigger = mac::MenuTrigger::default();
        div()
            .relative()
            .flex_none()
            .w(px(46.))
            .h(px(16.))
            .child(
                div()
                    .absolute()
                    .right_0()
                    .when(focused, |s| s.invisible())
                    .group_hover("session-card", |s| s.invisible())
                    .child(mark),
            )
            .child(
                div()
                    .absolute()
                    .top(px(-3.))
                    .right_0()
                    .flex()
                    .gap(px(2.))
                    .when(!focused, |s| {
                        s.invisible().group_hover("session-card", |s| s.visible())
                    })
                    .when(can_settle, |controls| controls.child(
                        button(
                            if room { "archive" } else { "settle" },
                            match (room, self.zh) {
                                (true, true) => "归档",
                                (true, false) => "Archive",
                                (false, true) => "收尾",
                                (false, false) => "Settle",
                            },
                            if room { "archive" } else { "check" },
                        )
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            cx.stop_propagation();
                            if room {
                                shell.archive_room(&archive, cx);
                            } else {
                                shell.settle(&archive, cx);
                            }
                        })),
                    ))
                    .child(
                        menu_trigger
                            .track(mac::menu_trigger(
                                button("menu", if self.zh { "更多" } else { "More" }, "ellipsis"),
                                menu_open,
                            ))
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(bounds) = menu_trigger.bounds() {
                                    if room {
                                        shell.open_group_menu(
                                            &more,
                                            mac::MenuPosition::Beside(bounds),
                                            cx,
                                        );
                                    } else {
                                        shell.open_session_menu(
                                            &more,
                                            mac::MenuPosition::Beside(bounds),
                                            cx,
                                        );
                                    }
                                }
                            })),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ActivationRanks, CARD_MARGIN_Y, CardIdentity, CardOrder, card_height, parse_activity_time, project_initials,
        px, session_activity_timestamp,
    };
    use threadterm_client::protocol::Session;

    #[test]
    fn session_and_lineage_cards_keep_their_surface_heights_and_list_pitch() {
        for (lineage, surface, pitch) in [(false, 78., 82.), (true, 98., 102.)] {
            assert_eq!(card_height(lineage), px(surface));
            assert_eq!(card_height(lineage) + px(2. * CARD_MARGIN_Y), px(pitch));
        }
    }

    fn session(updated_at: &str, created_at: &str) -> Session {
        serde_json::from_value(serde_json::json!({
            "id": "s", "projectId": null, "worktreePath": null, "title": "Session",
            "provider": "codex", "mode": "chat", "status": "idle", "cols": null,
            "rows": null, "exitCode": null, "updatedAt": updated_at, "createdAt": created_at,
            "nativeId": null, "intent": null, "activity": null, "delegation": null,
            "group": null, "run": null, "codeReview": null, "terminalAgent": null
        }))
        .expect("session fixture")
    }

    #[test]
    fn activity_timestamp_prefers_valid_update_and_falls_back_to_creation() {
        let created = "2026-11-28T10:00:00Z";
        assert_eq!(
            session_activity_timestamp(&session("not-a-date", created), &Default::default()),
            created
        );
        let updated = "2026-11-28T11:00:00Z";
        assert_eq!(
            session_activity_timestamp(&session(updated, created), &Default::default()),
            updated
        );
        assert_eq!(session_activity_timestamp(&session("", ""), &Default::default()), "");
    }

    #[test]
    fn activity_timestamp_accepts_offsets_and_fractional_seconds() {
        let offset =
            parse_activity_time("2026-11-28T10:00:00.250+02:00").expect("RFC 3339 timestamp");
        let utc = parse_activity_time("2026-11-28T08:00:00.250Z").expect("RFC 3339 timestamp");
        assert_eq!(offset, utc);
        assert!(parse_activity_time("2026-02-30T10:00:00Z").is_none());
    }

    #[test]
    fn project_mark_uses_one_han_glyph_or_two_word_initials() {
        assert_eq!(project_initials("线程终端"), "线");
        assert_eq!(project_initials("テスト"), "テ");
        assert_eq!(project_initials("Thread Term"), "TT");
        assert_eq!(project_initials("threadterm"), "TH");
        assert_eq!(project_initials("ThreadTerm-v3"), "TV");
        assert_eq!(project_initials("ThreadTerm"), "TT");
    }

    #[test]
    fn cards_keep_every_session_and_room_with_stable_ties_and_unknown_dates_last() {
        let mut records: Vec<_> = (0..17)
            .rev()
            .map(|i| {
                let mut s = session("2026-11-28T12:00:00Z", "");
                s.id = format!("s{i:02}");
                s
            })
            .collect();
        records[0].pinned = true;
        records[1].updated_at = String::new();
        let room: threadterm_client::protocol::group::GroupSummary = serde_json::from_value(
            serde_json::json!({"id":"r","title":"Group","members":[],"updatedAt":"2026-11-29T00:00:00Z"})
        ).unwrap();
        let mut rows: Vec<_> = records.iter().map(CardIdentity::Session).collect();
        rows.push(CardIdentity::Group(&room));
        let mut order = CardOrder::default();
        order.arrange(&mut rows, false, &Default::default());
        assert_eq!(rows.len(), 18);
        assert_eq!(order.visible_pins, 1);
        let ids = rows.iter().map(CardIdentity::key).collect::<Vec<_>>();
        assert_eq!(&ids[..3], ["session-s16", "group-row-r", "session-s00"]);
        assert_eq!(ids.last().unwrap(), "session-s15");
    }

    #[test]
    fn opening_a_chat_preserves_rank_until_new_conversation_activity() {
        let newer = session("2026-11-28T12:00:00Z", "");
        let mut opening = session("2026-11-28T10:00:00Z", "");
        opening.id = "opening".into();
        opening.status = "error".into();
        let mut ranks = ActivationRanks::default();
        ranks.preserve(&opening);
        opening.updated_at = "2026-11-29T14:25:20Z".into();
        opening.status = "idle".into();
        ranks.refresh(std::slice::from_ref(&opening));

        let keys = |chat: &Session, ranks: &ActivationRanks| {
            let mut rows = vec![CardIdentity::Session(chat), CardIdentity::Session(&newer)];
            CardOrder::default().arrange(&mut rows, false, ranks);
            rows.iter().map(CardIdentity::key).collect::<Vec<_>>()
        };
        assert_eq!(keys(&opening, &ranks), ["session-s", "session-opening"]);
        assert_eq!(session_activity_timestamp(&opening, &ranks), "2026-11-28T10:00:00Z");
        opening.status = "running".into();
        ranks.refresh(std::slice::from_ref(&opening));
        assert_eq!(keys(&opening, &ranks), ["session-opening", "session-s"]);
    }

    #[test]
    fn frozen_order_keeps_a_pointer_target_stable_until_released() {
        let mut a = session("2026-11-28T12:00:00Z", "");
        a.id = "a".into();
        let mut b = session("2026-11-28T11:00:00Z", "");
        b.id = "b".into();
        let mut c = session("2026-11-28T13:00:00Z", "");
        c.id = "c".into();
        let mut order = CardOrder::default();
        order.arrange(
            &mut vec![CardIdentity::Session(&a), CardIdentity::Session(&b)],
            false,
            &Default::default(),
        );
        b.pinned = true;
        let mut locked = vec![
            CardIdentity::Session(&b),
            CardIdentity::Session(&c),
            CardIdentity::Session(&a),
        ];
        order.arrange(&mut locked, true, &Default::default());
        assert_eq!(
            locked.iter().map(CardIdentity::key).collect::<Vec<_>>(),
            ["session-a", "session-b"]
        );
        assert_eq!(order.visible_pins, 0);
        let mut released = vec![
            CardIdentity::Session(&a),
            CardIdentity::Session(&b),
            CardIdentity::Session(&c),
        ];
        order.arrange(&mut released, false, &Default::default());
        assert_eq!(
            released.iter().map(CardIdentity::key).collect::<Vec<_>>(),
            ["session-b", "session-c", "session-a"]
        );
        assert_eq!(order.visible_pins, 1);
    }
}
