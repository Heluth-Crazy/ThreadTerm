use super::*;
use crate::content::responsive_explorer_width;
use crate::file_comments::CommentAnchor;
use crate::ui::{column, glyph, line};
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui_kit::{
    assets::IconName as Glyph,
    base::Popover,
    component::{
        Disableable, Selectable, Sizable,
        input::{Input, InputEvent, RopeExt, Textarea},
        text::{TextView, TextViewState, TextViewStyle},
    },
    prelude::FluentBuilder,
};
use serde::Deserialize;
use threadterm_mac as mac;

pub(super) struct FileFinderState {
    pub(super) input: Entity<InputState>,
    phase: FileFinderPhase,
    revision: u64,
    selected: usize,
    open: bool,
    scroll: ScrollHandle,
    debounce: Option<Task<()>>,
}

#[derive(Clone, Default)]
enum FileFinderPhase {
    #[default]
    Idle,
    Pending,
    Results {
        paths: Vec<String>,
        truncated: bool,
    },
    Error(String),
}

#[derive(Deserialize)]
struct FileList {
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    truncated: bool,
}

impl FileFinderState {
    pub(super) fn new(window: &mut Window, lang: Language, cx: &mut App) -> Self {
        Self {
            input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(if lang == Language::Chinese {
                    "按文件名查找"
                } else {
                    "Find file by name"
                })
            }),
            phase: FileFinderPhase::Idle,
            revision: 0,
            selected: 0,
            open: false,
            scroll: ScrollHandle::new(),
            debounce: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.revision += 1;
        self.phase = FileFinderPhase::Idle;
        self.selected = 0;
        self.open = false;
        self.debounce = None;
    }
}

fn filename_matches(mut paths: Vec<String>, query: &str) -> Vec<String> {
    let needle = query.to_lowercase();
    paths.retain(|path| path.to_lowercase().contains(&needle));
    paths.sort_by_cached_key(|path| {
        let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
        (
            !name.starts_with(&needle),
            !name.contains(&needle),
            path.to_lowercase(),
        )
    });
    paths.truncate(200);
    paths
}

pub(crate) struct FileWorkspaceState {
    pub preview_mode: bool,
    tabs: Vec<FileTab>,
    pub pinned: HashSet<String>,
    create: Option<CreateDraft>,
    comment: Option<Entity<TextareaState>>,
    comment_path: Option<String>,
    comment_anchor: Option<CommentAnchor>,
    history: Vec<HistoryEntry>,
    preview: Option<(String, String, Entity<TextViewState>)>,
    preview_address: Option<Entity<InputState>>,
    compose_recipients: Vec<(String, String)>,
    active_chat: Option<String>,
    pending_compose: Option<String>,
    pending_file_context: Option<FileContext>,
    file_context_from_tree: bool,
    pending_comment_ids: Vec<String>,
    compose_recipient: Option<String>,
    tree_scroll: UniformListScrollHandle,
    pending_reveal: Option<String>,
    tree_menu: Option<FileTreeMenu>,
}

#[derive(Clone)]
struct FileTreeMenu {
    path: String,
    position: Point<Pixels>,
}

struct FileToolbarAction {
    id: &'static str,
    icon: Glyph,
    label: &'static str,
    selected: bool,
    activate: fn(&mut Workbench, &mut Context<Workbench>),
}

#[derive(Clone)]
struct FileTab {
    id: String,
    path: String,
    external_id: Option<String>,
}

#[derive(Clone)]
struct HistoryEntry {
    hash: String,
    subject: String,
}

struct CreateDraft {
    parent: String,
    directory: bool,
    name: Entity<InputState>,
}

impl Default for FileWorkspaceState {
    fn default() -> Self {
        Self {
            preview_mode: false,
            tabs: Vec::new(),
            pinned: HashSet::new(),
            create: None,
            comment: None,
            comment_path: None,
            comment_anchor: None,
            history: Vec::new(),
            preview: None,
            preview_address: None,
            compose_recipients: Vec::new(),
            active_chat: None,
            pending_compose: None,
            pending_file_context: None,
            file_context_from_tree: false,
            pending_comment_ids: Vec::new(),
            compose_recipient: None,
            tree_scroll: UniformListScrollHandle::new(),
            pending_reveal: None,
            tree_menu: None,
        }
    }
}

impl FileWorkspaceState {
    pub(crate) fn set_compose_recipients(
        &mut self,
        mut recipients: Vec<(String, String)>,
        active_chat: Option<String>,
    ) {
        recipients.sort_by(|left, right| left.1.cmp(&right.1));
        self.compose_recipients = recipients;
        self.active_chat = active_chat.filter(|id| {
            self.compose_recipients
                .iter()
                .any(|(candidate, _)| candidate == id)
        });
        self.compose_recipient = self
            .active_chat
            .clone()
            .or_else(|| self.compose_recipients.first().map(|(id, _)| id.clone()));
        if self.pending_compose.is_some() && self.compose_recipients.is_empty() {
            self.pending_compose = None;
            self.pending_file_context = None;
            self.file_context_from_tree = false;
        }
    }
}

/// The file surface only offers rendered previews for formats the desktop can
/// render without an external viewer. Keeping this decision pure makes it
/// possible for callers to avoid presenting a Preview control that cannot act.
pub(crate) fn supports_preview(path: &str) -> bool {
    matches!(
        path.rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "md" | "mdx" | "htm" | "html"
    )
}

/// Match the desktop preview address field, which requires an absolute HTTP(S) URL.
pub(crate) fn development_preview_url(address: &str) -> Option<String> {
    let url = url::Url::parse(address.trim()).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.has_host()).then(|| url.to_string())
}

/// Match ExplorerView's path rule without letting an empty or rooted name
/// escape the workspace. Nested names deliberately remain valid because the
/// runtime creates their intermediate folders.
pub(crate) fn new_workspace_path(parent: &str, name: &str) -> Option<String> {
    let name = name.trim().replace('\\', "/");
    if name.contains(':')
        || name
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    Some(if parent.is_empty() {
        name.to_owned()
    } else {
        format!("{parent}/{name}")
    })
}

impl Workbench {
    /// Opens the retained filename finder without changing the explorer's
    /// folders, selection, or scroll position. Shell maps Ctrl+P here only
    /// when the Files sidebar owns the shortcut.
    pub fn focus_file_finder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_finder.open = true;
        self.file_finder
            .input
            .update(cx, |input, cx| input.focus(window, cx));
        self.queue_file_finder(cx);
        cx.notify();
    }

    fn close_file_finder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_finder.open = false;
        self.file_finder.debounce = None;
        self.sidebar_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn queue_file_finder(&mut self, cx: &mut Context<Self>) {
        self.file_finder.debounce = None;
        self.file_finder.revision += 1;
        let revision = self.file_finder.revision;
        let query = self.file_finder.input.read(cx).value().trim().to_owned();
        self.file_finder.selected = 0;
        if query.is_empty() {
            self.file_finder.phase = FileFinderPhase::Idle;
            cx.notify();
            return;
        }
        self.file_finder.phase = FileFinderPhase::Pending;
        let client = self.client.clone();
        let params = self.scope.params(serde_json::json!({}));
        self.file_finder.debounce = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let result = client
                .call::<FileList>("filesystem.files", params)
                .await
                .map_err(|error| error.to_string());
            let _ = weak.update(cx, |this, cx| {
                if revision != this.file_finder.revision || !this.file_finder.open {
                    return;
                }
                this.file_finder.phase = match result {
                    Ok(list) => FileFinderPhase::Results {
                        paths: filename_matches(list.paths, &query),
                        truncated: list.truncated,
                    },
                    Err(error) => FileFinderPhase::Error(error),
                };
                this.file_finder.selected = 0;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn move_file_finder_selection(
        &mut self,
        direction: i32,
        activate: bool,
        cx: &mut Context<Self>,
    ) {
        let FileFinderPhase::Results { paths, .. } = &self.file_finder.phase else {
            return;
        };
        let Some(last) = paths.len().checked_sub(1) else {
            return;
        };
        self.file_finder.selected =
            (self.file_finder.selected as i32 + direction).clamp(0, last as i32) as usize;
        self.file_finder
            .scroll
            .scroll_to_item(self.file_finder.selected);
        if activate {
            if let Some(path) = paths.get(self.file_finder.selected).cloned() {
                self.open_file(path, None, cx);
            }
        } else {
            cx.notify();
        }
    }

    fn move_tree_selection(&mut self, direction: i32, activate: bool, cx: &mut Context<Self>) {
        let rows = self.tree.rows();
        let Some(index) = (!rows.is_empty()).then(|| {
            self.tree
                .selected
                .as_ref()
                .and_then(|selected| rows.iter().position(|(_, entry)| entry.path == *selected))
                .unwrap_or(0)
        }) else {
            return;
        };
        let next = if activate {
            index
        } else {
            (index as i32 + direction).clamp(0, rows.len() as i32 - 1) as usize
        };
        let path = rows[next].1.path.clone();
        let directory = rows[next].1.directory();
        self.tree.selected = Some(path.clone());
        self.file_workspace
            .tree_scroll
            .scroll_to_item(next, ScrollStrategy::Center);
        if activate {
            if directory {
                self.toggle_dir(path, cx);
                return;
            }
            self.open_file(path, None, cx);
            return;
        }
        cx.notify();
    }

    pub(super) fn clear_comment_input(&mut self) {
        self.file_workspace.comment = None;
        self.file_workspace.comment_path = None;
        self.file_workspace.comment_anchor = None;
    }

    /// The Files header mirrors the desktop's compact 26px actions. The host
    /// provides the open-file event because it owns platform path picking and
    /// decides how an outside-workspace document is represented.
    pub(super) fn files_header(&self, header: Div, cx: &mut Context<Self>) -> Div {
        let selected = self.tree.selected.clone().unwrap_or_default();
        let new_file_parent = selected.clone();
        let new_folder_parent = selected;
        header
            .child(
                self.icon(
                    "open-external-file",
                    Glyph::ExternalLink,
                    self.t("Open file outside workspace…", "打开工作区外的文件…"),
                )
                .on_click(cx.listener(|this, _, window, cx| this.pick_external_file(window, cx))),
            )
            .child(
                self.icon("new-file", Glyph::FilePlus, self.t("New file", "新建文件"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.begin_create(new_file_parent.clone(), false, window, cx)
                    })),
            )
            .child(
                self.icon(
                    "new-folder",
                    Glyph::FolderPlus,
                    self.t("New folder", "新建文件夹"),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.begin_create(new_folder_parent.clone(), true, window, cx)
                })),
            )
            .child(
                self.icon("refresh-files", Glyph::RotateCw, self.t("Refresh", "刷新"))
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_tree(cx))),
            )
            .child(
                self.icon(
                    "collapse-all",
                    Glyph::ChevronsUpDown,
                    self.t("Collapse all", "全部折叠"),
                )
                .on_click(cx.listener(|this, _, _, cx| this.collapse_all_dirs(cx))),
            )
    }

    fn file_finder_ui(&self, cx: &mut Context<Self>) -> AnyElement {
        let tokens: mac::Tokens = (&self.theme).into();
        let phase = self.file_finder.phase.clone();
        let paths = match &phase {
            FileFinderPhase::Results { paths, .. } => paths.clone(),
            _ => Vec::new(),
        };
        let mut finder = column()
            .id("file-finder")
            .size_full()
            .p(px(8.))
            .gap(px(6.))
            .when(!self.panel_host, |el| el.bg(self.theme.panel))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => this.close_file_finder(window, cx),
                    "up" => this.move_file_finder_selection(-1, false, cx),
                    "down" => this.move_file_finder_selection(1, false, cx),
                    "enter" => this.move_file_finder_selection(0, true, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                line()
                    .gap(px(6.))
                    .child(
                        mac::field(tokens)
                            .flex_1()
                            .child(glyph(Glyph::Search))
                            .child(
                                Input::new(&self.file_finder.input)
                                    .appearance(false)
                                    .bordered(false)
                                    .flex_1()
                                    .min_w_0()
                                    .aria_label(self.t("Find file by name", "按文件名查找")),
                            ),
                    )
                    .child(
                        mac::button(
                            "close-file-finder",
                            self.t("Back to files (Esc)", "返回文件（Esc）"),
                            tokens,
                            mac::ButtonKind::Ghost,
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.close_file_finder(window, cx)),
                        ),
                    ),
            );
        let message = match phase {
            FileFinderPhase::Idle => self.t("Type a file name.", "输入文件名。").into(),
            FileFinderPhase::Pending => self.t("Finding files…", "正在查找文件…").into(),
            FileFinderPhase::Error(error) => error,
            FileFinderPhase::Results {
                paths,
                truncated: _,
            } if paths.is_empty() => self.t("No matching files.", "没有匹配的文件。").into(),
            FileFinderPhase::Results { paths, truncated } => {
                let base = if self.lang == Language::Chinese {
                    format!("{} 个文件", paths.len())
                } else {
                    format!("{} files", paths.len())
                };
                if truncated {
                    format!("{}{}", base, self.t(" · List truncated", " · 列表已截断"))
                } else {
                    base
                }
            }
        };
        finder = finder.child(self.note(message).my(px(0.)).mx(px(2.)));
        if !paths.is_empty() {
            let selected = self.file_finder.selected;
            finder = finder.child(
                column()
                    .id("file-finder-results")
                    .track_scroll(&self.file_finder.scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(paths.into_iter().enumerate().map(|(index, path)| {
                        let shown = path.clone();
                        self.row(format!("file-finder-result-{index}"))
                            .aria_label(path.clone())
                            .when(index == selected, |row| row.bg(self.theme.selected))
                            .child(div().min_w_0().truncate().child(shown))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.file_finder.selected = index;
                                this.open_file(path.clone(), None, cx);
                            }))
                    })),
            );
        }
        finder.into_any_element()
    }

    pub(super) fn files_tree_ui(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.file_finder.open {
            return self.file_finder_ui(cx);
        }
        let rows = self.tree.rows();
        let create = self.file_workspace.create.as_ref();
        if rows.is_empty() && create.is_none() {
            return self
                .note(if self.tree.children.contains_key("") {
                    self.t("This folder is empty.", "此文件夹为空。")
                } else {
                    self.t("Loading…", "正在加载…")
                })
                .into_any_element();
        }
        let entity = cx.entity();
        let root_owner = entity.clone();
        // `uniform_list` owns the scrolling viewport. Giving its parent a
        // competing scrollbar prevents it from receiving a usable height.
        // The right-panel body is a non-flex viewport. Make the tree claim
        // that viewport explicitly before assigning the virtual list its
        // remaining height. Without this, the list has no measured height and
        // only the Find file control is visible after root entries load.
        let tokens: mac::Tokens = (&self.theme).into();
        let mut tree = column()
            .size_full()
            .min_h_0()
            .p(px(6.))
            .when(!self.panel_host, |el| el.bg(self.theme.panel));
        let find_name = self.t("Find file by name", "按文件名查找");
        let find = mac::style_button(
            gpui_kit::base::Button::new("open-file-finder").accessibility_id("open-file-finder")
                .accessibility_label(find_name),
            tokens, mac::ButtonKind::Default,
        ).flex_1().min_w_0().justify_start()
            .child(glyph(Glyph::Search))
            .child(self.t("Find file", "查找文件"))
            .on_click(cx.listener(|this, _, window, cx| this.focus_file_finder(window, cx)));
        tree = tree.child(line().flex_none().child(find)
            .when(self.panel_host && self.panel_document_projection, |head| {
                head.child(self.explorer_toggle(cx))
            }));
        if let Some(draft) = create {
            tree = tree.child(self.create_row(draft, cx));
        }
        if self.file_workspace.file_context_from_tree {
            tree = tree.child(self.file_recipient_picker(cx));
        }
        let tree = tree.id("files-tree")
            .role(Role::Tree)
            .aria_label(self.t("Files", "文件"))
            .on_key_down(cx.listener(move |_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.control && event.keystroke.key == "p" {
                    root_owner.update(cx, |this, cx| this.focus_file_finder(window, cx));
                    cx.stop_propagation();
                    return;
                }
                let (direction, activate) = match event.keystroke.key.as_str() {
                    "up" => (-1, false),
                    "down" => (1, false),
                    "enter" | "space" => (0, true),
                    _ => return,
                };
                root_owner.update(cx, |this, cx| {
                    this.move_tree_selection(direction, activate, cx)
                });
                cx.stop_propagation();
            }))
            .child(
                div().flex_1().min_h_0().child(
                    uniform_list("explorer-tree", rows.len(), move |range, window, cx| {
                    let this = entity.read(cx);
                    range
                        .map(|n| {
                            let (depth, entry) = &rows[n];
                            let dir = entry.directory();
                            let path = entry.path.clone();
                            let icon = if !dir {
                                Glyph::File
                            } else if this.tree.expanded.contains(&path) {
                                Glyph::FolderOpen
                            } else {
                                Glyph::Folder
                            };
                            let chevron = if this.tree.expanded.contains(&path) {
                                Glyph::ChevronDown
                            } else {
                                Glyph::ChevronRight
                            };
                            let owner = entity.clone();
                            let key_owner = owner.clone();
                            let double_click_owner = owner.clone();
                            let double_click_path = path.clone();
                            let context_owner = owner.clone();
                            let context_path = path.clone();
                            let change_letter = this.status.as_ref().and_then(|status| {
                                status.changes.iter().find(|change| change.path == path).map(|change| {
                                    let letter = if !matches!(change.worktree_status.as_str(), " " | "?") {
                                        change.worktree_status.clone()
                                    } else if !matches!(change.index_status.as_str(), " " | "?") {
                                        change.index_status.clone()
                                    } else if change.untracked {
                                        "U".to_owned()
                                    } else {
                                        String::new()
                                    };
                                    (letter, change.untracked)
                                })
                            });
                            this.row(format!("entry/{path}"))
                                .role(Role::TreeItem)
                                .aria_label(if dir {
                                    format!(
                                        "{} {}",
                                        entry.name,
                                        if this.tree.expanded.contains(&path) {
                                            this.t("expanded", "已展开")
                                        } else {
                                            this.t("collapsed", "已折叠")
                                        }
                                    )
                                } else {
                                    entry.name.clone()
                                })
                                .aria_level(*depth + 1)
                                .gap(px(9.))
                                .when(dir, |row| {
                                    row.aria_expanded(this.tree.expanded.contains(&path))
                                })
                                .when(this.tree.selected.as_deref() == Some(&path), |row| {
                                    row.bg(this.theme.selected)
                                })
                                .pl(px(8. + *depth as f32 * 14.))
                                .child(
                                    div()
                                        .w(px(12.))
                                        .when(dir, |cell| cell.child(glyph(chevron))),
                                )
                                .child(if dir {
                                    glyph(icon).relative().top(px(2.5)).into_any_element()
                                } else {
                                    crate::icons::optical::file_row_icon(
                                        &path,
                                        &entry.name,
                                        &this.theme,
                                        px(-1.),
                                        window,
                                    )
                                })
                                .child(div().flex_1().min_w_0().truncate().child(entry.name.clone()))
                                .children(change_letter.map(|(letter, untracked)| {
                                    div()
                                        .w(px(16.))
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if untracked { this.theme.success } else { this.theme.warning })
                                        .child(letter)
                                }))
                                .when(
                                    this.drafts
                                        .contains_key(&(this.scope.clone(), path.clone())),
                                    |row| row.child("●"),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    move |event: &MouseDownEvent, _, cx| {
                                        if !dir && event.click_count == 2 {
                                            double_click_owner.update(cx, |this, cx| {
                                                if this.sidebar_list {
                                                    this.select_sidebar_file(
                                                        double_click_path.clone(),
                                                        None,
                                                        true,
                                                        cx,
                                                    );
                                                } else {
                                                    // Keep the editor's document alive and tell a
                                                    // panel host to turn its preview into a pinned
                                                    // surface. This is intentionally add-only.
                                                    this.open_file(double_click_path.clone(), None, cx);
                                                    if this.panel_host {
                                                        cx.emit(crate::WorkbenchEvent::PreviewContentFile {
                                                            path: double_click_path.clone(),
                                                            location: None,
                                                            pin: true,
                                                        });
                                                    }
                                                }
                                            });
                                        }
                                    },
                                )
                                .on_mouse_down(
                                    MouseButton::Right,
                                    move |event: &MouseDownEvent, _, cx| {
                                        if !dir {
                                            context_owner.update(cx, |this, cx| {
                                                this.file_workspace.tree_menu = Some(FileTreeMenu {
                                                    path: context_path.clone(),
                                                    position: event.position,
                                                });
                                                cx.notify();
                                            });
                                        }
                                    },
                                )
                                .on_click(move |_, _, cx| {
                                    key_owner.update(cx, |this, cx| {
                                        if dir {
                                            this.toggle_dir(path.clone(), cx)
                                        } else {
                                            this.open_file(path.clone(), None, cx)
                                        }
                                    })
                                })
                                .on_key_down(
                                    move |event: &KeyDownEvent, _: &mut Window, cx: &mut App| {
                                        let key = event.keystroke.key.as_str();
                                        let (direction, activate) = match key {
                                            "up" => (-1, false),
                                            "down" => (1, false),
                                            "enter" | "space" => (0, true),
                                            _ => return,
                                        };
                                        owner.update(cx, |this, cx| {
                                            this.move_tree_selection(direction, activate, cx)
                                        });
                                        cx.stop_propagation();
                                    },
                                )
                        })
                        .collect()
                })
                    .track_scroll(&self.file_workspace.tree_scroll)
                    .size_full(),
                ),
            )
            ;
        let mut root = div().size_full().relative().child(tree);
        if let Some(menu) = self.file_workspace.tree_menu.clone() {
            root = root.child(self.file_tree_menu(menu, cx));
        }
        root.into_any_element()
    }

    fn file_tree_menu(&self, menu: FileTreeMenu, cx: &mut Context<Self>) -> AnyElement {
        let tokens: mac::Tokens = (&self.theme).into();
        let path = menu.path.clone();
        let open_path = path.clone();
        let copy_path = std::path::Path::new(&path)
            .is_absolute()
            .then_some(path.clone())
            .or_else(|| {
                self.scope
                    .worktree_path
                    .as_ref()
                    .map(|root| {
                        std::path::Path::new(root)
                            .join(&path)
                            .to_string_lossy()
                            .to_string()
                    })
                    .or_else(|| {
                        self.project_root
                            .as_ref()
                            .map(|root| root.join(&path).to_string_lossy().to_string())
                    })
            })
            .unwrap_or_else(|| path.clone());
        let reveal_path = path.clone();
        let context_path = path.clone();
        let has_recipient = !self.file_workspace.compose_recipients.is_empty();
        let open = self.t("Open", "打开");
        let copy = self.t("Copy path", "复制路径");
        let reveal = self.t("Show in folder", "在文件夹中显示");
        let add_context = self.t("Add to chat", "添加到对话");
        let title = path.rsplit('/').next().unwrap_or(&path).to_owned();
        div()
            .id("file-tree-menu-scrim")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.file_workspace.tree_menu = None;
                    cx.notify();
                }),
            )
            .child(deferred(
                mac::context_menu(menu.position)
                    .child(
                        mac::menu(tokens)
                            .id("file-tree-context-menu")
                            .accessibility_id("file-tree-context-menu")
                            .role(Role::Menu)
                            .aria_label(self.t("File actions", "文件操作"))
                            .w(px(224.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(mac::menu_header(title, tokens))
                            .child(
                                mac::menu_item("file-menu-open", open, tokens, false, false)
                                    .child(glyph(Glyph::File))
                                    .child(open)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.file_workspace.tree_menu = None;
                                        this.open_file(open_path.clone(), None, cx);
                                    })),
                            )
                            .child(
                                mac::menu_item("file-menu-copy-path", copy, tokens, false, false)
                                    .child(glyph(Glyph::Copy))
                                    .child(copy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_path.clone(),
                                        ));
                                        this.file_workspace.tree_menu = None;
                                        cx.notify();
                                    })),
                            )
                            .child(mac::separator(tokens))
                            .child(
                                mac::menu_item("file-menu-reveal", reveal, tokens, false, false)
                                    .child(glyph(Glyph::FolderOpen))
                                    .child(reveal)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.file_workspace.tree_menu = None;
                                    this.reveal_workspace_file(&reveal_path, cx);
                                    })),
                            )
                            .child(
                                mac::menu_item(
                                    "file-menu-add-context",
                                    add_context,
                                    tokens,
                                    false,
                                    !has_recipient,
                                )
                                .child(glyph(Glyph::MessageSquareText))
                                .child(add_context)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.file_workspace.tree_menu = None;
                                        this.begin_whole_file_context(context_path.clone(), cx);
                                    },
                                )),
                            ),
                    ),
            ))
            .into_any_element()
    }

    fn explorer_toggle(&self, cx: &mut Context<Self>) -> gpui_kit::base::Button {
        let (label, icon) = if self.panel_explorer_collapsed {
            (self.t("Show file explorer", "显示文件资源管理器"), Glyph::ChevronRight)
        } else {
            (self.t("Hide file explorer", "隐藏文件资源管理器"), Glyph::ChevronLeft)
        };
        mac::icon_button("panel-files-collapse", label, (&self.theme).into(), glyph(icon))
            .accessibility_id("panel-files-collapse")
            .on_click(cx.listener(|this, _, _, cx| {
                this.panel_explorer_collapsed = !this.panel_explorer_collapsed;
                this.panel_explorer_drag = None;
                cx.notify();
            }))
    }

    /// The workspace toolbar is intentionally separate from the persistent
    /// explorer header. A file therefore closes as a document, never as the
    /// Files side bar itself.
    pub(super) fn file_workspace_toolbar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(target) = &self.target else {
            return div().into_any_element();
        };
        let path = target.path().to_owned();
        let previewable = supports_preview(&path);
        let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned();
        let full_path = path.clone();
        let tokens: mac::Tokens = (&self.theme).into();
        let is_workspace_file = matches!(target, Target::File(_));
        let pinned = self.file_workspace.pinned.contains(&path);
        let available = self.panel_explorer_available_width;
        let mut width = f32::from(window.viewport_size().width);
        if self.panel_host && self.panel_document_projection && available > 0. {
            width = available;
            if !self.panel_explorer_collapsed {
                width -= responsive_explorer_width(self.panel_explorer_width, available);
            }
        }
        let compact = width < if previewable { 470. } else { 360. };
        let secondary = [
            is_workspace_file.then_some(FileToolbarAction {
                id: "file-history",
                icon: Glyph::Clock,
                label: self.t("File history", "文件历史"),
                selected: false,
                activate: Self::load_file_history,
            }),
            is_workspace_file.then_some(FileToolbarAction {
                id: "pin-document",
                icon: Glyph::Bookmark,
                label: if pinned {
                    self.t("Remove from Plans & docs", "从计划与文档中移除")
                } else {
                    self.t("Add to Plans & docs", "添加到计划与文档")
                },
                selected: pinned,
                activate: Self::pin_current_document,
            }),
            Some(FileToolbarAction {
                id: "comment-file",
                icon: Glyph::MessageSquareText,
                label: self.t("Comment…", "评论…"),
                selected: false,
                activate: Self::begin_file_comment,
            }),
            Some(FileToolbarAction {
                id: "reveal-source-control",
                icon: Glyph::Folder,
                label: self.t("Reveal in Windows Explorer", "在资源管理器中显示"),
                selected: false,
                activate: Self::reveal_file_in_system,
            }),
        ];
        let mut toolbar = line()
            .min_h(px(38.))
            .flex_wrap()
            .pt(px(5.))
            .pb(px(3.))
            .flex_shrink_0()
            .pl(px(12.))
            .pr(px(6.))
            .gap(px(2.))
            .border_b_1()
            .border_color(self.theme.border)
            .bg(self.theme.background)
            .when(self.panel_host && self.panel_document_projection && self.panel_explorer_collapsed, |bar| {
                bar.child(self.explorer_toggle(cx))
            })
            .child(
                div()
                    .id("file-path-label")
                    .flex_1()
                    .min_w(px(60.))
                    .truncate()
                    .font_family(self.theme.ui_font.clone())
                    .tooltip(move |_, cx| mac::tip(full_path.clone(), tokens, cx))
                    .child(name),
            )
            .when(previewable, |bar| {
                bar.child(
                    mac::segment_track((&self.theme).into())
                        .child(
                            mac::segment(
                                "file-source",
                                self.t("Source", "源代码"),
                                (&self.theme).into(),
                                !self.file_workspace.preview_mode,
                            )
                            .w(px(52.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.file_workspace.preview_mode = false;
                                cx.notify()
                            })),
                        )
                        .child(
                            mac::segment(
                                "file-preview",
                                self.t("Preview", "预览"),
                                (&self.theme).into(),
                                self.file_workspace.preview_mode,
                            )
                            .w(px(41.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.file_workspace.preview_mode = true;
                                cx.notify()
                            })),
                        ),
                )
            });
        if compact {
            let owner = cx.entity().downgrade();
            let label = self.t("More file actions", "更多文件操作");
            toolbar = toolbar.child(
                Popover::new(SharedString::from(format!("file-actions-{path}")))
                    .anchor(Anchor::TopRight)
                    .offset(px(4.))
                    .flex_none()
                    .trigger_with(move |open, _, _| {
                        mac::menu_trigger(
                            mac::icon_button("file-actions-more", label, tokens, glyph(Glyph::Ellipsis)),
                            open,
                        )
                        .into_any_element()
                    })
                    .content(move |_, _, cx| {
                        mac::menu(tokens)
                            .id("file-actions-menu")
                            .accessibility_id("file-actions-menu")
                            .role(Role::Menu)
                            .aria_label(label)
                            .w(px(248.))
                            .children(secondary.into_iter().flatten().map(|action| {
                                let owner = owner.clone();
                                mac::menu_item(action.id, action.label, tokens, false, false)
                                    .child(div().flex_1().truncate().child(action.label))
                                    .child(mac::check(action.selected))
                                    .on_click(cx.listener(move |popover, _, window, cx| {
                                        popover.dismiss(window, cx);
                                        let _ = owner.update(cx, action.activate);
                                    }))
                            }))
                    }),
            );
        } else {
            toolbar = toolbar.children(secondary.into_iter().flatten().map(|action| {
                self.icon(action.id, action.icon, action.label)
                    .h(px(26.))
                    .selected(action.selected)
                    .when(action.id == "comment-file", |button| button.tooltip(self.t(
                        "Comment on the selection, or on the whole file if nothing is selected",
                        "评论：选中了内容就评论选区，否则评论整个文件",
                    )))
                    .on_click(cx.listener(move |this, _, _, cx| (action.activate)(this, cx)))
            }));
        }
        toolbar
            .child(
                self.icon(
                    "send-file-agent",
                    Glyph::Send,
                    self.t("Send to agent", "发送到当前会话"),
                )
                .tooltip(self.t(
                    "Send to the active conversation (Ctrl+L sends selected lines)",
                    "发送到当前会话（Ctrl+L 发送选中行）",
                ))
                .h(px(26.))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.begin_file_context(cx);
                })),
            )
            .when(
                matches!(&self.detail, Detail::Text(buffer) if !buffer.readonly && self.dirty(cx)),
                |bar| {
                    bar.child(
                        self.text_button("save-file", self.t("Save", "保存"))
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    )
                },
            )
            .into_any_element()
    }

    fn pin_current_document(&mut self, cx: &mut Context<Self>) {
        if let Some(Target::File(path)) = &self.target {
            self.toggle_document_pin(path.clone(), cx);
        }
    }

    fn begin_file_comment(&mut self, cx: &mut Context<Self>) {
        self.file_workspace.comment_path = self.target.as_ref().map(|target| target.path().to_owned());
        self.file_workspace.comment_anchor = if self.file_workspace.preview_mode {
            self.file_workspace
                .preview
                .as_ref()
                .map(|(_, _, view)| view.read(cx).selected_text())
                .filter(|text| !text.is_empty())
                .map(CommentAnchor::Selection)
        } else {
            self.selected_file_anchor(cx)
                .map(|(text, from, to)| CommentAnchor::Lines(text, from, to))
        };
        cx.notify();
    }

    /// A full editor projection for the session workspace. Shell places this
    /// beside chat while the narrow panel keeps navigation and other tools.
    pub fn workspace_body(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !matches!(
            self.target,
            Some(Target::File(_) | Target::External { .. } | Target::Commit { .. })
        ) {
            return None;
        }
        self.prepare_editor(window, cx);
        self.ensure_file_tab();
        Some(
            column()
                .size_full()
                .bg(self.theme.background)
                .child(self.file_workspace_toolbar(window, cx))
                .child(self.file_comment_form(window, cx))
                .child(self.pending_file_comments(cx))
                .when(!self.file_workspace.file_context_from_tree, |workspace| {
                    workspace.child(self.file_recipient_picker(cx))
                })
                .child(self.file_history_ui(cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .child(self.file_workspace_body(cx)),
                )
                .child(self.preview_address_footer(window, cx))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    let key = &event.keystroke;
                    if key.modifiers.control
                        && key.key == "s"
                        && matches!(this.detail, Detail::Text(_))
                    {
                        this.save(cx);
                        cx.stop_propagation();
                    } else if key.modifiers.control
                        && key.key == "l"
                        && this.file_workspace.comment_path.is_none()
                    {
                        this.begin_file_context(cx);
                        cx.stop_propagation();
                    }
                }))
                .into_any_element(),
        )
    }

    pub(super) fn file_workspace_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let typography = mac::Typography::current(cx);
        let code_font = typography.code_font();
        let code_size = typography.code_size();
        if self.file_workspace.preview_mode {
            if let Detail::Text(buffer) = &self.detail {
                let path = self.target.as_ref().map(Target::path).unwrap_or_default();
                if supports_preview(path) {
                    let content = buffer.state.read(cx).text().to_string();
                    let fresh = self.file_workspace.preview.as_ref().map_or(
                        true,
                        |(cached_path, cached_content, _)| {
                            cached_path != path || cached_content != &content
                        },
                    );
                    if fresh {
                        self.file_workspace.preview = Some((
                            path.to_owned(),
                            content.clone(),
                            cx.new(|cx| {
                                let html = path.rsplit('.').next().is_some_and(|ext| {
                                    ext.eq_ignore_ascii_case("htm")
                                        || ext.eq_ignore_ascii_case("html")
                                });
                                if html {
                                    TextViewState::html(&content, cx)
                                } else {
                                    TextViewState::markdown(&content, cx)
                                }
                                .selectable(true)
                            }),
                        ));
                    }
                    let markdown = self.file_workspace.preview.as_ref().unwrap().2.clone();
                    return div()
                        .id("file-markdown-preview")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(24.))
                        // Document previews use the editor surface. The panel
                        // surface is intentionally tinted in light mode, but
                        // the desktop preview remains white.
                        .bg(self.theme.background)
                        .text_color(self.theme.text)
                        .text_size(px(13.))
                        .line_height(px(21.))
                        .child(
                            TextView::new(&markdown)
                                .style(
                                    TextViewStyle::default()
                                        .paragraph_gap(rems(0.65))
                                        .code_block(
                                            StyleRefinement::default()
                                                .rounded(px(6.))
                                                .border_0()
                                                .bg(self.theme.hover)
                                                .p(px(12.))
                                                .font(code_font)
                                                .text_size(code_size)
                                                .line_height(relative(1.6)),
                                        )
                                        .inline_code(HighlightStyle {
                                            background_color: Some(self.theme.hover),
                                            ..Default::default()
                                        })
                                        .table({
                                            let mut style =
                                                StyleRefinement::default().rounded(px(0.));
                                            style.overflow.x = Some(Overflow::Scroll);
                                            style
                                        })
                                        .table_head(
                                            StyleRefinement::default()
                                                .bg(self.theme.background)
                                                .font_weight(FontWeight::BOLD),
                                        )
                                        .table_cell(
                                            StyleRefinement::default()
                                                .px(px(10.))
                                                .py(px(6.))
                                                .text_size(px(13.)),
                                        )
                                        .heading_font_size(|level, _| {
                                            px(match level {
                                                1 => 26.,
                                                2 => 19.5,
                                                3 => 15.25,
                                                _ => 13.,
                                            })
                                        }),
                                )
                                .selectable(true)
                                .code_block_actions(|_, _, _| div()),
                        )
                        .into_any_element();
                }
            }
            // A document can reach this projection before its asynchronous
            // buffer. Keep the requested README preview mode until a loaded
            // text buffer proves the format cannot be previewed.
            if matches!(self.detail, Detail::Text(_)) {
                self.file_workspace.preview_mode = false;
            }
        }
        self.detail_ui(cx)
    }

    fn preview_address_footer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let eligible = self.file_workspace.preview_mode
            && matches!(self.target, Some(Target::File(_)))
            && self
                .target
                .as_ref()
                .is_some_and(|target| supports_preview(target.path()));
        if !eligible {
            return div().into_any_element();
        }
        if self.file_workspace.preview_address.is_none() {
            self.file_workspace.preview_address =
                Some(cx.new(|cx| InputState::new(window, cx).placeholder("http://localhost:3000")));
        }
        let address = self
            .file_workspace
            .preview_address
            .as_ref()
            .unwrap()
            .clone();
        line()
            .h(px(38.))
            .flex_shrink_0()
            .p(px(6.))
            .gap(px(6.))
            .border_t_1()
            .border_color(self.theme.border)
            .child(
                mac::field((&self.theme).into()).flex_1().child(
                    Input::new(&address)
                        .appearance(false)
                        .bordered(false)
                        .flex_1()
                        .min_w_0()
                        .aria_label(self.t("Development preview address", "开发服务地址")),
                ),
            )
            .child(
                mac::button(
                    "preview-address",
                    self.t("Preview address", "预览地址"),
                    (&self.theme).into(),
                    mac::ButtonKind::Default,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(url) = development_preview_url(&address.read(cx).value()) {
                        this.issue = None;
                        cx.emit(WorkbenchEvent::PreviewAddress(url));
                    } else {
                        this.issue = Some(
                            this.t(
                                "Use an HTTP or HTTPS address.",
                                "请输入 HTTP 或 HTTPS 地址。",
                            )
                            .to_owned(),
                        );
                        cx.notify();
                    }
                })),
            )
            .into_any_element()
    }

    fn ensure_file_tab(&mut self) {
        let Some((id, path, external_id)) = self.target.as_ref().and_then(|target| match target {
            Target::File(path) => Some((path.clone(), path.clone(), None)),
            Target::External { id, path } => Some((id.clone(), path.clone(), Some(id.clone()))),
            _ => None,
        }) else {
            return;
        };
        if !self.file_workspace.tabs.iter().any(|tab| tab.id == id) {
            self.file_workspace.tabs.push(FileTab {
                id,
                path,
                external_id,
            });
        }
    }

    pub fn workspace_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.file_workspace.tabs.is_empty() {
            return None;
        }
        let active_id = self.target.as_ref().and_then(|target| match target {
            Target::File(path) => Some(path.as_str()),
            Target::External { id, .. } => Some(id.as_str()),
            _ => None,
        });
        let mut tabs = line()
            .h(px(34.))
            .flex_shrink_0()
            .px(px(8.))
            .gap(px(2.))
            .border_b_1()
            .border_color(self.theme.border)
            .bg(self.theme.panel);
        for tab in &self.file_workspace.tabs {
            let tab = tab.clone();
            let label = tab.path.rsplit('/').next().unwrap_or(&tab.path).to_owned();
            let close_id = tab.id.clone();
            tabs = tabs.child(
                line()
                    .gap(px(0.))
                    .child(
                        self.text_button(format!("file-tab/{}", tab.id), label)
                            .h(px(28.))
                            .selected(active_id == Some(tab.id.as_str()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(id) = tab.external_id.clone() {
                                    this.open_external_id(id, tab.path.clone(), cx)
                                } else {
                                    this.open_file(tab.path.clone(), None, cx)
                                }
                            })),
                    )
                    .child(
                        self.icon(
                            format!("file-tab-close/{close_id}"),
                            Glyph::X,
                            self.t("Close file", "关闭文件"),
                        )
                        .w(px(28.))
                        .h(px(28.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_file_tab(close_id.clone(), cx)
                        })),
                    ),
            );
        }
        Some(tabs.into_any_element())
    }

    fn file_comment_form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(_path) = self.file_workspace.comment_path.clone() else {
            return div().into_any_element();
        };
        if self.file_workspace.comment.is_none() {
            let comment = cx.new(|cx| {
                TextareaState::new(window, cx).rows(2).placeholder(self.t(
                    "What should the agent do here?",
                    "希望 Agent 在这里怎么改？",
                ))
            });
            let subscription = cx.subscribe(&comment, |this, _, event: &InputEvent, cx| {
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: true,
                        ..
                    }
                ) {
                    this.send_file_comment(cx);
                }
            });
            self._subscriptions.push(subscription);
            comment.update(cx, |input, cx| input.focus(window, cx));
            self.file_workspace.comment = Some(comment);
        }
        let comment = self.file_workspace.comment.as_ref().unwrap().clone();
        line()
            .p(px(8.))
            .gap(px(6.))
            .border_b_1()
            .border_color(self.theme.border)
            .child(
                div().flex_1().min_w_0().child(
                    Textarea::new(&comment)
                        .aria_label(self.t("Comment for the agent", "给 Agent 的评论"))
                        .appearance(false)
                        .bordered(true)
                        .text_size(px(13.)),
                ),
            )
            .child(
                self.text_button("save-file-comment", self.t("Add comment", "添加评论"))
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.send_file_comment(cx))),
            )
            .child(
                self.icon("cancel-file-comment", Glyph::X, self.t("Cancel", "取消"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clear_comment_input();
                        cx.notify()
                    })),
            )
            .into_any_element()
    }

    fn send_file_comment(&mut self, cx: &mut Context<Self>) {
        let (Some(path), Some(comment)) = (
            self.file_workspace.comment_path.clone(),
            self.file_workspace.comment.clone(),
        ) else {
            return;
        };
        let body = comment.read(cx).value().trim().to_owned();
        self.save_file_comment(path, body, self.file_workspace.comment_anchor.clone(), cx);
    }

    fn selected_file_anchor(&self, cx: &App) -> Option<(String, u32, u32)> {
        if self.file_workspace.preview_mode {
            let (_, source, view) = self.file_workspace.preview.as_ref()?;
            let view = view.read(cx);
            let range = view.selected_source_range()?;
            let selected = source.get(range.clone())?;
            if selected.is_empty() {
                return None;
            }
            let start = 1 + source[..range.start]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count() as u32;
            let end = start
                + selected
                    .strip_suffix('\n')
                    .unwrap_or(selected)
                    .bytes()
                    .filter(|byte| *byte == b'\n')
                    .count() as u32;
            return Some((view.selected_text(), start, end));
        }
        match &self.detail {
            Detail::Text(buffer) => {
                let state = buffer.state.read(cx);
                let range = state.selected_range();
                (!range.is_empty()).then(|| {
                    let text = state.text();
                    let selected = text.slice(range.clone()).to_string();
                    let before = text.slice(0..range.start).to_string();
                    let start_line =
                        before.bytes().filter(|byte| *byte == b'\n').count() as u32 + 1;
                    let selected_breaks =
                        selected.bytes().filter(|byte| *byte == b'\n').count() as u32;
                    let end_line = start_line
                        + selected_breaks.saturating_sub(selected.ends_with('\n') as u32);
                    (selected, start_line, end_line)
                })
            }
            _ => None,
        }
    }

    fn pending_file_comments(&self, cx: &mut Context<Self>) -> AnyElement {
        let comments = self.file_comments.comments.clone();
        if comments.is_empty() {
            return div().into_any_element();
        }
        let ids = comments
            .iter()
            .map(|comment| comment.id.clone())
            .collect::<Vec<_>>();
        let mut list = column()
            .p(px(8.))
            .gap(px(5.))
            .border_b_1()
            .border_color(self.theme.border)
            .bg(self.theme.panel)
            .child(
                line()
                    .child(div().flex_1().child(if self.lang == Language::Chinese {
                        format!("{} 条待发送评论", comments.len())
                    } else {
                        format!(
                            "{} pending comment{}",
                            comments.len(),
                            if comments.len() == 1 { "" } else { "s" }
                        )
                    }))
                    .child(
                        self.text_button(
                            "send-pending-comments",
                            self.t("Add to message", "加入消息"),
                        )
                        .disabled(self.busy || self.file_workspace.compose_recipients.is_empty())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.begin_pending_comments_compose(ids.clone(), cx)
                        })),
                    ),
            );
        for comment in comments {
            let id = comment.id.clone();
            let target = if let (Some(start), Some(end)) = (comment.start_line, comment.end_line) {
                if start == end {
                    format!("line {start}")
                } else {
                    format!("lines {start}-{end}")
                }
            } else if comment.excerpt.is_empty() {
                self.t("whole file", "整个文件").to_owned()
            } else {
                self.t("selection", "选中内容").to_owned()
            };
            list = list.child(
                line()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(format!("{} · {} — {}", comment.path, target, comment.body)),
                    )
                    .child(
                        self.icon(
                            SharedString::from(format!("delete-file-comment/{}", comment.id)),
                            Glyph::X,
                            self.t("Delete comment", "删除评论"),
                        )
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.delete_file_comment(id.clone(), cx)
                        })),
                    ),
            );
        }
        list.into_any_element()
    }

    fn begin_pending_comments_compose(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let comments = self
            .file_comments
            .comments
            .iter()
            .filter(|comment| ids.contains(&comment.id))
            .collect::<Vec<_>>();
        if comments.is_empty() {
            return;
        }
        if self.file_workspace.compose_recipients.is_empty() {
            self.issue = Some(
                self.t(
                    "No chat session is available to receive these comments.",
                    "没有可接收这些评论的聊天会话。",
                )
                .to_owned(),
            );
            cx.notify();
            return;
        }
        let heading = self.t("Review comments:", "审查意见：");
        let text = comments
            .iter()
            .map(|comment| {
                let target =
                    if let (Some(start), Some(end)) = (comment.start_line, comment.end_line) {
                        if start == end {
                            format!("line {start}")
                        } else {
                            format!("lines {start}-{end}")
                        }
                    } else if comment.excerpt.is_empty() {
                        self.t("whole file", "整个文件").to_owned()
                    } else {
                        self.t("selection", "选中内容").to_owned()
                    };
                let quote =
                    (!comment.excerpt.is_empty()).then(|| format!("\n  > {}", comment.excerpt));
                format!(
                    "- `{}` ({target}) — {}{}",
                    comment.path,
                    comment.body,
                    quote.unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.file_workspace.file_context_from_tree = false;
        self.file_workspace.pending_file_context = None;
        self.file_workspace.pending_comment_ids = ids;
        self.file_workspace.pending_compose = Some(format!("{heading}\n{text}"));
        cx.notify();
    }

    fn file_recipient_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(_text) = self.file_workspace.pending_compose.as_ref() else {
            return div().into_any_element();
        };
        let selected = self
            .file_workspace
            .compose_recipient
            .clone()
            .unwrap_or_default();
        let label = self
            .file_workspace
            .compose_recipients
            .iter()
            .find(|(id, _)| id == &selected)
            .map(|(_, label)| label.clone())
            .unwrap_or_default();
        let options = self.file_workspace.compose_recipients.clone();
        let owner = cx.weak_entity();
        column()
            .id("file-recipient-picker")
            .accessibility_id("file-recipient-picker")
            .role(Role::Group)
            .aria_label(self.t("Send file context to", "将文件上下文发送到"))
            .p(px(8.))
            .gap(px(4.))
            .border_b_1()
            .border_color(self.theme.border)
            .bg(self.theme.panel)
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(self.theme.muted)
                    .child(self.t("Send file context to", "将文件上下文发送到")),
            )
            .child({
                use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
                self.text_button("file-recipient", label)
                    .w_full()
                    .h(px(24.))
                    .justify_between()
                    .border_1()
                    .border_color(self.theme.border)
                    .rounded(px(6.))
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _, _| {
                        for (id, name) in &options {
                            let id = id.clone();
                            let owner = owner.clone();
                            menu = menu.item(
                                PopupMenuItem::new(name.clone())
                                    .checked(id == selected)
                                    .on_click(move |_, _, cx| {
                                        let _ = owner.update(cx, |this, cx| {
                                            this.file_workspace.compose_recipient =
                                                Some(id.clone());
                                            cx.notify()
                                        });
                                    }),
                            );
                        }
                        menu.scrollable(true)
                    })
            })
            .child(
                line()
                    .gap(px(6.))
                    .child(
                        self.text_button(
                            "confirm-file-context",
                            self.t("Add context", "添加上下文"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(id) = this.file_workspace.compose_recipient.clone() {
                                this.confirm_file_compose(id, cx)
                            }
                        })),
                    )
                    .child(
                        self.icon("cancel-file-recipient", Glyph::X, self.t("Cancel", "取消"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.file_workspace.pending_compose = None;
                                this.file_workspace.pending_file_context = None;
                                this.file_workspace.file_context_from_tree = false;
                                cx.notify()
                            })),
                    ),
            )
            .into_any_element()
    }

    fn confirm_file_compose(&mut self, session_id: String, cx: &mut Context<Self>) {
        let Some(text) = self.file_workspace.pending_compose.take() else {
            return;
        };
        self.file_workspace.file_context_from_tree = false;
        if let Some(context) = self.file_workspace.pending_file_context.take() {
            cx.emit(WorkbenchEvent::AttachFileContext {
                session_id,
                context,
            });
            cx.notify();
            return;
        }
        let comment_ids = std::mem::take(&mut self.file_workspace.pending_comment_ids);
        self.file_workspace.comment = None;
        self.file_workspace.comment_path = None;
        cx.emit(WorkbenchEvent::Compose { session_id, text });
        for id in comment_ids {
            self.delete_file_comment(id, cx);
        }
        cx.notify();
    }

    fn begin_file_context(&mut self, cx: &mut Context<Self>) {
        if self.file_workspace.compose_recipients.is_empty() {
            self.issue = Some(
                self.t(
                    "No chat session is available to receive this file.",
                    "没有可接收此文件的聊天会话。",
                )
                .to_owned(),
            );
            cx.notify();
            return;
        }
        let Some(target) = self.target.as_ref() else {
            return;
        };
        let selection = self.selected_file_anchor(cx);
        let (start_line, end_line) = selection
            .as_ref()
            .map(|(_, start, end)| (Some(*start), Some(*end)))
            .unwrap_or((None, None));
        let external = matches!(target, Target::External { .. });
        let quote = external
            .then(|| {
                if self.file_workspace.preview_mode {
                    self.file_workspace
                        .preview
                        .as_ref()
                        .map(|(_, _, view)| view.read(cx).selected_text())
                } else {
                    selection.as_ref().map(|(text, _, _)| text.clone())
                }
            })
            .flatten();
        let Some(context) = FileContext::new(
            target.path().to_owned(),
            start_line,
            end_line,
            external,
            quote,
        ) else {
            return;
        };
        self.file_workspace.pending_comment_ids.clear();
        self.file_workspace.file_context_from_tree = false;
        self.file_workspace.pending_file_context = Some(context);
        self.file_workspace.pending_compose = Some(String::new());
        cx.notify();
    }

    /// Attach a tree-menu file without relying on the editor target. Panel and
    /// sidebar hosts intentionally keep that target elsewhere, so opening the
    /// document first could attach a previously selected file (or nothing).
    fn begin_whole_file_context(&mut self, path: String, cx: &mut Context<Self>) {
        if self.file_workspace.compose_recipients.is_empty() {
            self.issue = Some(
                self.t(
                    "No chat session is available to receive this file.",
                    "没有可接收此文件的聊天会话。",
                )
                .to_owned(),
            );
            cx.notify();
            return;
        }
        let Some(context) = FileContext::new(path, None, None, false, None) else {
            return;
        };
        self.file_workspace.pending_comment_ids.clear();
        self.file_workspace.file_context_from_tree = true;
        self.file_workspace.pending_file_context = Some(context);
        self.file_workspace.pending_compose = Some(String::new());
        cx.notify();
    }

    fn reveal_file_in_system(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.target.as_ref() else {
            return;
        };
        let location = match target {
            Target::External { path, .. } => {
                let path = std::path::Path::new(path);
                path.is_absolute()
                    .then(|| path.canonicalize().ok())
                    .flatten()
            }
            _ => {
                let root = self
                    .scope
                    .worktree_path
                    .as_deref()
                    .map(std::path::Path::new)
                    .or(self.project_root.as_deref());
                root.and_then(|root| {
                    let root = root.canonicalize().ok()?;
                    let file = root.join(target.path()).canonicalize().ok()?;
                    file.starts_with(&root).then_some(file)
                })
            }
        };
        if let Some(location) = location {
            cx.reveal_path(&location);
        } else {
            self.issue = Some(
                self.t(
                    "This file cannot be revealed outside its workspace.",
                    "无法在工作区外显示此文件。",
                )
                .to_owned(),
            );
            cx.notify();
        }
    }

    /// Resolve a tree-relative path against the selected workspace without
    /// changing the document target. Canonicalization keeps reveal confined to
    /// that workspace even when the tree contains a symlink.
    fn reveal_workspace_file(&mut self, path: &str, cx: &mut Context<Self>) {
        let root = self
            .scope
            .worktree_path
            .as_deref()
            .map(std::path::Path::new)
            .or(self.project_root.as_deref());
        let location = root.and_then(|root| {
            let root = root.canonicalize().ok()?;
            let file = root.join(path).canonicalize().ok()?;
            file.starts_with(&root).then_some(file)
        });
        if let Some(location) = location {
            cx.reveal_path(&location);
        } else {
            self.issue = Some(
                self.t(
                    "This file cannot be revealed outside its workspace.",
                    "无法在工作区外显示此文件。",
                )
                .to_owned(),
            );
            cx.notify();
        }
    }

    fn load_file_history(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.target.as_ref().map(Target::path).map(str::to_owned) else {
            return;
        };
        let args = self.scope.params(json!({"path": path}));
        self.request(
            "file-history",
            self.client.call::<serde_json::Value>("git.log", args),
            |this, value, cx| {
                this.file_workspace.history = value
                    .get("commits")
                    .and_then(serde_json::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|commit| {
                        Some(HistoryEntry {
                            hash: commit.get("hash")?.as_str()?.to_owned(),
                            subject: commit.get("subject")?.as_str()?.to_owned(),
                        })
                    })
                    .collect();
                if this.file_workspace.history.is_empty() {
                    this.issue = Some(this.t("No file history.", "没有文件历史。").to_owned());
                }
                cx.notify();
            },
            cx,
        );
    }

    /// Keep a document in the session details list. This is add-only so a
    /// second click from a file preview can never turn into an unpin action.
    pub fn pin_document_if_unpinned(&mut self, path: String, cx: &mut Context<Self>) {
        if self.file_workspace.pinned.contains(&path) {
            return;
        }
        self.set_document_pin(path, false, cx);
    }

    fn toggle_document_pin(&mut self, path: String, cx: &mut Context<Self>) {
        let pinned = self.file_workspace.pinned.contains(&path);
        self.set_document_pin(path, pinned, cx);
    }

    fn set_document_pin(&mut self, path: String, pinned: bool, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session.clone() else {
            self.issue = Some(
                self.t(
                    "Open a session to pin a document.",
                    "请先打开会话再固定文档。",
                )
                .to_owned(),
            );
            cx.notify();
            return;
        };
        if self.busy {
            return;
        }
        let expected_session_id = session_id.clone();
        let args = json!({
            "sessionId": session_id,
            "path": path.clone(),
            "operationId": uuid::Uuid::new_v4().to_string(),
        });
        self.busy = true;
        self.request(
            "mutation",
            self.client.call::<serde_json::Value>(
                if pinned {
                    "session.documents.unpin"
                } else {
                    "session.documents.pin"
                },
                args,
            ),
            move |this, documents, cx| {
                if this.active_session.as_deref() != Some(expected_session_id.as_str()) {
                    return;
                }
                this.file_workspace.pinned = documents
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|document| document.get("path")?.as_str().map(str::to_owned))
                    .collect();
                cx.notify();
            },
            cx,
        );
    }

    pub(super) fn load_session_documents(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session.clone() else {
            self.file_workspace.pinned.clear();
            return;
        };
        let expected_session_id = session_id.clone();
        self.request(
            "session-documents",
            self.client.call::<serde_json::Value>(
                "session.documents.list",
                json!({"sessionId": session_id}),
            ),
            move |this, documents, cx| {
                if this.active_session.as_deref() != Some(expected_session_id.as_str()) {
                    return;
                }
                this.file_workspace.pinned = documents
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|document| document.get("path")?.as_str().map(str::to_owned))
                    .collect();
                cx.notify();
            },
            cx,
        );
    }

    fn file_history_ui(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.file_workspace.history.is_empty() {
            return div().into_any_element();
        }
        column()
            .id("file-history-list")
            .max_h(px(130.))
            .overflow_y_scroll()
            .p(px(8.))
            .gap(px(3.))
            .border_b_1()
            .border_color(self.theme.border)
            .children(self.file_workspace.history.iter().map(|entry| {
                let entry = entry.clone();
                self.text_button(
                    format!("file-history-entry/{}", entry.hash),
                    format!(
                        "{}  {}",
                        &entry.hash[..entry.hash.len().min(8)],
                        entry.subject
                    ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_history_revision(entry.hash.clone(), cx)
                }))
            }))
            .into_any_element()
    }

    fn open_history_revision(&mut self, commit: String, cx: &mut Context<Self>) {
        let Some(path) = self
            .target
            .as_ref()
            .and_then(|target| matches!(target, Target::File(_)).then(|| target.path().to_owned()))
        else {
            return;
        };
        self.open_diff(
            Target::Commit {
                path,
                original_path: None,
                commit,
            },
            cx,
        );
    }

    fn create_row(&self, draft: &CreateDraft, cx: &mut Context<Self>) -> AnyElement {
        let owner = cx.entity();
        line()
            .h(px(28.))
            .px(px(4.))
            .gap(px(6.))
            .child(glyph(if draft.directory {
                Glyph::Folder
            } else {
                Glyph::File
            }))
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&draft.name)
                        .small()
                        .aria_label(self.t("New name", "新名称")),
                ),
            )
            .child(
                self.icon("cancel-create", Glyph::X, self.t("Cancel", "取消"))
                    .on_click(move |_, _, cx| {
                        owner.update(cx, |this, cx| {
                            this.file_workspace.create = None;
                            cx.notify()
                        })
                    }),
            )
            .into_any_element()
    }

    fn begin_create(
        &mut self,
        selected: String,
        directory: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let parent = if self
            .tree
            .children
            .values()
            .flatten()
            .any(|entry| entry.path == selected && entry.directory())
        {
            selected
        } else {
            selected
                .rsplit_once('/')
                .map_or(String::new(), |(parent, _)| parent.to_owned())
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(self.t("Name", "名称")));
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let Some(draft) = this.file_workspace.create.take() else {
                    return;
                };
                let name = draft.name.read(cx).value().to_string();
                this.create_tree_entry(&draft.parent, &name, draft.directory, cx);
            }
        });
        self._subscriptions.push(subscription);
        input.update(cx, |input, cx| input.focus(window, cx));
        self.file_workspace.create = Some(CreateDraft {
            parent,
            directory,
            name: input,
        });
        cx.notify();
    }

    fn refresh_tree(&mut self, cx: &mut Context<Self>) {
        let dirs = self.tree.expanded.clone();
        self.list(String::new(), cx);
        for dir in dirs {
            self.list(dir, cx);
        }
    }

    fn pick_external_file(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                self.t("Open file outside workspace", "打开工作区外的文件")
                    .into(),
            ),
        });
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = weak.update(cx, |this, cx| {
                this.open_external_path(path.to_string_lossy().into_owned(), cx);
            });
        })
        .detach();
    }

    fn open_external_path(&mut self, path: String, cx: &mut Context<Self>) {
        self.leave_detail(cx);
        self.visible = true;
        self.issue = None;
        let session_id = self.active_session.clone();
        self.request(
            "external-open",
            self.client.call::<serde_json::Value>(
                "filesystem.external.open",
                json!({"path": path, "source": "dialog", "sessionId": session_id}),
            ),
            |this, opened, cx| {
                if let Some(scope) = opened.get("inWorkspace") {
                    if let Some(path) = scope.get("path").and_then(serde_json::Value::as_str) {
                        this.open_file(path.to_owned(), None, cx);
                        return;
                    }
                }
                let Some(file) = opened.get("file") else {
                    this.issue = Some(
                        this.t(
                            "The selected file could not be opened.",
                            "无法打开所选文件。",
                        )
                        .to_owned(),
                    );
                    return;
                };
                let (Some(id), Some(path)) = (
                    file.get("id").and_then(serde_json::Value::as_str),
                    file.get("path").and_then(serde_json::Value::as_str),
                ) else {
                    this.issue = Some(
                        this.t(
                            "The selected file could not be opened.",
                            "无法打开所选文件。",
                        )
                        .to_owned(),
                    );
                    return;
                };
                let id = id.to_owned();
                let path = path.to_owned();
                if this.navigation_host {
                    cx.emit(WorkbenchEvent::OpenExternalFile { path, id });
                    return;
                }
                this.target = Some(Target::External {
                    id: id.clone(),
                    path: path.clone(),
                });
                this.file_workspace.preview_mode = path
                    .rsplit('/')
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case("readme.md"));
                if !this.file_workspace.tabs.iter().any(|tab| tab.id == id) {
                    this.file_workspace.tabs.push(FileTab {
                        id: id.clone(),
                        path,
                        external_id: Some(id.clone()),
                    });
                }
                this.read_external_file(id, cx);
            },
            cx,
        );
    }

    pub(super) fn read_external_file(&mut self, id: String, cx: &mut Context<Self>) {
        if self.open_office_preview(cx) {
            return;
        }
        let image = self.target.as_ref().is_some_and(|target| {
            matches!(
                target
                    .path()
                    .rsplit('.')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif"
            )
        });
        if image {
            let read = self
                .client
                .call::<model::Asset>("filesystem.external.image", json!({"id": id}));
            let decode = cx.background_spawn(async move {
                let asset = read.await?;
                let format = match asset.mime.as_str() {
                    "image/png" => ImageFormat::Png,
                    "image/jpeg" => ImageFormat::Jpeg,
                    "image/gif" => ImageFormat::Gif,
                    "image/webp" => ImageFormat::Webp,
                    other => anyhow::bail!("Unsupported image format {other}"),
                };
                Ok::<_, anyhow::Error>(Arc::new(Image::from_bytes(
                    format,
                    STANDARD.decode(asset.data)?,
                )))
            });
            self.request(
                "detail",
                decode,
                |this, image, _| this.detail = Detail::Image(image),
                cx,
            );
            return;
        }
        self.detail = Detail::Loading;
        let client = self.client.clone();
        let read = async move {
            match client
                .call::<Document>("filesystem.external.read", json!({"id": id}))
                .await
            {
                Ok(document) => Ok(Loaded::Text(document)),
                Err(error) if error.to_string().contains("file_too_large") => Ok(Loaded::Page(
                    client
                        .call(
                            "filesystem.external.readWindow",
                            json!({"id": id, "offset": 0, "maxBytes": PAGE_SIZE}),
                        )
                        .await?,
                )),
                Err(error) => Err(error),
            }
        };
        self.request(
            "detail",
            read,
            |this, loaded, _| this.loaded = Some(loaded),
            cx,
        );
    }

    pub fn open_external_id(&mut self, id: String, path: String, cx: &mut Context<Self>) {
        self.leave_detail(cx);
        self.visible = true;
        if !self.file_workspace.tabs.iter().any(|tab| tab.id == id) {
            self.file_workspace.tabs.push(FileTab {
                id: id.clone(),
                path: path.clone(),
                external_id: Some(id.clone()),
            });
        }
        self.file_workspace.preview_mode = path
            .rsplit('/')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("readme.md"));
        self.target = Some(Target::External {
            id: id.clone(),
            path,
        });
        self.file_workspace.history.clear();
        self.file_workspace.comment = None;
        self.file_workspace.comment_path = None;
        self.file_workspace.preview = None;
        self.load_file_comments(cx);
        self.read_external_file(id, cx);
        cx.notify();
    }
    pub(super) fn list(&mut self, dir: String, cx: &mut Context<Self>) {
        let params = self.scope.params(json!({"path":dir}));
        self.request(
            format!("tree/{dir}"),
            self.client.call("filesystem.list", params),
            move |this, entries, cx| {
                this.tree.insert(dir, entries);
                this.finish_tree_reveal();
                cx.notify()
            },
            cx,
        )
    }
    pub(super) fn toggle_dir(&mut self, path: String, cx: &mut Context<Self>) {
        self.tree.selected = Some(path.clone());
        if !self.tree.expanded.remove(&path) {
            self.tree.expanded.insert(path.clone());
            self.list(path, cx)
        }
        cx.notify()
    }
    /// Select and expand a file in the explorer after an asynchronous search
    /// result becomes available. The list is virtualized, so the next render
    /// realizes the selected row without relying on stale row coordinates.
    pub fn reveal_tree_path(&mut self, path: &str, cx: &mut Context<Self>) {
        self.select_view(View::Files, cx);
        self.tree.selected = Some(path.to_owned());
        self.file_workspace.pending_reveal = Some(path.to_owned());
        for (end, _) in path.match_indices('/') {
            let dir = path[..end].to_owned();
            self.tree.expanded.insert(dir.clone());
            self.list(dir, cx);
        }
        self.finish_tree_reveal();
        cx.notify();
    }

    fn finish_tree_reveal(&mut self) {
        let Some(path) = self.file_workspace.pending_reveal.as_deref() else {
            return;
        };
        if let Some(index) = self
            .tree
            .rows()
            .iter()
            .position(|(_, entry)| entry.path == path)
        {
            self.file_workspace
                .tree_scroll
                .scroll_to_item(index, ScrollStrategy::Center);
            self.file_workspace.pending_reveal = None;
        }
    }
    /// Collapse descendants while retaining the root response. The desktop's
    /// Collapse all control leaves the top-level files ready for one-click use.
    pub(super) fn collapse_all_dirs(&mut self, cx: &mut Context<Self>) {
        self.tree.expanded.clear();
        cx.notify()
    }
    /// Create a tree entry through the runtime's mutation API. The input is
    /// intentionally normalized here so all future creation affordances share
    /// the same workspace-boundary behaviour.
    pub(super) fn create_tree_entry(
        &mut self,
        parent: &str,
        name: &str,
        directory: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = new_workspace_path(parent, name) else {
            self.issue = Some(
                self.t("Enter a file or folder name.", "请输入文件或文件夹名称。")
                    .to_owned(),
            );
            cx.notify();
            return;
        };
        if self.busy {
            return;
        }
        let parent = parent.to_owned();
        let args = self.scope.params(json!({
            "path": path,
            "kind": if directory { "directory" } else { "file" },
            "operationId": uuid::Uuid::new_v4().to_string(),
        }));
        self.busy = true;
        self.issue = None;
        self.request(
            "mutation",
            self.client.call::<Entry>("filesystem.create", args),
            move |this, entry, cx| {
                this.tree.selected = Some(entry.path.clone());
                this.tree.expanded.insert(parent);
                this.list(String::new(), cx);
                if !entry.directory() {
                    this.open_file(entry.path, None, cx);
                }
            },
            cx,
        );
    }
    /// Close the editor surface while retaining the selected tree row and any
    /// unsaved draft. This is the desktop tab-close semantic, not panel close.
    pub(super) fn close_open_file(&mut self, cx: &mut Context<Self>) {
        let tab_id = match &self.target {
            Some(Target::External { id, .. }) => Some(id.as_str()),
            Some(Target::File(path)) => Some(path.as_str()),
            _ => None,
        };
        if let Some(tab_id) = tab_id {
            self.file_workspace.tabs.retain(|tab| tab.id != tab_id);
        }
        // Closing a document selects the adjacent remaining tab. `open_file`
        // and `open_external_id` save the departing draft before loading it.
        if let Some(tab) = self.file_workspace.tabs.last().cloned() {
            if let Some(id) = tab.external_id {
                self.open_external_id(id, tab.path, cx);
            } else {
                self.open_file(tab.path, None, cx);
            }
            return;
        }
        self.leave_detail(cx);
        self.view = View::Files;
        self.visible = true;
        self.refresh(cx);
    }

    /// Closing an inactive document must not disturb the visible editor.
    /// Closing the active tab follows the normal draft-preserving transition.
    fn close_file_tab(&mut self, id: String, cx: &mut Context<Self>) {
        let active = match &self.target {
            Some(Target::File(path)) => path == &id,
            Some(Target::External {
                id: external_id, ..
            }) => external_id == &id,
            _ => false,
        };
        if active {
            self.close_open_file(cx);
        } else {
            self.file_workspace.tabs.retain(|tab| tab.id != id);
            cx.notify();
        }
    }
    pub(super) fn dirty(&self, cx: &App) -> bool {
        matches!(&self.detail, Detail::Text(b) if b.state.read(cx).text() != b.saved.as_str())
    }

    /// The panel host uses this before replacing a preview tab. Drafts are
    /// stored per scope, so an inactive file remains protected as well.
    pub fn document_is_dirty(&self, path: &str, cx: &App) -> bool {
        let active = matches!(
            self.target.as_ref(),
            Some(Target::File(current)) if current == path
        ) && self.dirty(cx);
        let retained = self
            .drafts
            .get(&(self.scope.clone(), path.to_owned()))
            .is_some_and(|buffer| buffer.state.read(cx).text() != buffer.saved.as_str());
        active || retained
    }

    /// Closing a panel tab first moves an active unsaved buffer into the
    /// scope-keyed draft store. A later Files/Search activation can restore it.
    pub fn close_panel_document(&mut self, path: &str, cx: &mut Context<Self>) {
        let workspace_file = matches!(&self.target, Some(Target::File(current)) if current == path);
        let external_office = matches!(&self.detail, Detail::Office(_))
            && matches!(&self.target, Some(Target::External { path: current, .. }) if current == path);
        if workspace_file || external_office {
            self.close_open_file(cx);
        }
    }

    /// Starts a normal optimistic write for either the active editor or a
    /// retained panel draft. Completion is emitted to the panel host; it is
    /// deliberately not inferred from `busy`, because a later keystroke can
    /// make a successfully written document dirty again before the response.
    pub fn save_panel_document(&mut self, path: &str, cx: &mut Context<Self>) -> bool {
        let buffer = if matches!(self.target.as_ref(), Some(Target::File(current)) if current == path)
        {
            match &self.detail {
                Detail::Text(buffer) => Some(buffer),
                _ => None,
            }
        } else {
            self.drafts.get(&(self.scope.clone(), path.to_owned()))
        };
        let Some(buffer) = buffer else { return false };
        if self.busy || buffer.readonly || buffer.state.read(cx).text() == buffer.saved.as_str() {
            return false;
        }

        let path = path.to_owned();
        let args = self.scope.params(json!({
            "path": path,
            "expectedFingerprint": buffer.fingerprint.clone(),
            "content": buffer.state.read(cx).value().to_string(),
            "operationId": uuid::Uuid::new_v4().to_string(),
        }));
        self.sequence += 1;
        let ticket = self.sequence;
        self.tickets.insert("mutation".into(), ticket);
        self.busy = true;
        self.issue = None;
        self.tickets.remove("detail");
        self.loaded = None;
        let request = self.client.call::<Document>("filesystem.write", args);
        cx.spawn(async move |weak, cx| {
            let result = request.await;
            let _ = weak.update(cx, |this, cx| {
                if this.tickets.get("mutation") != Some(&ticket) {
                    return;
                }
                this.tickets.remove("mutation");
                this.busy = false;
                match result {
                    Ok(doc) => {
                        let buffer = if this.target == Some(Target::File(path.clone())) {
                            match &mut this.detail {
                                Detail::Text(buffer) => Some(buffer),
                                _ => None,
                            }
                        } else {
                            this.drafts.get_mut(&(this.scope.clone(), path.clone()))
                        };
                        let clean = if let Some(buffer) = buffer {
                            buffer.saved = doc.content;
                            buffer.fingerprint = doc.fingerprint;
                            buffer.state.read(cx).text() == buffer.saved.as_str()
                        } else {
                            false
                        };
                        let key = (this.scope.clone(), path.clone());
                        if clean && this.drafts.contains_key(&key) {
                            this.drafts.remove(&key);
                        }
                        if this.target.is_none() {
                            this.refresh(cx);
                        }
                        cx.emit(WorkbenchEvent::PanelDocumentSaved { path, clean });
                    }
                    Err(err) => {
                        let error = err.to_string();
                        this.issue_detail = None;
                        this.show_issue_detail = false;
                        let message = if error.contains("file_conflict") || error.contains("index_conflict") {
                            this.t("The file or index changed on disk. Review the current version before trying again.",
                                "文件或索引已更改，请检查当前版本后重试。").to_owned()
                        } else if error.contains("binary_file") {
                            this.t("This file is not supported UTF-8 text.", "此文件不是受支持的 UTF-8 文本.").into()
                        } else if let Some(compact) = review::compact_git_error(&error) {
                            this.issue_detail = Some(error);
                            compact
                        } else {
                            error
                        };
                        this.issue = Some(message.clone());
                        cx.emit(WorkbenchEvent::PanelDocumentSaveFailed { path, message });
                    }
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
        true
    }

    /// Explicitly discard panel edits. `leave_detail` normally retains a draft;
    /// remove that exact scope/path draft only after the user chose Discard.
    pub fn discard_panel_document(&mut self, path: &str, cx: &mut Context<Self>) {
        if matches!(self.target.as_ref(), Some(Target::File(current)) if current == path) {
            self.leave_detail(cx);
        }
        self.drafts.remove(&(self.scope.clone(), path.to_owned()));
        cx.notify();
    }

    pub(super) fn leave_detail(&mut self, cx: &mut Context<Self>) {
        let detail = std::mem::replace(&mut self.detail, Detail::Loading);
        if let (Some(Target::File(path)), Detail::Text(b)) = (self.target.take(), detail)
            && b.state.read(cx).text() != b.saved.as_str()
        {
            self.drafts.insert((self.scope.clone(), path), b);
        }
        self.tickets.remove("detail");
        self.loaded = None;
        self.confirm_reload = false;
        self.jump = None;
        self.issue = None;
        self.issue_detail = None;
        self.show_issue_detail = false;
        cx.notify()
    }

    fn select_sidebar_file(
        &mut self,
        path: String,
        location: Option<(u32, u32)>,
        pin: bool,
        cx: &mut Context<Self>,
    ) {
        self.tree.selected = Some(path.clone());
        cx.emit(crate::sidebar::FileSelection {
            path,
            location,
            pin,
        });
        cx.notify();
    }

    pub fn open_file(
        &mut self,
        path: String,
        location: Option<(u32, u32)>,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_list {
            self.select_sidebar_file(path, location, false, cx);
            return;
        }
        // ux-w2
        if self.navigation_host {
            self.tree.selected = Some(path.clone());
            cx.emit(WorkbenchEvent::OpenContentFile { path, location });
            cx.notify();
            return;
        }
        let changed = self.target.as_ref().map(Target::path) != Some(path.as_str());
        self.leave_detail(cx);
        self.visible = true;
        self.tree.selected = Some(path.clone());
        for (slash, _) in path.match_indices('/') {
            self.tree.expanded.insert(path[..slash].to_owned());
        }
        self.target = Some(Target::File(path.clone()));
        if !self.file_workspace.tabs.iter().any(|tab| tab.id == path) {
            self.file_workspace.tabs.push(FileTab {
                id: path.clone(),
                path: path.clone(),
                external_id: None,
            });
        }
        if changed {
            self.file_workspace.preview_mode = path
                .rsplit('/')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case("readme.md"));
            self.file_workspace.history.clear();
            self.file_workspace.comment = None;
            self.file_workspace.comment_path = None;
            self.file_workspace.preview = None;
        }
        self.load_file_comments(cx);
        self.jump = location
            .map(|(line, col)| Position::new(line.saturating_sub(1), col.saturating_sub(1)));
        if let Some(b) = self.drafts.remove(&(self.scope.clone(), path.clone())) {
            self.detail = Detail::Text(b)
        } else {
            self.read_file(path.clone(), cx)
        }
        if self.panel_host {
            cx.emit(WorkbenchEvent::PreviewContentFile {
                path,
                location,
                pin: false,
            });
        }
        cx.notify()
    }
    pub(super) fn read_file(&mut self, path: String, cx: &mut Context<Self>) {
        if self.open_office_preview(cx) {
            return;
        }
        let params = self.scope.params(json!({"path":path}));
        if matches!(
            path.rsplit('.')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif"
        ) {
            let read = self.client.call::<model::Asset>("filesystem.image", params);
            let decode = cx.background_spawn(async move {
                let asset = read.await?;
                let format = match asset.mime.as_str() {
                    "image/png" => ImageFormat::Png,
                    "image/jpeg" => ImageFormat::Jpeg,
                    "image/gif" => ImageFormat::Gif,
                    "image/webp" => ImageFormat::Webp,
                    other => anyhow::bail!("Unsupported image format {other}"),
                };
                Ok::<_, anyhow::Error>(Arc::new(Image::from_bytes(
                    format,
                    STANDARD.decode(asset.data)?,
                )))
            });
            self.request(
                "detail",
                decode,
                |this, img, _| this.detail = Detail::Image(img),
                cx,
            );
        } else {
            let client = self.client.clone();
            let read = async move {
                match client
                    .call::<Document>("filesystem.read", params.clone())
                    .await
                {
                    Ok(doc) => Ok(Loaded::Text(doc)),
                    Err(error) if error.to_string().contains("file_too_large") => {
                        let mut params = params;
                        params["offset"] = json!(0);
                        params["maxBytes"] = json!(PAGE_SIZE);
                        Ok(Loaded::Page(
                            client.call("filesystem.readWindow", params).await?,
                        ))
                    }
                    Err(e) => Err(e),
                }
            };
            self.request(
                "detail",
                read,
                |this, doc, cx| {
                    let unchanged = matches!((&doc,&this.detail), (Loaded::Text(doc),Detail::Text(b)) if doc.fingerprint==b.fingerprint);
                    if !unchanged && !this.dirty(cx) {
                        this.loaded = Some(doc)
                    }
                },
                cx,
            )
        }
    }
    pub(super) fn jump_to_percent(&mut self, cx: &mut Context<Self>) {
        let Detail::Page(page, _) = &self.detail else {
            return;
        };
        let Ok(percent) = self.page_percent.read(cx).value().trim().parse::<f64>() else {
            return;
        };
        if percent.is_finite() {
            let offset = (page.size as f64 * percent.clamp(0., 100.) / 100.) as u64;
            self.read_page(offset.min(page.size.saturating_sub(PAGE_SIZE)), cx);
        }
    }
    pub(super) fn read_page(&mut self, offset: u64, cx: &mut Context<Self>) {
        let (Some(target), Detail::Page(page, _)) = (&self.target, &self.detail) else {
            return;
        };
        let (method, args) = match target {
            Target::External { id, .. } => (
                "filesystem.external.readWindow",
                json!({"id": id, "offset": offset, "changeToken": page.change_token, "maxBytes": PAGE_SIZE}),
            ),
            _ => (
                "filesystem.readWindow",
                self.scope.params(json!({"path": target.path(), "offset": offset, "changeToken": page.change_token, "maxBytes": PAGE_SIZE})),
            ),
        };
        self.request(
            "detail",
            self.client.call(method, args),
            |this, page, _| this.loaded = Some(Loaded::Page(page)),
            cx,
        )
    }
    pub(super) fn prepare_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(load), Some(target)) = (self.loaded.take(), &self.target) {
            self.detail = match load {
                Loaded::Text(doc) => {
                    let state = cx.new(|cx| {
                        EditorState::new(window, cx)
                            .language(language(target.path()))
                            .line_number(true)
                            .soft_wrap(false)
                            .default_value(doc.content.clone())
                    });
                    let sub = cx.subscribe(&state, |_, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify()
                        }
                    });
                    Detail::Text(Buffer {
                        state,
                        saved: doc.content,
                        fingerprint: doc.fingerprint,
                        readonly: doc.readonly,
                        _subscription: sub,
                    })
                }
                Loaded::Page(mut page) => {
                    let percent = page.start as f64 * 100. / page.size.max(1) as f64;
                    self.page_percent
                        .update(cx, |s, cx| s.set_value(format!("{percent:.1}"), window, cx));
                    let content = std::mem::take(&mut page.content);
                    let state = cx.new(|cx| {
                        EditorState::new(window, cx)
                            .line_number(false)
                            .soft_wrap(false)
                            .default_value(content)
                    });
                    Detail::Page(page, state)
                }
            }
        }
        if let Detail::Text(b) = &self.detail
            && let Some(position) = self.jump.take()
        {
            b.state.update(cx, |s, cx| {
                // The wire counts UTF-16 code units. GPUI takes a Unicode scalar column.
                let line = position
                    .line
                    .min(s.text().lines_len().saturating_sub(1) as u32);
                let mut units = 0;
                let column = s
                    .text()
                    .slice_line(line as usize)
                    .chars()
                    .take_while(|ch| {
                        units += ch.len_utf16();
                        units <= position.character as usize
                    })
                    .count();
                s.set_cursor_position(Position::new(line, column as u32), window, cx);
            });
        }
    }
    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(Target::File(path)), Detail::Text(b)) = (&self.target, &self.detail) else {
            return;
        };
        if self.busy || b.readonly || !self.dirty(cx) {
            return;
        }
        let path = path.clone();
        let args = self.scope.params(json!({
            "path": path,
            "expectedFingerprint": b.fingerprint,
            "content": b.state.read(cx).value().to_string(),
            "operationId": uuid::Uuid::new_v4().to_string()
        }));
        self.busy = true;
        self.issue = None;
        self.tickets.remove("detail");
        self.loaded = None;
        self.request(
            "mutation",
            self.client.call("filesystem.write", args),
            move |this, doc: Document, cx| {
                let buffer = if this.target == Some(Target::File(path.clone())) {
                    match &mut this.detail {
                        Detail::Text(b) => Some(b),
                        _ => None,
                    }
                } else {
                    this.drafts.get_mut(&(this.scope.clone(), path.clone()))
                };
                if let Some(b) = buffer {
                    b.saved = doc.content;
                    b.fingerprint = doc.fingerprint;
                }
                let key = (this.scope.clone(), path);
                if this
                    .drafts
                    .get(&key)
                    .is_some_and(|b| b.state.read(cx).text() == b.saved.as_str())
                {
                    this.drafts.remove(&key);
                }
                if this.target.is_none() {
                    this.refresh(cx)
                }
            },
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::filename_matches;

    #[test]
    fn filename_finder_prefers_name_prefixes_and_caps_results() {
        let matches = filename_matches(
            vec![
                "docs/feature-notes.md".into(),
                "src/feature.rs".into(),
                "src/another-feature.rs".into(),
                "src/ignored.rs".into(),
            ],
            "feature",
        );
        assert_eq!(
            matches,
            [
                "docs/feature-notes.md",
                "src/feature.rs",
                "src/another-feature.rs",
            ]
        );

        let capped = filename_matches(
            (0..201).map(|index| format!("src/a{index}.rs")).collect(),
            "a",
        );
        assert_eq!(capped.len(), 200);
    }
}
