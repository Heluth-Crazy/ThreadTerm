mod composer;
mod form;
pub(crate) mod model;
mod timeline;

pub use form::{Form, FormTarget};

use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::base::Button;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use threadterm_client::protocol::group::*;
use threadterm_mac as mac;


use crate::palette::Palette;
use crate::shell::Shell;
use crate::store::{Store, StoreEvent, operation_id};
use crate::{icon, tile};
use model::{state_label, tr};

fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    p: Palette,
    enabled: bool,
) -> Button {
    let id = id.into();
    mac::button(id.clone(), label, p.into(), mac::ButtonKind::Default)
        .accessibility_id(id)
        .disabled(!enabled)
}

fn field(value: &str, placeholder: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| {
        let mut input = InputState::new(window, cx).placeholder(placeholder.to_owned());
        input.set_value(value.to_owned(), window, cx);
        input
    })
}

fn line() -> Div {
    div().flex().items_center().gap(px(6.))
}
fn column() -> Div {
    div().flex().flex_col().gap(px(8.))
}
fn panel(p: Palette, title: impl Into<SharedString>) -> Stateful<Div> {
    mac::dialog("group-form", title, p.into())
        .w(px(500.))
        .max_w_full()
        .p(px(18.))
        .gap(px(8.))
        .text_size(px(13.))
}

fn text_reveal_fraction(text: &str, query: &str) -> f32 {
    let lower = text.to_lowercase();
    let query = query.trim().to_lowercase();
    if query.is_empty() || lower.is_empty() {
        return 0.;
    }
    lower
        .find(&query)
        .map(|at| (at as f32 / lower.len() as f32).clamp(0., 0.98))
        .unwrap_or(0.)
}

pub struct Room {
    id: String,
    pub title: String,
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    pub p: Palette,
    group: Option<Group>,
    list: ListState,
    markdown: HashMap<String, (String, Entity<TextViewState>)>,
    composer: Entity<TextareaState>,
    composer_zh: bool,
    attachment_trigger_focus: FocusHandle,
    recipient_trigger_focus: FocusHandle,
    recipient_menu_trigger: mac::MenuTrigger,
    recipient_menu_focus: FocusHandle,
    more_trigger_focus: FocusHandle,
    more_menu_focus: FocusHandle,
    name: Entity<InputState>,
    renaming: bool,
    more: bool,
    recipients: bool,
    completion_hidden: bool,
    completion_index: usize,
    finding: Option<String>,
    /// Exact catalogue result to reveal. The target survives initial loading
    /// and older-page reads until the runtime message id is present.
    jump_target: Option<(String, String)>,
    jump_reveal: Option<(usize, f32)>,
    overflowing: HashSet<String>,
    manual: Option<(Vec<String>, Vec<String>)>,
    extra: Vec<Value>,
    excluded: HashSet<String>,
    handoff: Option<String>,
    expanded: HashSet<String>,
    attachment: Option<Entity<InputState>>,
    busy: bool,
    visible: bool,
    reading: bool,
    ticker: Option<Task<()>>,
    again: bool,
    load_task: Option<Task<()>>,
    file_task: Option<Task<()>>,
    issue: Option<String>,
    _subscriptions: Vec<Subscription>,
}

pub fn tab_key(id: &str) -> String {
    format!("group:{id}")
}

impl Room {
    // ux2-a: the breadcrumb and the room toolbar share the room action menu.
    pub(crate) fn toggle_actions(&mut self, cx: &mut Context<Self>) {
        self.more = !self.more;
        cx.notify();
    }
    pub fn summary(&self) -> Option<&GroupSummary> {
        self.group.as_ref().map(|g| &g.summary)
    }
    pub fn is_visible(&self) -> bool {
        self.visible
    }
    pub fn new(
        id: String,
        title: String,
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let zh = store.read(cx).zh();
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(tr(zh, "Message the group — @ to address an agent…", "发送群聊消息 — 使用 @ 指定智能体…"))
                .auto_grow(1, 8)
                .submit_on_enter(true)
        });
        let name = field("", "", window, cx);
        let subscriptions = vec![
            cx.subscribe_in(&composer, window, |this: &mut Self, _, e: &InputEvent, w, cx| match e {
                InputEvent::PressEnter { shift: false, .. } => this.complete_or_send(w, cx),
                InputEvent::Change => {
                    this.completion_hidden = false;
                    this.completion_index = 0;
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(&name, window, |this, _, e: &InputEvent, w, cx| {
                if matches!(e, InputEvent::PressEnter { .. }) {
                    this.rename(w, cx)
                }
            }),
            cx.subscribe(&store, |this, _, e: &StoreEvent, cx| match e {
                StoreEvent::Ready => {
                    this.load_task = None;
                    this.reading = false;
                    this.refresh(false, cx);
                }
                StoreEvent::Runtime(e) if e.event == "state.changed" && e.data["kind"] == "group" && e.data["id"] == this.id => {
                    this.refresh(false, cx)
                }
                _ => cx.notify(),
            }),
        ];
        let list = ListState::new(0, ListAlignment::Top, px(600.));
        list.set_follow_mode(FollowMode::Tail);
        let mut this = Self {
            id,
            title,
            store,
            shell,
            p,
            group: None,
            list,
            markdown: HashMap::new(),
            composer,
            composer_zh: zh,
            attachment_trigger_focus: cx.focus_handle().tab_stop(true),
            recipient_trigger_focus: cx.focus_handle().tab_stop(true),
            recipient_menu_trigger: mac::MenuTrigger::default(),
            recipient_menu_focus: cx.focus_handle().tab_stop(true),
            more_trigger_focus: cx.focus_handle().tab_stop(true),
            more_menu_focus: cx.focus_handle().tab_stop(true),
            name,
            renaming: false,
            more: false,
            recipients: false,
            completion_hidden: false,
            completion_index: 0,
            finding: None,
            jump_target: None,
            jump_reveal: None,
            overflowing: HashSet::new(),
            manual: None,
            extra: vec![],
            excluded: HashSet::new(),
            handoff: None,
            expanded: HashSet::new(),
            attachment: None,
            busy: false,
            visible: true,
            reading: false,
            ticker: None,
            again: false,
            load_task: None,
            file_task: None,
            issue: None,
            _subscriptions: subscriptions,
        };
        this.refresh(false, cx);
        this
    }

    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible != visible {
            self.visible = visible;
            self.sync_clock(cx);
            if visible {
                self.refresh(false, cx);
            }
        }
    }

    pub(crate) fn jump_to_message(
        &mut self,
        message_id: &str,
        query: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.jump_target = Some((message_id.to_owned(), query.to_owned()));
        self.jump_reveal = None;
        self.issue = None;
        self.jump_to_loaded_message(cx)
    }

    fn jump_to_loaded_message(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((message_id, query)) = self.jump_target.clone() else {
            return false;
        };
        if let Some((index, fraction)) = self
            .group
            .as_ref()
            .and_then(|group| {
                group
                    .messages
                    .iter()
                    .position(|message| message.id == message_id)
                    .map(|index| {
                        let body = &group.messages[index].body;
                        (index, text_reveal_fraction(body, &query))
                    })
            })
        {
            self.list.set_follow_mode(FollowMode::Normal);
            self.list.scroll_to(ListOffset {
                item_ix: index,
                offset_in_item: px(0.),
            });
            self.jump_target = None;
            self.jump_reveal = Some((index, fraction));
            cx.notify();
            return true;
        }
        if self
            .group
            .as_ref()
            .is_some_and(|group| group.has_more)
            && !self.reading
        {
            self.refresh(true, cx);
        }
        false
    }

    fn apply(&mut self, page: Group, older: bool, cx: &mut Context<Self>) {
        let old_len = self.group.as_ref().map_or(0, |g| g.messages.len());
        let first = self.group.as_ref().and_then(|g| g.messages.first()).map(|m| m.id.clone());
        model::reconcile(&mut self.group, page, older);
        let g = self.group.as_ref().unwrap();
        self.title.clone_from(&g.summary.title);
        let added = g.messages.len().saturating_sub(old_len);
        let prepend = first
            .and_then(|id| g.messages.iter().position(|m| m.id == id))
            .unwrap_or(0)
            .min(added);
        if prepend > 0 {
            self.list.splice(0..0, prepend);
        }
        if added > prepend {
            self.list.splice(old_len + prepend..old_len + prepend, added - prepend);
        }
        self.list.remeasure();
        self.sync_clock(cx);
        self.jump_to_loaded_message(cx);
        cx.notify();
    }

    fn sync_clock(&mut self, cx: &mut Context<Self>) {
        let working = self.visible
            && self
                .group
                .as_ref()
                .is_some_and(|g| g.messages.iter().flat_map(|m| &m.deliveries).any(|d| d.state == "working"));
        if !working {
            self.ticker = None;
        } else if self.ticker.is_none() {
            self.ticker = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    fn refresh(&mut self, older: bool, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        if self.reading {
            self.again |= !older;
            return;
        }
        let Some(client) = self.store.read(cx).client() else {
            return;
        };
        let id = self.id.clone();
        let oldest = self.group.as_ref().and_then(|g| g.messages.first()).map(|m| m.id.clone());
        let mut params = json!({"id":id});
        if older {
            let Some(cursor) = self.group.as_ref().filter(|g| g.has_more).and_then(|g| g.before.as_ref()) else {
                return;
            };
            params["before"] = json!(cursor);
        }
        self.reading = true;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result: anyhow::Result<Group> = async {
                let mut page: Group = client.call("group.read", params).await?;
                let mut cursor = page.before.clone().filter(|_| page.has_more);
                while !older && oldest.as_ref().is_some_and(|id| !page.messages.iter().any(|m| &m.id == id)) {
                    let Some(before) = cursor.take() else {
                        break;
                    };
                    let previous: Group = client.call("group.read", json!({"id":id,"before":before})).await?;
                    cursor = previous.before.clone().filter(|s| previous.has_more && s != &before);
                    let mut merged = Some(page);
                    model::reconcile(&mut merged, previous, true);
                    page = merged.unwrap();
                }
                Ok(page)
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.reading = false;
                match result {
                    Ok(page) => {
                        this.apply(page, older, cx);
                        if let Some(handle) = this.finding.take()
                            && let Some(g) = &this.group
                            && g.has_more
                            && this.composition(g, cx).missing.contains(&handle)
                        {
                            this.finding = Some(handle);
                            this.refresh(true, cx);
                        }
                    }
                    Err(e) => this.issue = Some(e.to_string()),
                }
                if std::mem::take(&mut this.again) {
                    this.refresh(false, cx);
                }
                cx.notify();
            });
        }));
    }

    fn mutate(&mut self, method: &'static str, mut params: Value, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(g) = &self.group else {
            return;
        };
        let Some(client) = self.store.read(cx).client() else {
            return;
        };
        params["id"] = json!(self.id);
        params["expectedRevision"] = json!(g.revision);
        params["operationId"] = json!(operation_id());
        let submitted = params["text"].as_str().map(str::to_owned);
        self.busy = true;
        self.issue = None;
        let request = client.call::<Group>(method, params);
        cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            let _ = this.update_in(cx, |this, w, cx| {
                this.busy = false;
                match result {
                    Ok(page) => {
                        this.apply(page, false, cx);
                        if method == "group.archive" && let Some(group) = &this.group { // ux2-b
                            let _ = this
                                .shell
                                .update(cx, |shell, cx| shell.record_room_archive(group, cx));
                        }
                        if submitted.as_deref() == Some(this.composer.read(cx).value().as_ref()) {
                            this.composer.update(cx, |s, cx| s.set_value("", w, cx));
                            this.manual = None;
                            this.extra.clear();
                            this.excluded.clear();
                        }
                        if method == "group.rename" {
                            this.renaming = false;
                        }
                        this.more = false;
                        this.store.update(cx, |s, cx| s.reload_soon(cx));
                    }
                    Err(e) => {
                        this.issue = Some(e.to_string());
                        this.refresh(false, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn rename(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let title = self.name.read(cx).value().trim().to_owned();
        if self.renaming && !title.is_empty() {
            self.mutate("group.rename", json!({"title":title}), w, cx);
        }
    }

    fn edit(&self, member: Option<GroupMember>, handle: String, w: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = &self.group else {
            return;
        };
        let target = FormTarget::Member {
            id: self.id.clone(),
            revision: g.revision,
            members: g.summary.members.clone(),
            member,
            handle,
        };
        let _ = self.shell.update(cx, |s, cx| {
            s.group_form(target, g.summary.project_id.clone(), g.cwd.clone(), w, cx)
        });
    }

    fn header(&self, g: &Group, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let t: mac::Tokens = p.into();
        let zh = self.store.read(cx).zh();
        let trigger_bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let enabled = !self.busy && self.store.read(cx).client().is_some();
        let add = enabled && !g.archived && g.summary.members.len() < 6;
        let archived = g.archived;
        let mut bar = line()
            .gap(px(8.))
            .flex_none()
            .mt(px(10.))
            .h(px(38.))
            .pl(px(14.))
            .pr(px(6.))
            .border_b_1()
            .border_color(p.border);
        if self.renaming {
            bar = bar
                .child(
                    div()
                        .w(px(230.))
                        .child(Input::new(&self.name).accessibility_id("rename-input")),
                )
                .child(
                    button("save-name", tr(zh, "Save", "保存"), p, enabled).on_click(cx.listener(|s, _, w, cx| s.rename(w, cx))),
                )
                .child(
                    mac::round_icon_button(
                        "cancel-name",
                        tr(zh, "Cancel rename", "取消重命名"),
                        t,
                        icon("x", 12., p.muted),
                        mac::RoundButtonKind::Ghost,
                        26.,
                    )
                    .accessibility_id("cancel-name")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.renaming = false;
                        cx.notify();
                    })),
                );
        } else {
            bar = bar.child(
                line()
                    .flex_1()
                    .min_w_0()
                    .h(px(22.)).justify_center().rounded(px(6.)).border_1().border_color(p.border).bg(p.control)
                    .text_size(px(12.))
                    .id("group-name")
                    .accessibility_id("group-name")
                    .role(Role::Button)
                    .aria_label(tr(zh, "Rename group", "重命名群聊"))
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .child(crate::icon("users", 14., p.muted))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(g.summary.title.clone()),
                    )
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.renaming = true;
                        s.name.update(cx, |n, cx| {
                            n.set_value(s.title.clone(), w, cx);
                            n.focus_handle(cx).focus(w, cx);
                        });
                        cx.notify();
                    })),
            );
        }
        let count = g.summary.members.len();
        bar.when(self.renaming, |b| b.child(div().flex_1()))
            .child(div().text_color(p.muted).child(if zh {
                format!("{count} 位成员")
            } else {
                format!("{count} member{}", if count == 1 { "" } else { "s" })
            }))
            .when(archived, |b| b.child(tr(zh, "Archived", "已归档")))
            .child(
                button("add-agent", tr(zh, "+ Add agent", "＋ 添加智能体"), p, add).min_w(px(98.)).h(px(22.)).justify_center().when(add, |b| {
                    b.on_click(cx.listener(|s, _, w, cx| s.edit(None, String::new(), w, cx)))
                }),
            )
            .child(
                div()
                    .relative()
                    .on_children_prepainted({
                        let bounds = trigger_bounds.clone();
                        move |children, _, _| {
                            if let Some(trigger) = children.first() {
                                bounds.set(*trigger);
                            }
                        }
                    })
                    .child(
                        mac::round_icon_button(
                            "group-more",
                            tr(zh, "More group actions", "更多群聊操作"),
                            t,
                            icon("ellipsis", 14., p.muted),
                            mac::RoundButtonKind::Ghost,
                            26.,
                        )
                            .accessibility_id("group-more")
                            .track_focus(&self.more_trigger_focus)
                            .aria_expanded(self.more)
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.more = !s.more;
                                if s.more {
                                    s.more_menu_focus.focus(w, cx);
                                }
                                cx.notify();
                            })),
                    )
                    .when(self.more, |anchor| {
                        anchor.child(
                            deferred(
                                mac::menu(t)
                                .id("group-actions-menu")
                                .accessibility_id("group-actions-menu")
                                .role(Role::Menu)
                                .absolute()
                                .right_0()
                                .top_full()
                                .mt(px(6.))
                                .w(px(180.))
                                .track_focus(&self.more_menu_focus)
                                .capture_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| {
                                    if event.keystroke.key == "escape" {
                                        s.more = false;
                                        s.more_trigger_focus.focus(w, cx);
                                        cx.stop_propagation();
                                        cx.notify();
                                    }
                                }))
                                .on_mouse_down_out(cx.listener(move |s, event: &MouseDownEvent, _, cx| {
                                    if !trigger_bounds.get().contains(&event.position) {
                                        s.more = false;
                                        cx.notify();
                                    }
                                }))
                                .child(
                                    mac::menu_item(
                                        "archive",
                                        if archived {
                                            tr(zh, "Restore group", "恢复群聊")
                                        } else {
                                            tr(zh, "Archive group", "归档群聊")
                                        },
                                        t,
                                        false,
                                        !enabled,
                                    )
                                    .child(if archived {
                                        tr(zh, "Restore group", "恢复群聊")
                                    } else {
                                        tr(zh, "Archive group", "归档群聊")
                                    })
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        s.more = false;
                                        s.more_trigger_focus.focus(w, cx);
                                        s.mutate("group.archive", json!({"archived":!archived}), w, cx)
                                    })),
                                ),
                            )
                            .with_priority(2),
                        )
                    }),
            )
    }
}

impl Render for Room {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((message, fraction)) = self.jump_reveal.take() {
            cx.on_next_frame(w, move |this, _, cx| {
                if let Some(bounds) = this.list.bounds_for_item(message) {
                    let offset =
                        px((f32::from(bounds.size.height) * fraction - 48.).max(0.));
                    this.list.scroll_to(ListOffset {
                        item_ix: message,
                        offset_in_item: offset,
                    });
                } else {
                    this.jump_reveal = Some((message, fraction));
                }
                cx.notify();
            });
        }
        let zh = self.store.read(cx).zh();
        if self.composer_zh != zh {
            self.composer_zh = zh;
            self.composer.update(cx, |s, cx| {
                s.set_placeholder(tr(zh, "Message the group — @ to address an agent…", "发送群聊消息 — 使用 @ 指定智能体…"), w, cx)
            });
        }
        let p = self.p;
        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .text_size(px(13.));
        if let Some(issue) = &self.issue {
            root = root.child(
                line()
                    .px(px(24.))
                    .py(px(5.))
                    .child(model::issue_text(issue, zh).to_owned())
                    .child(
                        button("retry", tr(zh, "Retry", "重试"), p, true).on_click(cx.listener(|s, _, _, cx| {
                            s.issue = None;
                            s.refresh(false, cx);
                        })),
                    ),
            );
        }
        if self.group.as_ref().is_some_and(|g| g.has_more)
            && !self.reading
            && self.issue.is_none()
            && !self.list.is_following_tail()
            && self.list.logical_scroll_top().item_ix == 0
        {
            self.refresh(true, cx);
        }
        let Some(g) = &self.group else {
            return root.child(tr(zh, "Loading group chat…", "正在加载群聊…"));
        };
        root = root.child(self.header(g, cx)).child(self.member_strip(g, cx));
        if g.files_check.as_ref().is_some_and(|c| c.state == "off")
            && g.summary.members.iter().any(|m| m.mode.as_deref() == Some("read_only"))
        {
            root = root.child(div().mx(px(24.)).py(px(5.)).text_color(p.muted).child(tr(
                zh,
                "Changed-file checks are off for this folder — read-only members’ files are listed from their own tools only.",
                "此文件夹的变更文件检查已关闭 — 只读成员的文件仅按其自身工具记录列出。",
            )));
        }
        if g.has_more {
            root = root.child(
                button("older", tr(zh, "Load older messages", "加载更早的消息"), p, !self.reading)
                    .on_click(cx.listener(|s, _, _, cx| s.refresh(true, cx))),
            );
        }
        let timeline = if g.messages.is_empty() {
            column()
                .size_full()
                .justify_center()
                .items_center()
                .child(icon("users", 26., p.muted))
                .child(tr(
                    zh,
                    "A shared workspace. Private agent context.",
                    "共享工作空间，各智能体保留独立上下文。",
                ))
                .child(div().text_color(p.muted).child(tr(
                    zh,
                    "Address @All to work independently, or choose one member. Only the references you include are shared.",
                    "使用 @All 让成员独立处理，或指定一位成员。只有你附加的引用会被共享。",
                )))
                .into_any_element()
        } else {
            list(self.list.clone(), cx.processor(|s, i: usize, _, cx| s.message(i, cx)))
                .size_full()
                .into_any_element()
        };
        root.child(
            div().flex_1().min_h_0().px(px(24.)).flex().flex_col().items_center().child(
                div()
                    .w_full()
                    .max_w(px(920.))
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(div().flex_1().min_h_0().pt(px(16.)).child(timeline))
                    .child(self.compose(g, w, cx)),
            ),
        )
    }
}

#[cfg(test)]
mod catalogue_jump_tests {
    use super::text_reveal_fraction;

    #[test]
    fn long_room_message_reveals_a_late_match() {
        let body = format!("{}needle", "earlier ".repeat(800));
        assert!(text_reveal_fraction(&body, "needle") > 0.95);
    }
}
