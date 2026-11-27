//! One chat session's transcript, read from the runtime: the newest `chat.snapshot` page, older pages on demand, and
//! live `chat.item` events on top (as `chatState.ts`: events with a `seq` above the snapshot's `revision` apply, an
//! item replaces the one with its id, a user item with no parts is removed).
//!
//! Turns live in a virtual list (`gpui::list`): only the visible turns are laid out, and an update re-measures just
//! the turn it touched. Each turn's answer keeps one Markdown state entity, so streaming re-parses that text only.

use std::collections::HashMap;
use std::time::Instant;

use gpui_kit::component::text::{TextView, TextViewState, TextViewStyle};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::json;
use threadterm_client::Client;
use threadterm_client::protocol::{ChatItem, ChatSnapshot};

use crate::palette::Palette;
use crate::turns::{self, Turn};
use crate::{MONO_FONT, icon};

enum Phase {
    Loading,
    Ready,
    Failed(String),
}

pub struct ChatView {
    pub session_id: String,
    client: Option<Client>,
    p: Palette,
    zh: bool,
    items: Vec<ChatItem>,
    starts: Vec<usize>,
    turns: Vec<Turn>,
    /// Each turn's answer Markdown state, with the text it holds.
    answers: HashMap<String, (String, Entity<TextViewState>)>,
    list: ListState,
    phase: Phase,
    /// Live items that arrived while a snapshot page was loading, with their outbox `seq`.
    buffered: Option<Vec<(i64, ChatItem)>>,
    has_earlier: bool,
    next_before: Option<String>,
    loading_earlier: bool,
    opened: Instant,
    /// How long the first page took: request, parse, segmentation (ms), and the first frame after it.
    pub timing: Option<(u128, u128)>,
    first_frame_pending: bool,
    _load: Option<Task<()>>,
}

impl ChatView {
    /// A view over `items` (fixture mode) or, with a client, over the runtime's transcript of `session_id`.
    pub fn new(session_id: String, client: Option<Client>, items: Vec<ChatItem>, p: Palette, zh: bool, cx: &mut Context<Self>) -> Self {
        let list = ListState::new(0, ListAlignment::Bottom, px(1200.));
        list.set_follow_mode(FollowMode::Tail);
        let mut this = Self {
            session_id,
            client,
            p,
            zh,
            items: Vec::new(),
            starts: Vec::new(),
            turns: Vec::new(),
            answers: HashMap::new(),
            list,
            phase: Phase::Loading,
            buffered: Some(Vec::new()),
            has_earlier: false,
            next_before: None,
            loading_earlier: false,
            opened: Instant::now(),
            timing: None,
            first_frame_pending: false,
            _load: None,
        };
        let weak = cx.weak_entity();
        this.list.set_scroll_handler(move |event, _, cx| {
            if event.visible_range.start <= 1 {
                let _ = weak.update(cx, |this, cx| this.load_earlier(cx));
            }
        });
        if this.client.is_some() {
            this.load(cx);
        } else {
            this.apply_first_page(Ok(ChatSnapshot { items, revision: 0, has_earlier: false, next_before: None }), cx);
        }
        this
    }

    /// Scrolls the transcript by `distance` (negative is up), as a wheel would.
    pub fn scroll_by(&mut self, distance: Pixels, cx: &mut Context<Self>) {
        // `ListState::scroll_by` measures from the logical top, which is the item count while the list follows its
        // tail; go through the scrollbar offsets, which the wheel path also clamps to.
        let max = self.list.max_offset_for_scrollbar().y;
        let current = if self.list.logical_scroll_top().item_ix >= self.list.item_count() {
            max
        } else {
            -self.list.scroll_px_offset_for_scrollbar().y
        };
        let next = (current + distance).max(px(0.)).min(max);
        self.list.set_offset_from_scrollbar(point(px(0.), -next));
        cx.notify();
    }

    pub fn loaded_items(&self) -> String {
        let top = self.list.logical_scroll_top();
        format!("{} items, top turn {} +{:?}, earlier pages: {}, following {}", self.items.len(), top.item_ix, top.offset_in_item, self.has_earlier, self.list.is_following_tail())
    }

    pub fn is_ready(&self) -> bool {
        matches!(self.phase, Phase::Ready)
    }

    pub fn set_palette(&mut self, p: Palette, cx: &mut Context<Self>) {
        self.p = p;
        self.list.remeasure();
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(client) = &self.client else { return };
        let request = client.call::<ChatSnapshot>("chat.snapshot", json!({"sessionId": self.session_id}));
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| this.apply_first_page(result, cx));
        }));
    }

    fn apply_first_page(&mut self, result: anyhow::Result<ChatSnapshot>, cx: &mut Context<Self>) {
        let snapshot = match result {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.phase = Phase::Failed(format!("{error:#}"));
                self.buffered = None;
                cx.notify();
                return;
            }
        };
        let buffered = self.buffered.take().unwrap_or_default();
        self.items = snapshot.items;
        let mut late: Vec<_> = buffered.into_iter().filter(|(seq, _)| *seq > snapshot.revision).collect();
        late.sort_by_key(|(seq, _)| *seq);
        for (_, item) in late {
            upsert(&mut self.items, item);
        }
        self.has_earlier = snapshot.has_earlier;
        self.next_before = snapshot.next_before;
        self.rebuild();
        self.list.reset(self.turns.len());
        self.phase = Phase::Ready;
        self.timing = Some((self.opened.elapsed().as_millis(), 0));
        self.first_frame_pending = true;
        cx.notify();
    }

    fn load_earlier(&mut self, cx: &mut Context<Self>) {
        if !self.has_earlier || self.loading_earlier || !matches!(self.phase, Phase::Ready) {
            return;
        }
        let Some(before) = self.next_before.clone() else { return };
        let Some(client) = &self.client else { return };
        self.loading_earlier = true;
        let request = client.call::<ChatSnapshot>("chat.snapshot", json!({"sessionId": self.session_id, "before": before}));
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                this.loading_earlier = false;
                let Ok(page) = result else { return };
                let known: std::collections::HashSet<String> = this.items.iter().map(|item| item.id.clone()).collect();
                let mut older: Vec<ChatItem> = page.items.into_iter().filter(|item| !known.contains(&item.id)).collect();
                this.has_earlier = page.has_earlier;
                this.next_before = page.next_before;
                if older.is_empty() {
                    return;
                }
                let old_turns = this.turns.len();
                older.append(&mut this.items);
                this.items = older;
                this.rebuild();
                // The old first turn may have grown (a page can split a turn); everything after it is unchanged.
                let added = this.turns.len() + 1 - old_turns.max(1);
                this.list.splice(0..old_turns.min(1), added);
                cx.notify();
            });
        })
        .detach();
    }

    /// A live `chat.item` for this session.
    pub fn on_item(&mut self, seq: i64, item: ChatItem, cx: &mut Context<Self>) {
        if let Some(buffered) = self.buffered.as_mut() {
            buffered.push((seq, item));
            return;
        }
        let remove = item.role == "user" && item.parts.is_empty();
        match self.items.iter().position(|existing| existing.id == item.id) {
            Some(index) if remove => {
                self.items.remove(index);
                self.rebuild();
                self.list.reset(self.turns.len());
            }
            Some(index) => {
                self.items[index] = item;
                if turns::turn_starts(&self.items) != self.starts {
                    self.rebuild();
                    self.list.reset(self.turns.len());
                } else {
                    let turn = self.starts.partition_point(|&start| start <= index) - 1;
                    self.refresh_turn(turn, cx);
                    self.list.remeasure_items(turn..turn + 1);
                }
            }
            None if remove => return,
            None => {
                self.items.push(item);
                let before = self.turns.len();
                self.starts = turns::turn_starts(&self.items);
                if self.starts.len() > before {
                    let start = *self.starts.last().unwrap();
                    self.turns.push(turns::build_turn(&self.items[start..], self.zh));
                    self.list.splice(before..before, 1);
                } else {
                    let turn = before - 1;
                    self.refresh_turn(turn, cx);
                    self.list.remeasure_items(turn..turn + 1);
                }
            }
        }
        cx.notify();
    }

    fn rebuild(&mut self) {
        self.starts = turns::turn_starts(&self.items);
        self.turns = turns::segment(&self.items, self.zh);
        // Answer states of turns whose text changed are refreshed when they render.
    }

    fn refresh_turn(&mut self, turn: usize, cx: &mut Context<Self>) {
        let start = self.starts[turn];
        let end = self.starts.get(turn + 1).copied().unwrap_or(self.items.len());
        self.turns[turn] = turns::build_turn(&self.items[start..end], self.zh);
        if self.answers.contains_key(&self.turns[turn].key) {
            self.answer_state(turn, cx);
        }
    }

    /// The turn's answer state, created on first render and brought up to date with the turn's text.
    fn answer_state(&mut self, turn: usize, cx: &mut Context<Self>) -> Entity<TextViewState> {
        let key = self.turns[turn].key.clone();
        let text = &self.turns[turn].answer;
        if let Some((held, state)) = self.answers.get_mut(&key) {
            if held != text {
                let state = state.clone();
                // Streaming appends: hand over only the new tail when it is one.
                let tail = text.strip_prefix(held.as_str()).map(str::to_owned);
                *held = text.clone();
                let text = text.clone();
                state.update(cx, |state, cx| match tail {
                    Some(tail) => state.push_str(&tail, cx),
                    None => state.set_text(&text, cx),
                });
                return state;
            }
            return state.clone();
        }
        let state = cx.new(|cx| TextViewState::markdown(text, cx).selectable(true));
        self.answers.insert(key, (text.clone(), state.clone()));
        state
    }

    /// The user's message as plain text that joins the window's selection like the answers do (an independent
    /// `SelectableText` run is left out of a drag that starts elsewhere). HTML-escaped, so Markdown characters stay
    /// literal, as in the app's bubble.
    fn user_state(&mut self, turn: usize, cx: &mut Context<Self>) -> Option<Entity<TextViewState>> {
        let text = self.turns[turn].user.clone()?;
        let key = format!("user:{}", self.turns[turn].key);
        if let Some((held, state)) = self.answers.get(&key)
            && *held == text
        {
            return Some(state.clone());
        }
        let html = format!("<p>{}</p>", escape_html(&text).replace('\n', "<br>"));
        let state = cx.new(|cx| TextViewState::html(&html, cx).selectable(true));
        self.answers.insert(key, (text, state.clone()));
        Some(state)
    }

    fn text_style(&self) -> TextViewStyle {
        let p = self.p;
        let code_block = StyleRefinement::default()
            .bg(p.raised)
            .rounded(px(9.))
            .px(px(12.))
            .py(px(10.))
            .border_1()
            .border_color(p.border)
            .font_family(MONO_FONT)
            .text_size(px(12.))
            .line_height(px(19.8));
        TextViewStyle::default()
            .paragraph_gap(rems(0.55))
            .heading_font_size(|level, _| px(match level {
                1 => 19.,
                2 => 15.93,
                _ => 14.,
            }))
            .code_block(code_block)
            .inline_code(HighlightStyle { background_color: Some(p.soft), ..Default::default() })
            .table({
                let mut s = StyleRefinement::default().bg(hsla(0., 0., 0., 0.)).rounded(px(0.));
                s.overflow.x = Some(Overflow::Scroll);
                s
            })
            .table_head(StyleRefinement::default().bg(hsla(0., 0., 0., 0.)).font_weight(FontWeight::BOLD))
            .table_cell(StyleRefinement::default().px(px(8.)).py(px(5.)))
    }

    fn render_turn(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let Some(turn) = self.turns.get(index).cloned() else { return div().into_any_element() };
        // A record with nothing to show (a usage-only or empty completion record of its own turn) takes no space.
        if turn.user.is_none() && turn.fold.is_none() && turn.answer.is_empty() && turn.errors.is_empty() {
            return div().into_any_element();
        }
        let answer = (!turn.answer.is_empty()).then(|| self.answer_state(index, cx));
        let user = self.user_state(index, cx);
        let style = self.text_style();
        let elapsed = turn.elapsed_ms.map(|ms| turns::duration(ms, zh));
        let fold_label = turn.fold.as_ref().map(|fold| {
            let counts = fold.label(zh);
            let lead = if turn.live() { Some(if zh { "正在处理".to_owned() } else { "Working".to_owned() }) } else { elapsed.clone() };
            [lead, (!counts.is_empty()).then_some(counts)].into_iter().flatten().collect::<Vec<_>>().join(" · ")
        });
        // `turnFooter.ts`: the model and the token figures; the duration heads the fold when there is one.
        let footer = [
            turn.fold.is_none().then_some(()).and(elapsed.clone()),
            turn.model.clone(),
        ]
        .into_iter()
        .flatten()
        .chain(turn.usage.iter().cloned())
        .collect::<Vec<_>>()
        .join(" · ");
        div()
            .w_full()
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(676.))
                    .pt(px(if index == 0 { 26. } else { 0. }))
                    .pb(px(28.))
                    .flex()
                    .flex_col()
                    .when_some(user, |this, user| {
                        this.child(
                            div().flex().justify_end().child(
                                div()
                                    .max_w(px(560.))
                                    .px(px(14.))
                                    .py(px(8.))
                                    .rounded(px(18.))
                                    .bg(p.bubble)
                                    .text_color(p.text)
                                    .text_size(px(13.5))
                                    .line_height(px(21.6))
                                    .child(TextView::new(&user).selectable(true)),
                            ),
                        )
                    })
                    .when_some(fold_label, |this, label| {
                        let live = turn.live();
                        this.child(
                            div()
                                .mt(px(18.))
                                .ml(px(-8.))
                                .h(px(28.))
                                .px(px(8.))
                                .rounded(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(12.5))
                                .text_color(p.muted)
                                .hover(move |s| s.bg(p.fill_hover))
                                .child(icon(if live { "loader" } else { "check" }, 12., if live { p.primary } else { p.muted }))
                                .child(div().flex_1().truncate().child(SharedString::from(label)))
                                .child(icon("chevron-right", 13., p.faint)),
                        )
                    })
                    .when_some(answer, |this, state| {
                        this.child(
                            div()
                                .mt(px(20.))
                                .text_size(px(13.5))
                                .line_height(px(22.3))
                                .text_color(p.text)
                                .child(TextView::new(&state).selectable(true).style(style).code_block_actions(|_, _, _| div())),
                        )
                    })
                    .children(turn.errors.iter().map(|error| {
                        div()
                            .mt(px(12.))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(8.))
                            .bg(rgb(0xff453a).opacity(0.12))
                            .text_size(px(12.5))
                            .text_color(rgb(0xff6961))
                            .child(SharedString::from(error.clone()))
                    }))
                    .when(!footer.is_empty() && !turn.live(), |this| {
                        this.child(div().mt(px(18.)).text_size(px(11.)).text_color(p.muted).child(SharedString::from(footer)))
                    }),
            )
            .into_any_element()
    }
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// `chatState.ts::upsertChatItem`.
fn upsert(items: &mut Vec<ChatItem>, item: ChatItem) {
    let index = items.iter().position(|existing| existing.id == item.id);
    match index {
        Some(index) if item.role == "user" && item.parts.is_empty() => {
            items.remove(index);
        }
        Some(index) => items[index] = item,
        None if item.role == "user" && item.parts.is_empty() => {}
        None => items.push(item),
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        if self.first_frame_pending {
            self.first_frame_pending = false;
            cx.on_next_frame(window, |this, _, cx| {
                if let Some((data, _)) = this.timing {
                    let frame = this.opened.elapsed().as_millis();
                    this.timing = Some((data, frame));
                    eprintln!(
                        "chat {}: {} items, {} turns (earlier pages: {}); data {data} ms, first frame {frame} ms",
                        this.session_id,
                        this.items.len(),
                        this.turns.len(),
                        this.has_earlier
                    );
                    cx.notify();
                }
            });
        }
        // Near the top: fetch the page before. Checked here too, because a programmatic scroll fires no scroll event.
        if matches!(self.phase, Phase::Ready) && self.has_earlier && !self.loading_earlier && self.list.logical_scroll_top().item_ix <= 1 {
            self.load_earlier(cx);
        }
        match &self.phase {
            Phase::Loading => div().size_full().into_any_element(),
            Phase::Failed(message) => div()
                .size_full()
                .pt(px(120.))
                .flex()
                .justify_center()
                .text_color(p.muted)
                .child(SharedString::from(format!("{} {message}", if self.zh { "无法读取对话：" } else { "Could not read the chat:" })))
                .into_any_element(),
            Phase::Ready => list(self.list.clone(), cx.processor(|this, index: usize, _window, cx| this.render_turn(index, cx)))
                .size_full()
                .into_any_element(),
        }
    }
}
