//! Session-owned right panel tabs. Logical pixel preferences survive viewport changes.
use super::*;
use gpui_kit::base::Button;
use threadterm_mac as mac;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::{cell::{Cell, RefCell}, rc::Rc};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Content {
    Files,
    Search,
    Review,
    File { path: String },
    Diff { path: String, scope: String },
    Browser { service: Option<u16> },
    Terminal { session_id: Option<String> },
    Details,
}

fn staged_tab_name(path: &str, zh: bool) -> String {
    format!("{path} · {}", if zh { "已暂存" } else { "Staged" })
}

#[derive(PartialEq)]
struct TabLayout {
    width: Pixels,
    overflow: bool,
    current: Option<usize>,
    labels: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct SessionContent {
    pub(super) items: Vec<Content>,
    pub(super) current: Option<usize>,
    width: Option<f32>,
    pub(super) open: bool,
    pub(super) maximized: bool,
    pub(super) recent_browser: Option<u16>,
    /// Per-chat terminal drawer presentation, persisted alongside this session's
    /// panel tabs. The live `TerminalView` itself stays in `Shell::terminals`.
    pub(super) drawer_open: bool,
    pub(super) drawer_terminal: Option<String>,
    pub(super) drawer_height: Option<f32>,
    pub(super) last_auto_review: Option<String>,
    pub(super) recently_closed: Vec<Content>,
    preview: Option<String>,
    before_details: Option<Content>,
    #[serde(skip)]
    details_return_focus: Option<WeakFocusHandle>,
    #[serde(skip)]
    pub(super) editor: Option<(Entity<Workbench>, Subscription)>,
    #[serde(skip)]
    pub(super) document: Option<Content>,
    #[serde(skip)]
    pub(super) host: super::workbench_surfaces::SurfaceHost,
    #[serde(skip)]
    tabs_scroll: ScrollHandle,
    // Layout changes can move a selected tab after the original selection event.
    #[serde(skip)]
    tab_layout: RefCell<Option<TabLayout>>,
    #[serde(skip)]
    pub(super) external_files: HashMap<String, String>,
}

impl SessionContent {
    pub(super) fn index_changed(&mut self, path: &str, staged: bool) {
        let diff = |scope: &str| Content::Diff { path: path.into(), scope: scope.into() };
        let previous = diff(if staged { "unstaged" } else { "staged" });
        let current = diff(if staged { "staged" } else { "unstaged" });
        if let Some(index) = self.items.iter().position(|item| item == &previous) {
            let selected = self.current == Some(index);
            if self.items.contains(&current) {
                self.remove(&previous);
                if selected {
                    self.select(current.clone());
                }
            } else {
                self.items[index] = current.clone();
            }
        }
        self.recently_closed.retain(|item| item != &previous);
        if matches!(&self.document, Some(document) if document == &previous || document == &current) {
            self.document = None;
        }
    }

    pub(super) fn selected(&self) -> Option<&Content> {
        self.items.get(self.current?)
    }

    fn select(&mut self, item: Content) {
        if let Content::Browser { service } = &item {
            self.recent_browser = *service;
        }
        let index = self
            .items
            .iter()
            .position(|e| e == &item)
            .unwrap_or_else(|| {
                self.items.push(item);
                self.items.len() - 1
            });
        self.current = Some(index);
        self.tabs_scroll.scroll_to_item(index);
    }

    fn select_details(&mut self, focus: Option<WeakFocusHandle>) {
        if self.selected() != Some(&Content::Details) {
            self.before_details = self.selected().cloned();
            self.details_return_focus = focus;
        }
        self.select(Content::Details);
    }

    fn preview_file(&mut self, path: &str, pin: bool, previous_dirty: bool) {
        let file = Content::File { path: path.to_owned() };
        if !self.items.contains(&file) {
            if let Some(previous) = self.preview.take() && !previous_dirty {
                self.remove(&Content::File { path: previous });
            }
            if !pin {
                self.preview = Some(path.to_owned());
            }
        } else if pin && self.preview.as_deref() == Some(path) {
            self.preview = None;
        }
        self.select(file);
    }

    fn remove(&mut self, item: &Content) {
        let Some(i) = self.items.iter().position(|e| e == item) else {
            return;
        };
        self.items.remove(i);
        self.current = self.current.and_then(|j| {
            (!self.items.is_empty()).then(|| {
                if j > i {
                    j - 1
                } else {
                    j.min(self.items.len() - 1)
                }
            })
        });
        if let Content::File { path } = item
            && self.preview.as_ref() == Some(path)
        {
            self.preview = None;
        }
        if let Content::Browser { service } = item
            && self.recent_browser == *service
        {
            self.recent_browser = self
                .items
                .iter()
                .rev()
                .find_map(|c| match c {
                    Content::Browser { service } => Some(*service),
                    _ => None,
                })
                .flatten();
        }
    }

    fn reorder(&mut self, from: &Content, to: &Content) {
        let (Some(a), Some(b)) = (
            self.items.iter().position(|c| c == from),
            self.items.iter().position(|c| c == to),
        ) else {
            return;
        };
        let selected = self.selected().cloned();
        let tab = self.items.remove(a);
        self.items.insert(b, tab);
        if let Some(tab) = selected {
            self.select(tab);
        }
    }

    fn reorder_group(&mut self, group: &[Content], target: &Content) {
        if group.is_empty() || !self.items.contains(target) {
            return;
        }
        let selected = self.selected().cloned();
        let removed: Vec<_> = self
            .items
            .iter()
            .filter(|item| group.contains(item))
            .cloned()
            .collect();
        self.items.retain(|item| !group.contains(item));
        let at = self
            .items
            .iter()
            .position(|item| item == target)
            .unwrap_or(self.items.len());
        self.items.splice(at..at, removed);
        if let Some(selected) = selected {
            self.select(selected);
        }
    }
}

pub(super) struct ContentState {
    pub(super) sessions: HashMap<String, SessionContent>,
    divider: FocusHandle,
    pub(super) chooser: FocusHandle,
    pub(super) add_button: FocusHandle,
    active_tab: FocusHandle,
    pub(super) panel_focus: FocusHandle,
    pub(super) menu_open: bool,
    pub(super) tool_menu_trigger: mac::MenuTrigger,
    pub(super) tool_index: usize,
    pub(super) drag: Option<(String, f32, f32)>,
    pub(super) tab_selection: Vec<Content>,
    pub(super) tab_menu: Option<Content>,
    pub(super) tab_menu_position: Option<Point<Pixels>>,
    pub(super) dirty_close: Option<Vec<Content>>,
    pub(super) panel_save_pending: Vec<String>,
    pub(super) panel_save_error: Option<String>,
    /// Updated during prepaint from the real scroll handle, so arrows appear
    /// only when horizontal tab content truly exceeds its viewport.
    tab_overflow: Rc<Cell<bool>>,
    directory: Option<PathBuf>,
}
impl ContentState {
    pub(super) fn new(root: Option<&Path>, cx: &mut Context<Shell>) -> Self {
        Self {
            sessions: HashMap::new(),
            divider: cx.focus_handle(),
            chooser: cx.focus_handle(),
            add_button: cx.focus_handle(),
            active_tab: cx.focus_handle(),
            panel_focus: cx.focus_handle(),
            menu_open: false,
            tool_menu_trigger: mac::MenuTrigger::default(),
            tool_index: 0,
            drag: None,
            tab_selection: Vec::new(),
            tab_menu: None,
            tab_menu_position: None,
            dirty_close: None,
            panel_save_pending: Vec::new(),
            panel_save_error: None,
            tab_overflow: Rc::new(Cell::new(false)),
            directory: root.map(|p| p.join("right-panel")),
        }
    }

    fn path(&self, id: &str) -> Option<PathBuf> {
        let name: String = id.bytes().map(|b| format!("{b:02x}")).collect();
        Some(self.directory.as_ref()?.join(format!("{name}.json")))
    }

    pub(super) fn restore(&mut self, id: &str) {
        if self.sessions.contains_key(id) {
            return;
        }
        let state = self
            .path(id)
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        self.sessions.insert(id.to_owned(), state);
    }

    /// A rerun's new terminal session takes the ended one's place in every panel and drawer that shows it (#84).
    /// Saves each changed chat's panel; true when any entry changed.
    pub(super) fn replace_terminal(&mut self, old: &str, new: &str) -> bool {
        let mut changed = Vec::new();
        for (chat, state) in &mut self.sessions {
            let mut hit = false;
            for item in &mut state.items {
                if let Content::Terminal { session_id } = item
                    && session_id.as_deref() == Some(old)
                {
                    *session_id = Some(new.to_owned());
                    hit = true;
                }
            }
            if hit {
                changed.push(chat.clone());
            }
        }
        for chat in &changed {
            self.save(chat);
        }
        !changed.is_empty()
    }

    fn save(&self, id: &str) {
        let (Some(path), Some(state)) = (self.path(id), self.sessions.get(id)) else {
            return;
        };
        let result = (|| -> anyhow::Result<()> {
            let directory = path.parent().unwrap();
            std::fs::create_dir_all(directory)?;
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            serde_json::to_writer(&mut file, state)?;
            file.persist(path)?;
            Ok(())
        })();
        if let Err(err) = result {
            eprintln!("Saving right panel: {err}");
        }
    }
    pub(super) fn retain(&mut self, known: &HashSet<String>) {
        self.sessions.retain(|id, _| known.contains(id));
    }
    pub(super) fn editors(&self) -> impl Iterator<Item = Entity<Workbench>> + use<'_> {
        self.sessions
            .values()
            .filter_map(|s| s.editor.as_ref().map(|(e, _)| e.clone()))
            .chain(
                self.sessions
                    .values()
                    .filter_map(|s| s.host.review_aux_entity().map(|(_, workbench)| workbench)),
            )
    }
    pub(super) fn reviews(
        &self,
    ) -> impl Iterator<Item = Entity<threadterm_workbench::review::ReviewView>> + use<'_> {
        self.sessions
            .values()
            .filter_map(|s| s.host.review_entity())
    }
    pub(super) fn finish_transition(&mut self) {
        self.drag = None;
        self.menu_open = false;
        self.tool_index = 0;
        self.tab_selection.clear();
        self.tab_menu = None;
        self.tab_menu_position = None;
        self.dirty_close = None;
        self.panel_save_pending.clear();
        self.panel_save_error = None;
    }
}

impl Shell {
    pub(super) fn session_content(&self) -> Option<&SessionContent> {
        self.content.sessions.get(self.active.as_ref()?)
    }
    pub(super) fn selected_content(&self) -> Option<&Content> {
        self.session_content()?.selected()
    }
    pub(super) fn panel_open(&self) -> bool {
        self.session_content().is_some_and(|s| s.open)
    }
    pub(super) fn persist_panel(&self) {
        if let Some(id) = &self.active {
            self.content.save(id);
        }
    }

    pub(crate) fn replace_active_panel_terminal(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(active) = self.active.clone() else {
            return;
        };
        let state = self.content.sessions.entry(active).or_default();
        let terminal = Content::Terminal {
            session_id: Some(id),
        };
        if let Some(index) = state.current.filter(|index| {
            matches!(
                state.items.get(*index),
                Some(Content::Terminal { session_id: None })
            )
        }) {
            state.items[index] = terminal;
        } else {
            state.select(terminal);
        }
        state.open = true;
        self.persist_panel();
        cx.notify();
    }

    pub fn open_content(&mut self, content: Content, w: &mut Window, cx: &mut Context<Self>) {
        self.open_content_at(content, None, w, cx);
    }

    /// Opens this session's unique details tab and restores the supplied source focus when it closes.
    pub(super) fn open_session_details(
        &mut self,
        return_focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_content_at_with_focus(
            Content::Details,
            None,
            return_focus.map(|handle| handle.downgrade()),
            window,
            cx,
        );
    }

    fn open_content_at(
        &mut self,
        content: Content,
        location: Option<(u32, u32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_content_at_with_focus(content, location, None, window, cx);
    }

    fn open_content_at_with_focus(
        &mut self,
        content: Content,
        location: Option<(u32, u32)>,
        return_focus: Option<WeakFocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.active.clone() else {
            return;
        };
        if self.page != Page::Session || self.catalogue_scope.is_some() {
            return;
        }
        if matches!(content, Content::Details)
            && !self.rooms.contains_key(&id)
            && self.sessions.iter().all(|session| session.id != id)
        {
            return;
        }
        self.dismiss_overview_popover();
        self.content.menu_open = false;
        let state = self.content.sessions.entry(id).or_default();
        if content == Content::Details {
            state.select_details(
                return_focus.or_else(|| window.focused(cx).map(|handle| handle.downgrade())),
            );
        } else {
            state.select(content);
        }
        state.open = true;
        self.persist_panel();
        self.activate_content(location, window, cx);
    }

    pub(super) fn open_document_at(
        &mut self,
        path: String,
        location: Option<(u32, u32)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_content_at(Content::File { path }, location, w, cx);
    }

    /// The sidebar file list can pin a document as it opens it. The content
    /// editor is the authoritative workbench for the right-hand tab, while
    /// the ordinary workspace workbench might not exist at all.
    pub(super) fn pin_content_document(&mut self, path: String, cx: &mut Context<Self>) {
        let editor = self
            .active
            .as_ref()
            .and_then(|id| self.content.sessions.get(id))
            .and_then(|state| state.editor.as_ref().map(|(editor, _)| editor.clone()));
        if let Some(editor) = editor {
            editor.update(cx, |editor, cx| editor.pin_document_if_unpinned(path, cx));
        }
    }

    pub(super) fn open_external_document(
        &mut self,
        path: String,
        external_id: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.active.clone() else {
            return;
        };
        self.content
            .sessions
            .entry(id)
            .or_default()
            .external_files
            .insert(path.clone(), external_id);
        self.open_content(Content::File { path }, w, cx);
    }

    pub(super) fn activate_content(
        &mut self,
        location: Option<(u32, u32)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = self.selected_content().cloned();
        self.details_open = selected == Some(Content::Details);
        self.browser_open = matches!(selected, Some(Content::Browser { .. }));
        match selected {
            Some(Content::Browser { .. }) => {
                self.sync_browser_scope(w, cx);
                self.ensure_browser(w, cx)
                    .update(cx, |b, cx| b.focus_current(w, cx));
            }
            Some(Content::Details) => {
                if let Some(id) = self.active.clone()
                    && !id.starts_with("group:")
                {
                    self.load_documents(&id, cx);
                }
                self.content.active_tab.focus(w, cx);
            }
            Some(Content::Terminal { session_id }) => {
                self.content.active_tab.focus(w, cx);
                if let Some(id) = session_id
                    && self
                        .sessions
                        .iter()
                        .any(|s| s.id == id && s.mode == "terminal")
                {
                    if !self.terminals.contains_key(&id) {
                        self.bind_terminal(&id, w, cx);
                    }
                    if let Some((view, _)) = self.terminals.get(&id) {
                        view.read(cx).focus_handle(cx).focus(w, cx);
                    }
                }
            }
            Some(item) => {
                self.content.active_tab.focus(w, cx);
                self.activate_workbench_surface(&item, location, w, cx);
            }
            None => self.content.chooser.focus(w, cx),
        }
        cx.notify();
    }

    pub(super) fn content_workbench(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Workbench>> {
        let id = self.active.clone()?;
        let scope = self.panel_scope(cx)?;
        if let Some(wb) = self
            .session_content()
            .and_then(|s| s.editor.as_ref())
            .map(|(e, _)| e.clone())
            && wb.read(cx).scope() == &scope
        {
            return Some(wb);
        }
        let (wb, sub) = self.create_workbench(scope.clone(), w, cx)?;
        let root = self
            .projects
            .iter()
            .find(|p| p.id == scope.project_id)
            .map(|p| p.path.clone().into());
        let members = self
            .sessions
            .iter()
            .filter(|s| {
                s.project_id.as_ref() == Some(&scope.project_id)
                    && s.worktree_path == scope.worktree_path
            })
            .map(|s| s.id.clone())
            .collect::<Vec<_>>();
        wb.update(cx, |wb, cx| {
            wb.set_panel_host(true);
            wb.set_project_root(root);
            wb.set_host_sessions(
                &self.sessions,
                &members,
                Some(id.clone()),
                &self.store.read(cx).providers.clone(),
                cx,
            );
            wb.set_sessions(members, Some(id.clone()), cx);
        });
        let state = self.content.sessions.entry(id).or_default();
        state.document = None;
        state.editor = Some((wb.clone(), sub));
        Some(wb)
    }

    /// A file opened from the hosted tree/search is already loaded by its owner.
    pub(super) fn mirror_file_preview(
        &mut self,
        path: String,
        pin: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.active.clone() else {
            return;
        };
        let state = self.content.sessions.entry(id).or_default();
        let tab = Content::File { path: path.clone() };
        let previous_dirty = state.preview.as_ref().is_some_and(|previous| {
            state.editor.as_ref().is_some_and(|(wb, _)| wb.read(cx).document_is_dirty(previous, cx))
        });
        state.preview_file(&path, pin, previous_dirty);
        state.document = Some(tab);
        state.open = true;
        self.browser_open = false;
        self.details_open = false;
        self.content.menu_open = false;
        if pin {
            self.pin_content_document(path, cx);
        }
        self.persist_panel();
        let _ = w;
        cx.notify();
    }

    pub(super) fn close_content_item(
        &mut self,
        item: &Content,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self
            .active
            .as_ref()
            .and_then(|id| self.content.sessions.get_mut(id))
        {
            state.recently_closed.push(item.clone());
            if state.recently_closed.len() > 20 {
                state.recently_closed.remove(0);
            }
        }
        // File tabs close through their owning workbench first. That moves a
        // dirty active buffer into its retained per-scope draft store instead
        // of silently dropping edits when the outer panel tab disappears.
        if let Content::File { path } = item
            && let Some(workbench) = self
                .active
                .as_ref()
                .and_then(|id| self.content.sessions.get(id))
                .and_then(|state| {
                    state
                        .editor
                        .as_ref()
                        .map(|(workbench, _)| workbench.clone())
                })
        {
            workbench.update(cx, |workbench, cx| workbench.close_panel_document(path, cx));
        }
        let Some(state) = self
            .active
            .as_ref()
            .and_then(|id| self.content.sessions.get_mut(id))
        else {
            return;
        };
        let was_active = state.selected() == Some(item);
        state.remove(item);
        let focus = if was_active && *item == Content::Details {
            if let Some(previous) = state.before_details.take()
                && state.items.contains(&previous)
            {
                state.select(previous);
            }
            state.details_return_focus.take()
        } else {
            None
        };
        let empty = state.items.is_empty();
        if empty {
            state.open = false;
            state.maximized = false;
        }
        if let Content::Terminal {
            session_id: Some(id),
        } = item
        {
            self.release_terminal_from_panel(id, cx);
        }
        if let Content::Browser { service } = item {
            self.close_browser_page(*service, cx);
        }
        self.content.menu_open = false;
        if was_active {
            self.activate_content(None, w, cx);
            if let Some(focus) = focus.and_then(|f| f.upgrade()) {
                focus.focus(w, cx);
            } else if empty {
                self.focus_session(w, cx);
            }
        }
        self.persist_panel();
        cx.notify();
    }

    pub(super) fn panel_width(&self, viewport: f32, workspace: f32) -> f32 {
        if self.session_content().is_some_and(|s| s.maximized) {
            return workspace;
        }
        if viewport <= 980. {
            right_panel::sheet_width(viewport)
        } else {
            right_panel::inline_width(
                self.session_content().and_then(|s| s.width).unwrap_or(540.),
                viewport,
                workspace,
            )
        }
    }

    pub(super) fn content_divider(
        &self,
        viewport: f32,
        workspace: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let width = self.panel_width(viewport, workspace);
        let p = self.p;
        div()
            .id("content-divider")
            .accessibility_id("content-divider")
            .role(Role::Splitter)
            .aria_label(if self.zh {
                "调整右侧面板宽度"
            } else {
                "Resize right panel"
            })
            .aria_orientation(Orientation::Vertical)
            .aria_value(format!("{width:.0} px"))
            .track_focus(&self.content.divider)
            .tab_stop(true)
            .absolute()
            .left(px(-2.))
            .top_0()
            .bottom_0()
            .w(px(4.))
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(move |s| s.bg(p.border))
            .focus_visible(move |s| s.bg(p.primary))
            .active(move |s| s.bg(p.primary))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    let Some(id) = s.active.clone() else { return };
                    s.content.divider.focus(w, cx);
                    if e.click_count == 2 {
                        s.content.sessions.entry(id).or_default().width = Some(workspace / 2.);
                        s.persist_panel();
                    } else {
                        s.content.drag = Some((id, e.position.x.into(), width));
                    }
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                let proposed = match e.keystroke.key.as_str() {
                    "home" => workspace / 2.,
                    "left" => width + 16.,
                    "right" => width - 16.,
                    _ => return,
                };
                if let Some(id) = s.active.clone() {
                    s.content.sessions.entry(id).or_default().width =
                        Some(right_panel::inline_width(proposed, viewport, workspace));
                    s.persist_panel();
                    cx.notify();
                }
                cx.stop_propagation();
            }))
    }

    pub(super) fn track_content_drag(
        &self,
        root: Div,
        viewport: f32,
        workspace: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        root.on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
            if let Some((id, origin, width)) = &s.content.drag {
                if e.pressed_button == Some(MouseButton::Left) {
                    let width = right_panel::inline_width(
                        *width + *origin - f32::from(e.position.x),
                        viewport,
                        workspace,
                    );
                    s.content.sessions.entry(id.clone()).or_default().width = Some(width);
                } else {
                    s.content.save(id);
                    s.content.drag = None;
                }
                cx.notify();
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|s, _, _, cx| {
                if let Some((id, _, _)) = s.content.drag.take() {
                    s.content.save(&id);
                    cx.notify();
                }
            }),
        )
    }
}

#[derive(Clone)]
struct TabDrag {
    owner: String,
    items: Vec<Content>,
    label: String,
    p: Palette,
}
impl Render for TabDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(9.))
            .py(px(5.))
            .rounded(px(6.))
            .bg(self.p.raised)
            .text_color(self.p.text)
            .child(self.label.clone())
    }
}

impl Shell {
    fn panel_tab_label(&self, tab: &Content, cx: &App) -> String {
        let zh = self.zh;
        match tab {
            Content::Diff { path, scope } if scope == "staged" => {
                staged_tab_name(path.rsplit(['/', '\\']).next().unwrap_or(path), zh)
            }
            Content::File { path } | Content::Diff { path, .. } => {
                path.rsplit(['/', '\\']).next().unwrap_or(path).into()
            }
            Content::Browser { service } => self
                .browser_for_service(*service, cx)
                .and_then(|b| b.read(cx).tab_title())
                .unwrap_or_else(|| {
                    service.map(|port| format!(":{port}")).unwrap_or_else(|| {
                        if zh {
                            "浏览器".into()
                        } else {
                            "Browser".into()
                        }
                    })
                }),
            Content::Terminal { session_id } => session_id
                .as_ref()
                .and_then(|id| self.sessions.iter().find(|s| s.id == *id))
                .map(|s| s.title.clone())
                .unwrap_or_else(|| {
                    if zh {
                        "终端".into()
                    } else {
                        "Terminal".into()
                    }
                }),
            Content::Files => if zh { "文件" } else { "Files" }.into(),
            Content::Search => if zh { "搜索" } else { "Search" }.into(),
            Content::Review => if zh { "审查" } else { "Review" }.into(),
            Content::Details => {
                let title = self
                    .active
                    .as_ref()
                    .and_then(|id| self.sessions.iter().find(|s| s.id == *id))
                    .map(|s| s.title.as_str())
                    .unwrap_or("");
                format!(
                    "{} · {title}",
                    if zh {
                        "会话详情"
                    } else {
                        "Session details"
                    }
                )
            }
        }
    }

    fn panel_tab_icon(&self, tab: &Content, backing: Hsla, cx: &App) -> AnyElement {
        use crate::icons::{favicon_first, file_type_icon, tool_icon};
        let icon = |glyph| tool_icon(glyph, 14., self.p, backing);
        match tab {
            Content::Browser { service } => favicon_first(
                self.browser_for_service(*service, cx).and_then(|browser| browser.read(cx).tab_favicon()),
                |favicon| img(favicon).size(px(14.)).into_any_element(),
                || icon("globe"),
            ),
            Content::File { path } | Content::Diff { path, .. } => file_type_icon(path, 14., &self.p),
            Content::Details => icon("square-menu"),
            Content::Review => icon("file-diff"),
            Content::Terminal { .. } => icon("square-terminal"),
            Content::Files => icon("folder-open"),
            Content::Search => icon("search"),
        }
    }

    fn panel_strip(&self, width: f32, cx: &mut Context<Self>, picture: bool, sheet: bool) -> AnyElement {
        let p = self.p;
        let t: mac::Tokens = p.into();
        let zh = self.zh;
        let state = self.session_content().unwrap();
        let owner = self.active.clone().unwrap();
        let tab_overflow = self.content.tab_overflow.clone();
        let tabs_scroll = state.tabs_scroll.clone();
        let show_tab_scroll = tab_overflow.get();
        let layout = TabLayout {
            width: px(width),
            overflow: show_tab_scroll,
            current: state.current,
            labels: state.items.iter().map(|tab| self.panel_tab_label(tab, cx)).collect(),
        };
        let mut previous_layout = state.tab_layout.borrow_mut();
        if previous_layout.as_ref() != Some(&layout) && let Some(index) = state.current {
            // Queue before the strip's layout. The handle scrolls with this
            // frame's child bounds, including the first frame of sheet mode.
            tabs_scroll.scroll_to_item(index);
        }
        let panel_fill = p.inspector;
        let active_fill = match state.selected() {
            Some(Content::Files | Content::Search | Content::Review | Content::Details) => panel_fill,
            Some(Content::Browser { .. }) => p.bg,
            _ => p.editor,
        };
        let mut tabs = div()
            .id("content-tabs")
            .accessibility_id("content-tabs")
            .role(Role::TabList)
            .h_full()
            .flex_1()
            .min_w_0()
            .px(px(8.))
            .flex()
            .items_end()
            .overflow_x_scroll()
            .track_scroll(&state.tabs_scroll)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if s.handle_panel_tab_key(e, w, cx) {
                    cx.stop_propagation();
                    return;
                }
                let Some(state) = s.session_content() else {
                    return;
                };
                let Some(index) = state.current else { return };
                let len = state.items.len();
                let next = match e.keystroke.key.as_str() {
                    "left" => (index + len - 1) % len,
                    "right" => (index + 1) % len,
                    "home" => 0,
                    "end" => len - 1,
                    _ => return,
                };
                s.open_content(state.items[next].clone(), w, cx);
                s.content.active_tab.focus(w, cx);
                cx.stop_propagation();
            }));
        for (index, (entry, label)) in state.items.iter().zip(&layout.labels).enumerate() {
            let active = state.current == Some(index);
            let backing = if active { active_fill } else { p.tabbar };
            let (select, close, middle, target) =
                (entry.clone(), entry.clone(), entry.clone(), entry.clone());
            let menu_target = target.clone();
            let label = label.clone();
            let preview = matches!(entry, Content::File { path } if state.preview.as_ref() == Some(path));
            let tip = match entry {
                Content::Diff { path, scope } if scope == "staged" => staged_tab_name(path, zh),
                Content::Diff { path, scope } if scope == "unstaged" => {
                    format!("{path} · {}", if zh { "未暂存" } else { "Unstaged" })
                }
                Content::File { path } | Content::Diff { path, .. } => path.clone(),
                Content::Browser { service } => self
                    .panel_browser_url(*service, cx)
                    .unwrap_or_else(|| label.clone()),
                Content::Terminal {
                    session_id: Some(id),
                } => self
                    .sessions
                    .iter()
                    .find(|session| session.id == *id)
                    .map(|session| format!("{} · {}", session.title, session.id))
                    .unwrap_or_else(|| label.clone()),
                _ => label.clone(),
            };
            let close_label = format!("{} {label}", if zh { "关闭" } else { "Close" });
            let drag = TabDrag {
                owner: owner.clone(),
                items: if self.content.tab_selection.contains(entry) {
                    self.content.tab_selection.clone()
                } else {
                    vec![entry.clone()]
                },
                label: label.clone(),
                p,
            };
            let select_button = mac::menu_trigger(Button::new(("select-content", index))
                .accessibility_label(label.clone())
                .accessibility_id(format!("content-tab-{index}"))
                .role(Role::Tab)
                .aria_selected(active)
                .tab_stop(active)
                .when(active, |b| b.track_focus(&self.content.active_tab))
                .h_full()
                .min_w_0()
                .flex_1()
                .pl(px(9.))
                .flex()
                .gap(px(7.))
                .items_center()
                .cursor_pointer()
                .focus_visible(move |b| mac::focus_ring(b, t))
                .tooltip(move |w, cx| crate::tooltip(tip.clone(), w, cx))
                .child(
                    div()
                        .size(px(14.))
                        .relative()
                        .top(px(0.5))
                        .flex_none()
                        .when(picture && !active, |mark| mark.child(
                            mac::edge_fill(div().absolute().top(px(-2.)).right(px(-2.)).bottom(px(-2.)).left(px(-2.)).bg(backing.alpha(1.)),
                                mac::radius::ROW, 0., mac::Edge::All),
                        ))
                        .child(div().relative().child(self.panel_tab_icon(entry, backing, cx))),
                )
                .child(div().min_w_0().truncate().text_size(px(12.)).line_height(px(18.)).when(preview, |text| text.italic()).child(label))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, event: &MouseDownEvent, w, cx| {
                        s.select_panel_tab(select.clone(), event.modifiers.shift, w, cx);
                    }),
                ), self.content.tab_menu.as_ref() == Some(entry));
            tabs = tabs.child(
                div()
                    .id(("panel-tab", index))
                    .group("panel-tab")
                    .relative()
                    .group("panel-strip-tab")
                    .flex()
                    .items_center()
                    .flex_none()
                    .min_w(px(112.))
                    .max_w(px(190.))
                    .h(px(if active { 33. } else { 32. }))
                    .map(|tab| mac::edge_fill(tab, mac::radius::TAB, 0., mac::Edge::Top))
                    .when(active, |t| {
                        t.bg(active_fill)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(mac::tab_foot(true, active_fill)).child(mac::tab_foot(false, active_fill))
                    })
                    .when(!active, |t| {
                        t.text_color(p.muted).hover(move |b| b.bg(p.soft))
                    })
                    .when(
                        !active
                            && index + 1 < state.items.len()
                            && state.current != Some(index + 1),
                        |t| {
                            t.child(
                                div()
                                    .absolute()
                                    .right_0()
                                    .top(px(8.))
                                    .bottom(px(8.))
                                    .w(px(1.))
                                    .bg(p.border),
                            )
                        },
                    )
                    .on_drag(drag, |tab, _, _, cx| cx.new(|_| tab.clone()))
                    .on_drop(cx.listener(move |s, drag: &TabDrag, _, cx| {
                        if s.active.as_ref() == Some(&drag.owner)
                            && let Some(state) = s.content.sessions.get_mut(&drag.owner)
                        {
                            state.reorder_group(&drag.items, &target);
                            s.persist_panel();
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |s, _, w, cx| {
                            s.close_panel_tab_items(vec![middle.clone()], w, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |s, event: &MouseDownEvent, _, cx| {
                            s.open_panel_tab_menu(menu_target.clone(), event.position, cx);
                        }),
                    )
                    .child(select_button)
                    .child(
                        mac::icon_button(
                            ("close-content", index), close_label, t, crate::icon("x", 12., p.muted),
                        )
                            .size(px(22.))
                            .mr(px(2.))
                            .tab_stop(active)
                            .when(!active, |button| {
                                button.invisible().group_hover("panel-strip-tab", |s| s.visible())
                            })
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.close_panel_tab_items(vec![close.clone()], w, cx);
                                cx.stop_propagation();
                            })),
                    ),
            );
        }
        let plus = if zh { "打开工具" } else { "Open a tool" };
        let max = state.maximized;
        let max_label = match (zh, max) {
            (true, true) => "还原右侧面板",
            (true, false) => "最大化右侧面板",
            (false, true) => "Restore panel",
            _ => "Maximize panel",
        };
        let action = |id: &'static str, label: &'static str, glyph: &'static str| {
            mac::icon_button(id, label, t, crate::icon(glyph, 14., p.muted))
                .accessibility_id(id)
                .size(px(22.))
        };
        *previous_layout = Some(layout);
        let last_tab = state.items.len().saturating_sub(1);
        let count = state.items.len();
        let measure_tabs = canvas(
                    move |_, window, _| {
                        let Some(first) = tabs_scroll.bounds_for_item(0) else {
                            return;
                        };
                        let Some(last) = count
                            .checked_sub(1)
                            .and_then(|i| tabs_scroll.bounds_for_item(i))
                        else {
                            return;
                        };
                        let needed = last.right() - first.left() + px(16.);
                        let space = tabs_scroll.bounds().size.width
                            + if show_tab_scroll { px(56.) } else { px(0.) };
                        let overflow = needed > space + px(0.5);
                        if tab_overflow.replace(overflow) != overflow {
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size(px(0.));
        div()
            .relative()
            .h(px(SESSION_TAB_BAR_HEIGHT))
            .pr(px(6.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .when(!picture, |strip| strip.bg(p.tabbar))
            .when(sheet, |strip| mac::edge_fill(strip, mac::radius::SHEET, 1., mac::Edge::Top))
            .when(show_tab_scroll, |bar| {
                bar.child(
                    action(
                        "content-tabs-scroll-left",
                        if zh {
                            "滚动标签至开头"
                        } else {
                            "Scroll tabs to start"
                        },
                        "arrow-left",
                    )
                    .on_click(cx.listener(|shell, _, _, cx| {
                        if let Some(state) = shell.session_content() {
                            state.tabs_scroll.scroll_to_item(0);
                            cx.notify();
                        }
                    })),
                )
                .child(
                    action(
                        "content-tabs-scroll-right",
                        if zh {
                            "滚动标签至末尾"
                        } else {
                            "Scroll tabs to end"
                        },
                        "arrow-right",
                    )
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        if let Some(state) = shell.session_content() {
                            state.tabs_scroll.scroll_to_item(last_tab);
                            cx.notify();
                        }
                    })),
                )
            })
            .child(tabs)
            .child(measure_tabs)
            .child(
                self.content.tool_menu_trigger.track(mac::menu_trigger(
                    action("content-add", plus, "plus").aria_expanded(self.content.menu_open),
                    self.content.menu_open,
                ))
                    .track_focus(&self.content.add_button)
                    .on_click(cx.listener(|s, _, w, cx| s.toggle_tool_menu(w, cx))),
            )
            .child(
                action(
                    "content-maximize",
                    max_label,
                    if max { "minimize-2" } else { "maximize-2" },
                )
                .on_click(cx.listener(|s, _, w, cx| s.maximize_panel(w, cx))),
            )
            .into_any_element()
    }

    pub(super) fn render_content(
        &mut self,
        width: f32,
        w: &mut Window,
        cx: &mut Context<Self>,
        picture: Option<&background::Picture>,
        sheet: bool,
    ) -> Option<AnyElement> {
        if !self.panel_open() {
            return None;
        }
        let item = self.selected_content().cloned();
        let body = match &item {
            None => Some(self.tool_chooser(false, cx)),
            Some(Content::Browser { .. }) => {
                let browser = self.ensure_browser(w, cx);
                browser.update(cx, |browser, cx| browser.set_panel_width(width, cx));
                Some(browser.into_any_element())
            }
            Some(Content::Details) => self.render_details(w, cx),
            Some(Content::Terminal { session_id }) => {
                Some(self.render_panel_terminal(session_id.as_deref(), w, cx))
            }
            Some(_) if self.panel_scope(cx).is_none() => Some(self.folder_prompt(cx)),
            Some(item) => self.render_workbench_surface(item, width, w, cx),
        }
        .unwrap_or_else(|| {
            div()
                .p(px(14.))
                .text_color(self.p.muted)
                .child(if self.zh {
                    "正在连接…"
                } else {
                    "Connecting…"
                })
                .into_any_element()
        });
        Some(
            div()
                .id("content-pane")
                .accessibility_id("content-pane")
                .role(Role::Pane)
                .aria_label(if self.zh {
                    "右侧面板"
                } else {
                    "Workspace panel"
                })
                .track_focus(&self.content.panel_focus)
                .relative()
                .size_full()
                .overflow_hidden()
                .flex()
                .flex_col()
                .when(picture.is_none(), |panel| panel.bg(self.p.inspector))
                .when_some(picture, |panel, picture| {
                    let corner_radius = if sheet { mac::radius::SHEET - 1. } else { 0. };
                    panel.child(picture.frost(px(corner_radius)))
                })
                // Docked over a picture, the panel's frost continues the top band's; no line between them.
                .when(!sheet && picture.is_none(), |panel| {
                    panel.border_l_1().border_color(self.p.border)
                })
                // The Browser is a native child window outside the GPUI compositor clip.
                .when(!sheet && matches!(item, Some(Content::Browser { .. })), |panel| {
                    panel.pb(w.client_corner_radius())
                })
                .when(sheet, |panel| {
                    mac::edge_fill(panel, mac::radius::SHEET, 1., mac::Edge::All)
                        .pb(px(mac::radius::SHEET - 1.))
                })
                .child(self.panel_strip(width, cx, picture.is_some(), sheet))
                .child(div().flex_1().min_h_0().overflow_hidden().child(body))
                .when(self.content.menu_open, |el| {
                    el.child(self.tool_chooser(true, cx))
                })
                .when_some(self.render_panel_tab_menu(cx), |el, menu| el.child(menu))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Content, SessionContent, right_panel};

    #[test]
    fn changing_the_index_replaces_the_stale_scope_and_invalidates_the_diff() {
        let mut state = SessionContent::default();
        let diff = |scope: &str| Content::Diff { path: "src/demo.txt".into(), scope: scope.into() };
        state.select(Content::Review);
        state.select(diff("unstaged"));
        state.document = Some(diff("unstaged"));
        state.index_changed("src/demo.txt", true);
        assert_eq!(state.selected(), Some(&diff("staged")));
        assert!(state.document.is_none());
        state.select(diff("unstaged"));
        state.select(diff("staged"));
        state.document = Some(diff("staged"));
        state.index_changed("src/demo.txt", false);
        assert_eq!(state.items, [Content::Review, diff("unstaged")]);
        assert_eq!(state.selected(), Some(&diff("unstaged")));
        assert!(state.document.is_none());
        assert_eq!(super::staged_tab_name("demo.txt", true), "demo.txt · 已暂存");
    }

    #[test]
    fn preview_replacement_keeps_files_pinned_and_dirty_tabs() {
        let mut state = SessionContent::default();
        state.select(Content::Files);
        let file = |path: &str| Content::File { path: path.into() };
        state.preview_file("readme", false, false);
        state.preview_file("readme", true, false);
        state.preview_file("notes", false, false);
        state.preview_file("readme", false, false);
        assert_eq!(state.preview.as_deref(), Some("notes"));
        state.preview_file("next", false, true);
        state.preview_file("last", false, false);
        assert_eq!(state.items, [Content::Files, file("readme"), file("notes"), file("last")]);
        assert_eq!(state.selected(), Some(&file("last")));
    }
    #[test]
    fn split_width_keeps_chat_visible_and_remembers_unclamped_pixels() {
        let state = SessionContent {
            width: Some(680.),
            ..Default::default()
        };
        assert_eq!(
            right_panel::inline_width(state.width.unwrap(), 1000., 756.),
            396.
        );
        assert_eq!(
            right_panel::inline_width(state.width.unwrap(), 1600., 1356.),
            680.
        );
    }
    #[test]
    fn split_ratios_fit_both_sides_and_use_wide_displays() {
        assert_eq!(right_panel::inline_width(1260., 2000., 1756.), 1260.);
        assert_eq!(right_panel::inline_width(630., 740., 496.), 360.);
        assert_eq!(right_panel::inline_width(500., 1000., 756.), 396.);
    }
    #[test]
    fn content_selection_and_saved_width_belong_to_the_session() {
        let file = Content::File {
            path: "src/main.rs".into(),
        };
        let mut a = SessionContent::default();
        a.width = Some(623.);
        a.select(file.clone());
        a.select(Content::Search);
        a.select(Content::Details);
        a.select(Content::Search);
        a.remove(&Content::Search);
        assert_eq!(a.selected(), Some(&Content::Details));
        a.remove(&Content::Details);
        assert_eq!(a.selected(), Some(&file));
        let recovered: SessionContent =
            serde_json::from_value(serde_json::to_value(&a).unwrap()).unwrap();
        assert_eq!(recovered.width, Some(623.));
        assert_eq!(recovered.selected(), Some(&file));
        assert_eq!(SessionContent::default().width, None);
    }
    #[test]
    fn content_selection_and_saved_ratio_belong_to_the_session() {
        let file = Content::File { path: "src/main.rs".into() };
        let browser = Content::Browser { service: None };
        let mut pane = SessionContent { width: Some(620.), ..Default::default() };
        pane.select(file.clone());
        pane.select(browser.clone());
        pane.select(file.clone());
        assert_eq!(pane.items.len(), 2);
        pane.remove(&browser);
        assert_eq!(pane.selected(), Some(&file));
        pane.remove(&file);
        assert_eq!(pane.selected(), None);
        pane.select(browser.clone());
        assert_eq!(pane.width, Some(620.));

        let mut other = SessionContent::default();
        other.select(browser);
        assert_eq!(other.width, None);
    }
    #[test]
    fn details_are_unique_and_remember_previous_tab_after_reordering() {
        let mut panel = SessionContent::default();
        panel.select(Content::Files);
        panel.select(Content::Search);
        panel.select_details(None);
        panel.select_details(None);
        panel.reorder(&Content::Search, &Content::Files);
        assert_eq!(panel.before_details, Some(Content::Search));
        assert_eq!(panel.selected(), Some(&Content::Details));
        assert_eq!(panel.items.len(), 3);
    }
    #[test]
    fn details_are_unique_and_restore_the_previous_content() {
        let mut panel = SessionContent::default();
        panel.select(Content::Files);
        panel.select(Content::Search);
        panel.select_details(None);
        panel.select_details(None);
        assert_eq!(panel.items.iter().filter(|item| *item == &Content::Details).count(), 1);
        assert_eq!(panel.before_details, Some(Content::Search));
        panel.remove(&Content::Details);
        assert_eq!(panel.selected(), Some(&Content::Search));
    }
}
