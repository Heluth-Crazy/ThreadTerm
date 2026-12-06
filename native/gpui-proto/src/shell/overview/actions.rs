use super::*;
use gpui_kit::component::input::{Input, InputState};

pub(super) enum CatalogueOverlay {
    Menu(PageMenu),
    Relocate(Relocation),
    Files {
        workbench: Entity<Workbench>,
        opener: FocusHandle,
        close_focus: FocusHandle,
    },
}

pub(super) struct PageMenu {
    target: PageScope,
    anchor: Bounds<Pixels>,
    opener: FocusHandle,
    items: Vec<(PageAction, FocusHandle)>,
}

pub(super) struct Relocation {
    target: PageScope,
    input: Entity<InputState>,
    opener: FocusHandle,
    error: Option<String>,
}

#[derive(Clone, Copy)]
pub(super) enum PageAction {
    Usage,
    Editor,
    Explorer,
    Files,
    CopyPath,
    CopyBranch,
    CreateWorktree,
    SwitchBranch,
    Refresh,
    ProjectSettings,
    Pin,
    Archive,
}

impl PageAction {
    fn label(self, target: &PageScope, zh: bool) -> &'static str {
        let (en, cn) = match self {
            Self::Usage => ("Project usage", "项目用量"),
            Self::Editor => ("Open in editor", "在编辑器中打开"),
            Self::Explorer => ("Open in Explorer", "在资源管理器中打开"),
            Self::Files => ("Browse files", "浏览文件"),
            Self::CopyPath => ("Copy path", "复制路径"),
            Self::CopyBranch => ("Copy branch name", "复制分支名"),
            Self::CreateWorktree => ("New worktree…", "新建工作树…"),
            Self::SwitchBranch => ("Switch Git branch…", "切换 Git 分支…"),
            Self::Refresh => ("Refresh", "刷新"),
            Self::ProjectSettings => ("Rename project…", "重命名项目…"),
            Self::Pin if target.project.pinned => ("Unpin project", "取消置顶"),
            Self::Pin => ("Pin project", "置顶项目"),
            Self::Archive => ("Archive project…", "归档项目…"),
        };
        tr(zh, en, cn)
    }

    fn id(self) -> &'static str {
        match self {
            Self::Usage => "overview-menu-usage",
            Self::Editor => "overview-menu-editor",
            Self::Explorer => "overview-menu-explorer",
            Self::Files => "overview-menu-files",
            Self::CopyPath => "overview-menu-copy-path",
            Self::CopyBranch => "overview-menu-copy-branch",
            Self::CreateWorktree => "overview-menu-new-worktree",
            Self::SwitchBranch => "overview-menu-switch-branch",
            Self::Refresh => "overview-menu-refresh",
            Self::ProjectSettings => "overview-menu-project-settings",
            Self::Pin => "overview-menu-pin",
            Self::Archive => "overview-menu-archive",
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Self::Usage => "chart-no-axes-column",
            Self::Editor => "code",
            Self::Explorer | Self::Files => "folder-open",
            Self::CopyPath | Self::CopyBranch => "copy",
            Self::CreateWorktree => "plus",
            Self::SwitchBranch => "git-branch",
            Self::Refresh => "refresh-cw",
            Self::ProjectSettings => "pencil",
            Self::Pin => "pin",
            Self::Archive => "archive",
        }
    }
}

impl Shell {
    pub(super) fn open_catalogue_usage(
        &mut self,
        scope: WbScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_usage_for_project(scope.project_id.clone(), window, cx);
        self.catalogue_pages.usage_parent = Some(scope);
    }

    pub(super) fn open_catalogue_row_menu(
        &mut self,
        row: &RowControl,
        opener: FocusHandle,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let anchor = row
            .trigger
            .bounds()
            .unwrap_or_else(|| Bounds::new(position, Size::default()));
        let at = mac::MenuPosition::Below(anchor, mac::MenuAlignment::Trailing);
        self.previous_focus = Some(opener.downgrade());
        match &row.action {
            RowAction::Session(id) => self.open_session_menu(id, at, cx),
            RowAction::Group(id) => self.open_group_menu(id, at, cx),
            RowAction::Branch(target) => {
                self.open_catalogue_page_menu(target.clone(), anchor, opener, window, cx)
            }
            RowAction::Fold => {}
        }
    }

    pub(super) fn open_catalogue_page_menu(
        &mut self,
        target: PageScope,
        anchor: Bounds<Pixels>,
        opener: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use PageAction::*;
        let mut actions = Vec::new();
        if target.available() {
            if target.local {
                if self.has_local_editor() {
                    actions.push(Editor);
                }
                actions.push(Explorer);
            } else {
                actions.push(Files);
            }
        }
        actions.push(CopyPath);
        if target.branch()
            && target
                .tree
                .as_ref()
                .is_some_and(|tree| tree.branch.is_some())
        {
            actions.push(CopyBranch);
        }
        if target.available() && target.project.git {
            actions.push(CreateWorktree);
            if target.branch() {
                actions.push(SwitchBranch);
            }
        }
        actions.push(Usage);
        if target.online {
            actions.push(Refresh);
            if !target.branch() {
                actions.extend([ProjectSettings, Pin, Archive]);
            }
        }
        let items: Vec<_> = actions
            .into_iter()
            .map(|action| (action, cx.focus_handle()))
            .collect();
        let initial = items[0].1.clone();
        self.catalogue_pages.overlay = Some(CatalogueOverlay::Menu(PageMenu {
            target,
            anchor,
            opener,
            items,
        }));
        initial.focus(window, cx);
        cx.notify();
    }

    fn apply_catalogue_page_action(
        &mut self,
        action: PageAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(CatalogueOverlay::Menu(menu)) = self.catalogue_pages.overlay.take() else {
            return;
        };
        let target = menu.target;
        let opener = menu.opener;
        opener.focus(window, cx);
        match action {
            PageAction::Usage => {
                let scope = self.catalogue_scope.clone().unwrap_or(target.scope);
                self.open_catalogue_usage(scope, window, cx);
            }
            PageAction::Editor => self.open_preferred_editor(target.folder, cx),
            PageAction::Explorer => self.reveal_local_folder(target.folder, cx),
            PageAction::Files => self.open_catalogue_files(target.scope, opener, window, cx),
            PageAction::CopyPath => cx.write_to_clipboard(ClipboardItem::new_string(
                menus::display_path(&target.folder),
            )),
            PageAction::CopyBranch => {
                if let Some(branch) = target.tree.and_then(|tree| tree.branch) {
                    cx.write_to_clipboard(ClipboardItem::new_string(branch));
                }
            }
            PageAction::CreateWorktree | PageAction::SwitchBranch => self.open_branch_picker(
                target.scope,
                menu.anchor,
                Some(opener),
                matches!(action, PageAction::CreateWorktree),
                window,
                cx,
            ),
            PageAction::Refresh => {
                self.runs.scope_changed();
                self.store.update(cx, |store, cx| store.reload_soon(cx));
            }
            PageAction::ProjectSettings => self.begin_rename(
                None,
                Some(target.project.id),
                target.project.name,
                window,
                cx,
            ),
            PageAction::Pin => self.pin_project(target.project.id, cx),
            PageAction::Archive => self.confirm_catalogue_visibility(
                "project",
                target.project.id.clone(),
                target.project.name,
                "archived",
                Some(target.project.id),
                None,
                window,
                cx,
            ),
        }
        cx.notify();
    }

    fn open_catalogue_files(
        &mut self,
        scope: WbScope,
        opener: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.store.read(cx).client() else {
            return;
        };
        let lang = if self.zh {
            WbLanguage::Chinese
        } else {
            WbLanguage::English
        };
        let theme = Self::panel_theme(&self.p);
        let workbench = cx.new(|cx| {
            let mut wb = Workbench::new(client, scope, lang, theme, window, cx);
            wb.set_strip(false, cx);
            wb
        });
        let close_focus = cx.focus_handle();
        close_focus.focus(window, cx);
        self.catalogue_pages.overlay = Some(CatalogueOverlay::Files {
            workbench,
            opener,
            close_focus,
        });
    }

    pub(super) fn open_catalogue_relocation(
        &mut self,
        target: PageScope,
        opener: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx
            .new(|cx| InputState::new(window, cx).placeholder(menus::display_path(&target.folder)));
        input.update(cx, |input, cx| input.focus(window, cx));
        self.catalogue_pages.overlay = Some(CatalogueOverlay::Relocate(Relocation {
            target,
            input,
            opener,
            error: None,
        }));
        cx.notify();
    }

    fn choose_catalogue_relocation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(CatalogueOverlay::Relocate(sheet)) = &self.catalogue_pages.overlay else {
            return;
        };
        let owner = sheet.input.entity_id();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |shell, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = shell.update_in(cx, |shell, window, cx| {
                let Some(CatalogueOverlay::Relocate(sheet)) = &shell.catalogue_pages.overlay else {
                    return;
                };
                if sheet.input.entity_id() == owner {
                    sheet.input.update(cx, |input, cx| {
                        input.set_value(path.to_string_lossy().into_owned(), window, cx);
                        input.focus(window, cx);
                    });
                }
            });
        })
        .detach();
    }

    fn relocate_catalogue_folder(&mut self, cx: &mut Context<Self>) {
        if self.catalogue_pages.relocating.is_some() {
            return;
        }
        let Some(CatalogueOverlay::Relocate(sheet)) = &mut self.catalogue_pages.overlay else {
            return;
        };
        let Some(worktree) = &sheet.target.tree else {
            return;
        };
        let path = sheet.input.read(cx).value().trim().to_owned();
        if path.is_empty() {
            sheet.error = Some(
                tr(
                    self.zh,
                    "Enter the existing folder’s full path.",
                    "请输入现有目录的完整路径。",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        sheet.error = None;
        let scope = sheet.target.scope.clone();
        let id = worktree.id.clone();
        let owner = sheet.input.entity_id();
        self.catalogue_pages.relocating = Some(id.clone());
        let request = self.store.read(cx).request("worktree.relocate",
            serde_json::json!({"id": id, "path": path, "operationId": crate::store::operation_id()}));
        cx.spawn(async move |shell, cx| {
            let result = request.await;
            let _ = shell.update(cx, |shell, cx| {
                shell.catalogue_pages.relocating = None;
                let current = matches!(&shell.catalogue_pages.overlay,
                    Some(CatalogueOverlay::Relocate(sheet)) if sheet.input.entity_id() == owner);
                match result {
                    Ok(value) => {
                        shell.store.update(cx, |store, cx| store.reload_soon(cx));
                        if current && let Some(path) = value["path"].as_str() {
                            shell.open_catalogue(
                                WbScope {
                                    worktree_path: Some(path.to_owned()),
                                    ..scope
                                },
                                cx,
                            );
                        }
                    }
                    Err(error) => {
                        if let Some(CatalogueOverlay::Relocate(sheet)) =
                            &mut shell.catalogue_pages.overlay
                            && sheet.input.entity_id() == owner
                        {
                            sheet.error = Some(error.message);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn close_catalogue_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opener = match self.catalogue_pages.overlay.take() {
            Some(CatalogueOverlay::Menu(menu)) => menu.opener,
            Some(CatalogueOverlay::Relocate(sheet)) => sheet.opener,
            Some(CatalogueOverlay::Files { opener, .. }) => opener,
            None => return,
        };
        opener.focus(window, cx);
        cx.notify();
    }
}

impl Shell {
    pub(in crate::shell) fn catalogue_page_overlay_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.catalogue_pages.overlay.is_none() {
            return false;
        }
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            self.close_catalogue_overlay(window, cx);
        } else if let Some(CatalogueOverlay::Menu(menu)) = &self.catalogue_pages.overlay {
            if !matches!(key, "up" | "down" | "tab") {
                return false;
            }
            let count = menu.items.len();
            let backwards = key == "up" || (key == "tab" && event.keystroke.modifiers.shift);
            let next = match menu
                .items
                .iter()
                .position(|(_, focus)| focus.is_focused(window))
            {
                Some(i) if backwards => (i + count - 1) % count,
                Some(i) => (i + 1) % count,
                None if backwards => count - 1,
                None => 0,
            };
            menu.items[next].1.focus(window, cx);
        } else {
            return false;
        }
        cx.stop_propagation();
        true
    }

    pub(in crate::shell) fn render_catalogue_page_overlay(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t: mac::Tokens = self.p.into();
        let zh = self.zh;
        let viewport = window.viewport_size();
        let dismiss = cx.listener(|shell, _, window, cx| shell.close_catalogue_overlay(window, cx));
        Some(match self.catalogue_pages.overlay.as_ref()? {
            CatalogueOverlay::Menu(menu) => div()
                .id("overview-action-scrim")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(MouseButton::Left, dismiss)
                .child(deferred(
                    mac::menu_below(menu.anchor, mac::MenuAlignment::Trailing).child(
                        mac::menu(t)
                            .id("overview-action-menu")
                            .accessibility_id("overview-action-menu")
                            .role(Role::Menu)
                            .aria_label(tr(zh, "More actions", "更多操作"))
                            .w(px(220.))
                            .max_h((viewport.height - px(16.)).max(px(0.)))
                            .overflow_y_scroll()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .children(menu.items.iter().map(|(action, focus)| {
                                let label = action.label(&menu.target, zh);
                                let action = *action;
                                let glyph = action.glyph();
                                // The one menu system (standard §4): 24 px rows, neutral highlight.
                                mac::menu_item(action.id(), label, t, false, false)
                                .accessibility_id(action.id())
                                .track_focus(focus)
                                .child(tool_icon(glyph, 14., self.p, t.menu_fill()))
                                .child(label)
                                .on_click(cx.listener(
                                    move |shell, _, window, cx| {
                                        shell.apply_catalogue_page_action(action, window, cx)
                                    },
                                ))
                            })),
                    ),
                ))
                .into_any_element(),
            CatalogueOverlay::Relocate(sheet) => {
                let label = tr(zh, "Locate folder", "重新定位目录");
                let busy = self.catalogue_pages.relocating.is_some();
                mac::scrim().id("overview-relocate-scrim").items_center().justify_center().flex()
                    // An outside click closes it, as the button and Esc do (standard §6).
                    .on_click(cx.listener(|shell, _, window, cx| shell.close_catalogue_overlay(window, cx)))
                    .child(mac::dialog("overview-relocate-sheet", label, t).w(px(440.)).max_w(viewport.width - px(24.))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(mac::dialog_header().child(label))
                        .child(mac::dialog_body()
                            .child(tr(zh, "Enter the folder’s current location. Files stay where they are.", "请输入目录当前所在的路径。文件将留在原处。"))
                            .child(div().flex().items_center().gap(px(8.))
                                .child(mac::field(t).flex_1().min_w_0().child(Input::new(&sheet.input).appearance(false).bordered(false)
                                    .focus_bordered(false).px_0().accessibility_id("overview-relocate-path")
                                    .aria_label(tr(zh, "Existing absolute path", "现有绝对路径"))))
                                .when(sheet.target.local, |row| row.child(
                                    mac::button("overview-relocate-browse", tr(zh, "Browse…", "浏览…"), t, mac::ButtonKind::Default)
                                        .disabled(busy).on_click(cx.listener(|shell, _, window, cx| shell.choose_catalogue_relocation(window, cx))),
                                )))
                            .when_some(sheet.error.clone(), |body, error| body
                                .child(div().text_color(t.danger).child(tr(zh, "This folder could not be located.", "无法定位到这个目录。")))
                                .child(mac::technical_details_keyed("overview-relocate-technical", error, zh, t, window, cx))))
                        .child(mac::dialog_footer()
                            .child(mac::button("overview-relocate-cancel", tr(zh, "Cancel", "取消"), t, mac::ButtonKind::Default)
                                .on_click(cx.listener(|shell, _, window, cx| shell.close_catalogue_overlay(window, cx))))
                            .child(mac::button("overview-relocate-confirm",
                                if busy { tr(zh, "Locating…", "正在定位…") } else { label }, t, mac::ButtonKind::Primary)
                                .disabled(busy).on_click(cx.listener(|shell, _, _, cx| shell.relocate_catalogue_folder(cx))))))
                    .into_any_element()
            }
            CatalogueOverlay::Files {
                workbench,
                close_focus,
                ..
            } => {
                let label = tr(zh, "Project files", "项目文件");
                mac::scrim()
                    .id("overview-files-scrim")
                    .items_center()
                    .justify_center()
                    .flex()
                    .on_click(cx.listener(|shell, _, window, cx| shell.close_catalogue_overlay(window, cx)))
                    .child(
                        mac::dialog("overview-files", label, t)
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .w(px(900.))
                            .h(px(680.))
                            .max_w(viewport.width - px(24.))
                            .max_h(viewport.height - px(64.))
                            .child(
                                mac::dialog_header().child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(label)
                                        .child(
                                            mac::button(
                                                "overview-files-close",
                                                tr(zh, "Close", "关闭"),
                                                t,
                                                mac::ButtonKind::Ghost,
                                            )
                                            .track_focus(close_focus)
                                            .on_click(
                                                cx.listener(|shell, _, window, cx| {
                                                    shell.close_catalogue_overlay(window, cx)
                                                }),
                                            ),
                                        ),
                                ),
                            )
                            .child(div().flex_1().min_h_0().w_full().child(workbench.clone())),
                    )
                    .into_any_element()
            }
        })
    }
}
