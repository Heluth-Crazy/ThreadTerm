use super::*;
use crate::group::model::tr;
use crate::icons::tool_icon;
use crate::new_session::DraftScope;
use crate::sidebar::{ProjectRecent, WorktreeProjection};
use gpui_kit::base::Button;
use std::cell::RefCell;
use std::rc::Rc;

mod actions;
use actions::CatalogueOverlay;

#[derive(Default)]
pub(super) struct CataloguePages {
    views: HashMap<(String, Option<String>), Rc<RefCell<CatalogueView>>>,
    overlay: Option<CatalogueOverlay>,
    session_parent: Option<(String, WbScope)>,
    pub(super) usage_parent: Option<WbScope>,
    focus_on_open: bool,
    relocating: Option<String>,
}

impl CataloguePages {
    pub(super) fn covered(&self) -> bool {
        self.overlay.is_some()
    }

    pub(super) fn dismiss(&mut self) {
        self.overlay = None;
    }
}

#[derive(Default)]
struct CatalogueView {
    scroll: ScrollHandle,
    focus: HashMap<SharedString, FocusHandle>,
    open_folds: HashSet<SharedString>,
    last_row: Option<SharedString>,
}

impl CatalogueView {
    fn focus(&mut self, id: &SharedString, cx: &App) -> FocusHandle {
        self.focus
            .entry(id.clone())
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }
}

#[derive(Clone)]
struct PageScope {
    scope: WbScope,
    project: ProjectRow,
    folder: String,
    local: bool,
    online: bool,
    tree: Option<Worktree>,
    missing: bool,
}

impl PageScope {
    fn available(&self) -> bool {
        self.online && !self.missing
    }

    fn branch(&self) -> bool {
        self.scope.worktree_path.is_some()
    }

    fn draft(&self, machine: Option<&crate::machines::Machine>) -> DraftScope {
        DraftScope {
            machine: Some(machine.map_or("local", |host| host.id.as_str()).to_owned()),
            project_id: Some(self.scope.project_id.clone()),
            worktree_path: Some(self.folder.clone()),
            agent: None,
        }
    }

    fn for_branch(&self, tree: &Worktree) -> Self {
        let mut next = self.clone();
        next.scope.worktree_path = Some(tree.path.clone());
        next.folder = tree.path.clone();
        next.missing = tree.missing;
        next.tree = Some(tree.clone());
        next
    }
}

#[derive(Clone)]
enum RowAction {
    Session(String),
    Group(String),
    Branch(PageScope),
    Fold,
}

#[derive(Clone)]
struct RowControl {
    id: SharedString,
    focus: FocusHandle,
    action: RowAction,
    trigger: mac::MenuTrigger,
    index: usize,
}

struct CatalogueList {
    items: Vec<AnyElement>,
    controls: Vec<RowControl>,
    view: Rc<RefCell<CatalogueView>>,
    scope: WbScope,
    tokens: mac::Tokens,
    zh: bool,
}

impl CatalogueList {
    fn section(&mut self, name: &'static str) {
        let t = self.tokens;
        self.items.push(
            div()
                .flex_none()
                .mt(px(24.))
                .border_t_1()
                .border_color(t.hairline())
                .pt(px(10.))
                .pb(px(4.))
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(name)
                .into_any_element(),
        );
    }

    fn fold(
        &mut self,
        id: impl Into<SharedString>,
        name: String,
        p: Palette,
        cx: &mut Context<Shell>,
    ) -> bool {
        let id = id.into();
        let expanded = self.view.borrow().open_folds.contains(&id);
        let glyph = if expanded {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let label = if expanded {
            format!("{} {name}", tr(self.zh, "Collapse", "收起"))
        } else {
            format!("{} {name}", tr(self.zh, "Expand", "展开"))
        };
        self.row(id, label, RowAction::Fold, 0, cx, |row| {
            row.aria_expanded(expanded)
                .text_color(p.muted)
                .child(icon(glyph, 16., p.muted))
                .child(name)
        });
        expanded
    }

    fn row(
        &mut self,
        id: SharedString,
        label: String,
        action: RowAction,
        indent: usize,
        cx: &mut Context<Shell>,
        contents: impl FnOnce(Button) -> Button,
    ) {
        let focus = self.view.borrow_mut().focus(&id, cx);
        let more = !matches!(action, RowAction::Fold);
        let trigger = mac::MenuTrigger::default();
        let control = RowControl {
            id: id.clone(),
            focus: focus.clone(),
            trigger: trigger.clone(),
            action,
            index: self.items.len(),
        };
        self.controls.push(control.clone());
        let t = self.tokens;
        let row_view = self.view.clone();
        let scope = self.scope.clone();
        let activate = control.clone();
        let open = contents(
            mac::style_button(
                Button::new(id.clone())
                    .accessibility_id(id.clone())
                    .accessibility_label(label.clone()),
                t,
                mac::ButtonKind::Ghost,
            )
            .track_focus(&focus)
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(36.))
            .pl(px(10. + 18. * indent as f32))
            .pr(px(10.))
            .gap(px(8.))
            .justify_start()
            .text_size(px(13.))
            .on_click(cx.listener(move |shell, _, window, cx| {
                row_view.borrow_mut().last_row = Some(activate.id.clone());
                match &activate.action {
                    RowAction::Fold => {
                        let mut view = row_view.borrow_mut();
                        if !view.open_folds.remove(&activate.id) {
                            view.open_folds.insert(activate.id.clone());
                        }
                        cx.notify();
                    }
                    RowAction::Branch(branch) => shell.open_catalogue(branch.scope.clone(), cx),
                    RowAction::Session(id) => {
                        shell.open_catalogue_session(id.clone(), scope.clone(), window, cx)
                    }
                    RowAction::Group(id) => shell.open_catalogue_session(
                        format!("group:{id}"),
                        scope.clone(),
                        window,
                        cx,
                    ),
                }
            })),
        );
        let zh = self.zh;
        let menu_control = control.clone();
        let context_control = control.clone();
        self.items.push(
            div()
                .id(SharedString::from(format!("{id}-line")))
                .flex_none()
                .min_w_0()
                .h(px(36.))
                .flex()
                .items_center()
                .when(more, |row| {
                    row.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |shell, event: &MouseDownEvent, window, cx| {
                            context_control.focus.focus(window, cx);
                            shell.open_catalogue_row_menu(
                                &context_control,
                                context_control.focus.clone(),
                                event.position,
                                window,
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    )
                })
                .child(trigger.track(open))
                .when(more, |row| {
                    row.child(
                        mac::style_button(
                            Button::new(SharedString::from(format!("{id}-more")))
                                .accessibility_id(format!("{id}-more"))
                                .accessibility_label(format!(
                                    "{} · {label}",
                                    tr(zh, "More actions", "更多操作")
                                )),
                            t,
                            mac::ButtonKind::Ghost,
                        )
                        .size(px(28.))
                        .px_0()
                        .child(icon("ellipsis", 16., t.muted))
                        .on_click(cx.listener(
                            move |shell, event: &ClickEvent, window, cx| {
                                let opener = window
                                    .focused(cx)
                                    .unwrap_or_else(|| menu_control.focus.clone());
                                shell.open_catalogue_row_menu(
                                    &menu_control,
                                    opener,
                                    event.position(),
                                    window,
                                    cx,
                                );
                            },
                        )),
                    )
                })
                .into_any_element(),
        );
    }
}

impl Shell {
    pub(super) fn open_catalogue(&mut self, scope: WbScope, cx: &mut Context<Self>) {
        if self
            .projects
            .iter()
            .any(|project| project.id == scope.project_id)
        {
            self.draft_visit += 1;
            self.picker = None;
            self.visible_room(None, cx);
            self.page = Page::Session;
            self.menu = None;
            self.header_branch = None;
            self.catalogue_pages.dismiss();
            self.runs.scope_changed();
            self.catalogue_scope = Some(scope);
            self.catalogue_pages.focus_on_open = true;
            cx.notify();
        }
    }

    pub(super) fn go_home(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.show_page(Page::Landing, w, cx);
    }

    pub(super) fn go_back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(scope) = self.catalogue_scope.clone() {
            if scope.worktree_path.is_some() {
                self.open_catalogue(
                    WbScope {
                        worktree_path: None,
                        ..scope
                    },
                    cx,
                );
            } else if let Some(id) = self.active.clone() {
                self.open_session(id, w, cx);
            } else {
                self.go_home(w, cx);
            }
        } else if self.page == Page::Usage
            && let Some(scope) = self.catalogue_pages.usage_parent.take()
        {
            self.open_catalogue(scope, cx);
        } else if self.page != Page::Session {
            if let Some(id) = self.active.clone() {
                self.open_session(id, w, cx);
            } else {
                self.go_home(w, cx);
            }
        } else if let Some((_, scope)) = self
            .catalogue_pages
            .session_parent
            .take()
            .filter(|(session, _)| self.active.as_ref() == Some(session))
        {
            self.open_catalogue(scope, cx);
        } else if let Some(mut scope) = self.panel_scope(cx) {
            if scope.worktree_path.is_none() {
                scope.worktree_path = self
                    .projects
                    .iter()
                    .find(|p| p.id == scope.project_id)
                    .map(|p| p.path.clone());
            }
            self.open_catalogue(scope, cx);
        } else {
            self.show_page(Page::Terminals, w, cx);
        }
    }

    fn open_catalogue_session(
        &mut self,
        id: String,
        parent: WbScope,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.catalogue_pages.session_parent = Some((id.clone(), parent));
        self.open_session(id, w, cx);
    }

    pub(super) fn catalogue_branch_name(&self, project: &str, path: &str) -> String {
        let key = sidebar::canonical(path);
        self.trees
            .get(project)
            .into_iter()
            .flatten()
            .filter(|tree| sidebar::canonical(&tree.path) == key)
            .min_by_key(|tree| tree.missing)
            .and_then(|tree| tree.branch.clone())
            .unwrap_or_else(|| folder_name(path).to_owned())
    }

    pub(super) fn render_catalogue_scope(
        &mut self,
        content_width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let scope = self.catalogue_scope.clone()?;
        let view = self
            .catalogue_pages
            .views
            .entry((
                scope.project_id.clone(),
                scope.worktree_path.as_deref().map(sidebar::canonical),
            ))
            .or_default()
            .clone();
        let project = self.projects.iter().find(|p| p.id == scope.project_id)?;
        let pending = self.catalogue_pending_requests(cx);
        let projection = sidebar::Tree {
            groups: &self.groups,
            projects: &self.projects,
            sessions: &self.sessions,
            trees: &self.trees,
            visibility: &self.visibility,
            closed_projects: &self.closed_projects,
            closed_branches: &self.closed_branches,
            open_folds: &self.open_folds,
            pending_requests: &pending,
            activation_ranks: &self.catalogue_state.activation_ranks,
            active: self.active.as_deref(),
            zh: self.zh,
        }
        .project_projection(&scope.project_id, scope.worktree_path.as_deref());
        let branches: Vec<_> = projection
            .as_ref()
            .into_iter()
            .flat_map(|project| project.branches.iter().chain(&project.other_branches))
            .collect();
        let branch = scope.worktree_path.as_deref().and_then(|path| {
            let key = sidebar::canonical(path);
            branches
                .iter()
                .copied()
                .find(|item| sidebar::canonical(&item.worktree.path) == key)
        });
        let folder = branch
            .map(|item| item.worktree.path.clone())
            .or_else(|| scope.worktree_path.clone())
            .unwrap_or_else(|| project.path.clone());
        let online = self.store.read(cx).client().is_some();
        let local = !self.store.read(cx).is_peer();
        let current_tree = branch.map(|item| item.worktree);
        let missing = current_tree.map_or_else(
            || local && online && !std::path::Path::new(&folder).is_dir(),
            |tree| tree.missing,
        );
        let mut target = PageScope {
            scope: scope.clone(),
            project: project.clone(),
            folder,
            local,
            online,
            tree: current_tree.cloned(),
            missing,
        };
        if target.branch() {
            target.scope.worktree_path = Some(target.folder.clone());
        }
        let wide = content_width >= 640.;
        let p = self.p;
        let t: mac::Tokens = p.into();
        let mut list = CatalogueList {
            items: Vec::new(),
            controls: Vec::new(),
            view: view.clone(),
            scope: scope.clone(),
            tokens: t,
            zh: self.zh,
        };
        let heading_focus = view.borrow_mut().focus(&"overview-heading".into(), cx);
        list.items.push(self.render_catalogue_page_heading(
            &target,
            wide,
            &heading_focus,
            &view,
            cx,
        ));
        if let Some(project) = projection.as_ref() {
            self.catalogue_sessions(&mut list, project, wide, cx);
            if !target.branch() && target.project.git && !branches.is_empty() {
                // The sidebar folds empty branches to stay short; this page is where branches are looked at, so
                // every branch whose folder exists is listed and only deleted folders fold.
                list.section(tr(self.zh, "Branches", "分支"));
                let (deleted, live): (Vec<_>, Vec<_>) = project
                    .other_branches
                    .iter()
                    .partition(|item| item.worktree.missing);
                for item in project.branches.iter().chain(live) {
                    self.catalogue_branch_row(&mut list, &target, item, &branches, cx);
                }
                let count = deleted.len();
                if count > 0
                    && list.fold(
                        "overview-other-branches",
                        if self.zh {
                            format!("目录已删除的 {count} 个分支")
                        } else {
                            format!("Branches with deleted folders ({count})")
                        },
                        p,
                        cx,
                    )
                {
                    for item in deleted {
                        self.catalogue_branch_row(&mut list, &target, item, &branches, cx);
                    }
                }
            }
        }
        let scroll = view.borrow().scroll.clone();
        if std::mem::take(&mut self.catalogue_pages.focus_on_open) {
            let focus = {
                let saved = view.borrow().last_row.clone();
                list.controls
                    .iter()
                    .find(|row| Some(&row.id) == saved.as_ref())
                    .map(|row| row.focus.clone())
                    .unwrap_or_else(|| heading_focus.clone())
            };
            let destination = scope.clone();
            cx.on_next_frame(window, move |shell, window, cx| {
                if shell.catalogue_scope.as_ref() == Some(&destination) && !shell.covered() {
                    focus.focus(window, cx);
                }
            });
        }
        let scroll_keys = scroll.clone();
        let controls = list.controls;
        Some(
            div()
                .id("scope-overview")
                .accessibility_id("scope-overview")
                .role(Role::Group)
                .aria_label(tr(self.zh, "Project catalogue", "项目目录"))
                .size_full()
                .flex()
                .justify_center()
                .bg(t.surface)
                .text_color(t.text)
                .child(
                    div()
                        .id("overview-scroll")
                        .track_scroll(&scroll)
                        .w_full()
                        .max_w(px(856.))
                        .h_full()
                        .overflow_y_scroll()
                        .px(px(if wide { 28. } else { 16. }))
                        .pt(px(if wide { 32. } else { 20. }))
                        .pb(px(24.))
                        .flex()
                        .flex_col()
                        .capture_key_down(cx.listener(
                            move |shell, event: &KeyDownEvent, window, cx| {
                                if shell.covered() {
                                    return;
                                }
                                let Some(index) =
                                    controls.iter().position(|row| row.focus.is_focused(window))
                                else {
                                    return;
                                };
                                let row = &controls[index];
                                match event.keystroke.key.as_str() {
                                    "up" | "down" => {
                                        let next = if event.keystroke.key == "up" {
                                            index.saturating_sub(1)
                                        } else {
                                            (index + 1).min(controls.len() - 1)
                                        };
                                        controls[next].focus.focus(window, cx);
                                        view.borrow_mut().last_row =
                                            Some(controls[next].id.clone());
                                        scroll_keys.scroll_to_item(controls[next].index);
                                    }
                                    "left" | "right" if matches!(row.action, RowAction::Fold) => {
                                        let mut view = view.borrow_mut();
                                        if event.keystroke.key == "right" {
                                            view.open_folds.insert(row.id.clone());
                                        } else {
                                            view.open_folds.remove(&row.id);
                                        }
                                    }
                                    "contextmenu" | "f10"
                                        if event.keystroke.key == "contextmenu"
                                            || event.keystroke.modifiers.shift =>
                                    {
                                        shell.open_catalogue_row_menu(
                                            row,
                                            row.focus.clone(),
                                            row.trigger
                                                .bounds()
                                                .map(|bounds| bounds.origin)
                                                .unwrap_or_default(),
                                            window,
                                            cx,
                                        );
                                    }
                                    _ => return,
                                }
                                cx.stop_propagation();
                                cx.notify();
                            },
                        ))
                        .children(list.items),
                )
                .into_any_element(),
        )
    }

    fn render_catalogue_page_heading(
        &self,
        target: &PageScope,
        wide: bool,
        focus: &FocusHandle,
        view: &Rc<RefCell<CatalogueView>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let t: mac::Tokens = p.into();
        let zh = self.zh;
        let machine = self.machine.as_ref().map(|machine| machine.name.as_str());
        let title = target
            .tree
            .as_ref()
            .and_then(|tree| tree.branch.clone())
            .unwrap_or_else(|| {
                if target.branch() {
                    folder_name(&target.folder).to_owned()
                } else {
                    target.project.name.clone()
                }
            });
        let display_path = menus::display_path(&target.folder);
        let copy_path = display_path.clone();
        let path_label = if let Some(machine) = machine {
            format!("{machine} · {display_path}")
        } else {
            display_path
        };
        let no_branch = target
            .tree
            .as_ref()
            .is_some_and(|tree| tree.branch.is_none());
        let metadata = target
            .tree
            .as_ref()
            .and_then(|tree| self.store.read(cx).worktree_details.get(&tree.id));
        let sha = metadata
            .and_then(|data| data.head.as_deref())
            .filter(|head| no_branch && !head.is_empty())
            .map(|head| head.chars().take(7).collect::<String>());
        let location = if target.branch() {
            format!("{}/{title}", target.project.name)
        } else {
            title.clone()
        };
        let start_label = match (zh, machine) {
            (true, Some(host)) => format!("在 {host} 的 {location} 新建会话"),
            (true, None) => format!("在 {location} 新建会话"),
            (false, Some(host)) => format!("New session in {location} on {host}"),
            (false, None) => format!("New session in {location}"),
        };
        let start = target.clone();
        let terminal = target.clone();
        let usage = target.scope.clone();
        let menu_target = target.clone();
        let relocate = target.clone();
        let run = target.clone();
        let view = view.clone();
        let more_focus = view.borrow_mut().focus(&"overview-more".into(), cx);
        let menu_opener = more_focus.clone();
        let trigger = mac::MenuTrigger::default();
        let menu_anchor = trigger.clone();
        let run_anchor = mac::MenuTrigger::default();
        let run_at = run_anchor.clone();
        let info = div()
            .id("overview-heading")
            .accessibility_id("overview-heading")
            .role(Role::Heading)
            .aria_label(title.clone())
            .track_focus(focus)
            .focus_visible(move |e| mac::focus_ring(e, t))
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(4.))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .when_some(sha, |e, sha| {
                        e.child(div().text_color(t.muted).text_size(px(12.)).child(sha))
                    }),
            )
            .child(
                mac::style_button(
                    Button::new("overview-copy-path")
                        .accessibility_id("overview-copy-path")
                        .accessibility_label(format!(
                            "{} · {path_label}",
                            tr(zh, "Copy path", "复制路径")
                        )),
                    t,
                    mac::ButtonKind::Ghost,
                )
                .max_w_full()
                .min_w_0()
                .h(px(22.))
                .px_0()
                .justify_start()
                .text_size(px(12.))
                .text_color(t.muted)
                .gap(px(4.))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()))
                }))
                .child(div().min_w_0().truncate().child(path_label))
                .child(icon("copy", 12., t.muted)),
            );
        let actions = div()
            .max_w_full()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .when(target.available(), |e| {
                e.child(
                    mac::style_button(
                        Button::new("overview-new-session")
                            .accessibility_id("overview-new-session")
                            .accessibility_label(start_label),
                        t,
                        mac::ButtonKind::Primary,
                    )
                    .h(px(30.))
                    .min_w(px(96.))
                    .child(icon("plus", 16., t.on_accent))
                    .child(tr(zh, "New session", "新建会话"))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.open_new_draft(start.draft(shell.machine.as_ref()), window, cx);
                    })),
                )
            })
            .when(target.branch() && target.available(), |e| {
                e.child(
                    catalogue_button("overview-terminal", tr(zh, "Open terminal", "打开终端"), t)
                        .child(tool_icon("square-terminal", 16., p, t.surface))
                        .child(tr(zh, "Open terminal", "打开终端"))
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.new_terminal(
                                terminal.scope.project_id.clone(),
                                Some(terminal.folder.clone()),
                                cx,
                            );
                        })),
                )
            })
            .when(
                target.branch() && target.available() && self.catalogue_has_run(),
                |e| {
                    e.child(
                        run_anchor.track(
                            catalogue_button("overview-run", tr(zh, "Run…", "运行…"), t)
                                .relative()
                                .child(tool_icon("play", 16., p, t.surface))
                                .child(tr(zh, "Run…", "运行…"))
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    shell.run_anchor = run_at.clone();
                                    shell.run_here(
                                        run.scope.project_id.clone(),
                                        run.folder.clone(),
                                        window,
                                        cx,
                                    );
                                })),
                        ),
                    )
                },
            )
            .when(!target.branch() && wide, |e| {
                e.child(
                    catalogue_button("overview-usage", tr(zh, "Project usage", "项目用量"), t)
                        .child(tr(zh, "Usage", "用量"))
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            shell.open_catalogue_usage(usage.clone(), window, cx)
                        })),
                )
            })
            .when(
                target.missing && target.online && target.tree.is_some(),
                |e| {
                    e.child(
                        catalogue_button(
                            "overview-relocate",
                            tr(zh, "Locate folder…", "重新定位目录…"),
                            t,
                        )
                        .disabled(self.catalogue_pages.relocating.is_some())
                        .child(tr(zh, "Locate folder…", "重新定位目录…"))
                        .on_click(cx.listener(
                            move |shell, _, window, cx| {
                                let opener =
                                    window.focused(cx).unwrap_or_else(|| shell.focus.clone());
                                shell.open_catalogue_relocation(
                                    relocate.clone(),
                                    opener,
                                    window,
                                    cx,
                                );
                            },
                        )),
                    )
                },
            )
            .child(
                trigger.track(
                    catalogue_button("overview-more", tr(zh, "More actions", "更多操作"), t)
                        .relative()
                        .track_focus(&more_focus)
                        .size(px(28.))
                        .px_0()
                        .child(icon("ellipsis", 16., t.muted))
                        .on_click(cx.listener(move |shell, event: &ClickEvent, window, cx| {
                            let at = menu_anchor
                                .bounds()
                                .unwrap_or_else(|| Bounds::new(event.position(), Size::default()));
                            shell.open_catalogue_page_menu(
                                menu_target.clone(),
                                at,
                                menu_opener.clone(),
                                window,
                                cx,
                            );
                        })),
                ),
            );
        let main = target.tree.as_ref().is_some_and(|tree| tree.is_main);
        let locked = metadata.is_some_and(|data| data.locked);
        let connecting = matches!(
            self.link,
            Link::Starting | Link::Connecting | Link::Failed { retrying: true, .. }
        );
        div()
            .flex_none()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .gap(px(if wide { 16. } else { 8. }))
                    .when(wide, |e| e.items_start().justify_between())
                    .when(!wide, |e| e.flex_col().items_start())
                    .child(info.when(!wide, |info| info.w_full()))
                    .child(actions),
            )
            .when(main || locked || target.missing || !target.online, |e| {
                e.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(12.))
                        .text_size(px(12.))
                        .text_color(t.muted)
                        .when(main, |row| row.child(tr(zh, "Main worktree", "主工作树")))
                        .when(locked, |row| {
                            let label = tr(zh, "Locked", "已锁定");
                            row.child(
                                div()
                                    .id("overview-worktree-locked")
                                    .accessibility_id("overview-worktree-locked")
                                    .role(Role::Status)
                                    .aria_label(label)
                                    .child(label),
                            )
                        })
                        .when(target.missing, |row| {
                            let label = tr(
                                zh,
                                "Folder deleted. History is available.",
                                "目录已删除，可查看历史",
                            );
                            row.child(
                                div()
                                    .id("overview-folder-missing")
                                    .accessibility_id("overview-folder-missing")
                                    .role(Role::Status)
                                    .aria_label(label)
                                    .text_color(t.danger)
                                    .child(label),
                            )
                        })
                        .when(!target.online && !self.fixture, |row| {
                            row.child(if connecting {
                                tr(zh, "Connecting…", "正在连接…")
                            } else {
                                tr(zh, "Disconnected", "未连接")
                            })
                        }),
                )
            })
            .when(
                !self.store.read(cx).loaded
                    || (target.project.git
                        && target.online
                        && !self.trees.contains_key(&target.project.id)),
                |e| {
                    e.child(div().text_size(px(12.)).text_color(t.muted).child(tr(
                        zh,
                        "Loading project…",
                        "正在读取项目…",
                    )))
                },
            )
            .into_any_element()
    }

    fn catalogue_sessions(
        &self,
        list: &mut CatalogueList,
        project: &sidebar::ProjectProjection<'_>,
        wide: bool,
        cx: &mut Context<Self>,
    ) {
        let entries = &project.recent;
        let older = project.older_sessions.as_slice();
        if entries.is_empty() && older.is_empty() {
            return;
        }
        list.section(tr(self.zh, "Recent sessions", "最近会话"));
        for entry in entries {
            self.catalogue_recent_row(list, project, entry, wide, cx);
        }
        let count = older.len();
        if count > 0
            && list.fold(
                "overview-older-sessions",
                if self.zh {
                    format!("更早的 {count} 个会话")
                } else {
                    format!("Earlier sessions ({count})")
                },
                self.p,
                cx,
            )
        {
            for entry in older {
                self.catalogue_recent_row(list, project, entry, wide, cx);
            }
        }
    }

    fn catalogue_recent_row(
        &self,
        list: &mut CatalogueList,
        project: &sidebar::ProjectProjection<'_>,
        entry: &ProjectRecent<'_>,
        wide: bool,
        cx: &mut Context<Self>,
    ) {
        match entry {
            ProjectRecent::Session(session) => {
                self.catalogue_conversation_rows(list, project, session, wide, cx)
            }
            ProjectRecent::Group(group) => {
                let members: Vec<_> = group
                    .members
                    .iter()
                    .filter_map(|member| {
                        self.sessions
                            .iter()
                            .find(|session| session.id == member.session_id && !session.archived)
                    })
                    .collect();
                let status = sidebar::aggregate_attention(&members);
                let status = if status == "ended" { "quiet" } else { status };
                let status_name = status_label(status, self.zh);
                let label = format!(
                    "{} {} · {status_name}",
                    tr(self.zh, "Open group", "打开群聊"),
                    group.title
                );
                list.row(
                    format!("overview-group-{}", group.id).into(),
                    label,
                    RowAction::Group(group.id.clone()),
                    0,
                    cx,
                    |row| {
                        row.child(icon("users", 16., self.p.muted))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(group.title.clone()),
                            )
                            .child(status_mark(
                                format!("overview-group-ring-{}", group.id).into(),
                                status,
                                status_name,
                                self.p,
                            ))
                            .when(wide, |row| {
                                row.child(time_label(&group.updated_at, self.p.muted))
                            })
                    },
                );
            }
        }
    }

    fn catalogue_conversation_rows(
        &self,
        list: &mut CatalogueList,
        project: &sidebar::ProjectProjection<'_>,
        session: &Session,
        wide: bool,
        cx: &mut Context<Self>,
    ) {
        self.catalogue_session_row(list, session, wide, 0, cx);
        let Some(children) = project.delegates.get(session.id.as_str()) else {
            return;
        };
        let (finished, active): (Vec<_>, Vec<_>) = children
            .iter()
            .copied()
            .partition(|child| sidebar::finished_delegate(child));
        for child in active {
            self.catalogue_session_row(list, child, wide, 1, cx);
        }
        let count = finished.len();
        if count > 0 {
            let label = if self.zh {
                format!("{count} 个已结束的子会话")
            } else {
                format!("Finished child sessions ({count})")
            };
            let id = format!("overview-delegate-{}", session.id);
            if list.fold(id, label, self.p, cx) {
                for child in finished {
                    self.catalogue_session_row(list, child, wide, 1, cx);
                }
            }
        }
    }

    fn catalogue_session_row(
        &self,
        list: &mut CatalogueList,
        session: &Session,
        wide: bool,
        indent: usize,
        cx: &mut Context<Self>,
    ) {
        let p = self.p;
        let id = session.id.clone();
        let status = session_status(session);
        let status_name = status_label(status, self.zh);
        let label = format!(
            "{} {} · {status_name}",
            tr(self.zh, "Open session", "打开会话"),
            session.title
        );
        list.row(
            format!("overview-session-{id}").into(),
            label,
            RowAction::Session(id.clone()),
            indent,
            cx,
            |row| {
                row.child(crate::tiles::tile(&session.provider, 16., &p))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(session.title.clone()),
                    )
                    .child(status_mark(
                        format!("overview-session-ring-{id}").into(),
                        status,
                        status_name,
                        p,
                    ))
                    .when(wide, |row| {
                        row.child(time_label(&session.updated_at, p.muted))
                    })
            },
        );
    }

    fn catalogue_branch_row(
        &self,
        list: &mut CatalogueList,
        target: &PageScope,
        item: &WorktreeProjection<'_>,
        branches: &[&WorktreeProjection<'_>],
        cx: &mut Context<Self>,
    ) {
        let p = self.p;
        let zh = self.zh;
        let tree = item.worktree;
        let title = tree
            .branch
            .as_deref()
            .unwrap_or_else(|| folder_name(&tree.path));
        let peers: Vec<_> = branches
            .iter()
            .filter(|candidate| {
                candidate.worktree.id != tree.id
                    && candidate
                        .worktree
                        .branch
                        .as_deref()
                        .unwrap_or_else(|| folder_name(&candidate.worktree.path))
                        == title
            })
            .map(|candidate| candidate.worktree.path.as_str())
            .collect();
        let title = if peers.is_empty() {
            title.to_owned()
        } else {
            format!("{title} · {}", distinct_folder_suffix(&tree.path, &peers))
        };
        let count = item.session_count;
        let active = item.active_session_count;
        let count_label = if zh {
            format!("{count} 个会话")
        } else if count == 1 {
            "1 session".into()
        } else {
            format!("{count} sessions")
        };
        // A row says only what is there: no "0 sessions", no mark for a quiet branch.
        let shown_count = (count > 0).then(|| count_label.clone());
        let attention = if item.pending_count > 0 {
            "needs"
        } else if item.attention == "ended" {
            "quiet"
        } else {
            item.attention
        };
        let status = status_label(attention, zh);
        let missing = tree.missing.then(|| tr(zh, "Folder deleted", "目录已删除"));
        let label = if zh {
            format!("打开分支 {title}，{count_label}，{active} 个运行中，{status}")
        } else {
            format!("Open branch {title}, {count_label}, {active} running, {status}")
        };
        let label = missing.map_or(label.clone(), |missing| format!("{label} · {missing}"));
        let t: mac::Tokens = p.into();
        list.row(
            format!("overview-tree-{}", tree.id).into(),
            label,
            RowAction::Branch(target.for_branch(tree)),
            0,
            cx,
            |row| {
                row.child(tool_icon("git-branch", 16., p, t.surface))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .when_some(shown_count, |row, count_label| {
                        row.child(
                            div()
                                .flex_none()
                                .text_color(t.muted)
                                .text_size(px(12.))
                                .child(count_label),
                        )
                    })
                    .when_some(missing, |row, missing| {
                        row.child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(t.danger)
                                .child(missing),
                        )
                    })
                    .when(attention != "quiet", |row| {
                        row.child(status_mark(
                            format!("overview-tree-ring-{}", tree.id).into(),
                            attention,
                            status,
                            p,
                        ))
                    })
            },
        );
    }
}

fn catalogue_button(id: &'static str, label: &'static str, t: mac::Tokens) -> Button {
    mac::style_button(
        Button::new(id)
            .accessibility_id(id)
            .accessibility_label(label),
        t,
        mac::ButtonKind::Ghost,
    )
    .h(px(28.))
    .gap(px(6.))
}

fn folder_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(trimmed)
}

fn distinct_folder_suffix(path: &str, peers: &[&str]) -> String {
    let path = menus::display_path(path);
    let parts: Vec<_> = path
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    let keys: Vec<_> = peers.iter().map(|peer| sidebar::canonical(peer)).collect();
    for count in 1..parts.len() {
        let suffix = parts[parts.len() - count..].join("/");
        let key = sidebar::canonical(&suffix);
        if !keys.iter().any(|peer| {
            peer == &key
                || peer
                    .strip_suffix(&key)
                    .is_some_and(|prefix| prefix.ends_with('/'))
        }) {
            return suffix;
        }
    }
    path
}

fn session_status(session: &Session) -> &'static str {
    let state = sidebar::attention(session);
    if state == "ended" && !sidebar::ended(session) {
        "quiet"
    } else {
        state
    }
}

fn status_label(status: &str, zh: bool) -> &'static str {
    match status {
        "needs" => tr(zh, "Needs you", "待处理"),
        "failed" => tr(zh, "Failed", "出错"),
        "stalled" => tr(zh, "Interrupted", "已中断"),
        "running" => tr(zh, "Running", "运行中"),
        "ended" => tr(zh, "Ended", "已结束"),
        _ => tr(zh, "Quiet", "安静"),
    }
}

fn status_mark(id: SharedString, status: &str, label: &'static str, p: Palette) -> Div {
    let ink = match status {
        "needs" | "stalled" => p.warning,
        "running" => mac::ring_ink(p.dark, p.running),
        "failed" => p.danger,
        _ => p.muted,
    };
    let glyph = match status {
        "needs" | "stalled" => "triangle-alert",
        "failed" => "circle-x",
        _ => "circle",
    };
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.))
        .text_size(px(12.))
        .text_color(p.muted)
        .child(mac::status_ring(
            id,
            icon(glyph, 8., ink),
            8.,
            (status == "running").then_some(ink),
        ))
        .child(label)
}

fn time_label(iso: &str, color: Hsla) -> Div {
    let formatted = chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|stamp| {
            let local = stamp.with_timezone(&chrono::Local);
            let pattern = if local.date_naive() == chrono::Local::now().date_naive() {
                "%H:%M"
            } else {
                "%m-%d"
            };
            local.format(pattern).to_string()
        })
        .unwrap_or_default();
    div()
        .flex_none()
        .text_size(px(12.))
        .text_color(color)
        .child(formatted)
}

#[cfg(test)]
mod tests {
    use super::{
        DraftScope, PageScope, ProjectRow, WbScope, Worktree, distinct_folder_suffix, folder_name,
    };

    #[test]
    fn full_path_tail_distinguishes_identical_branch_names_and_folder_names() {
        assert_eq!(
            distinct_folder_suffix("D:/one/src/topic", &["D:/two/src/topic"]),
            "one/src/topic"
        );
        assert_eq!(
            distinct_folder_suffix(r"\\?\D:\one\feature", &["D:/two/some-feature"]),
            "feature"
        );
        assert_eq!(folder_name(r"\\?\D:\a\detached\"), "detached");
    }

    #[test]
    fn drafts_use_the_page_machine_and_folder_including_the_explicit_project_root() {
        let project = ProjectRow {
            id: "project".into(),
            name: "Project".into(),
            path: "D:/project".into(),
            git: true,
            pinned: false,
        };
        let target = PageScope {
            scope: WbScope {
                project_id: project.id.clone(),
                worktree_path: None,
            },
            folder: project.path.clone(),
            project,
            local: true,
            online: true,
            missing: false,
            tree: None,
        };
        assert_eq!(
            target.draft(None),
            DraftScope {
                machine: Some("local".into()),
                project_id: Some("project".into()),
                worktree_path: Some("D:/project".into()),
                agent: None,
            }
        );
        let branch = target.for_branch(&Worktree {
            id: "branch".into(),
            branch: Some("dev".into()),
            path: "D:/dev".into(),
            is_main: false,
            missing: true,
        });
        assert_eq!(branch.draft(None).worktree_path.as_deref(), Some("D:/dev"));
        assert!(!branch.available());
    }
}
