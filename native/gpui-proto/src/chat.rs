//! One chat session: its transcript and its composer.
//!
//! Transcript: the newest `chat.snapshot` page, older pages on demand, and live `chat.item` events on top (as
//! `chatState.ts`: events with a `seq` above the snapshot's `revision` apply, an item replaces the one with its id, a
//! user item with no parts is removed). Turns live in a virtual list (`gpui::list`): only the visible turns are laid
//! out, and an update re-measures just the turn it touched. Each turn's answer keeps one Markdown state entity, so
//! streaming re-parses that text only.
//!
//! Control (as `ChatView.tsx`): the view holds the session's lease through the store. With it, the chat is connected
//! (`chat.connect`; a released chat only on an explicit 继续 or send), the draft is read and saved
//! (`chat.draft.read` / `chat.draft.save` with its revision), Enter sends (`chat.send`, or `chat.queue.add` while a
//! turn runs), the stop button cancels the running turn, and approval buttons answer (`chat.approve`). Without the
//! lease (another window controls the session) everything reads, nothing writes.

mod options;
mod overview;
mod page_comments;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;

use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::text::{TextView, TextViewState, TextViewStyle};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use threadterm_client::protocol::{ChatItem, ChatItemEvent, ChatSnapshot, RuntimeEvent};
use threadterm_workbench::FileContext; // parity-p3

use crate::palette::Palette;
use crate::store::{LeaseState, Store, StoreEvent, operation_id};
use crate::turns::{self, ImageRef, Turn};

/// The `choosing` key of the model chip's menu (models and thinking levels together).
const MODEL_MENU: &str = "\u{0}model-menu";

/// `chatImages.ts`: at most four images, 4 MiB of data URLs in all.
const MAX_IMAGES: usize = 4;
const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;

/// A `data:image/…;base64,…` URL as an image GPUI can draw.
fn decode_data_url(url: &str) -> Option<Arc<Image>> {
    let (head, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
    let format = match head {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::Webp,
        _ => return None,
    };
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

/// A picked file as a data URL, when it is an image the agents accept.
fn data_url_of(path: &std::path::Path) -> Option<String> {
    let mime = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    };
    let bytes = std::fs::read(path).ok()?;
    Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}
use crate::{MONO_FONT, icon};

/// `ChatSessionOption`: a model, mode or thinking choice the agent offers.
#[derive(Clone, Debug)]
struct UiOption {
    id: String,
    name: String,
    value: String,
    /// `mode`, `model`, `thinking` or `other` from the runtime; empty on old rows (guessed from the id and name).
    category: String,
    /// `boolean` or `select`; empty on old rows.
    kind: String,
    choices: Vec<(String, String)>,
}

/// The composer's agent UI (`ChatUiState`): options and slash commands. A `chat.ui` event replaces it whole.
#[derive(Clone, Debug, Default)]
struct Ui {
    options: Vec<UiOption>,
    commands: Vec<(String, String)>,
}

impl Ui {
    fn parse(value: &Value) -> Self {
        let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
        let options = value
            .get("options")
            .and_then(Value::as_array)
            .map(|options| {
                options
                    .iter()
                    .map(|o| UiOption {
                        id: text(o, "id"),
                        name: text(o, "name"),
                        value: text(o, "value"),
                        category: text(o, "category"),
                        kind: text(o, "kind"),
                        choices: o
                            .get("choices")
                            .and_then(Value::as_array)
                            .map(|c| c.iter().map(|c| (text(c, "value"), text(c, "name"))).collect())
                            .unwrap_or_default(),
                    })
                    .filter(|o| !o.id.is_empty() && !o.choices.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let mut commands: Vec<(String, String)> = value
            .get("commands")
            .and_then(Value::as_array)
            .map(|c| c.iter().map(|c| (text(c, "name"), text(c, "description"))).filter(|(n, _)| !n.is_empty()).collect())
            .unwrap_or_default();
        if let Some(skills) = value.get("skills").and_then(Value::as_array) {
            commands.extend(skills.iter().map(|s| (text(s, "invocation").trim_start_matches('/').to_owned(), text(s, "description"))).filter(|(n, _)| !n.is_empty()));
        }
        Self { options, commands }
    }
}

enum Phase {
    Loading,
    Ready,
    Failed(String),
}

pub struct ChatView {
    pub session_id: String,
    store: Entity<Store>,
    /// False for the static reference data: nothing is read from or written to a runtime.
    live: bool,
    p: Palette,
    zh: bool,
    items: Vec<ChatItem>,
    starts: Vec<usize>,
    turns: Vec<Turn>,
    /// Each turn's Markdown / bubble state, with the text it holds.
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
    /// Activity folds the user opened, by turn key.
    open_folds: HashSet<String>,
    composer: Entity<TextareaState>,
    draft_revision: Option<i64>,
    draft_saved: String,
    draft_loaded: bool,
    /// `chat.connection` phase: `disconnected`, `connecting`, `ready`, `failed` or `unavailable`.
    connection: String,
    connecting: bool,
    resume: bool,
    /// What is being sent right now (`send`, `cancel`, an approval id), so its button waits.
    busy: Option<String>,
    notice: Option<String>,
    /// Decoded message images by `ImageRef::key` (`None`: could not be read), and the ones being read.
    images: HashMap<String, Option<Arc<Image>>>,
    images_pending: HashSet<String>,
    /// Images to send with the next message (data URL, decoded).
    attachments: Vec<(String, Arc<Image>)>,
    file_contexts: Vec<FileContext>, // parity-p3
    ui: Ui,
    /// The session's project files for `@` (`filesystem.files`), read the first time `@` is typed.
    files: Option<Vec<String>>,
    files_loading: bool,
    /// Chrome page comments being taken into the composer, and whether another change arrived meanwhile.
    page_comments_busy: bool,
    page_comments_dirty: bool,
    /// The overview card (delegates, changes, plan) and what it remembers.
    overview: overview::State,
    /// Opens another session in the shell (a delegate row of the overview).
    pub on_open: Option<Rc<dyn Fn(String, &mut Window, &mut App)>>,
    /// Opens the workbench panel on a view (the overview's change rows).
    pub on_panel: Option<Rc<dyn Fn(threadterm_workbench::View, &mut Window, &mut App)>>,
    /// Opens a web link of the transcript (the shell shows it in the panel's browser).
    pub on_link: Option<Rc<dyn Fn(String, &mut Window, &mut App)>>,
    /// The `@` matches for the text as it is now (computed before drawing).
    mention_matches_cached: Vec<String>,
    /// Picks in open question forms: approval id → question id → chosen option labels.
    picks: HashMap<String, HashMap<String, Vec<String>>>,
    /// The option whose choices are listed above the composer.
    choosing: Option<String>,
    /// Messages waiting to be sent after the running turn (`chat.queue`): id and text.
    queue: Vec<(String, String)>,
    _subscriptions: Vec<Subscription>,
    _load: Option<Task<()>>,
    _draft: Option<Task<()>>,
}

impl ChatView {
    /// The runtime's chat `session_id`, or, without a runtime (`--fixture`), a view over `items`.
    pub fn new(session_id: String, store: Entity<Store>, items: Vec<ChatItem>, p: Palette, zh: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let live = store.read(cx).client().is_some();
        let list = ListState::new(0, ListAlignment::Bottom, px(1200.));
        list.set_follow_mode(FollowMode::Tail);
        let placeholder = if zh { "发送消息，或输入 / 命令" } else { "Send a message" };
        let composer = cx.new(|cx| TextareaState::new(window, cx).placeholder(placeholder).auto_grow(2, 8).submit_on_enter(true));
        let stored_file_contexts = FileContext::load(&session_id); // parity-p3
        let mut subscriptions = vec![
            cx.subscribe_in(&composer, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.save_draft_soon(cx);
                    // The `/` menu and the send button follow the text.
                    cx.notify();
                }
                // With the `@` list open, Enter takes its first file instead of sending.
                InputEvent::PressEnter { shift: false, .. } => match this.mention_matches_cached.first().cloned() {
                    Some(path) => this.accept_mention(path, window, cx),
                    None => this.send(window, cx),
                },
                _ => {}
            }),
            cx.subscribe_in(&store, window, |this, _, event: &StoreEvent, window, cx| this.on_store(event, window, cx)),
        ];
        let release_store = store.clone();
        let release_id = session_id.clone();
        subscriptions.push(cx.on_release(move |_, cx| {
            if live {
                release_store.update(cx, |store, cx| store.release(&release_id, cx));
            }
        }));
        let mut this = Self {
            session_id,
            store,
            live,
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
            open_folds: HashSet::new(),
            composer,
            draft_revision: None,
            draft_saved: String::new(),
            draft_loaded: false,
            connection: String::new(),
            connecting: false,
            resume: false,
            busy: None,
            notice: None,
            images: HashMap::new(),
            images_pending: HashSet::new(),
            attachments: Vec::new(),
            file_contexts: stored_file_contexts, // parity-p3
            ui: Ui::default(),
            picks: HashMap::new(),
            files: None,
            files_loading: false,
            mention_matches_cached: Vec::new(),
            overview: overview::State::default(),
            page_comments_busy: false,
            page_comments_dirty: false,
            on_open: None,
            on_link: None,
            on_panel: None,
            choosing: None,
            queue: Vec::new(),
            _subscriptions: subscriptions,
            _load: None,
            _draft: None,
        };
        let weak = cx.weak_entity();
        this.list.set_scroll_handler(move |event, _, cx| {
            if event.visible_range.start <= 1 {
                let _ = weak.update(cx, |this, cx| this.load_earlier(cx));
            }
        });
        if live {
            let id = this.session_id.clone();
            this.store.update(cx, |store, cx| store.acquire(&id, cx));
            this.load(cx);
            this.read_draft(window, cx);
            this.read_connection(cx);
            this.read_ui(cx);
            this.read_queue(cx);
        } else {
            this.apply_first_page(Ok(ChatSnapshot { items, revision: 0, has_earlier: false, next_before: None }), cx);
        }
        this
    }

    // ── Test hooks ──────────────────────────────────────────────────────────────────────────────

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

    pub fn composer(&self) -> &Entity<TextareaState> {
        &self.composer
    }
    pub fn attach_file_context(&mut self, context: FileContext, cx: &mut Context<Self>) { // parity-p3
        if let Err(message) = FileContext::attach_to_draft(&self.session_id, &mut self.file_contexts, context, self.zh) { self.notice = Some(message); } // parity-p3
        cx.notify();
    }

    pub fn set_palette(&mut self, p: Palette, cx: &mut Context<Self>) {
        self.p = p;
        self.list.remeasure();
        cx.notify();
    }

    // ── Store events ────────────────────────────────────────────────────────────────────────────

    fn on_store(&mut self, event: &StoreEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            StoreEvent::Runtime(event) => {
                self.overview_event(event, cx);
                self.page_comment_event(event, window, cx);
                self.on_runtime(event, cx);
            }
            StoreEvent::Lease(id) if *id == self.session_id => {
                self.maybe_connect(cx);
                if !self.draft_loaded {
                    self.read_draft(window, cx);
                } else {
                    self.take_page_comments(window, cx);
                }
                cx.notify();
            }
            StoreEvent::Ready => {
                // A new connection: re-read everything this view shows.
                self.phase = Phase::Loading;
                self.buffered = Some(Vec::new());
                self.connection.clear();
                self.connecting = false;
                self.load(cx);
                self.read_connection(cx);
                self.read_ui(cx);
                self.read_queue(cx);
            }
            StoreEvent::Changed => cx.notify(),
            _ => {}
        }
    }

    fn on_runtime(&mut self, event: &RuntimeEvent, cx: &mut Context<Self>) {
        match event.event.as_str() {
                "chat.item" => {
                    let Ok(data) = serde_json::from_value::<ChatItemEvent>(event.data.clone()) else { return };
                    if data.session_id == self.session_id {
                        self.on_item(event.seq, data.item, cx);
                    }
                }
                "chat.ui" => {
                    if event.data.get("sessionId").and_then(Value::as_str) == Some(self.session_id.as_str()) {
                        self.ui = Ui::parse(&event.data);
                        cx.notify();
                    }
                }
                "state.changed" => {
                    if event.data.get("kind").and_then(Value::as_str) == Some("chat.queue")
                        && event.data.get("sessionId").and_then(Value::as_str) == Some(self.session_id.as_str())
                    {
                        self.read_queue(cx);
                    }
                }
                "chat.connection" => {
                    if event.data.get("sessionId").and_then(Value::as_str) == Some(self.session_id.as_str()) {
                        self.connection = event.data.get("phase").and_then(Value::as_str).unwrap_or_default().to_owned();
                        if self.connection == "ready" {
                            self.connecting = false;
                        }
                        self.maybe_connect(cx);
                        cx.notify();
                    }
                }
                _ => {}
        }
    }

    // ── Transcript ──────────────────────────────────────────────────────────────────────────────

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.store.read(cx).client() else { return };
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
        let Some(client) = self.store.read(cx).client() else { return };
        self.loading_earlier = true;
        let request = client.call::<ChatSnapshot>("chat.snapshot", json!({"sessionId": self.session_id, "before": before}));
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                this.loading_earlier = false;
                let Ok(page) = result else { return };
                let known: HashSet<String> = this.items.iter().map(|item| item.id.clone()).collect();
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
        let state = markdown_state(text, cx);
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

    /// A message image, decoded once; a stored one is read from the runtime the first time it is drawn.
    fn image(&mut self, turn: usize, image: &ImageRef, cx: &mut Context<Self>) -> Option<Arc<Image>> {
        let key = image.key();
        if let Some(found) = self.images.get(&key) {
            return found.clone();
        }
        match image {
            ImageRef::Inline(url) => {
                let decoded = decode_data_url(url);
                self.images.insert(key, decoded.clone());
                decoded
            }
            ImageRef::Stored { item_id, part, index } => {
                if self.images_pending.insert(key.clone()) {
                    let request = self.store.read(cx).request(
                        "chat.image.read",
                        json!({"sessionId": self.session_id, "itemId": item_id, "part": part, "index": index}),
                    );
                    cx.spawn(async move |this, cx| {
                        let decoded = request.await.ok().and_then(|value| value.get("data").and_then(Value::as_str).and_then(decode_data_url));
                        let _ = this.update(cx, |this, cx| {
                            this.images_pending.remove(&key);
                            this.images.insert(key, decoded);
                            if turn < this.turns.len() {
                                this.list.remeasure_items(turn..turn + 1);
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
                None
            }
        }
    }

    /// The composer's + : pick images to send with the next message.
    fn attach(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(if self.zh { "添加图片".into() } else { "Add images".into() }),
        });
        let zh = self.zh;
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let urls = cx.background_spawn(async move { paths.iter().filter_map(|path| data_url_of(path)).collect::<Vec<_>>() }).await;
            let _ = this.update(cx, |this, cx| {
                for url in urls {
                    let total: usize = this.attachments.iter().map(|(u, _)| u.len()).sum::<usize>() + url.len();
                    if this.attachments.len() >= MAX_IMAGES || total > MAX_IMAGE_BYTES {
                        this.notice = Some(if zh {
                            "最多四张 PNG、JPEG、GIF 或 WebP 图片，总大小不超过 4 MiB。".into()
                        } else {
                            "Up to four PNG, JPEG, GIF or WebP images, 4 MiB in all.".into()
                        });
                        break;
                    }
                    if let Some(image) = decode_data_url(&url) {
                        this.attachments.push((url, image));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_ui(&mut self, cx: &mut Context<Self>) {
        let request = self.store.read(cx).request("chat.options", json!({"sessionId": self.session_id}));
        cx.spawn(async move |this, cx| {
            if let Ok(state) = request.await {
                let _ = this.update(cx, |this, cx| {
                    this.ui = Ui::parse(&state);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn read_queue(&mut self, cx: &mut Context<Self>) {
        let request = self.store.read(cx).request("chat.queue.read", json!({"sessionId": self.session_id}));
        cx.spawn(async move |this, cx| {
            if let Ok(queue) = request.await {
                let _ = this.update(cx, |this, cx| {
                    this.queue = queue
                        .get("items")
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(|item| Some((item.get("id")?.as_str()?.to_owned(), item.get("text").and_then(Value::as_str).unwrap_or_default().to_owned())))
                                .collect()
                        })
                        .unwrap_or_default();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn set_option(&mut self, option: String, value: String, cx: &mut Context<Self>) {
        self.choosing = None;
        let Some(epoch) = self.epoch(cx) else { return };
        let request = self.store.read(cx).request(
            "chat.option.set",
            json!({"sessionId": self.session_id, "optionId": option, "value": value, "leaseEpoch": epoch, "operationId": operation_id()}),
        );
        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(state) => this.ui = Ui::parse(&state),
                    Err(error) => this.notice = Some(error.message),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remove_queued(&mut self, item: String, cx: &mut Context<Self>) {
        let Some(epoch) = self.epoch(cx) else { return };
        self.queue.retain(|(id, _)| *id != item);
        let request = self.store.read(cx).request(
            "chat.queue.remove",
            json!({"sessionId": self.session_id, "itemId": item, "leaseEpoch": epoch, "operationId": operation_id()}),
        );
        cx.spawn(async move |this, cx| {
            let _ = request.await;
            let _ = this.update(cx, |this, cx| this.read_queue(cx));
        })
        .detach();
        cx.notify();
    }

    /// The agent's latest plan (`ChatPlanPart`): entries and their status. An empty plan clears the one before it.
    fn current_plan(&self) -> Option<Vec<(String, String)>> {
        for item in self.items.iter().rev() {
            for part in item.parts.iter().rev() {
                if part.kind != "plan" {
                    continue;
                }
                let entries: Vec<(String, String)> = part
                    .data
                    .as_ref()
                    .and_then(|d| d.get("entries"))
                    .and_then(Value::as_array)
                    .map(|entries| {
                        entries
                            .iter()
                            .filter_map(|e| Some((e.get("content")?.as_str()?.to_owned(), e.get("status").and_then(Value::as_str).unwrap_or("pending").to_owned())))
                            .collect()
                    })
                    .unwrap_or_default();
                return (!entries.is_empty()).then_some(entries);
            }
        }
        None
    }

    /// `@query` at the end of the composer text: where it starts and what follows the `@`.
    fn mention_query(&self, cx: &App) -> Option<(usize, String)> {
        let text = self.composer.read(cx).value().to_string();
        let at = text.rfind('@')?;
        let query = &text[at + 1..];
        let starts_word = at == 0 || text[..at].ends_with(char::is_whitespace);
        (starts_word && !query.contains(char::is_whitespace)).then(|| (at, query.to_owned()))
    }

    fn mention_matches(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        let Some((_, query)) = self.mention_query(cx) else { return Vec::new() };
        if self.files.is_none() && !self.files_loading {
            self.load_files(cx);
        }
        let query = query.to_lowercase();
        let Some(files) = self.files.as_ref() else { return Vec::new() };
        // Paths whose file name starts with the query first, then any that contain it.
        let mut ranked: Vec<(u8, &String)> = files
            .iter()
            .filter_map(|path| {
                let lower = path.to_lowercase();
                let name = lower.rsplit(['/', '\\']).next().unwrap_or(&lower).to_owned();
                if name.starts_with(&query) {
                    Some((0, path))
                } else if lower.contains(&query) {
                    Some((1, path))
                } else {
                    None
                }
            })
            .collect();
        ranked.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.len().cmp(&b.1.len())));
        ranked.into_iter().take(8).map(|(_, path)| path.clone()).collect()
    }

    /// Replaces the trailing `@query` with `@path ` (the agent reads the path relative to the session's folder).
    fn accept_mention(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some((at, _)) = self.mention_query(cx) else { return };
        let text = self.composer.read(cx).value().to_string();
        let next = format!("{}@{} ", &text[..at], path);
        self.composer.update(cx, |composer, cx| composer.set_value(next, window, cx));
        self.mention_matches_cached.clear();
        cx.notify();
    }

    fn load_files(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.store.read(cx).session(&self.session_id).cloned() else { return };
        let Some(project) = session.project_id.clone() else { return };
        self.files_loading = true;
        let mut scope = json!({"projectId": project});
        if let Some(worktree) = session.worktree_path.clone() {
            scope["worktreePath"] = json!(worktree);
        }
        let request = self.store.read(cx).request("filesystem.files", scope);
        cx.spawn(async move |this, cx| {
            let paths = request.await.ok().and_then(|v| v.get("paths").and_then(Value::as_array).cloned()).unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.files_loading = false;
                this.files = Some(paths.iter().filter_map(|p| p.as_str().map(str::to_owned)).collect());
                cx.notify();
            });
        })
        .detach();
    }

    /// The `/` menu: commands matching what follows the slash, while the composer holds only that word.
    fn slash_matches(&self, cx: &App) -> Vec<(String, String)> {
        let text = self.composer.read(cx).value();
        let Some(word) = text.strip_prefix('/') else { return Vec::new() };
        if word.contains(char::is_whitespace) {
            return Vec::new();
        }
        let word = word.to_lowercase();
        self.ui.commands.iter().filter(|(name, _)| name.to_lowercase().starts_with(&word)).take(8).cloned().collect()
    }

    // ── Control ─────────────────────────────────────────────────────────────────────────────────

    fn lease(&self, cx: &App) -> Option<LeaseState> {
        self.store.read(cx).lease(&self.session_id).cloned()
    }

    fn epoch(&self, cx: &App) -> Option<i64> {
        self.store.read(cx).epoch(&self.session_id)
    }

    /// `ChatView.tsx::isEnded`: read-only, or exited without merely having been released.
    fn ended(&self, cx: &App) -> bool {
        self.store.read(cx).session(&self.session_id).is_some_and(|s| s.read_only || (s.status == "exited" && !s.released))
    }

    /// A released chat (resources freed, or exited after a release): it reconnects only on an explicit 继续 or send.
    fn stopped(&self, cx: &App) -> bool {
        self.connection != "ready" && self.store.read(cx).session(&self.session_id).is_some_and(|s| s.released || s.status == "exited")
    }

    fn writable(&self, cx: &App) -> bool {
        self.live && self.epoch(cx).is_some() && !self.ended(cx)
    }

    /// The turn the agent is working on, if any.
    fn live_turn(&self) -> Option<&Turn> {
        self.turns.iter().rev().find(|turn| turn.live())
    }

    fn read_connection(&mut self, cx: &mut Context<Self>) {
        let request = self.store.read(cx).request("chat.connection", json!({"sessionId": self.session_id}));
        cx.spawn(async move |this, cx| {
            if let Ok(state) = request.await {
                let _ = this.update(cx, |this, cx| {
                    this.connection = state.get("phase").and_then(Value::as_str).unwrap_or_default().to_owned();
                    this.maybe_connect(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Connects the chat once this view controls it, as the desktop does: never a released chat on its own.
    fn maybe_connect(&mut self, cx: &mut Context<Self>) {
        let Some(epoch) = self.epoch(cx) else { return };
        // The phase is known only once `chat.connection` answered; until then there is nothing to decide.
        let needs = matches!(self.connection.as_str(), "disconnected" | "connecting");
        let held_back = self.stopped(cx) && !self.resume;
        if !self.live || self.connecting || !needs || held_back {
            return;
        }
        if self.store.read(cx).session(&self.session_id).is_some_and(|s| s.read_only) {
            return;
        }
        self.connecting = true;
        let request = self.store.read(cx).request(
            "chat.connect",
            json!({"sessionId": self.session_id, "leaseEpoch": epoch, "operationId": operation_id(), "resume": self.resume}),
        );
        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            let _ = this.update(cx, |this, cx| {
                this.connecting = false;
                match outcome {
                    Ok(state) => this.connection = state.get("phase").and_then(Value::as_str).unwrap_or_default().to_owned(),
                    // The runtime refuses an automatic reconnect to a released chat; that is not an error to show.
                    Err(error) if error.code.as_deref() == Some("session_resume_required") || error.message.contains("session_resume_required") => {}
                    Err(error) => this.notice = Some(error.message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.live || self.draft_loaded {
            return;
        }
        let request = self.store.read(cx).request("chat.draft.read", json!({"sessionId": self.session_id}));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(draft) = request.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let text = draft.get("text").and_then(Value::as_str).unwrap_or_default().to_owned();
                this.draft_revision = draft.get("revision").and_then(Value::as_i64);
                this.draft_saved = text.clone();
                this.draft_loaded = true;
                // Text typed before the draft arrived wins; an empty composer shows the saved draft.
                if this.composer.read(cx).value().is_empty() && !text.is_empty() {
                    this.composer.update(cx, |composer, cx| composer.set_value(text, window, cx));
                }
                this.maybe_connect(cx);
                // Page comments that arrived from Chrome while this chat was closed.
                this.take_page_comments(window, cx);
            });
        })
        .detach();
    }

    /// Saves the composer text 700 ms after the last change (`chat.draft.save` with the revision last seen).
    fn save_draft_soon(&mut self, cx: &mut Context<Self>) {
        if !self.draft_loaded || !self.writable(cx) {
            return;
        }
        self._draft = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(700)).await;
            let _ = this.update(cx, |this, cx| this.save_draft(cx));
        }));
    }

    fn save_draft(&mut self, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
        let (Some(epoch), Some(revision)) = (self.epoch(cx), self.draft_revision) else { return };
        if text == self.draft_saved {
            return;
        }
        let request = self.store.read(cx).request(
            "chat.draft.save",
            json!({"sessionId": self.session_id, "text": text, "expectedRevision": revision, "leaseEpoch": epoch, "operationId": operation_id()}),
        );
        self._draft = Some(cx.spawn(async move |this, cx| {
            let outcome = request.await;
            let _ = this.update(cx, |this, cx| match outcome {
                Ok(saved) => {
                    this.draft_revision = saved.get("revision").and_then(Value::as_i64);
                    this.draft_saved = saved.get("text").and_then(Value::as_str).unwrap_or_default().to_owned();
                }
                Err(_) => {
                    // Another writer moved the revision on: take its revision, keep what is typed here.
                    let read = this.store.read(cx).request("chat.draft.read", json!({"sessionId": this.session_id}));
                    cx.spawn(async move |this, cx| {
                        if let Ok(draft) = read.await {
                            let _ = this.update(cx, |this, cx| {
                                this.draft_revision = draft.get("revision").and_then(Value::as_i64);
                                this.draft_saved = draft.get("text").and_then(Value::as_str).unwrap_or_default().to_owned();
                                this.save_draft_soon(cx);
                            });
                        }
                    })
                    .detach();
                }
            });
        }));
    }

    /// Enter: sends the composer text, or queues it while a turn runs. A released chat is resumed first.
    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft_text = self.composer.read(cx).value().trim().to_owned();
        let Some(text) = FileContext::envelope(&self.file_contexts, &draft_text) else {
            self.notice = Some(if self.zh { "上下文和消息不能超过 128 KiB。".into() } else { "Context attachments and message must not exceed 128 KiB.".into() });
            cx.notify(); return;
        };
        if (text.is_empty() && self.attachments.is_empty()) || self.busy.is_some() {
            return;
        }
        if !self.writable(cx) {
            self.notice = Some(if self.zh { "这个会话现在不能发送：".to_owned() + &self.control_hint(cx) } else { "This chat cannot send now.".into() });
            cx.notify();
            return;
        }
        let Some(epoch) = self.epoch(cx) else { return };
        let queue = self.live_turn().is_some();
        let resume = self.stopped(cx);
        self.busy = Some("send".into());
        self.notice = None;
        // Snapshot the tray, not the mutable view state: a file attached while
        // this request is in flight belongs to the following message.
        let sent_context_ids = self.file_contexts.iter().map(|context| context.id.clone()).collect::<HashSet<_>>(); // parity-p3
        let session = self.session_id.clone();
        let store = self.store.clone();
        let method = if queue { "chat.queue.add" } else { "chat.send" };
        let mut params = json!({"sessionId": session, "text": text, "operationId": operation_id(), "leaseEpoch": epoch});
        if !self.attachments.is_empty() {
            params["images"] = json!(self.attachments.iter().map(|(url, _)| url.clone()).collect::<Vec<_>>());
        }
        cx.spawn_in(window, async move |this, cx| {
            if resume {
                let connect = store.read_with(cx, |store, _| {
                    store.request("chat.connect", json!({"sessionId": session, "leaseEpoch": epoch, "operationId": operation_id(), "resume": true}))
                });
                if let Err(error) = connect.await {
                    let _ = this.update(cx, |this, cx| {
                        this.busy = None;
                        this.notice = Some(error.message);
                        cx.notify();
                    });
                    return;
                }
            }
            let request = store.read_with(cx, |store, _| store.request(method, params));
            let outcome = request.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match outcome {
                    Ok(_) => {
                        this.resume = false;
                        this.attachments.clear();
                        FileContext::complete_send(&this.session_id, &mut this.file_contexts, &sent_context_ids); // parity-p3
                        this.composer.update(cx, |composer, cx| composer.set_value("", window, cx));
                        this.save_draft(cx);
                    }
                    Err(error) => this.notice = Some(error.message),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let (Some(epoch), Some(turn_id)) = (self.epoch(cx), self.live_turn().and_then(|turn| turn.turn_id.clone())) else { return };
        self.busy = Some("cancel".into());
        let request = self.store.read(cx).request("chat.cancel", json!({"sessionId": self.session_id, "turnId": turn_id, "leaseEpoch": epoch}));
        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                if let Err(error) = outcome {
                    this.notice = Some(error.message);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn approve(&mut self, turn_id: Option<String>, approval_id: String, choice_id: String, cx: &mut Context<Self>) {
        let Some(epoch) = self.epoch(cx) else { return };
        let Some(turn_id) = turn_id else { return };
        self.busy = Some(approval_id.clone());
        let request = self.store.read(cx).request(
            "chat.approve",
            json!({"sessionId": self.session_id, "turnId": turn_id, "approvalId": approval_id, "choiceId": choice_id, "leaseEpoch": epoch, "operationId": operation_id()}),
        );
        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                if let Err(error) = outcome {
                    this.notice = Some(error.message);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `chat.answer`: a question form's picks, a dismissal, or a plan decision.
    fn answer(&mut self, turn_id: Option<String>, approval_id: String, response: Value, cx: &mut Context<Self>) {
        let (Some(epoch), Some(turn_id)) = (self.epoch(cx), turn_id) else { return };
        self.busy = Some(approval_id.clone());
        let request = self.store.read(cx).request(
            "chat.answer",
            json!({"sessionId": self.session_id, "turnId": turn_id, "approvalId": approval_id, "leaseEpoch": epoch, "operationId": operation_id(), "response": response}),
        );
        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                if let Err(error) = outcome {
                    this.notice = Some(error.message);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Why the composer cannot write, in the app's words; empty when it can.
    fn control_hint(&self, cx: &App) -> String {
        let zh = self.zh;
        let say = |en: &str, cn: &str| (if zh { cn } else { en }).to_owned();
        if !self.live {
            return say("Sample data", "示例数据");
        }
        if self.ended(cx) {
            return say("This session has ended", "这个会话已结束");
        }
        match self.lease(cx) {
            None | Some(LeaseState::Claiming) => say("Connecting…", "正在连接…"),
            Some(LeaseState::Busy) => say("Another window controls this chat", "另一个窗口正在控制这个会话"),
            Some(LeaseState::Lost(_)) => say("Control of this chat was lost", "已失去这个会话的控制"),
            Some(LeaseState::Held(_)) => {
                if self.stopped(cx) {
                    say("Stopped — send or Continue to resume", "已停止 — 发送或点继续即可恢复")
                } else if self.connection == "failed" || self.connection == "unavailable" {
                    say("The agent is not connected", "智能体未连接")
                } else {
                    String::new()
                }
            }
        }
    }

    // ── Rendering ───────────────────────────────────────────────────────────────────────────────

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

    fn render_step(&self, step: &turns::Step) -> AnyElement {
        let p = self.p;
        let glyph = match step.kind {
            "thinking" => "brain",
            "commentary" => "message-square",
            "command" => "terminal",
            "read" => "file-text",
            "search" => "search",
            "edit" => "pencil",
            "delegate" => "users",
            _ => "code",
        };
        let (status_icon, status_color): (Option<&str>, Hsla) = match step.status.as_deref() {
            Some("running") => (Some("loader"), p.primary),
            Some("failed") => (Some("circle-x"), rgb(0xff453a).into()),
            Some("cancelled") => (Some("circle-alert"), p.muted),
            _ => (None, p.muted),
        };
        let prose = matches!(step.kind, "thinking" | "commentary");
        div()
            .flex()
            .gap(px(8.))
            .py(px(3.))
            .child(div().pt(px(3.)).child(icon(glyph, 12., p.faint)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().text_size(px(12.5)).text_color(p.text).child(SharedString::from(step.title.clone())))
                            .when_some(step.detail.clone().filter(|_| !prose), |this, detail| {
                                this.child(div().flex_1().min_w_0().truncate().font_family(MONO_FONT).text_size(px(11.5)).text_color(p.muted).child(SharedString::from(detail)))
                            }),
                    )
                    .when_some(step.detail.clone().filter(|_| prose), |this, detail| {
                        let short: String = detail.chars().take(600).collect();
                        this.child(div().text_size(px(12.)).line_height(px(18.)).text_color(p.muted).child(SharedString::from(short)))
                    }),
            )
            .when_some(status_icon, |this, name| this.child(div().pt(px(3.)).child(icon(name, 12., status_color))))
            .into_any_element()
    }

    fn render_approval(&self, request: &turns::Approval, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let pending = request.status == "pending";
        let writable = self.writable(cx);
        let busy = self.busy.as_deref() == Some(request.approval_id.as_str());
        let asks = matches!(request.interaction.as_str(), "question" | "userInput" | "elicitation");
        // A question is titled by what it asks (`ChatQuestionCard.tsx`), not by its tool (`AskUserQuestion`).
        let title = match request.interaction.as_str() {
            _ if asks => request
                .questions
                .first()
                .map(|q| if q.question.trim().is_empty() { q.header.clone() } else { q.question.clone() })
                .filter(|text| !text.trim().is_empty())
                .unwrap_or_else(|| if zh { "智能体在提问".into() } else { "The agent asks".into() }),
            "plan" => if zh { "计划".into() } else { "Plan".into() },
            _ => request.title.clone(),
        };
        // `ToolActivity.tsx::approvalStepLabel`: a decided request is one quiet line, not a card.
        if !pending {
            let outcome = match request.status.as_str() {
                "dismissed" => if zh { "已忽略" } else { "Dismissed" },
                "expired" | "failed" | "outcomeUnknown" => if zh { "已失效" } else { "No longer active" },
                _ if asks => if zh { "已回答" } else { "Answered" },
                _ => if zh { "已作出决定" } else { "Decided" },
            };
            return div()
                .mt(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.5))
                .text_color(p.muted)
                .child(icon("shield-check", 13., p.faint))
                .child(div().flex_none().child(if zh { "批准" } else { "Approval" }))
                .child(div().min_w_0().truncate().text_color(p.text).child(SharedString::from(title)))
                .child(div().flex_none().child(SharedString::from(format!("· {outcome}"))))
                .into_any_element();
        }
        let outcome: Option<&str> = None;
        div()
            .mt(px(14.))
            .p(px(12.))
            .rounded(px(12.))
            .border_1()
            .border_color(if pending { Hsla::from(rgb(0xff9f0a)).opacity(0.55) } else { p.border })
            .bg(p.raised)
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon("shield-check", 14., if pending { rgb(0xff9f0a).into() } else { p.muted }))
                    .child(div().min_w_0().font_weight(FontWeight::SEMIBOLD).text_size(px(13.)).text_color(p.text).child(SharedString::from(title)))
                    .child(div().flex_1())
                    .when_some(outcome, |this, outcome| this.child(div().text_size(px(11.5)).text_color(p.muted).child(outcome))),
            )
            .when_some(request.command.clone(), |this, command| {
                this.child(
                    div()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(7.))
                        .bg(p.soft)
                        .font_family(MONO_FONT)
                        .text_size(px(12.))
                        .text_color(p.text)
                        .child(SharedString::from(command)),
                )
            })
            .when_some(request.plan.clone().filter(|_| request.interaction == "plan"), |this, plan| {
                this.child(
                    div()
                        .id(SharedString::from(format!("plan-{}", request.approval_id)))
                        .max_h(px(260.))
                        .overflow_y_scroll()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(7.))
                        .bg(p.soft)
                        .text_size(px(12.5))
                        .line_height(px(19.))
                        .text_color(p.text)
                        .child(SharedString::from(plan)),
                )
            })
            .when(pending && request.interaction == "plan", |this| {
                let enabled = writable && self.busy.is_none();
                let button = |key: &'static str, label: &'static str, primary: bool| {
                    let (turn, approval) = (request.turn_id.clone(), request.approval_id.clone());
                    div()
                        .id(SharedString::from(format!("plan-{key}-{}", request.approval_id)))
                        .h(px(28.))
                        .px(px(12.))
                        .rounded(px(7.))
                        .flex()
                        .items_center()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(primary, |this| this.bg(p.primary).text_color(hsla(0., 0., 1., 1.)))
                        .when(!primary, |this| this.bg(p.control).border_1().border_color(p.border).text_color(p.text))
                        .when(!enabled, |this| this.opacity(0.5))
                        .when(enabled, |this| {
                            this.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.answer(turn.clone(), approval.clone(), json!({"action": key}), cx)))
                        })
                        .child(label)
                };
                this.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button("approve", if zh { "批准并执行" } else { "Approve & build" }, true))
                        .child(button("request_changes", if zh { "要求修改" } else { "Request changes" }, false))
                        .child(button("abandon", if zh { "放弃" } else { "Abandon" }, false)),
                )
            })
            .when(pending && request.interaction == "question" && !request.unsupported, |this| {
                let enabled = writable && self.busy.is_none();
                let picked = self.picks.get(&request.approval_id).cloned().unwrap_or_default();
                let complete = request.questions.iter().all(|q| picked.get(&q.id).is_some_and(|v| !v.is_empty()));
                let (turn, approval) = (request.turn_id.clone(), request.approval_id.clone());
                let (dismiss_turn, dismiss_approval) = (request.turn_id.clone(), request.approval_id.clone());
                this.children(request.questions.iter().map(|question| {
                    let chosen = picked.get(&question.id).cloned().unwrap_or_default();
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(div().text_size(px(12.5)).text_color(p.text).child(SharedString::from(if question.question.is_empty() { question.header.clone() } else { question.question.clone() })))
                        .child(div().flex().flex_wrap().gap(px(6.)).children(question.options.iter().map(|option| {
                            let selected = chosen.contains(option);
                            let (approval, qid, label, multi) = (request.approval_id.clone(), question.id.clone(), option.clone(), question.multi);
                            div()
                                .id(SharedString::from(format!("pick-{}-{}-{option}", request.approval_id, question.id)))
                                .h(px(28.))
                                .px(px(10.))
                                .rounded(px(7.))
                                .flex()
                                .items_center()
                                .text_size(px(12.5))
                                .border_1()
                                .when(selected, |this| this.border_color(p.primary).bg(p.primary.opacity(0.12)).text_color(p.primary))
                                .when(!selected, |this| this.border_color(p.border).bg(p.control).text_color(p.text))
                                .when(enabled, |this| {
                                    this.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                        let slot = this.picks.entry(approval.clone()).or_default().entry(qid.clone()).or_default();
                                        if slot.contains(&label) {
                                            slot.retain(|l| *l != label);
                                        } else if multi {
                                            slot.push(label.clone());
                                        } else {
                                            *slot = vec![label.clone()];
                                        }
                                        cx.notify();
                                    }))
                                })
                                .child(SharedString::from(option.clone()))
                        })))
                }))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            div()
                                .id(SharedString::from(format!("submit-{}", request.approval_id)))
                                .h(px(28.))
                                .px(px(12.))
                                .rounded(px(7.))
                                .flex()
                                .items_center()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .bg(p.primary)
                                .text_color(hsla(0., 0., 1., 1.))
                                .when(!enabled || !complete, |this| this.opacity(0.5))
                                .when(enabled && complete, |this| {
                                    this.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                        let values = this.picks.get(&approval).cloned().unwrap_or_default();
                                        this.answer(turn.clone(), approval.clone(), json!({"action": "submit", "values": values}), cx);
                                    }))
                                })
                                .child(if zh { "提交" } else { "Submit" }),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("dismiss-{}", request.approval_id)))
                                .h(px(28.))
                                .px(px(12.))
                                .rounded(px(7.))
                                .flex()
                                .items_center()
                                .text_size(px(12.5))
                                .bg(p.control)
                                .border_1()
                                .border_color(p.border)
                                .text_color(p.text)
                                .when(!enabled, |this| this.opacity(0.5))
                                .when(enabled, |this| {
                                    this.cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| this.answer(dismiss_turn.clone(), dismiss_approval.clone(), json!({"action": "dismiss"}), cx)))
                                })
                                .child(if zh { "忽略" } else { "Dismiss" }),
                        ),
                )
            })
            .when(pending && request.unsupported, |this| {
                this.child(div().text_size(px(12.)).text_color(p.muted).child(if zh {
                    "这个请求需要填写表单或打开链接，这个版本还不能在这里回答。"
                } else {
                    "This request needs a form or a link; this version cannot answer it here yet."
                }))
            })
            .when(pending && !request.unsupported && request.interaction != "question" && request.interaction != "plan" && !request.choices.is_empty(), |this| {
                this.child(div().flex().flex_wrap().gap(px(8.)).children(request.choices.iter().map(|choice| {
                    let allow = choice.kind == "allow";
                    let enabled = writable && self.busy.is_none();
                    let (turn, approval, id) = (request.turn_id.clone(), request.approval_id.clone(), choice.id.clone());
                    div()
                        .id(SharedString::from(format!("choice-{}-{}", request.approval_id, choice.id)))
                        .h(px(28.))
                        .px(px(12.))
                        .rounded(px(7.))
                        .flex()
                        .items_center()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(allow, |this| this.bg(p.primary).text_color(hsla(0., 0., 1., 1.)))
                        .when(!allow, |this| this.bg(p.control).border_1().border_color(p.border).text_color(p.text))
                        .when(!enabled, |this| this.opacity(0.5))
                        .when(enabled, |this| {
                            this.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.approve(turn.clone(), approval.clone(), id.clone(), cx)))
                        })
                        .child(SharedString::from(if busy { "…".to_owned() } else { choice.label.clone() }))
                })))
            })
            .into_any_element()
    }

    fn render_turn(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let Some(turn) = self.turns.get(index).cloned() else { return div().into_any_element() };
        // A record with nothing to show (a usage-only or empty completion record of its own turn) takes no space.
        if turn.user.is_none() && turn.fold.is_none() && turn.answer.is_empty() && turn.errors.is_empty() && turn.approvals.is_empty() {
            return div().into_any_element();
        }
        let answer = (!turn.answer.is_empty()).then(|| self.answer_state(index, cx));
        let user = self.user_state(index, cx).filter(|_| turn.user.as_ref().is_some_and(|text| !text.trim().is_empty()));
        let user_images: Vec<Option<Arc<Image>>> = turn.user_images.clone().iter().map(|image| self.image(index, image, cx)).collect();
        let style = self.text_style();
        let elapsed = turn.elapsed_ms.map(|ms| turns::duration(ms, zh));
        let open = self.open_folds.contains(&turn.key);
        let fold_label = turn.fold.as_ref().map(|fold| {
            let counts = fold.label(zh);
            let lead = if turn.live() { Some(if zh { "正在处理".to_owned() } else { "Working".to_owned() }) } else { elapsed.clone() };
            [lead, (!counts.is_empty()).then_some(counts)].into_iter().flatten().collect::<Vec<_>>().join(" · ")
        });
        let steps = turn.fold.as_ref().map(|fold| fold.steps.clone()).unwrap_or_default();
        // `turnFooter.ts`: the model and the token figures; the duration heads the fold when there is one.
        let footer = [turn.fold.is_none().then_some(()).and(elapsed.clone()), turn.model.clone()]
            .into_iter()
            .flatten()
            .chain(turn.usage.iter().cloned())
            .collect::<Vec<_>>()
            .join(" · ");
        let key = turn.key.clone();
        let approvals: Vec<AnyElement> = turn.approvals.iter().map(|request| self.render_approval(request, cx)).collect();
        // The column narrows with the chat (a panel open beside it), keeping 20 px each side.
        div()
            .w_full()
            .px(px(20.))
            .flex()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(676.))
                    .min_w_0()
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
                    .when(!user_images.is_empty(), |this| {
                        this.child(div().mt(px(8.)).flex().justify_end().gap(px(8.)).children(user_images.into_iter().map(|image| match image {
                            Some(image) => img(image).max_w(px(240.)).max_h(px(180.)).rounded(px(10.)).into_any_element(),
                            None => div()
                                .size(px(96.))
                                .rounded(px(10.))
                                .bg(p.soft)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("image", 18., p.faint))
                                .into_any_element(),
                        })))
                    })
                    .when_some(fold_label, |this, label| {
                        let live = turn.live();
                        this.child(
                            div()
                                .id(SharedString::from(format!("fold-{key}")))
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
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.fill_hover))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.open_folds.remove(&key) {
                                        this.open_folds.insert(key.clone());
                                    }
                                    this.list.remeasure_items(index..index + 1);
                                    cx.notify();
                                }))
                                .child(icon(if live { "loader" } else { "check" }, 12., if live { p.primary } else { p.muted }))
                                .child(div().flex_1().truncate().child(SharedString::from(label)))
                                .child(icon(if open { "chevron-down" } else { "chevron-right" }, 13., p.faint)),
                        )
                    })
                    .when(open && !steps.is_empty(), |this| {
                        this.child(
                            div()
                                .mt(px(4.))
                                .ml(px(4.))
                                .pl(px(12.))
                                .border_l_1()
                                .border_color(p.border)
                                .flex()
                                .flex_col()
                                .children(steps.iter().map(|step| self.render_step(step))),
                        )
                    })
                    .children(approvals)
                    .when_some(answer, |this, state| {
                        this.child(
                            div()
                                .mt(px(20.))
                                .text_size(px(13.5))
                                .line_height(px(22.3))
                                .text_color(p.text)
                                .child(TextView::new(&state).selectable(true).style(style).code_block_actions(|_, _, _| div()).on_link_click({
                                    let chat = cx.entity().downgrade();
                                    move |href, event, window, cx| {
                                        // As TextView does without a handler: left or middle click, keyboard, tap.
                                        let open = match event {
                                            ClickEvent::Mouse(click) => matches!(click.up.button, MouseButton::Left | MouseButton::Middle),
                                            ClickEvent::Keyboard(_) => true,
                                            ClickEvent::Touch(click) => !click.long_press,
                                        };
                                        if !open {
                                            return;
                                        }
                                        let web = href.starts_with("http://") || href.starts_with("https://");
                                        match chat.upgrade().and_then(|chat| chat.read(cx).on_link.clone()).filter(|_| web) {
                                            Some(open) => open(href.to_string(), window, cx),
                                            None => cx.open_url(href),
                                        }
                                    }
                                })),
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
                        let answer = turn.answer.clone();
                        this.child(
                            div()
                                .mt(px(18.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().text_size(px(11.)).text_color(p.muted).child(SharedString::from(footer)))
                                .when(!answer.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .id(SharedString::from(format!("copy-{}", turn.key)))
                                            .size(px(22.))
                                            .rounded(px(5.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(p.fill_hover))
                                            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(answer.clone())))
                                            .child(icon("copy", 12., p.faint)),
                                    )
                                }),
                        )
                    }),
            )
            .into_any_element()
    }

    /// What sits right above the composer: the `/` menu, an option's choices, the queued messages.
    fn render_above_composer(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.p;
        let zh = self.zh;
        let panel = || div().w_full().max_w(px(760.)).mb(px(6.)).p(px(4.)).rounded(px(10.)).border_1().border_color(p.border).bg(p.raised).flex().flex_col();
        let row = |id: SharedString| {
            div().id(id).min_h(px(30.)).px(px(10.)).py(px(4.)).rounded(px(7.)).flex().items_center().gap(px(10.)).cursor_pointer().hover(move |s| s.bg(p.fill_hover))
        };
        if self.choosing.as_deref()==Some("quick-messages") && self.writable(cx){
            let snippets=crate::settings::quick::messages(self.store.read(cx).settings.extra.get("quickMessages"));
            return Some(panel().id("composer-add-menu").max_h(px(240.)).overflow_y_scroll()
                .child(row("attach-image".into()).accessibility_id("attach-image").role(Role::Button).aria_label(if zh { "添加图片" } else { "Attach image" }).on_click(cx.listener(|s,_,_,cx|{s.choosing=None;s.attach(cx);cx.notify()})).child(if zh{"添加图片"}else{"Attach image"}))
                .children(snippets.into_iter().map(|m|{
                    let id=format!("insert-{}",m.id);row(id.clone().into()).accessibility_id(id).role(Role::Button).aria_label(m.title.clone()).child(m.title).on_click(cx.listener(move|s,_,w,cx|{
                        s.composer.update(cx,|v,cx|{v.replace_text_in_range(None,&m.text,w,cx);v.focus(w,cx)});s.choosing=None;cx.notify()
                    }))
                })).into_any_element());
        }
        let mentions = self.mention_matches_cached.clone();
        if !mentions.is_empty() {
            return Some(
                panel()
                    .children(mentions.into_iter().map(|path| {
                        let insert = path.clone();
                        let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned();
                        row(SharedString::from(format!("mention-{path}")))
                            .on_click(cx.listener(move |this, _, window, cx| this.accept_mention(insert.clone(), window, cx)))
                            .child(icon("file-text", 12., p.muted))
                            .child(div().text_size(px(12.5)).text_color(p.text).child(SharedString::from(name)))
                            .child(div().flex_1().min_w_0().truncate().text_size(px(11.5)).text_color(p.muted).child(SharedString::from(path)))
                    }))
                    .into_any_element(),
            );
        }
        let slash = self.slash_matches(cx);
        if !slash.is_empty() {
            let _ = window;
            return Some(
                panel()
                    .children(slash.into_iter().map(|(name, description)| {
                        let insert = format!("/{name} ");
                        row(SharedString::from(format!("slash-{name}")))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let text = insert.clone();
                                this.composer.update(cx, |composer, cx| composer.set_value(text, window, cx));
                                cx.notify();
                            }))
                            .child(div().font_family(MONO_FONT).text_size(px(12.5)).text_color(p.text).child(SharedString::from(format!("/{name}"))))
                            .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(p.muted).child(SharedString::from(description)))
                    }))
                    .into_any_element(),
            );
        }
        if let Some(choosing) = self.choosing.clone() {
            let groups = options::partition(&self.ui.options);
            // The model chip (`MODEL_MENU`) lists the models, then the thinking levels; any other chip its own choices.
            let shown: Vec<&UiOption> = if choosing == MODEL_MENU {
                [groups.model, groups.thinking].into_iter().flatten().map(|at| &self.ui.options[at]).collect()
            } else {
                self.ui.options.iter().filter(|o| o.id == choosing).collect()
            };
            if !shown.is_empty() {
                let mut menu = panel().id("option-menu").max_h(px(360.)).overflow_y_scroll();
                for option in shown {
                    let current = option.value.clone();
                    menu = menu.child(div().px(px(10.)).py(px(4.)).text_size(px(11.5)).text_color(p.faint).child(SharedString::from(options::title(option, zh))));
                    menu = menu.children(option.choices.iter().map(|(value, name)| {
                        let (option_id, value_set) = (option.id.clone(), value.clone());
                        let selected = *value == current;
                        row(SharedString::from(format!("choice-{}-{value}", option.id)))
                            .on_click(cx.listener(move |this, _, _, cx| this.set_option(option_id.clone(), value_set.clone(), cx)))
                            .child(div().flex_1().text_size(px(12.5)).text_color(p.text).child(SharedString::from(options::choice_text(option, value, name, zh))))
                            .when(selected, |this| this.child(icon("circle-check", 13., p.primary)))
                    }));
                }
                return Some(menu.into_any_element());
            }
        }
        if !self.queue.is_empty() {
            return Some(
                panel()
                    .child(div().px(px(10.)).py(px(4.)).text_size(px(11.5)).text_color(p.faint).child(if zh { "排队中，当前这一轮结束后发送" } else { "Queued; sent after this turn" }))
                    .children(self.queue.iter().map(|(id, text)| {
                        let item = id.clone();
                        div()
                            .min_h(px(30.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(icon("list-checks", 12., p.faint))
                            .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).text_color(p.text).child(SharedString::from(text.lines().next().unwrap_or_default().to_owned())))
                            .child(
                                div()
                                    .id(SharedString::from(format!("unqueue-{id}")))
                                    .size(px(22.))
                                    .rounded(px(5.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(p.fill_hover))
                                    .on_click(cx.listener(move |this, _, _, cx| this.remove_queued(item.clone(), cx)))
                                    .child(icon("x", 12., p.muted)),
                            )
                    }))
                    .into_any_element(),
            );
        }
        None
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let writable = self.writable(cx);
        let running = self.live_turn().is_some();
        let hint = self.control_hint(cx);
        let busy_lease = matches!(self.lease(cx), Some(LeaseState::Busy | LeaseState::Lost(_)));
        let stopped = writable && self.stopped(cx);
        let empty = self.composer.read(cx).value().trim().is_empty() && self.attachments.is_empty() && self.file_contexts.is_empty();
        let groups = options::partition(&self.ui.options);
        let chip_order: Vec<usize> = groups.mode.into_iter().chain(groups.extras.iter().copied()).collect();
        let model_chip = match (groups.model.map(|at| &self.ui.options[at]), groups.thinking.map(|at| &self.ui.options[at])) {
            (Some(model), Some(thinking)) => Some(format!("{} · {}", options::chip_text(model, zh), options::thinking_text(thinking, zh))),
            (Some(model), None) => Some(options::chip_text(model, zh)),
            (None, Some(thinking)) => Some(format!("{} {}", options::title(thinking, zh), options::thinking_text(thinking, zh))),
            (None, None) => None,
        };
        div()
            .w_full()
            .max_w(px(760.))
            .min_w_0()
            .mb(px(16.))
            .rounded(px(14.))
            .border_1()
            .border_color(p.border)
            .bg(p.composer)
            .shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.08), offset: point(px(0.), px(2.)), blur_radius: px(12.), spread_radius: px(-2.), inset: false }])
            .px(px(7.))
            .pb(px(7.))
            .flex()
            .flex_col()
            .when(!hint.is_empty(), |this| {
                this.child(
                    div()
                        .px(px(8.))
                        .pt(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(SharedString::from(hint))
                        .when(busy_lease, |this| {
                            this.child(
                                div()
                                    .id("retry-lease")
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .bg(p.soft)
                                    .text_color(p.text)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let id = this.session_id.clone();
                                        this.store.update(cx, |store, cx| store.retry_lease(&id, cx));
                                    }))
                                    .child(if zh { "重试" } else { "Retry" }),
                            )
                        })
                        .when(stopped, |this| {
                            this.child(
                                div()
                                    .id("resume")
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .bg(p.soft)
                                    .text_color(p.text)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resume = true;
                                        this.maybe_connect(cx);
                                        cx.notify();
                                    }))
                                    .child(if zh { "继续" } else { "Continue" }),
                            )
                        }),
                )
            })
            .when(!self.attachments.is_empty(), |this| {
                this.child(div().px(px(8.)).pt(px(10.)).flex().gap(px(8.)).children(self.attachments.iter().enumerate().map(|(at, (_, image))| {
                    div()
                        .relative()
                        .child(img(image.clone()).size(px(56.)).rounded(px(8.)).object_fit(ObjectFit::Cover))
                        .child(
                            div()
                                .id(SharedString::from(format!("remove-attachment-{at}")))
                                .absolute()
                                .top(px(-6.))
                                .right(px(-6.))
                                .size(px(18.))
                                .rounded_full()
                                .bg(p.text)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if at < this.attachments.len() {
                                        this.attachments.remove(at);
                                    }
                                    cx.notify();
                                }))
                                .child(icon("x", 10., p.bg)),
                        )
                })))
            })
            .children(FileContext::tray(&self.file_contexts, zh, p.soft, p.muted, |chat: &mut ChatView| (&chat.session_id, &mut chat.file_contexts), cx)) // parity-p3
            .child(
                div()
                    .px(px(8.))
                    .pt(px(10.))
                    .text_size(px(13.5))
                    .line_height(px(20.25))
                    .on_mouse_down(MouseButton::Right,cx.listener(|s,_,_,cx|{
                        if s.writable(cx) && !crate::settings::quick::messages(s.store.read(cx).settings.extra.get("quickMessages")).is_empty(){s.choosing=Some("quick-messages".into());cx.notify()}
                    }))
                    .child(Textarea::new(&self.composer).appearance(false).bordered(false).text_size(px(13.5))),
            )
            .child(
                div()
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("attach")
                            .accessibility_id("composer-add")
                            .role(Role::Button)
                            .aria_label(if zh { "添加" } else { "Add" })
                            .size(px(28.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(writable, |this| this.cursor_pointer().hover(move |s| s.bg(p.fill_hover)).on_click(cx.listener(|this, _, _, cx| {if crate::settings::quick::messages(this.store.read(cx).settings.extra.get("quickMessages")).is_empty(){this.attach(cx)}else{this.choosing=if this.choosing.as_deref()==Some("quick-messages"){None}else{Some("quick-messages".into())};cx.notify()}})))
                            .child(icon("plus", 15., p.muted)),
                    )
                    .children(chip_order.into_iter().map(|at| {
                        let option = &self.ui.options[at];
                        let id = option.id.clone();
                        let open = self.choosing.as_deref() == Some(option.id.as_str());
                        let boolean = options::is_boolean(option);
                        let on = boolean && options::is_on(option);
                        let label = if boolean { format!("{}: {}", options::title(option, zh), options::chip_text(option, zh)) } else { options::chip_text(option, zh) };
                        let next = option.choices.iter().find(|(value, _)| *value != option.value).map(|(value, _)| value.clone()).unwrap_or_default();
                        let tip = if running && writable { if zh { "当前回合结束后可用".to_owned() } else { "Available after the current turn".to_owned() } } else { options::title(option, zh) };
                        div()
                            .id(SharedString::from(format!("option-{}", option.id)))
                            .h(px(24.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(12.))
                            .text_color(if on { p.primary } else { p.muted })
                            .when(on, |this| this.bg(p.primary.opacity(0.1)))
                            .when(open, |this| this.bg(p.fill_selected))
                            .when(!writable || running, |this| this.opacity(0.55))
                            .tooltip(move |window, cx| crate::tooltip(SharedString::from(tip.clone()), window, cx))
                            .when(writable && !running, |this| {
                                this.cursor_pointer().hover(move |s| s.bg(p.fill_hover)).on_click(cx.listener(move |this, _, _, cx| {
                                    if boolean {
                                        this.set_option(id.clone(), next.clone(), cx);
                                    } else {
                                        this.choosing = if this.choosing.as_deref() == Some(id.as_str()) { None } else { Some(id.clone()) };
                                    }
                                    cx.notify();
                                }))
                            })
                            .child(SharedString::from(label))
                            .when(!boolean, |this| this.child(icon("chevron-down", 11., p.faint)))
                    }))
                    .child(div().flex_1())
                    .when_some(model_chip, |this, label| {
                        let open = self.choosing.as_deref() == Some(MODEL_MENU);
                        this.child(
                            div()
                                .id("option-model")
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .when(open, |this| this.bg(p.fill_selected))
                                .when(!writable || running, |this| this.opacity(0.55))
                                .when(writable && !running, |this| {
                                    this.cursor_pointer().hover(move |s| s.bg(p.fill_hover)).on_click(cx.listener(|this, _, _, cx| {
                                        this.choosing = if this.choosing.as_deref() == Some(MODEL_MENU) { None } else { Some(MODEL_MENU.to_owned()) };
                                        cx.notify();
                                    }))
                                })
                                .child(SharedString::from(label))
                                .child(icon("chevron-down", 11., p.faint)),
                        )
                    })
                    .when(running, |this| {
                        this.child(
                            div()
                                .id("stop")
                                .size(px(28.))
                                .rounded_full()
                                .bg(p.text)
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(writable, |this| this.cursor_pointer().on_click(cx.listener(|this, _, _, cx| this.stop(cx))))
                                .child(icon("square", 11., p.bg)),
                        )
                    })
                    .when(!running || !empty, |this| {
                        this.child(
                            div()
                                .id("send")
                                .size(px(28.))
                                .rounded_full()
                                .bg(p.primary)
                                .when(!writable || empty || self.busy.is_some(), |this| this.opacity(0.45))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(writable, |this| this.cursor_pointer().on_click(cx.listener(|this, _, window, cx| this.send(window, cx))))
                                .child(icon(if self.busy.as_deref() == Some("send") { "loader" } else { "arrow-up" }, 15., hsla(0., 0., 1., 1.))),
                        )
                    }),
            )
    }
}

pub(crate) fn markdown_state(text: &str, cx: &mut App) -> Entity<TextViewState> {
    cx.new(|cx| TextViewState::markdown(text, cx).selectable(true))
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
        self.mention_matches_cached = self.mention_matches(cx);
        // Near the top: fetch the page before. Checked here too, because a programmatic scroll fires no scroll event.
        if matches!(self.phase, Phase::Ready) && self.has_earlier && !self.loading_earlier && self.list.logical_scroll_top().item_ix <= 1 {
            self.load_earlier(cx);
        }
        let transcript = match &self.phase {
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
        };
        let width = self.overview.width.clone();
        let entity = cx.entity().downgrade();
        let overview = self.render_overview(cx);
        let origin = self.render_origin(cx);
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            // The chat's width decides whether the overview docks; measured here, re-rendered when it changes.
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let w = f32::from(bounds.size.width);
                        if (width.get() - w).abs() > 0.5 {
                            width.set(w);
                            cx.defer(move |cx| {
                                let _ = entity.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when_some(origin, |this, origin| this.child(origin))
            .child(div().flex_1().min_h_0().child(transcript))
            .when_some(self.notice.clone(), |this, notice| {
                this.child(
                    div()
                        .flex()
                        .justify_center()
                        .px(px(12.))
                        .child(div().w_full().max_w(px(760.)).px(px(12.)).py(px(4.)).text_size(px(12.)).text_color(rgb(0xff6961)).child(SharedString::from(notice))),
                )
            })
            .when_some(self.render_above_composer(window, cx), |this, above| this.child(div().px(px(12.)).flex().justify_center().child(above)))
            .child(div().px(px(12.)).flex().justify_center().child(self.render_composer(cx)))
            .when_some(overview, |this, overview| this.child(overview))
    }
}
