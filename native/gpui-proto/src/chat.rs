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

mod attachments;
mod connection;
mod mention_context;
mod mentions;
mod menus;
pub(crate) use menus::bind_menu_keys;
mod model_menu;
mod navigation;
mod options;
mod overview;
mod page_comments;
mod queue;
#[cfg(test)]
mod regression_tests;
mod status_card;
mod turn_footer;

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
use threadterm_client::protocol::{ChatItem, ChatItemEvent, ChatSnapshot, ChatTurnReview, RuntimeEvent};
use threadterm_workbench::FileContext; // parity-p3

use crate::palette::Palette;
use crate::store::{LeaseState, Store, StoreEvent, operation_id};
use crate::turns::{self, ImageRef, Turn, TurnChanges};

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

use self::chat_icon as icon;
use crate::MONO_FONT;

// ux2-icons: share the chat stroke weight until the app-wide icon loader lands.
pub(crate) fn chat_icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(SharedString::from(format!("ux2-c/icons/{name}.svg")))
        .size(px(size))
        .flex_none()
        .text_color(color)
}

const CHAT_COLUMN: f32 = 760.;
const CHAT_GUTTER: f32 = 12.;

// At 12 px, Segoe UI model labels with a descender sit half a pixel lower
// beside the same glyph than the mixed CJK/Latin labels.
fn model_icon_offset(label: &str) -> Pixels {
    let latin = label.chars().all(|c| c.is_ascii() || c == '·');
    px(if latin && label.contains(['g', 'j', 'p', 'q', 'y']) { 0.5 } else { 0. })
}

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
    /// Runtime model catalogue grouping. Preserved separately so legacy choice
    /// tuples remain available to the rest of the composer.
    choice_groups: HashMap<String, String>,
    recommended: Option<String>,
}

/// The composer's agent UI (`ChatUiState`): options and slash commands. A `chat.ui` event replaces it whole.
#[derive(Clone, Debug, Default)]
struct Ui {
    options: Vec<UiOption>,
    commands: Vec<(String, String)>,
    skills: Vec<(String, String, String)>,
    steer: String,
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
                        recommended: o["recommended"]
                            .as_str()
                            .or_else(|| o["choices"].as_array()?.iter().find(|v| v["recommended"] == true)?["value"].as_str())
                            .map(str::to_owned),
                        choices: o
                            .get("choices")
                            .and_then(Value::as_array)
                            .map(|c| {
                                c.iter()
                                    .map(|c| (text(c, "value"), text(c, "name")))
                                    .collect()
                            })
                            .unwrap_or_default(),
                        choice_groups: o
                            .get("choices")
                            .and_then(Value::as_array)
                            .map(|choices| {
                                choices
                                    .iter()
                                    .filter_map(|choice| {
                                        Some((text(choice, "value"), text(choice, "group"))).filter(
                                            |(value, group)| !value.is_empty() && !group.is_empty(),
                                        )
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                    .filter(|o| !o.id.is_empty() && !o.choices.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let commands: Vec<(String, String)> = value
            .get("commands")
            .and_then(Value::as_array)
            .map(|c| c.iter().map(|c| (text(c, "name"), text(c, "description"))).filter(|(n, _)| !n.is_empty()).collect())
            .unwrap_or_default();
        let skills: Vec<(String, String, String)> = value
            .get("skills")
            .and_then(Value::as_array)
            .map(|skills| {
                skills
                    .iter()
                    .filter_map(|s| {
                        let name = text(s, "name").trim_start_matches('/').to_owned();
                        let invocation = text(s, "invocation");
                        (!name.is_empty() && !invocation.is_empty()).then_some((name, invocation, text(s, "description")))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let steer = value
            .get("inputCapabilities")
            .and_then(|value| value.get("steer"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Self { options, commands, skills, steer }
    }
}

enum Phase {
    Loading,
    Ready,
    Failed(String),
}

/// A submitted snapshot kept until its receipt is conclusive. Retrying reuses
/// the same operation id, so an uncertain transport result cannot duplicate it.
struct PendingSend {
    display: String,
    text: String,
    images: Vec<(String, Arc<Image>)>,
    mentions: Vec<mention_context::Entry>,
    context_ids: HashSet<String>,
    queued: bool,
    resume: bool,
    operation_id: String,
    epoch: i64,
    uncertain: bool,
    error: String,
}

#[derive(Clone)]
enum TurnChangesState {
    Loading,
    Ready(TurnChanges),
    Failed(String),
}

#[derive(Clone)]
struct TurnChangesEntry {
    from: String,
    to: String,
    state: TurnChangesState,
}

fn retry_params(session_id: &str, pending: &PendingSend, epoch: i64) -> Value {
    let mut params = json!({
        "sessionId": session_id,
        "text": pending.text,
        "operationId": pending.operation_id,
        "leaseEpoch": epoch,
    });
    if !pending.images.is_empty() {
        params["images"] = json!(pending.images.iter().map(|(url, _)| url.clone()).collect::<Vec<_>>());
    }
    params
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
    /// Visible completed turns lazily fetch their own frozen checkpoint range.
    /// The key is the stable turn key, never the current worktree state.
    turn_changes: HashMap<String, TurnChangesEntry>,
    /// Each turn's Markdown / bubble state, with the text it holds.
    answers: HashMap<String, (String, Entity<TextViewState>)>,
    list: ListState,
    navigation: navigation::Navigation,
    phase: Phase,
    /// Live items that arrived while a snapshot page was loading, with their outbox `seq`.
    buffered: Option<Vec<(i64, ChatItem)>>,
    has_earlier: bool,
    next_before: Option<String>,
    loading_earlier: bool,
    earlier_failed: bool,
    split_anchor: Option<(ListOffset, Pixels)>,
    history_generation: u64,
    /// A catalogue search result can point into a paged transcript. It stays
    /// local to this view and is cleared as soon as the exact item is found.
    jump_target: Option<TranscriptJump>,
    /// Pending second-stage reveal after the containing virtual turn is laid out.
    jump_reveal: Option<(usize, f32)>,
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
    draft_reading: bool,
    draft_edited: bool,
    recovered_draft: Option<(String, Vec<mention_context::Entry>)>,
    /// `chat.connection` phase: `disconnected`, `connecting`, `ready`, `failed` or `unavailable`.
    connection: String,
    connection_details: Value,
    connecting: bool,
    resume: bool,
    /// What is being sent right now (`send`, `cancel`, an approval id), so its button waits.
    busy: Option<String>,
    notice: Option<String>,
    status_message: Option<String>,
    /// Decoded message images by `ImageRef::key` (`None`: could not be read), and the ones being read.
    images: HashMap<String, Option<Arc<Image>>>,
    images_pending: HashSet<String>,
    /// Images to send with the next message (data URL, decoded).
    attachments: Vec<(String, Arc<Image>)>,
    failed_send: Option<PendingSend>,
    /// The immutable outgoing snapshot while its receipt is pending. The editor
    /// is already free for the next draft, so a receipt cannot erase new typing.
    in_flight_message: Option<String>,
    file_contexts: Vec<FileContext>, // parity-p3
    ui: Ui,
    ui_revision: u64,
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
    /// Opens the Git sidebar scoped to one completed turn.
    /// Opens a saved turn range. A file path requests focus after the Review
    /// surface is ready, while `None` opens the range summary.
    pub on_review_turn: Option<Rc<dyn Fn(ChatTurnReview, Option<String>, &mut Window, &mut App)>>,
    /// Opens a web link of the transcript (the shell shows it in the panel's browser).
    pub on_link: Option<Rc<dyn Fn(String, &mut Window, &mut App)>>,
    /// Starts this chat provider's existing sign-in flow from a recovery action.
    pub on_sign_in: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
    /// The `@` matches for the text as it is now (computed before drawing).
    mention_matches_cached: Vec<mentions::Item>,
    commits: Option<Vec<(String, String, String)>>,
    commits_loading: bool,
    mention_context: Vec<mention_context::Entry>,
    /// Picks in open question forms: approval id → question id → chosen option labels.
    picks: HashMap<String, HashMap<String, Vec<String>>>,
    /// The option whose choices are listed above the composer.
    choosing: Option<String>,
    review_picker: menus::ReviewPicker,
    menu_index: usize,
    menu_scroll: ScrollHandle,
    composer_generation: u64,
    mention_ticket: u64,
    menu_dismissed: Option<String>,
    slash: mentions::SlashMenuState,
    model_menu: model_menu::State,
    model_chip_focus: FocusHandle,
    /// Messages waiting to be sent after the running turn (`chat.queue`): id and text.
    queue: queue::Queue,
    queue_controls: queue::Controls,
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
        let composer = cx.new(|cx| TextareaState::new(window, cx).placeholder(placeholder).auto_grow(1, 8).submit_on_enter(true));
        let stored_file_contexts = FileContext::load(&session_id); // parity-p3
        let mut subscriptions = vec![
            cx.subscribe_in(
                &composer,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        this.draft_edited = true;
                        this.composer_generation += 1;
                        // The input also emits Change after our own command completion.
                        // Keep the completed word dismissed even when the caret precedes a suffix.
                        if this.menu_dismissed.as_deref() != Some(this.composer.read(cx).value().as_ref()) {
                            this.menu_dismissed = None;
                            this.status_message = None;
                            this.slash_draft_changed(cx);
                        }
                        this.save_draft_soon(cx);
                        // The `/` menu and the send button follow the text.
                        cx.notify();
                    }
                    // With the `@` list open, Enter takes the keyboard-selected result.
                    InputEvent::PressEnter { shift: false, .. } => {
                        if this.choosing.is_none() {
                            this.send(window, cx);
                        }
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(&store, window, |this, _, event: &StoreEvent, window, cx| {
                this.on_store(event, window, cx)
            }),
        ];
        let editor_focus = composer.read(cx).focus_handle(cx);
        let navigation = navigation::Navigation::new(cx);
        subscriptions.push(cx.on_focus_out(&navigation.root, window, |this, event, _, _| {
            this.navigation.left(event.blurred);
        }));
        subscriptions.push(cx.on_focus(&editor_focus, window, |_, _, cx| cx.notify()));
        subscriptions.push(cx.on_blur(&editor_focus, window, |_, _, cx| cx.notify()));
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
            turn_changes: HashMap::new(),
            answers: HashMap::new(),
            list,
            navigation,
            phase: Phase::Loading,
            buffered: Some(Vec::new()),
            has_earlier: false,
            next_before: None,
            loading_earlier: false,
            earlier_failed: false,
            split_anchor: None,
            history_generation: 0,
            jump_target: None,
            jump_reveal: None,
            opened: Instant::now(),
            timing: None,
            first_frame_pending: false,
            open_folds: HashSet::new(),
            composer,
            draft_revision: None,
            draft_saved: String::new(),
            draft_loaded: false,
            draft_reading: false,
            draft_edited: false,
            recovered_draft: None,
            connection: String::new(),
            connection_details: Value::Null,
            connecting: false,
            resume: false,
            busy: None,
            notice: None,
            status_message: None,
            images: HashMap::new(),
            images_pending: HashSet::new(),
            attachments: Vec::new(),
            failed_send: None,
            in_flight_message: None,
            file_contexts: stored_file_contexts, // parity-p3
            ui: Ui::default(),
            ui_revision: 0,
            picks: HashMap::new(),
            files: None,
            files_loading: false,
            mention_matches_cached: Vec::new(),
            commits: None,
            commits_loading: false,
            mention_context: Vec::new(),
            overview: overview::State::default(),
            page_comments_busy: false,
            page_comments_dirty: false,
            on_open: None,
            on_link: None,
            on_sign_in: None,
            on_panel: None,
            on_review_turn: None,
            choosing: None,
            review_picker: Default::default(),
            menu_index: 0,
            menu_scroll: ScrollHandle::new(),
            composer_generation: 0,
            mention_ticket: 0,
            menu_dismissed: None,
            slash: Default::default(),
            model_menu: Default::default(),
            model_chip_focus: cx.focus_handle().tab_stop(true),
            queue: queue::Queue::default(),
            queue_controls: queue::Controls::default(),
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

    /// Brings a known transcript item into view. Catalogue results only expose
    /// item ids that were returned by the runtime, so this never guesses an
    /// adjacent turn when a transcript has changed underneath the page.
    pub(crate) fn jump_to_item(
        &mut self,
        item_id: &str,
        query: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.jump_target = Some(TranscriptJump {
            item_id: item_id.to_owned(),
            query: query.to_owned(),
        });
        self.jump_reveal = None;
        self.earlier_failed = false;
        self.jump_to_loaded_item(cx)
    }

    fn jump_to_loaded_item(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(target) = self.jump_target.clone() else {
            return false;
        };
        let Some(item) = self
            .items
            .iter()
            .position(|item| item.id == target.item_id)
        else {
            if self.has_earlier && !self.loading_earlier {
                self.load_earlier(cx);
            }
            return false;
        };
        let turn = self
            .starts
            .partition_point(|&start| start <= item)
            .saturating_sub(1);
        let start = self.starts[turn];
        let end = self
            .starts
            .get(turn + 1)
            .copied()
            .unwrap_or(self.items.len());
        let fraction = transcript_reveal_fraction(
            &self.items[start..end],
            &target.item_id,
            &target.query,
            self.zh,
        )
        .unwrap_or(0.);
        self.list.set_follow_mode(FollowMode::Normal);
        self.list.scroll_to(ListOffset {
            item_ix: turn,
            offset_in_item: px(0.),
        });
        self.jump_target = None;
        self.jump_reveal = Some((turn, fraction));
        cx.notify();
        true
    }
    pub fn attach_file_context(&mut self, context: FileContext, cx: &mut Context<Self>) { // parity-p3
        if let Err(message) = FileContext::attach_to_draft(&self.session_id, &mut self.file_contexts, context, self.zh) { self.notice = Some(message); } // parity-p3
        cx.notify();
    }

    // ux-w2 · append to the existing session composer and attachment queue.
    /// Adds browser feedback to the unsent composer draft. A screenshot is
    /// optional because WebView2 preview capture may fail independently of the
    /// selected element and its comment.
    pub fn attach_browser_feedback(
        &mut self,
        text: String,
        screenshot: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut image_added = false;
        if let Some(data_url) = screenshot {
            let used = self.attachments.iter().map(|(url, _)| url.len()).sum::<usize>();
            if self.attachments.len() < MAX_IMAGES && used.saturating_add(data_url.len()) <= MAX_IMAGE_BYTES {
                if let Some(image) = decode_data_url(&data_url) {
                    self.attachments.push((data_url, image));
                    image_added = true;
                }
            }
        }
        let current = self.composer.read(cx).value().to_owned();
        let draft = attachments::join_drafts(&current, &text);
        self.composer.update(cx, |composer, cx| composer.set_value(draft, window, cx));
        if !image_added {
            self.notice = Some(if self.zh {
                "页面截图未添加，评论已保留在草稿中。"
            } else {
                "The page screenshot was not added. The comment remains in the draft."
            }.into());
        }
        self.save_draft_soon(cx);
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
                if !self.draft_loaded {
                    self.read_draft(window, cx);
                }
            }
            StoreEvent::Changed => cx.notify(),
            _ => {}
        }
    }

    fn on_runtime(&mut self, event: &RuntimeEvent, cx: &mut Context<Self>) {
        match event.event.as_str() {
            "chat.item" => {
                let Ok(data) = serde_json::from_value::<ChatItemEvent>(event.data.clone()) else {
                    return;
                };
                if data.session_id == self.session_id {
                    self.on_item(event.seq, data.item, cx);
                }
            }
            "chat.ui" => {
                if event.data.get("sessionId").and_then(Value::as_str)
                    == Some(self.session_id.as_str())
                {
                    self.apply_ui_state(&event.data, cx);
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
                    self.apply_connection(event.data.clone());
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
        let Some(client) = self.store.read(cx).client() else {
            return;
        };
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
        self.history_generation += 1;
        self.split_anchor = None;
        self.earlier_failed = false;
        self.loading_earlier = false;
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
        self.jump_to_loaded_item(cx);
        self.timing = Some((self.opened.elapsed().as_millis(), 0));
        self.first_frame_pending = true;
        cx.notify();
    }

    fn load_earlier(&mut self, cx: &mut Context<Self>) {
        if self.earlier_failed || !self.has_earlier || self.loading_earlier || !matches!(self.phase, Phase::Ready) {
            return;
        }
        let Some(before) = self.next_before.clone() else {
            return;
        };
        let Some(client) = self.store.read(cx).client() else {
            self.earlier_failed = true;
            cx.notify();
            return;
        };
        self.loading_earlier = true;
        let generation = self.history_generation;
        cx.notify();
        let request = client.call::<ChatSnapshot>("chat.snapshot", json!({"sessionId": self.session_id, "before": before}));
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_earlier_page(generation, result, cx);
            });
        })
        .detach();
    }

    /// Applies one older snapshot only if it belongs to the currently displayed history.
    /// Keeping this transition together is what preserves the reader's turn anchor when
    /// the first visible turn is split by the older page.
    fn finish_earlier_page(&mut self, generation: u64, result: anyhow::Result<ChatSnapshot>, cx: &mut Context<Self>) {
        if self.history_generation != generation {
            return;
        }
        self.loading_earlier = false;
        let Ok(page) = result else {
            self.earlier_failed = true;
            cx.notify();
            return;
        };
        self.has_earlier = page.has_earlier;
        self.next_before = page.next_before;
        let mut older = unseen_older_items(&self.items, page.items);
        if !older.is_empty() {
            let top = self.list.logical_scroll_top();
            let old_count = self.turns.len();
            let first_old_item = self.starts.get(top.item_ix).copied();
            let old_height = self.list.bounds_for_item(top.item_ix).map(|b| b.size.height);
            let prepended = older.len();
            older.append(&mut self.items);
            self.items = older;
            self.rebuild();
            let replacement = self.turns.len().saturating_sub(old_count.saturating_sub(1));
            self.list.splice(0..old_count.min(1), replacement);
            if let Some(old) = first_old_item {
                let first = old + prepended;
                let index = self.starts.partition_point(|&start| start <= first).saturating_sub(1);
                let target = ListOffset { item_ix: index, ..top };
                self.list.scroll_to(target);
                // A page may add content inside the anchored turn as well as whole turns.
                // Its new height is known only after GPUI lays out the replacement.
                if self.starts[index] < first {
                    self.split_anchor = old_height.map(|height| (target, height));
                }
            }
        }
        // A result from the catalogue may be in a preceding snapshot page.
        // Continue page-by-page until that exact message is available, then
        // stop rather than leaving a partial, nearby result selected.
        self.jump_to_loaded_item(cx);
        cx.notify();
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
        self.turn_changes
            .retain(|key, _| self.turns.iter().any(|turn| &turn.key == key));
    }

    fn refresh_turn(&mut self, turn: usize, cx: &mut Context<Self>) {
        let start = self.starts[turn];
        let end = self.starts.get(turn + 1).copied().unwrap_or(self.items.len());
        self.turns[turn] = turns::build_turn(&self.items[start..end], self.zh);
        if self.answers.contains_key(&self.turns[turn].key) {
            self.answer_state(turn, cx);
        }
    }

    /// Start one bounded request for a rendered settled turn. Its `from` and
    /// `to` values came from that turn's persisted review record, so later
    /// worktree changes cannot rewrite the transcript card.
    fn turn_changes_state(
        &mut self,
        turn: &Turn,
        cx: &mut Context<Self>,
    ) -> Option<TurnChangesState> {
        let range = turn.review.as_ref()?.clone();
        if range.file_count == 0 || turn.live() {
            return None;
        }
        if let Some(entry) = self.turn_changes.get(&turn.key)
            && entry.from == range.from
            && entry.to == range.to
        {
            return Some(entry.state.clone());
        }
        if !self.live {
            let state = TurnChangesState::Ready(TurnChanges::default());
            self.turn_changes.insert(
                turn.key.clone(),
                TurnChangesEntry {
                    from: range.from,
                    to: range.to,
                    state: state.clone(),
                },
            );
            return Some(state);
        }
        let key = turn.key.clone();
        let from = range.from.clone();
        let to = range.to.clone();
        self.turn_changes.insert(
            key.clone(),
            TurnChangesEntry {
                from: from.clone(),
                to: to.clone(),
                state: TurnChangesState::Loading,
            },
        );
        let session_id = self.session_id.clone();
        let request = self.store.read(cx).request(
            "review.changes",
            json!({"sessionId": session_id, "from": from.clone(), "to": to.clone()}),
        );
          let zh = self.zh;
        cx.spawn(async move |this, cx| {
            let state = match request.await {
                Ok(value) => TurnChanges::from_review(&value)
                    .map(TurnChangesState::Ready)
                      .unwrap_or_else(|| TurnChangesState::Failed(
                          if zh { "未返回本轮文件列表" } else { "The checkpoint returned no file list" }.into()
                      )),
                Err(error) => TurnChangesState::Failed(error.message),
            };
            let _ = this.update(cx, |this, cx| {
                // A transcript refresh can remove this historical turn while
                // the request is in flight. Do not resurrect it.
                if this.turns.iter().any(|turn| {
                    turn.key == key
                        && turn
                            .review
                            .as_ref()
                            .is_some_and(|range| range.from == from && range.to == to)
                }) {
                    this.turn_changes
                        .insert(key.clone(), TurnChangesEntry { from, to, state });
                    if let Some(index) = this.turns.iter().position(|turn| turn.key == key) {
                        this.list.remeasure_items(index..index + 1);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        Some(TurnChangesState::Loading)
    }

    fn retry_turn_changes(&mut self, key: &str, cx: &mut Context<Self>) {
        self.turn_changes.remove(key);
        if let Some(turn) = self.turns.iter().find(|turn| turn.key == key).cloned() {
            self.turn_changes_state(&turn, cx);
        }
        cx.notify();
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
        let display = group_delivery_parts(&text).map_or_else(|| text.clone(), |(_, body)| body.to_owned());
        let key = format!("user:{}", self.turns[turn].key);
        if let Some((held, state)) = self.answers.get(&key)
            && *held == display
        {
            return Some(state.clone());
        }
        let html = format!("<p>{}</p>", escape_html(&display).replace('\n', "<br>"));
        let state = cx.new(|cx| TextViewState::html(&html, cx).selectable(true));
        self.answers.insert(key, (display, state.clone()));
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

    fn apply_ui_state(&mut self, state: &Value, cx: &App) {
        self.ui_revision += 1;
        self.ui = Ui::parse(state);
        self.slash_catalogue_refreshed(cx);
    }

    fn repair_permissions(&self) -> bool {
        self.connection_details
            .pointer("/error/code")
            .and_then(Value::as_str)
            == Some("chat_permission_restore_failed")
    }

    fn read_ui(&mut self, cx: &mut Context<Self>) {
        self.ui_revision += 1;
        let revision = self.ui_revision;
        let request = self
            .store
            .read(cx)
            .request("chat.options", json!({"sessionId": self.session_id}));
        cx.spawn(async move |this, cx| {
            if let Ok(state) = request.await {
                let _ = this.update(cx, |this, cx| {
                    if this.ui_revision == revision {
                        this.apply_ui_state(&state, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn set_option(&mut self, option: String, value: String, cx: &mut Context<Self>) {
        if self.model_menu.is_applying() || !self.writable(cx) || self.busy.is_some() {
            return;
        }
        let Some(entry) = self
            .ui
            .options
            .iter()
            .find(|entry| entry.id == option && entry.choices.iter().any(|(v, _)| v == &value))
        else {
            return;
        };
        if self.connection != "ready"
            && !(self.repair_permissions() && options::is_permission(entry))
        {
            return;
        }
        let Some(epoch) = self.epoch(cx) else { return };
        self.model_menu.applying(value.clone());
        let request = self.store.read(cx).request(
            "chat.option.set",
            json!({"sessionId": self.session_id, "optionId": option, "value": value, "leaseEpoch": epoch, "operationId": operation_id()}),
        );
        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(state) => {
                        if let Some(error) = state.pointer("/error/message").and_then(Value::as_str)
                        {
                            this.model_menu.failed(error.to_owned());
                        } else {
                            this.apply_ui_state(&state, cx);
                            this.model_menu.applied();
                        }
                    }
                    Err(error) => {
                        let message = error.message;
                        this.model_menu.failed(message);
                    }
                }
                cx.notify();
            });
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

    fn load_files(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.store.read(cx).session(&self.session_id).cloned() else {
            return;
        };
        let Some(project) = session.project_id.clone() else {
            return;
        };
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

    fn active_turn(&self, cx: &App) -> Option<&Turn> {
        let session = self.store.read(cx).session(&self.session_id)?;
        if !matches!(session.status.as_str(), "running" | "waiting") {
            return None;
        }
        self.turns.iter().rev().find(|turn| turn.turn_id.is_some()).filter(|turn| turn.live())
    }

    fn should_queue(&self, cx: &App) -> bool {
        self.active_turn(cx).is_some() || self.queue.paused && !self.queue.items.is_empty()
    }

    fn read_connection(&mut self, cx: &mut Context<Self>) {
        let request = self.store.read(cx).request("chat.connection", json!({"sessionId": self.session_id}));
        cx.spawn(async move |this, cx| {
            if let Ok(state) = request.await {
                let _ = this.update(cx, |this, cx| {
                    this.apply_connection(state);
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
                    Ok(state) => this.apply_connection(state),
                    // The runtime refuses an automatic reconnect to a released chat; that is not an error to show.
                    Err(error) if error.code.as_deref() == Some("session_resume_required") || error.message.contains("session_resume_required") => {}
                    Err(error) => this.apply_connection(json!({
                        "phase": "failed", "error": {"code": error.code, "message": error.message}
                    })),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.live || self.draft_loaded || self.draft_reading {
            return;
        }
        self.draft_reading = true;
        let request = self.store.read(cx).request("chat.draft.read", json!({"sessionId": self.session_id}));
        cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.draft_reading = false;
                let Ok(draft) = result else {
                    // Leave `draft_loaded` false: the next lease/state refresh can retry instead
                    // of letting a failed initial read silently make the editor permanently inert.
                    this.notice = Some(
                        if this.zh {
                            "草稿读取失败；重连后将重试。"
                        } else {
                            "Could not read the draft; it will retry after reconnecting."
                        }
                        .into(),
                    );
                    cx.notify();
                    return;
                };
                this.apply_draft_read(draft, window, cx);
            });
        })
        .detach();
    }

    fn apply_draft_read(&mut self, draft: Value, window: &mut Window, cx: &mut Context<Self>) {
        let raw = draft.get("text").and_then(Value::as_str).unwrap_or_default().to_owned();
        let (text, mentions) = mention_context::decode_draft(&raw);
        self.draft_revision = draft.get("revision").and_then(Value::as_i64);
        self.draft_saved = raw;
        self.draft_loaded = true;
        let current = self.composer.read(cx).value().to_string();
        match draft_restore_action(self.draft_edited, &current, &text) {
            DraftRestoreAction::Set => {
                self.mention_context = mentions;
                self.mark_restored_slash_draft(&text);
                self.composer
                    .update(cx, |editor, cx| editor.set_value(text, window, cx));
            }
            DraftRestoreAction::Offer => self.recovered_draft = Some((text, mentions)),
            DraftRestoreAction::None if !self.draft_edited => self.mention_context = mentions,
            DraftRestoreAction::None if self.draft_edited && mention_context::copied(&mentions) => {
                self.recovered_draft = Some((text, mentions))
            }
            DraftRestoreAction::None => {}
        }
        self.save_draft_soon(cx);
        cx.notify();
        self.maybe_connect(cx);
        self.take_page_comments(window, cx);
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
        let text = mention_context::encode_draft(&self.composer.read(cx).value(), &self.mention_context);
        let (Some(epoch), Some(revision)) = (self.epoch(cx), self.draft_revision) else {
            return;
        };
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
        // Input can emit PressEnter before the OS commits its candidate.
        if self.composer_is_composing(window, cx) {
            return;
        }
        let raw_text = self.composer.read(cx).value().trim().to_owned();
        if (raw_text.is_empty()
            && self.attachments.is_empty()
            && !mention_context::copied(&self.mention_context)
            && self.file_contexts.is_empty())
            || self.busy.is_some()
            || self.failed_send.is_some()
            || !self.draft_loaded
        {
            return;
        }
        if !self.writable(cx) {
            self.notice = Some(if self.zh { "这个会话现在不能发送：".to_owned() + &self.control_hint(cx) } else { "This chat cannot send now.".into() });
            cx.notify();
            return;
        }
        if self.handle_local_slash_submission(&raw_text, window, cx) {
            return;
        }
        if self.handle_native_slash_preflight(&raw_text, cx) {
            return;
        }
        let serialized = mention_context::serialize_submission(&raw_text, &self.mention_context);
        let Some(text) = FileContext::envelope(&self.file_contexts, &serialized) else {
            // parity-p3
            self.notice = Some(if self.zh {
                "上下文和消息不能超过 128 KiB。".into()
            } else {
                "Context attachments and message must not exceed 128 KiB.".into()
            });
            cx.notify();
            return;
        };
        let Some(epoch) = self.epoch(cx) else { return };
        if !self.mention_context.is_empty() && text.len() > 128 * 1024 {
            self.notice = Some(
                if self.zh {
                    "上下文附件和消息总大小不能超过 128 KiB。"
                } else {
                    "Context attachments and message must not exceed 128 KiB."
                }
                .into(),
            );
            cx.notify();
            return;
        }
        let queue = self.should_queue(cx);
        let resume = self.stopped(cx);
        self.busy = Some("send".into());
        self.notice = None;
        // Snapshot the tray, not the mutable view state: a file attached while
        // this request is in flight belongs to the following message.
        let sent_context_ids = self.file_contexts.iter().map(|context| context.id.clone()).collect::<HashSet<_>>(); // parity-p3
        let session = self.session_id.clone();
        let store = self.store.clone();
        let method = if queue { "chat.queue.add" } else { "chat.send" };
        let send_operation_id = operation_id();
        let mut params = json!({"sessionId": session, "text": text, "operationId": send_operation_id.clone(), "leaseEpoch": epoch});
        if !self.attachments.is_empty() {
            params["images"] = json!(self.attachments.iter().map(|(url, _)| url.clone()).collect::<Vec<_>>());
        }
        // Separate the submitted draft from the next one at the input boundary. A receipt only
        // acknowledges this snapshot, even when the next draft has exactly the same contents.
        let sent_text = self.composer.read(cx).value().to_string();
        self.in_flight_message = Some(sent_text.clone());
        let sent_images = std::mem::take(&mut self.attachments);
        let sent_mentions = std::mem::take(&mut self.mention_context);
        let pending = PendingSend {
            display: sent_text.clone(),
            text: params["text"].as_str().unwrap_or_default().to_owned(),
            images: sent_images,
            mentions: sent_mentions,
            context_ids: sent_context_ids,
            queued: queue,
            resume,
            operation_id: send_operation_id,
            epoch,
            uncertain: false,
            error: String::new(),
        };
        self.composer.update(cx, |editor, cx| editor.set_value("", window, cx));
        cx.spawn_in(window, async move |this, cx| {
            let outcome = async {
                if resume {
                    store
                        .read_with(cx, |store, _| {
                            store.request(
                                "chat.connect",
                                json!({
                                    "sessionId": session, "leaseEpoch": epoch, "operationId": operation_id(), "resume": true
                                }),
                            )
                        })
                        .await?;
                }
                store.read_with(cx, |store, _| store.request(method, params)).await
            }
            .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_send_receipt(outcome, pending, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_send_receipt(
        &mut self,
        outcome: Result<Value, threadterm_client::RequestError>,
        mut pending: PendingSend,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = None;
        self.in_flight_message = None;
        match outcome {
            Ok(_) => {
                self.resume = false;
                FileContext::complete_send(&self.session_id, &mut self.file_contexts, &pending.context_ids); // parity-p3
                self.save_draft(cx);
            }
            Err(error) => {
                use crate::new_session::{SendRetryOperation, send_retry_operation};
                if !pending.uncertain
                    && send_retry_operation(error.code.as_deref(), &error.message)
                        == SendRetryOperation::Replace
                {
                    // The runtime rejected this attempt before it could send. Its operation
                    // binding still contains the old lease, even when that lease has ended.
                    pending.operation_id = operation_id();
                } else {
                    pending.uncertain = true;
                }
                pending.error = error.to_string();
                self.failed_send = Some(pending);
            }
        }
        cx.notify();
    }

    fn restore_failed_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.failed_send.take() else { return };
        let text = pending.display;
        let mut images = pending.images;
        let newer = std::mem::take(&mut self.mention_context);
        for entry in pending.mentions.into_iter().chain(newer) {
            if !self.mention_context.iter().any(|existing| existing.token == entry.token) {
                self.mention_context.push(entry);
            }
        }
        images.append(&mut self.attachments);
        self.attachments = images;
        let current = self.composer.read(cx).value().to_string();
        let joined = attachments::join_drafts(&text, &current);
        self.mark_restored_slash_draft(&joined);
        self.composer
            .update(cx, |editor, cx| editor.set_value(joined, window, cx));
        self.save_draft_soon(cx);
        cx.notify();
    }

    /// Retries the original immutable submission. The composer stays as the
    /// next draft and its later attachments/context remain untouched.
    fn retry_failed_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(mut pending) = self.failed_send.take() else {
            return;
        };
        let Some(epoch) = self.epoch(cx) else {
            self.failed_send = Some(pending);
            return;
        };
        if pending.uncertain && pending.epoch != epoch {
            self.notice = Some(if self.zh { "发送回执未知，控制权已变更。请先核对会话记录或队列。" }
                else { "The send receipt is unknown and the lease changed. Check the transcript or queue first." }.into());
            self.failed_send = Some(pending);
            cx.notify();
            return;
        }
        pending.epoch = epoch;
        self.busy = Some("send".into());
        self.notice = None;
        self.in_flight_message = Some(pending.display.clone());
        let session = self.session_id.clone();
        let store = self.store.clone();
        let method = if pending.queued { "chat.queue.add" } else { "chat.send" };
        let params = retry_params(&session, &pending, epoch);
        cx.spawn_in(window, async move |this, cx| {
            let outcome = async {
                if pending.resume {
                    store.read_with(cx, |store, _| store.request("chat.connect", json!({"sessionId": session.clone(), "leaseEpoch": epoch, "operationId": operation_id(), "resume": true}))).await?;
                }
                store.read_with(cx, |store, _| store.request(method, params)).await
            }.await;
            let _ = this.update_in(cx, |this, window, cx| this.finish_send_receipt(outcome, pending, window, cx));
        }).detach();
        cx.notify();
    }

    fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(turn_id) = self.active_turn(cx).and_then(|turn| turn.turn_id.clone()) else {
            return;
        };
        self.stop_turn(turn_id, None, window, cx);
    }

    fn stop_turn(
        &mut self,
        turn_id: String,
        draft: Option<(u64, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(epoch) = self.epoch(cx) else { return };
        if self
            .active_turn(cx)
            .and_then(|turn| turn.turn_id.as_deref())
            != Some(turn_id.as_str())
        {
            self.notice = Some(
                if self.zh {
                    "原回合已结束，请重新选择 /stop。"
                } else {
                    "The selected turn has ended. Choose /stop again."
                }
                .into(),
            );
            cx.notify();
            return;
        }
        self.busy = Some("cancel".into());
        let request = self.store.read(cx).request(
            "chat.cancel",
            json!({"sessionId": self.session_id, "turnId": turn_id, "leaseEpoch": epoch}),
        );
        cx.spawn_in(window, async move |this, cx| {
            let outcome = request.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match outcome {
                    Ok(_) => {
                        if let Some((generation, text)) = draft.as_ref()
                            && this.composer_generation == *generation
                            && this.composer.read(cx).value().as_ref() == text.as_str()
                        {
                            this.composer
                                .update(cx, |composer, cx| composer.set_value("", window, cx));
                        }
                        this.slash.stop_turn = None;
                        this.notice = None;
                        this.status_message = Some(
                            if this.zh {
                                "已停止，队列已暂停。"
                            } else {
                                "Stopped. The queue is paused."
                            }
                            .into(),
                        );
                        this.read_queue(cx);
                    }
                    Err(error) => this.notice = Some(error.message),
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
        let (Some(epoch), Some(turn_id)) = (self.epoch(cx), turn_id) else {
            return;
        };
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

    fn fork(&mut self, item_id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(epoch) = self.epoch(cx) else { return };
        if self.busy.is_some() {
            return;
        }
        if self.active_turn(cx).is_some() {
            self.notice = Some(if self.zh { "运行期间无法分叉" } else { "Can't fork while a turn is running" }.into());
            cx.notify();
            return;
        }
        let slash_generation = item_id.is_none().then_some(self.composer_generation);
        self.busy = Some("fork".into());
        let request = self.store.read(cx).request(
            "chat.fork",
            json!({"sessionId": self.session_id, "itemId": item_id, "leaseEpoch": epoch, "operationId": operation_id()}),
        );
        cx.spawn_in(window, async move |this, cx| {
            let outcome = request.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match outcome {
                    Ok(result) => {
                        if let Some(id) = result.get("session").and_then(|session| session.get("id")).and_then(Value::as_str)
                            && let Some(open) = this.on_open.clone()
                        {
                            if slash_generation == Some(this.composer_generation) {
                                this.composer.update(cx, |editor, cx| editor.set_value("", window, cx));
                                this.save_draft_soon(cx);
                            }
                            open(id.to_owned(), window, cx);
                        }
                    }
                    Err(error) => this.notice = Some(error.message),
                }
                cx.notify();
            });
        })
        .detach();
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

    fn render_step(&self, step: &turns::Step, id: String, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let glyph = match step.kind {
            "thinking" => "brain",
            "commentary" => "message-square",
            "command" => "terminal",
            "read" => "wrench",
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
        let expanded = self.open_folds.contains(&id);
        // Align the icon box with mixed CJK text and Latin paths on this baseline.
        let step_icon = |glyph: &str, size, color| icon(glyph, size, color).relative().top(px(0.5));
        // Protocol identifiers belong in saved data. The transcript shows the
        // resolved action and target.
        let title = if prose {
            step.detail.clone().unwrap_or_else(|| step.title.clone())
        } else if let Some(detail) = step.detail.as_deref().filter(|detail| !detail.is_empty()) {
            format!("{} {detail}", step.title)
        } else {
            step.title.clone()
        };
        let row = div()
            .id(SharedString::from(id.clone()))
            .accessibility_id(id.clone())
            .when(!prose, |row| {
                row.role(Role::Button).aria_label(title.clone())
            })
            .flex()
            .min_w_0()
            .gap(px(9.))
            .min_h(px(26.))
            .py(px(3.))
            .items_center()
            .when(!prose, |this| {
                let toggle = id.clone();
                this.track_focus(&self.control_focus(&id,cx)).rounded(px(5.)).aria_expanded(expanded)
                    .focus_visible(move |s| s.border_2().border_color(p.primary))
                    .active(move |s| s.bg(p.fill_selected))
                    .cursor_pointer().hover(move |s| s.bg(p.fill_hover)).on_click(cx.listener(move |this, _, _, cx| {
                    if !this.open_folds.remove(&toggle) {
                        this.open_folds.insert(toggle.clone());
                    }
                    this.list.remeasure_items(index..index + 1);
                    cx.notify();
                }))
            })
            .child(step_icon(glyph, 15., p.faint))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .text_color(p.text)
                    .child(title),
            )
            .when_some(status_icon, |this, name| {
                this.child(step_icon(name, 14., status_color))
            })
            .when(!prose, |this| {
                this.child(step_icon(
                    if expanded {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    14.,
                    p.faint,
                ))
            });
        if prose || !expanded {
            return row.into_any_element();
        }
        let blocks = step
            .tool_source
            .as_ref()
            .and_then(|(key, index)| {
                self.items
                    .iter()
                    .find(|item| &item.id == key)?
                    .parts
                    .get(*index)
            })
            .map(|part| turns::tool_blocks(part, self.zh))
            .unwrap_or_default();
        let details = div()
            .ml(px(24.))
            .pl(px(8.))
            .border_l_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .gap(px(4.))
            .when(blocks.is_empty(), |s| {
                s.text_size(px(12.)).text_color(p.muted).child(if self.zh {
                    "无参数"
                } else {
                    "No arguments"
                })
            })
            .children(blocks.into_iter().map(|(label, body)| {
                div()
                    .min_w_0()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(p.soft)
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(div().text_size(px(11.)).text_color(p.muted).child(label))
                    .child(
                        div()
                            .font_family(MONO_FONT)
                            .text_size(px(11.5))
                            .text_color(p.text)
                            .child(body),
                    )
            }));
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .child(row)
            .child(details)
            .into_any_element()
    }

    fn question_action(&self, id: String, label: &str, enabled: bool, cx: &App) -> Stateful<Div> {
        let p = self.p;
        div()
            .id(SharedString::from(id.clone()))
            .accessibility_id(id.clone())
            .role(Role::Button)
            .aria_label(label.to_owned())
            .when(enabled, |s| {
                s.track_focus(&self.control_focus(&id, cx))
                    .focus_visible(move |s| {
                        s.bg(p.fill_selected).border_2().border_color(p.primary)
                    })
            })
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
                "dismissed" => {
                    if zh {
                        "已忽略"
                    } else {
                        "Dismissed"
                    }
                }
                "expired" => {
                    if zh {
                        "已失效"
                    } else {
                        "Expired"
                    }
                }
                "failed" => {
                    if zh {
                        "失败"
                    } else {
                        "Failed"
                    }
                }
                "outcomeUnknown" => {
                    if zh {
                        "结果未知"
                    } else {
                        "Outcome unknown"
                    }
                }
                "denied" | "rejected" => {
                    if zh {
                        "已拒绝"
                    } else {
                        "Denied"
                    }
                }
                "approved" | "allowed" => {
                    if zh {
                        "已批准"
                    } else {
                        "Approved"
                    }
                }
                "answered" if asks => {
                    if zh {
                        "已回答"
                    } else {
                        "Answered"
                    }
                }
                _ => {
                    if zh {
                        "已作出决定"
                    } else {
                        "Decided"
                    }
                }
            };
            let result = match request.answer_summary.as_deref() {
                Some(answer) if asks && request.status == "answered" => {
                    format!("{outcome}{}{answer}", if zh { "：" } else { ": " })
                }
                _ => outcome.to_owned(),
            };
            return div()
                .id(SharedString::from(format!("approval-result-{}", request.approval_id)))
                .accessibility_id(format!("approval-result-{}", request.approval_id))
                .role(Role::Group)
                .min_h(px(22.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .text_size(px(12.5))
                .text_color(p.muted)
                .aria_label(format!("{title} · {result}"))
                .child(div().text_color(p.text).child(title))
                .child(result)
                .into_any_element();
        }

        div()
            .id(SharedString::from(format!("request-{}", request.approval_id)))
            .accessibility_id(format!("request-{}", request.approval_id))
            .role(Role::Group)
            .aria_label(title.clone())
            .mt(px(14.))
            .w_full()
            .min_w_0()
            .px(px(14.))
            .py(px(14.))
            .rounded(px(10.))
            .border_1()
            .border_color(p.border)
            .bg(if asks && p.dark { p.control } else { p.bg })
            .flex()
            .flex_col()
            .gap(px(if asks { 0. } else { 8. }))
            .when(asks, |s| {
                s.shadow(vec![
                    BoxShadow { color: p.border, offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(0.5), inset: true },
                    BoxShadow { color: hsla(0., 0., 0., 0.14), offset: point(px(0.), px(6.)), blur_radius: px(18.), spread_radius: px(-6.), inset: false },
                ])
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .child(icon(if asks { "circle-question-mark" } else { "shield-check" }, if asks { 12. } else { 16. }, p.muted))
                    .when(asks, |this| {
                        this.child(
                            div()
                                .px(px(6.))
                                .h(px(22.))
                                .flex()
                                .items_center()
                                .rounded(px(5.))
                                .border_1()
                                .border_color(p.border)
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(11.))
                                .text_color(p.muted)
                                .child(if zh { "问题" } else { "Question" }),
                        )
                    })
                    .when(!asks || request.questions.is_empty() || request.unsupported, |s| {
                        s.child(
                            div()
                                .min_w_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(14.))
                                .line_height(px(22.))
                                .text_color(p.text)
                                .child(SharedString::from(title)),
                        )
                    })
                    .child(div().flex_1()),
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
                    self.question_action(format!("plan-{key}-{}", request.approval_id), label, enabled, cx)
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
                        .child(
                            div()
                                .pt(px(4.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(14.))
                                .line_height(px(22.))
                                .text_color(p.text)
                                .child(if question.question.is_empty() {
                                    question.header.clone()
                                } else {
                                    question.question.clone()
                                }),
                        )
                        .child(div().max_w(px(560.)).mt(px(10.)).flex().flex_col().gap(px(8.)).children(
                            question.options.iter().enumerate().map(|(index, option)| {
                                let selected = chosen.contains(option);
                                let (approval, qid, label, multi) =
                                    (request.approval_id.clone(), question.id.clone(), option.clone(), question.multi);
                                let id = format!("pick-{approval}-{qid}-{option}");
                                let choices = question.options.clone();
                                let arrow_approval = approval.clone();
                                let arrow_qid = qid.clone();
                                div()
                                    .id(SharedString::from(id.clone()))
                                    .accessibility_id(id.clone())
                                    .w_full()
                                    .min_h(px(45.2))
                                    .role(if multi { Role::CheckBox } else { Role::RadioButton })
                                    .aria_toggled(if selected { Toggled::True } else { Toggled::False })
                                    .aria_label(option.clone())
                                    .px(px(12.))
                                    .rounded(px(6.))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .text_size(px(12.5))
                                    .border_1()
                                    .when(selected, |this| {
                                        this.border_color(p.primary).bg(p.primary.opacity(0.12)).text_color(p.primary)
                                    })
                                    .when(!selected, |this| this.border_color(p.border).bg(p.raised).text_color(p.text))
                                    .when(enabled, |this| {
                                        this.track_focus(&self.control_focus(&id, cx))
                                            .focus_visible(move |s| s.border_2().border_color(p.primary))
                                            .when(!multi, |s| s.on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                                                let n = choices.len();
                                                let next = match event.keystroke.key.as_str() {
                                                    "up" | "left" => (index + n - 1) % n,
                                                    "down" | "right" => (index + 1) % n,
                                                    _ => return,
                                                };
                                                let choice = &choices[next];
                                                this.picks.entry(arrow_approval.clone()).or_default()
                                                    .insert(arrow_qid.clone(), vec![choice.clone()]);
                                                this.control_focus(&format!("pick-{arrow_approval}-{arrow_qid}-{choice}"), cx)
                                                    .focus(window, cx);
                                                window.prevent_default();
                                                cx.stop_propagation();
                                                cx.notify();
                                            })))
                                            .cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                            let slot =
                                                this.picks.entry(approval.clone()).or_default().entry(qid.clone()).or_default();
                                            if multi && slot.contains(&label) {
                                                slot.retain(|l| *l != label);
                                            } else if multi {
                                                slot.push(label.clone());
                                            } else {
                                                *slot = vec![label.clone()];
                                            }
                                            cx.notify();
                                        }))
                                    })
                                    .child(if multi {
                                        icon(
                                            if selected { "square-check" } else { "square" },
                                            14.,
                                            if selected { p.primary } else { p.muted },
                                        )
                                    } else {
                                        icon(
                                            if selected { "circle-dot" } else { "circle" },
                                            14.,
                                            if selected { p.primary } else { p.muted },
                                        )
                                    })
                                    .child(div().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(option.clone())))
                            }),
                        ))
                }))
                .child(
                    div()
                        .mt(px(18.))
                        .pt(px(12.))
                        .border_t_1()
                        .border_color(p.border)
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            self.question_action(format!("submit-{}", request.approval_id),
                                if zh { "提交" } else { "Submit" }, enabled && complete, cx)
                                .h(px(22.))
                                .px(px(8.))
                                .rounded(px(6.))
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
                            self.question_action(format!("dismiss-{}", request.approval_id),
                                if zh { "忽略" } else { "Dismiss" }, enabled, cx)
                                .h(px(22.))
                                .px(px(8.))
                                .rounded(px(6.))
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
                    self.question_action(format!("choice-{}-{}", request.approval_id, choice.id), &choice.label, enabled, cx)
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

    fn render_turn(&mut self, index: usize, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let Some(turn) = self.turns.get(index).cloned() else {
            return div().into_any_element();
        };
        // A record with nothing to show (a usage-only or empty completion record of its own turn) takes no space.
        if turn.user.is_none()
            && turn.fold.is_none()
            && turn.answer.is_empty()
            && turn.status_card.is_none()
            && turn.errors.is_empty()
            && turn.approvals.is_empty()
            && turn.review.as_ref().is_none_or(|review| review.file_count == 0)
        {
            return div().into_any_element();
        }
        let answer = (!turn.answer.is_empty()).then(|| self.answer_state(index, cx));
        let user = self.user_state(index, cx).filter(|_| turn.user.as_ref().is_some_and(|text| !text.trim().is_empty()));
        let user_images: Vec<Option<Arc<Image>>> = turn.user_images.clone().iter().map(|image| self.image(index, image, cx)).collect();
        let style = self.text_style();
        let open = self.open_folds.contains(&turn.key);
        let steps = turn
            .fold
            .as_ref()
            .map(|fold| fold.steps.clone())
            .unwrap_or_default();
        let has_resolved = turn
            .approvals
            .iter()
            .any(|request| request.status != "pending");
        let pending_question = turn
            .approvals
            .iter()
            .any(|request| request.status == "pending" && request.interaction == "question");
        let fold_label = (!pending_question && (turn.fold.is_some() || has_resolved)).then(|| {
            let tool_count = steps
                .iter()
                .filter(|step| !matches!(step.kind, "thinking" | "commentary"))
                .count();
            let live = turn.live() && (!steps.is_empty() || !has_resolved);
            let counts = if !live && tool_count > 0 {
                if zh {
                    format!("使用 {tool_count} 项工具")
                } else if tool_count == 1 {
                    "Used 1 tool".into()
                } else {
                    format!("Used {tool_count} tools")
                }
            } else if steps.is_empty() && has_resolved {
                let decided: Vec<_> = turn
                    .approvals
                    .iter()
                    .filter(|a| a.status != "pending")
                    .collect();
                let n = decided.len();
                if decided.iter().all(|a| {
                    a.status == "answered"
                        && matches!(
                            a.interaction.as_str(),
                            "question" | "userInput" | "elicitation"
                        )
                }) {
                    if zh {
                        format!("已回答 {n} 个问题")
                    } else {
                        format!("Questions answered: {n}")
                    }
                } else {
                    if zh {
                        format!("已处理 {n} 项请求")
                    } else {
                        format!("Resolved requests: {n}")
                    }
                }
            } else {
                turn.fold
                    .as_ref()
                    .map(|fold| fold.label(zh))
                    .unwrap_or_default()
            };
            // The footer already owns completed-turn duration. The collapsed
            // activity summary keeps its useful count without repeating it.
            let lead = live.then(|| {
                if zh {
                    "正在处理".to_owned()
                } else {
                    "Working".to_owned()
                }
            });
            (lead, counts)
        });
        let footer = self.turn_footer(&turn, index, cx);
        let turn_changes_card = self.turn_changes_card(&turn, index, cx);
        let key = turn.key.clone();
        let group_delivery = turn.user.as_deref().and_then(group_delivery_parts).map(|(details, _)| details.to_owned());
        let pending_approvals: Vec<AnyElement> = turn
            .approvals
            .iter()
            .filter(|request| request.status == "pending")
            .map(|request| self.render_approval(request, cx))
            .collect();
        let resolved_approvals: Vec<AnyElement> = turn
            .approvals
            .iter()
            .filter(|request| request.status != "pending")
            .map(|request| self.render_approval(request, cx))
            .collect();
        div()
            .w_full()
            .px(px(CHAT_GUTTER))
            .flex()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(CHAT_COLUMN))
                    .group("chat-transcript-turn")
                    .min_w_0()
                    .pt(px(if index == 0 { 26. } else { 0. }))
                    .pb(px(28.))
                    .flex()
                    .flex_col()
                    .when_some(group_delivery, |this, details| {
                        let disclosure_key = format!("group-delivery-{key}");
                        let expanded = self.open_folds.contains(&disclosure_key);
                        let toggle_key = disclosure_key.clone();
                        this.child(
                            div()
                                .mb(px(8.))
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(7.))
                                .bg(p.soft)
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .id(SharedString::from(disclosure_key.clone()))
                                .accessibility_id(disclosure_key.clone()).role(Role::Button).aria_expanded(expanded)
                                .track_focus(&self.control_focus(&disclosure_key,cx))
                                .hover(move |s| s.bg(p.fill_hover)).active(move |s| s.bg(p.fill_selected))
                                .focus_visible(move |s| s.border_2().border_color(p.primary))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.open_folds.remove(&toggle_key) {
                                        this.open_folds.insert(toggle_key.clone());
                                    }
                                    this.list.remeasure_items(index..index + 1);
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(icon(if expanded { "chevron-down" } else { "chevron-right" }, 12., p.faint))
                                        .child(if zh { "投递详情" } else { "Delivery details" }),
                                )
                                .when(expanded, |this| {
                                    this.child(
                                        div()
                                            .mt(px(6.))
                                            .text_size(px(11.5))
                                            .line_height(px(17.))
                                            .text_color(p.muted)
                                            .child(SharedString::from(details)),
                                    )
                                }),
                        )
                    })
                    .when_some(user, |this, user| {
                        this.child(
                            div().flex().justify_end().child(
                                div()
                                    .id(SharedString::from(format!("user-bubble-{key}")))
                                    .accessibility_id(format!("user-bubble-{key}"))
                                    .role(Role::Group)
                                    .aria_label(if zh { "用户消息" } else { "User message" })
                                    .min_w_0()
                                    .max_w(px(560.))
                                    .px(px(14.))
                                    .py(px(8.))
                                    .rounded(px(18.))
                                    .border_1()
                                    .border_color(p.muted.opacity(if p.dark { 0.35 } else { 0.42 }))
                                    .bg(p.bubble)
                                    .text_color(p.text)
                                    .text_size(px(13.5))
                                    .line_height(px(21.6))
                                    .child(TextView::new(&user).selectable(true)),
                            ),
                        )
                    })
                    .when(!user_images.is_empty(), |this| {
                        this.child(div().mt(px(8.)).flex().flex_wrap().justify_end().gap(px(8.)).children(user_images.into_iter().map(|image| match image {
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
                    .when_some(fold_label, |this, (lead, counts)| {
                        let has_lead = lead.is_some();
                        let label = [
                            lead.as_deref(),
                            (!counts.is_empty()).then_some(counts.as_str()),
                        ]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" · ");
                        let live = has_lead;
                        let fold_key = key.clone();
                        this.child(
                            div()
                                .id(SharedString::from(format!("fold-{fold_key}")))
                                .accessibility_id(format!("fold-{fold_key}"))
                                .track_focus(&self.control_focus(&format!("fold-{fold_key}"),cx))
                                .focus_visible(move |s| s.border_2().border_color(p.primary))
                                .active(move |s| s.bg(p.fill_selected))
                                .role(Role::Button)
                                .aria_label(label.clone())
                                .aria_expanded(open)
                                .mt(px(18.))
                                .h(px(32.))
                                .pr(px(8.))
                                .rounded(px(8.))
                                .when(open, |s| s.bg(p.soft))
                                .flex()
                                .items_center()
                                .gap(px(9.))
                                .text_size(px(12.5))
                                .text_color(p.muted)
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.fill_hover))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.open_folds.remove(&fold_key) {
                                        this.open_folds.insert(fold_key.clone());
                                    }
                                    this.list.remeasure_items(index..index + 1);
                                    cx.notify();
                                }))
                                .child(icon(
                                    if live { "loader" } else { "check" },
                                    14.,
                                    if live { p.primary } else { p.muted },
                                ))
                                .when_some(lead, |s, lead| {
                                    s.child(
                                        div().min_w_0().truncate().child(SharedString::from(lead)),
                                    )
                                })
                                .when(!counts.is_empty(), |s| {
                                    s.child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(if has_lead { p.faint } else { p.muted })
                                            .child(SharedString::from(if has_lead {
                                                format!("· {counts}")
                                            } else {
                                                counts
                                            })),
                                    )
                                })
                                .when(open, |this| {
                                    this.child(div().flex_none().text_size(px(12.)).child(if zh {
                                        "收起"
                                    } else {
                                        "Collapse"
                                    }))
                                })
                                .child(div().flex_1())
                                .child(icon(if open { "chevron-down" } else { "chevron-right" }, 13., p.faint)),
                        )
                    })
                    .when(open && (!steps.is_empty() || has_resolved), |this| {
                        this.child(
                            div()
                                .relative()
                                .mt(px(4.))
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(-6.))
                                        .top_0()
                                        .bottom_0()
                                        .w(px(1.))
                                        .bg(p.border),
                                )
                                .children(steps.iter().enumerate().map(|(step_index, step)| {
                                    self.render_step(
                                        step,
                                        format!("step-{key}-{step_index}"),
                                        index,
                                        cx,
                                    )
                                }))
                                .children(resolved_approvals),
                        )
                    })
                    .when(open && (!steps.is_empty() || has_resolved), |this| {
                        let key = key.clone();
                        this.child(
                            div()
                                .id(SharedString::from(format!("collapse-tools-{key}")))
                                .accessibility_id(format!("collapse-tools-{key}"))
                                .aria_label(if zh {
                                    "收起工具详情"
                                } else {
                                    "Collapse tool details"
                                })
                                .track_focus(
                                    &self.control_focus(&format!("collapse-tools-{key}"), cx),
                                )
                                .focus_visible(move |s| {
                                    s.border_color(p.primary).bg(p.fill_selected)
                                })
                                .min_w(px(110.))
                                .role(Role::Button)
                                .items_center()
                                .justify_center()
                                .self_start()
                                .gap(px(6.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(p.border)
                                .bg(p.control)
                                .mt(px(6.))
                                .h(px(22.))
                                .flex()
                                .items_center()
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.fill_hover))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_folds.remove(&key);
                                    this.control_focus(&format!("fold-{key}"), cx)
                                        .focus(window, cx);
                                    this.list.remeasure_items(index..index + 1);
                                    cx.notify();
                                }))
                                .child(icon("chevron-up", 14., p.muted))
                                .child(if zh {
                                    "收起工具详情"
                                } else {
                                    "Collapse tool details"
                                }),
                        )
                    })
                    .children(pending_approvals)
                    .when_some(turn.status_card.as_ref(), |this, status| this.child(self.render_status_card(status)))
                    .when_some(answer, |this, state| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("reply-{key}")))
                                .accessibility_id(format!("reply-{key}"))
                                .role(Role::Group)
                                .aria_label(if zh { "回复" } else { "Reply" })
                                .min_w_0()
                                .max_w_full()
                                .overflow_x_hidden()
                                .mt(px(20.))
                                .text_size(px(13.5))
                                .line_height(px(22.3))
                                .text_color(p.text)
                                .child(
                                    TextView::new(&state)
                                        .selectable(true)
                                        .style(style)
                                        .code_block_actions(|_, _, _| div())
                                        .on_link_click({
                                            let chat = cx.entity().downgrade();
                                            move |href, event, window, cx| {
                                                // As TextView does without a handler: left or middle click, keyboard, tap.
                                                let open = match event {
                                                    ClickEvent::Mouse(click) => {
                                                        matches!(click.up.button, MouseButton::Left | MouseButton::Middle)
                                                    }
                                                    ClickEvent::Keyboard(_) => true,
                                                    ClickEvent::Touch(click) => !click.long_press,
                                                };
                                                if !open {
                                                    return;
                                                }
                                                match chat
                                                    .upgrade()
                                                    .and_then(|chat| chat.read(cx).on_link.clone())
                                                {
                                                    Some(open) => open(href.to_string(), window, cx),
                                                    None => {}
                                                }
                                            }
                                        }),
                                ),
                        )
                    })
                    .when_some(turn_changes_card, |this, card| this.child(card))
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
                    .when_some(footer, |row, footer| row.child(footer)),
            )
            .into_any_element()
    }

    fn render_composer(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let writable = self.writable(cx);
        let running = self.active_turn(cx).is_some();
        let can_send = writable && self.draft_loaded && self.busy.is_none() && self.failed_send.is_none();
        let hint = self.control_hint(cx);
        let option_reason = if !writable {
            hint.clone()
        } else if self.connection != "ready" {
            if zh {
                "连接智能体后可以调整选项"
            } else {
                "Connect the agent to change options"
            }
            .into()
        } else {
            String::new()
        };
        let options_enabled = self.busy.is_none()
            && (option_reason.is_empty()
                || (writable
                    && self.repair_permissions()
                    && self.ui.options.iter().any(options::is_permission)));
        let busy_lease = matches!(self.lease(cx), Some(LeaseState::Busy | LeaseState::Lost(_)));
        let empty = self.composer.read(cx).value().trim().is_empty()
            && self.attachments.is_empty()
            && !mention_context::copied(&self.mention_context)
            && self.file_contexts.is_empty();
        let submit_intent = self.submit_intent(cx);
        let (submit_label, submit_icon) = match (submit_intent, zh) {
            (mentions::SubmitIntent::Stop, true) => ("停止此轮并暂停队列", "square"),
            (mentions::SubmitIntent::Stop, false) => ("Stop this turn and pause the queue", "square"),
            (mentions::SubmitIntent::Fork, true) => ("分叉会话", "git-branch"),
            (mentions::SubmitIntent::Fork, false) => ("Fork session", "git-branch"),
            (mentions::SubmitIntent::ForkUnavailable, true) => ("当前回合结束后才能分叉", "git-branch"),
            (mentions::SubmitIntent::ForkUnavailable, false) => ("Fork is available after the current turn ends", "git-branch"),
            (mentions::SubmitIntent::ConfigureReview, true) => ("配置代码审查", "clipboard-check"),
            (mentions::SubmitIntent::ConfigureReview, false) => ("Configure code review", "clipboard-check"),
            (mentions::SubmitIntent::Queue, true) => ("加入队列", "clock"),
            (mentions::SubmitIntent::Queue, false) => ("Add to queue", "clock"),
            (mentions::SubmitIntent::Send, true) => ("发送", "arrow-up"),
            (mentions::SubmitIntent::Send, false) => ("Send", "arrow-up"),
        };
        let groups = options::partition(&self.ui.options);
        let model_chip = groups
            .model
            .map(|at| options::chip_text(&self.ui.options[at], zh));
        let thinking = groups
            .thinking
            .map(|at| options::thinking_text(&self.ui.options[at], zh));
        let provider = self
            .store
            .read(cx)
            .session(&self.session_id)
            .map(|session| session.provider.clone())
            .unwrap_or_default();
        let focused = self.composer.read(cx).focus_handle(cx).is_focused(window);
        let chooser_keys = if writable && self.choosing.is_none() && focused
            && !self.composer_is_composing(window, cx)
        {
            let current = self.composer.read(cx).value();
            if self.menu_dismissed.as_deref() == Some(current.as_ref()) {
                current.trim_start().starts_with('/').then_some("ChatCompleted")
            } else if self.slash_query(cx).is_some() || !self.mention_matches_cached.is_empty() {
                Some(if self.slash.selected_id.is_some() || !self.mention_matches_cached.is_empty() {
                    "ChatSuggestions ChatCompletion"
                } else { "ChatSuggestions" })
            } else { None }
        } else { None };
        let mut shadows = vec![BoxShadow {
            color: hsla(0., 0., 0., 0.08),
            offset: point(px(0.), px(2.)),
            blur_radius: px(12.),
            spread_radius: px(-2.),
            inset: false,
        }];
        if focused {
            shadows.push(BoxShadow {
                color: p.primary.opacity(0.45),
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(2.),
                inset: false,
            });
        }
        div()
            .id("chat-composer")
            .accessibility_id("chat-composer")
            .role(Role::Group)
            .aria_label(if zh {
                "消息输入框"
            } else {
                "Message composer"
            })
            .relative()
            .flex_none()
            .w_full()
            .max_w(px(CHAT_COLUMN))
            .min_w_0()
            .mt(px(8.))
            .mb(px(16.))
            .rounded(px(14.))
            .border_1()
            .border_color(p.border)
            .bg(p.composer)
            .shadow(shadows)
            .px(px(7.))
            .pb(px(7.))
            .flex()
            .flex_col()
            .when(self.recovered_draft.is_some(), |root| {
                root.child(
                    div()
                        .id("recover-old-draft")
                        .role(Role::Button)
                        .px(px(12.))
                        .py(px(4.))
                        .cursor_pointer()
                        .text_color(p.primary)
                        .on_click(cx.listener(|s, _, w, cx| {
                            if let Some((old, mentions)) = s.recovered_draft.take() {
                                for entry in mentions {
                                    if !s.mention_context.iter().any(|e| e.token == entry.token) {
                                        s.mention_context.push(entry);
                                    }
                                }
                                let text = attachments::join_drafts(&old, &s.composer.read(cx).value().to_string());
                                s.composer.update(cx, |e, cx| e.set_value(text, w, cx));
                                s.save_draft_soon(cx);
                                cx.notify();
                            }
                        }))
                        .child(if zh { "发现旧草稿 · 恢复" } else { "Previous draft found · Restore" }),
                )
            })
            .when(!hint.is_empty() && !self.stopped(cx), |this| {
                this.child(
                    div()
                        .px(px(8.))
                        .pt(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(SharedString::from(hint.clone()))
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
                        }),
                )
            })
            .when(mention_context::copied(&self.mention_context), |card| {
                card.child(
                    div()
                        .id("copied-conversation")
                        .py(px(4.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon("messages-square", 14., p.muted))
                        .child(if zh { "复制的对话" } else { "Copied conversation" })
                        .child(
                            div()
                                .id("remove-copied-conversation")
                                .role(Role::Button)
                                .aria_label(if zh { "移除对话上下文" } else { "Remove conversation context" })
                                .cursor_pointer()
                                .child(icon("x", 12., p.muted))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.mention_context.retain(|e| e.item["kind"] != "conversation");
                                    s.save_draft(cx);
                                    cx.notify();
                                })),
                        ),
                )
            })
            .when(!self.attachments.is_empty(), |this| {
                this.child(div().px(px(8.)).pt(px(10.)).flex().gap(px(8.)).children(self.attachments.iter().enumerate().map(
                    |(at, (_, image))| {
                        div()
                            .relative()
                            .child(img(image.clone()).size(px(56.)).rounded(px(8.)).object_fit(ObjectFit::Cover))
                            .child(
                                div()
                                    .id(SharedString::from(format!("remove-attachment-{at}")))
                                    .accessibility_id(format!("remove-attachment-{at}"))
                                    .role(Role::Button)
                                    .aria_label(if zh { "移除图片" } else { "Remove image" })
                                    .focusable()
                                    .tab_stop(true)
                                    .focus_visible(move |s| s.border_2().border_color(p.primary))
                                    .absolute()
                                    .top(px(-6.))
                                    .right(px(-6.))
                                    .size(px(18.))
                                    .rounded_full()
                                    .bg(p.text)
                                    .hover(move |s| s.bg(p.muted))
                                    .active(move |s| s.bg(p.faint))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if at < this.attachments.len() {
                                            this.attachments.remove(at);
                                            this.take_page_comments(window, cx);
                                        }
                                        cx.notify();
                                    }))
                                    .child(icon("x", 10., p.bg)),
                            )
                    },
                )))
            })
            .children(FileContext::tray(&self.file_contexts, zh, p.soft, p.muted, |chat: &mut ChatView| (&chat.session_id, &mut chat.file_contexts), cx)) // parity-p3
            .child(
                div()
                    .min_h(px(54.))
                    .when_some(chooser_keys, |el, keys| el.key_context(keys))
                    .text_size(px(13.5))
                    .line_height(px(20.25))
                    .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if this.model_menu_key(event, window, cx)
                            || (this.composer.read(cx).focus_handle(cx).is_focused(window) && this.menu_key(event, window, cx))
                        {
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_down(MouseButton::Right,cx.listener(|s,_,_,cx|{
                        if s.writable(cx) && !crate::settings::quick::messages(s.store.read(cx).settings.extra.get("quickMessages")).is_empty(){s.choosing=Some("quick-messages".into());cx.notify()}
                    }))
                    .child(
                        Textarea::new(&self.composer)
                            .appearance(false)
                            .bordered(false)
                            .px(px(4.))
                            .pt(px(4.))
                            .pb(px(2.))
                            .line_height(px(20.25))
                            .text_size(px(13.5)),
                    ),
            )
            .child(
                div()
                    .h(px(32.))
                    .pt(px(4.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(1.))
                    .child(
                        div()
                            .id("attach")
                            .accessibility_id("composer-add")
                            .role(Role::Button)
                            .aria_label(if zh { "添加" } else { "Add" })
                            .size(px(26.))
                            .rounded_full()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(writable, |s| {
                                s.cursor_pointer().hover(move |s| s.bg(p.fill_hover)).on_click(cx.listener(|s, _, window, cx| {
                                    s.composer.update(cx, |input, cx| input.focus(window, cx));
                                    s.choosing = if s.choosing.as_deref() == Some(menus::ADD_MENU) {
                                        None
                                    } else {
                                        Some(menus::ADD_MENU.into())
                                    };
                                    cx.notify();
                                }))
                            })
                            .child(icon("plus", 15., p.muted)),
                    )
                    .child(div().flex_1())
                    .child({
                        let open = self.choosing.as_deref() == Some(MODEL_MENU);
                        let available = !self.ui.options.is_empty();
                        let label = match (&model_chip, &thinking) {
                            (Some(model), Some(effort)) => format!("{model} · {effort}"),
                            (Some(model), None) => model.clone(),
                            (None, Some(effort)) => {
                                format!(
                                    "{} · {effort}",
                                    if zh {
                                        "会话选项"
                                    } else {
                                        "Session options"
                                    }
                                )
                            }
                            (None, None) => {
                                if zh {
                                    "会话选项".into()
                                } else {
                                    "Session options".into()
                                }
                            }
                        };
                        let icon_offset = model_icon_offset(&label);
                        let unavailable = if !available {
                            if zh { "此智能体当前没有提供模型或强度选项。" } else { "This agent does not expose model or effort options now." }.to_owned()
                        } else {
                            option_reason.clone()
                        };
                        let permission_repair = self.connection != "ready" && self.repair_permissions();
                        let tooltip_label = if permission_repair {
                            if zh { "修复权限" } else { "Repair permissions" }.to_owned()
                        } else { label.clone() };
                        div()
                            .id("option-model")
                            .when(open, |el| el.key_context("ChatModelKeys"))
                            .track_focus(&self.model_chip_focus)
                            .capture_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| {
                                if s.model_menu_key(event, w, cx) {
                                    w.prevent_default();
                                    cx.stop_propagation();
                                }
                            }))
                            .focus_visible(move |s| s.border_2().border_color(p.primary))
                            .accessibility_id("option-model")
                            .role(Role::Button)
                            .aria_label(format!(
                                "{} · {label}",
                                if permission_repair {
                                    if zh { "修复权限" } else { "Repair permissions" }
                                } else if zh {
                                    "会话选项"
                                } else {
                                    "Session options"
                                }
                            ))
                            .aria_expanded(open)
                            .h(px(28.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .min_w_0()
                            .max_w(px(260.))
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .when(open, |this| this.bg(p.fill_selected))
                            .when(!options_enabled || !available, |this| this.opacity(0.55))
                            .when(!open, |chip| chip.tooltip(move |window, cx| {
                                crate::tooltip(
                                    SharedString::from(if unavailable.is_empty() {
                                        tooltip_label.clone()
                                    } else {
                                        unavailable.clone()
                                    }),
                                    window,
                                    cx,
                                )
                            }))
                            .when(options_enabled && available, |this| {
                                this.cursor_pointer()
                                    .hover(move |s| s.bg(p.fill_hover))
                                    .active(move |s| s.bg(p.fill_selected))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_model_menu(window, cx)
                                    }))
                            })
                            .when(!provider.is_empty() && (self.overview.width.get() == 0. || self.overview.width.get() >= 540.), |this| {
                                // ux2-icons: provider tile is the model entry's visual anchor.
                                this.child(div().size(px(14.)).relative().top(icon_offset).child(crate::tile(&provider, 14., &p)))
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text)
                                    .child(label),
                            )
                            .child(icon("chevron-down", 10., p.faint).relative().top(icon_offset))
                    })
                    .child(self.connection_chip(cx))
                    .when(running, |this| {
                        this.child(
                            div()
                                .id("stop")
                                .accessibility_id("stop-turn")
                                .role(Role::Button)
                                .aria_label(if zh {
                                    "停止此轮并暂停队列"
                                } else {
                                    "Stop this turn and pause the queue"
                                })
                                .focusable()
                                .tab_stop(true)
                                .size(px(28.))
                                .rounded_full()
                                .bg(p.text)
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(writable, |this| {
                                    this.cursor_pointer()
                                        .on_click(cx.listener(|this, _, window, cx| this.stop(window, cx)))
                                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                                            if !event.is_held
                                                && matches!(event.keystroke.key.as_str(), "enter" | "space")
                                            {
                                                this.stop(window, cx);
                                                cx.stop_propagation();
                                            }
                                        }))
                                })
                                .child(icon("square", 11., p.bg)),
                        )
                    })
                    .map(|this| {
                        this.child(
                            div()
                                .id("send")
                                .accessibility_id("composer-send")
                                .role(Role::Button)
                                .aria_label(submit_label)
                                .tooltip(move |window, cx| {
                                    crate::tooltip(SharedString::from(submit_label), window, cx)
                                })
                                .size(px(28.))
                                .rounded_full()
                                .bg(p.primary)
                                .when(!can_send || empty, |this| this.opacity(0.5))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(can_send && !empty, |this| {
                                    this.cursor_pointer().on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
                                })
                                .child(icon(
                                    if self.busy.as_deref() == Some("send") {
                                        "loader"
                                    } else {
                                        submit_icon
                                    },
                                    15.,
                                    hsla(0., 0., 1., 1.),
                                )),
                        )
                    }),
            )
            .when_some(self.render_composer_menu(window, cx), |s, menu| {
                let anchor = match self.choosing.as_deref() {
                    Some(MODEL_MENU) => div().absolute().right(px(63.)).bottom(px(40.)),
                    Some(_) => div().absolute().left(px(7.)).bottom(px(40.)),
                    None => div().absolute().left(px(12.)).right(px(12.)).bottom_full().mb(px(-9.)),
                };
                s.child(deferred(anchor.child(menu)))
            })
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

/// The runtime prefixes the first message delivered to a Group member with
/// routing information. It belongs in a disclosure, while the member's chat
/// should read as the message the user sent.
fn group_delivery_parts(text: &str) -> Option<(&str, &str)> {
    let (details, body) = text.split_once("\n\n")?;
    (details.starts_with("[Group chat]\nYou are @") && details.contains("Shared folder:")).then_some((details, body))
}

#[derive(Debug, PartialEq, Eq)]
enum DraftRestoreAction {
    None,
    Set,
    Offer,
}

/// A reply to the initial draft request must never overwrite typing that began
/// after the view opened, including a user deliberately clearing the editor.
fn draft_restore_action(edited: bool, current: &str, saved: &str) -> DraftRestoreAction {
    if saved.is_empty() || current == saved {
        DraftRestoreAction::None
    } else if edited {
        DraftRestoreAction::Offer
    } else {
        DraftRestoreAction::Set
    }
}

/// Retain page order while ignoring overlap with the displayed page. The caller
/// then rebuilds turns and restores the previous turn key as its scroll anchor.
fn unseen_older_items(existing: &[ChatItem], page: Vec<ChatItem>) -> Vec<ChatItem> {
    let known: HashSet<&str> = existing.iter().map(|item| item.id.as_str()).collect();
    page.into_iter().filter(|item| !known.contains(item.id.as_str())).collect()
}

#[derive(Clone)]
struct TranscriptJump {
    item_id: String,
    query: String,
}

/// Estimate the matching sentence's position inside a rendered turn. The
/// actual pixel offset is applied only after the virtual item has been measured.
/// Folded commentary/tool prose returns `None` and falls back to the turn start.
fn transcript_reveal_fraction(
    items: &[ChatItem],
    item_id: &str,
    query: &str,
    zh: bool,
) -> Option<f32> {
    let target = items.iter().find(|item| item.id == item_id)?;
    let turn = turns::build_turn(items, zh);
    let user = turn.user.as_deref().unwrap_or_default();
    let answer = turn.answer.as_str();
    let total = user.chars().count() + answer.chars().count();
    if total == 0 {
        return Some(0.);
    }
    let query = query.trim().to_lowercase();
    let within = |text: &str| {
        if query.is_empty() {
            return 0.;
        }
        let lower = text.to_lowercase();
        lower
            .find(&query)
            .map(|at| at as f32 / lower.len().max(1) as f32)
            .unwrap_or(0.)
    };
    if items
        .first()
        .is_some_and(|item| item.id == item_id && item.role == "user")
    {
        let position = within(user) * user.chars().count() as f32;
        return Some((position / total as f32).clamp(0., 0.98));
    }
    for text in target
        .parts
        .iter()
        .filter(|part| part.kind == "text")
        .filter_map(|part| part.text.as_deref())
        .filter(|text| !text.trim().is_empty())
    {
        let Some(answer_at) = answer.find(text) else {
            continue;
        };
        let before = answer[..answer_at].chars().count() as f32;
        let position = user.chars().count() as f32
            + before
            + within(text) * text.chars().count() as f32;
        return Some((position / total as f32).clamp(0., 0.98));
    }
    None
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
        self.finish_activation(window, cx);
        self.sync_model_search(window, cx);
        let p = self.p;
        if let Some((turn, fraction)) = self.jump_reveal.take() {
            cx.on_next_frame(window, move |this, _, cx| {
                if let Some(bounds) = this.list.bounds_for_item(turn) {
                    let offset =
                        px((f32::from(bounds.size.height) * fraction - 48.).max(0.));
                    this.list.scroll_to(ListOffset {
                        item_ix: turn,
                        offset_in_item: offset,
                    });
                } else {
                    this.jump_reveal = Some((turn, fraction));
                }
                cx.notify();
            });
        }
        if let Some((target, previous_height)) = self.split_anchor.take() {
            cx.on_next_frame(window, move |this, _, cx| {
                let current = this.list.logical_scroll_top();
                if current.item_ix == target.item_ix
                    && current.offset_in_item == target.offset_in_item
                    && let Some(bounds) = this.list.bounds_for_item(target.item_ix)
                {
                    this.list.scroll_to(ListOffset {
                        offset_in_item: (target.offset_in_item + bounds.size.height - previous_height).max(px(0.)),
                        ..target
                    });
                    cx.notify();
                }
            });
        }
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
            Phase::Failed(_) => div()
                .size_full()
                .pt(px(120.))
                .flex()
                .justify_center()
                .text_color(p.muted)
                .child(if self.zh { "会话未能载入" } else { "The session could not load" })
                .into_any_element(),
            Phase::Ready => list(
                self.list.clone(),
                cx.processor(|this, index: usize, window, cx| {
                    let turn = this.render_turn(index, window, cx);
                    if index != 0 || !this.live {
                        return turn;
                    }
                    let label = match (this.loading_earlier, this.earlier_failed, this.has_earlier, this.zh) {
                        (true, _, _, true) => "正在加载…",
                        (true, _, _, false) => "Loading…",
                        (_, true, _, true) => "加载失败 · 重试",
                        (_, true, _, false) => "Load failed · Retry",
                        (_, _, false, true) => "已到会话开头",
                        (_, _, false, false) => "Beginning of conversation",
                        _ => return turn,
                    };
                    let header = div()
                        .id("earlier-page-status")
                        .h(px(24.))
                        .flex()
                        .justify_center()
                        .items_center()
                        .text_size(px(11.))
                        .text_color(this.p.muted)
                        .when(this.earlier_failed, |s| {
                            s.cursor_pointer().role(Role::Button).on_click(cx.listener(|s, _, _, cx| {
                                s.earlier_failed = false;
                                s.load_earlier(cx)
                            }))
                        })
                        .child(label);
                    div().child(header).child(turn).into_any_element()
                }),
            )
            .size_full()
            .into_any_element(),
        };
        let width = self.overview.width.clone();
        let entity = cx.entity().downgrade();
        let overview = self.render_overview(cx);
        let origin = self.render_origin(cx);
        div()
            .id("chat-session")
            .track_focus(&self.navigation.root)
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
            .when_some(self.notice.as_ref().or(self.status_message.as_ref()).cloned(), |this, notice| {
                this.child(
                    div().flex().justify_center().px(px(CHAT_GUTTER)).child(
                        div()
                            .id("chat-notice")
                            .accessibility_id("chat-notice")
                            .role(if self.notice.is_some() { Role::Alert } else { Role::Status })
                            .aria_label(notice.clone())
                            .w_full()
                            .max_w(px(CHAT_COLUMN))
                            .px(px(12.))
                            .py(px(4.))
                            .text_size(px(12.))
                            .text_color(if self.notice.is_some() { p.danger } else { p.muted })
                            .child(SharedString::from(notice)),
                    ),
                )
            })
            .when_some(self.render_queue(cx), |this, above| {
                this.child(
                    div()
                        .px(px(CHAT_GUTTER))
                        .flex()
                        .justify_center()
                        .child(above),
                )
            })
            .when_some(self.recovery_bar(cx), |this, bar| {
                this.child(div().px(px(CHAT_GUTTER)).flex().justify_center().child(bar))
            })
            .when_some(self.in_flight_message.as_ref(), |this, text| {
                let p = self.p;
                let zh = self.zh;
                let summary = text.lines().next().unwrap_or_default().trim();
                this.child(
                    div().px(px(CHAT_GUTTER)).flex().justify_center().child(
                        div()
                            .w_full()
                            .max_w(px(CHAT_COLUMN))
                            .mb(px(8.))
                            .flex()
                            .justify_end()
                            .child(
                                div()
                                    .id("in-flight-message")
                                    .accessibility_id("in-flight-message")
                                    .max_w_full()
                                    .h(px(22.))
                                    .px(px(8.))
                                    .rounded_full()
                                    .bg(p.primary.opacity(0.10))
                                    .text_size(px(12.))
                                    .text_color(p.primary)
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(icon("loader", 12., p.primary))
                                    .child(div().min_w_0().truncate().child(format!(
                                        "{}{}",
                                        if zh { "发送中：" } else { "Sending: " },
                                        summary
                                    ))),
                            ),
                    ),
                )
            })
            .child(
                div()
                    .px(px(CHAT_GUTTER))
                    .flex()
                    .justify_center()
                    .child(self.render_composer(window, cx)),
            )
            .when_some(overview, |this, overview| this.child(overview))
    }
}
