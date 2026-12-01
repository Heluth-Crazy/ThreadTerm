use super::*;
use gpui_kit::component::input::{Input, InputState};
use threadterm_mac as mac;

pub(super) struct HeaderBranchMenu {
    scope: WbScope,
    anchor: Bounds<Pixels>,
    branches: Vec<(String, Option<String>)>,
    loading: bool,
    branch: Entity<InputState>,
    path: Entity<InputState>,
    issue: Option<String>,
    current: Option<String>,
    creating: bool,
    active: usize,
    scroll: ScrollHandle,
    list_focus: FocusHandle,
    opener: FocusHandle,
    catalogue: bool,
    create_only: bool,
}

impl Shell {
    fn activate_header_branch(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.header_branch.as_ref() else {
            return;
        };
        let Some((branch, worktree)) = menu.branches.get(index).cloned() else {
            return;
        };
        let scope = menu.scope.clone();
        if menu.creating {
            return;
        }
        if menu.current.as_ref() == Some(&branch) {
            let opener = menu.opener.clone();
            self.header_branch = None;
            opener.focus(window, cx);
            cx.notify();
            return;
        }
        if let Some(path) = worktree {
            if menu.catalogue {
                self.open_catalogue(WbScope { project_id: scope.project_id, worktree_path: Some(path) }, cx);
                return;
            }
            let project_root = self
                .projects
                .iter()
                .find(|p| p.id == scope.project_id)
                .map(|p| p.path.as_str());
            let session = self
                .sessions
                .iter()
                .filter(|session| {
                    session.project_id.as_ref() == Some(&scope.project_id)
                        && self.store.read(cx).current_terminal(session)
                        && session
                            .worktree_path
                            .as_deref()
                            .or(project_root)
                            .is_some_and(|root| {
                                sidebar::canonical(root) == sidebar::canonical(&path)
                            })
                })
                .max_by_key(|s| &s.updated_at)
                .map(|session| session.id.clone());
            self.header_branch = None;
            if let Some(id) = session {
                self.open_session(id, window, cx);
            } else {
                self.open_catalogue(
                    WbScope {
                        project_id: scope.project_id,
                        worktree_path: Some(path),
                    },
                    cx,
                );
            }
            return;
        }
        let owner = menu.branch.entity_id();
        self.header_branch.as_mut().unwrap().creating = true;
        let mut params = serde_json::json!(scope);
        params["branch"] = serde_json::json!(branch);
        params["operationId"] = serde_json::json!(crate::store::operation_id());
        // The runtime checks for conflicting local changes before switching.
        let request = self.store.read(cx).request("git.checkout", params);
        cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            let _ = this.update_in(cx, |shell, window, cx| {
                let Some(menu) = shell
                    .header_branch
                    .as_mut()
                    .filter(|m| m.branch.entity_id() == owner)
                else {
                    return;
                };
                match result {
                    Ok(_) => {
                        let opener = menu.opener.clone();
                        if menu.catalogue {
                            shell.runs.scope_changed();
                        }
                        shell.header_branch = None;
                        shell.header_git = None;
                        opener.focus(window, cx);
                        shell.store.update(cx, |store, cx| store.reload_soon(cx));
                    }
                    Err(error) => {
                        menu.creating = false;
                        menu.issue = Some(error.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn open_header_branch_menu(
        &mut self,
        scope: WbScope,
        anchor: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_branch_picker(scope, anchor, None, false, window, cx);
    }

    pub(super) fn open_branch_picker(
        &mut self,
        scope: WbScope,
        anchor: Bounds<Pixels>,
        catalogue_opener: Option<FocusHandle>,
        create_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let branch = cx.new(|cx| {
            InputState::new(window, cx).placeholder(if self.zh {
                "新分支名称"
            } else {
                "New branch name"
            })
        });
        let path = cx.new(|cx| {
            InputState::new(window, cx).placeholder(if self.zh {
                "工作树完整路径"
            } else {
                "Full worktree path"
            })
        });
        let list_focus = cx.focus_handle();
        let owner = branch.entity_id();
        let catalogue = catalogue_opener.is_some();
        if create_only {
            branch.update(cx, |input, cx| input.focus(window, cx));
        }
        self.header_branch = Some(HeaderBranchMenu {
            scope: scope.clone(),
            anchor,
            branches: Vec::new(),
            loading: true,
            branch,
            path,
            issue: None,
            current: None,
            creating: false,
            active: 0,
            scroll: ScrollHandle::new(),
            list_focus: list_focus.clone(),
            opener: catalogue_opener.unwrap_or_else(|| self.branch_crumb_focus.clone()),
            catalogue,
            create_only,
        });
        if !create_only {
            list_focus.focus(window, cx);
        }
        let request = self
            .store
            .read(cx)
            .request("git.branches", serde_json::json!(scope));
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |shell, cx| {
                let Some(menu) = shell
                    .header_branch
                    .as_mut()
                    .filter(|menu| menu.branch.entity_id() == owner)
                else {
                    return;
                };
                menu.loading = false;
                match result {
                    Ok(value) => {
                        menu.current = value["current"].as_str().map(str::to_owned);
                        menu.branches = value["branches"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|row| row["remote"] != true && row["worktreeMissing"] != true)
                            .filter_map(|row| {
                                Some((
                                    row["name"].as_str()?.to_owned(),
                                    row["worktreePath"].as_str().map(str::to_owned),
                                ))
                            })
                            .collect();
                        menu.active = menu
                            .branches
                            .iter()
                            .position(|(name, _)| Some(name) == menu.current.as_ref())
                            .unwrap_or(0);
                        menu.scroll.scroll_to_item(menu.active + 1);
                    }
                    Err(error) => menu.issue = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_header_branch_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.header_branch.as_ref()?;
        let p = self.p;
        let zh = self.zh;
        let scope = menu.scope.clone();
        let anchor = menu.anchor;
        let row = |id: SharedString, label: SharedString, active: bool| {
            mac::menu_item(id, label, p.into(), active, false)
        };
        let branches = if menu.create_only { &[][..] } else { menu.branches.as_slice() };
        let branch_input = menu.branch.clone();
        let path_input = menu.path.clone();
        let creating = menu.creating;
        let active = menu.active;
        let branch_count = branches.len();
        let list_focus = menu.list_focus.clone();
        let scroll = menu.scroll.clone();
        let height = (window.viewport_size().height - px(18.)).min(px(460.));
        let opener = menu.opener.clone();
        Some(
            div()
                .id("header-branch-scrim")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.header_branch = None;
                        cx.notify();
                    }),
                )
                .child(deferred(
                    mac::menu_below(anchor, mac::MenuAlignment::Leading)
                        .child(
                            mac::menu(p.into())
                                .id("header-branch-menu")
                                .w(px(320.))
                                .max_h(height)
                                .overflow_y_scroll()
                                .track_scroll(&scroll)
                                .track_focus(&list_focus)
                                .tab_stop(true)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .capture_key_down(cx.listener(
                                    move |this, event: &KeyDownEvent, window, cx| {
                                        let Some(menu) = this.header_branch.as_mut() else {
                                            return;
                                        };
                                        let key = event.keystroke.key.as_str();
                                        if key != "escape" && !menu.list_focus.is_focused(window) {
                                            return;
                                        }
                                        match key {
                                            "escape" => {
                                                this.header_branch = None;
                                                opener.focus(window, cx);
                                                cx.notify();
                                            }
                                            "up" if branch_count > 0 => {
                                                menu.active = menu.active.saturating_sub(1);
                                                scroll.scroll_to_item(menu.active + 1);
                                                cx.notify();
                                            }
                                            "down" if branch_count > 0 => {
                                                menu.active =
                                                    (menu.active + 1).min(branch_count - 1);
                                                scroll.scroll_to_item(menu.active + 1);
                                                cx.notify();
                                            }
                                            "home" if branch_count > 0 => {
                                                menu.active = 0;
                                                scroll.scroll_to_item(1);
                                                cx.notify();
                                            }
                                            "end" if branch_count > 0 => {
                                                menu.active = branch_count - 1;
                                                scroll.scroll_to_item(menu.active + 1);
                                                cx.notify();
                                            }
                                            "enter" if branch_count > 0 => {
                                                let index = menu.active;
                                                let _ = menu;
                                                this.activate_header_branch(index, window, cx);
                                            }
                                            _ => return,
                                        }
                                        cx.stop_propagation();
                                    },
                                ))
                                .gap(px(4.))
                                .when(!menu.create_only, |card| card.child(
                                    div()
                                        .px(px(6.))
                                        .text_size(px(11.))
                                        .text_color(p.muted)
                                        .child(if zh { "切换分支" } else { "Switch branch" }),
                                ))
                                .when(menu.loading, |card| {
                                    card.child(
                                        div().px(px(8.)).py(px(6.)).text_color(p.muted).child(
                                            if zh {
                                                "正在读取分支…"
                                            } else {
                                                "Loading branches…"
                                            },
                                        ),
                                    )
                                })
                                .children(branches.iter().enumerate().map(|(index, (name, _))| {
                                    row(
                                        SharedString::from(format!("header-branch-{name}")),
                                        name.clone().into(),
                                        active == index,
                                    )
                                    .accessibility_id(format!("header-branch-{name}"))
                                    .role(Role::MenuItem)
                                    .aria_label(name.clone())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.activate_header_branch(index, window, cx)
                                    }))
                                    .child(mac::menu_ink(
                                        icon(
                                            if menu.current.as_ref() == Some(name) {
                                                "check"
                                            } else {
                                                "git-branch"
                                            },
                                            13.,
                                            p.muted,
                                        ),
                                        p.muted,
                                        active == index,
                                    ))
                                    .child(name.clone())
                                }))
                                .when(!menu.create_only, |card| card.child(mac::separator(p.into())))
                                .child(
                                    div()
                                        .px(px(6.))
                                        .text_size(px(11.))
                                        .text_color(p.muted)
                                        .child(if zh {
                                            "新建工作树"
                                        } else {
                                            "New worktree"
                                        }),
                                )
                                .child(
                                    Input::new(&branch_input)
                                        .accessibility_id("header-worktree-branch"),
                                )
                                .child(
                                    Input::new(&path_input)
                                        .accessibility_id("header-worktree-path"),
                                )
                                .when_some(menu.issue.clone(), |card, issue| {
                                    card.child(
                                        div()
                                            .px(px(6.))
                                            .text_size(px(11.))
                                            .text_color(p.danger)
                                            .child(issue),
                                    )
                                })
                                .child(
                                    row(
                                        "header-create-worktree".into(),
                                        if zh {
                                            "新建工作树"
                                        } else {
                                            "Create worktree"
                                        }
                                        .into(),
                                        false,
                                    )
                                    .role(Role::Button)
                                    .accessibility_id("header-create-worktree")
                                    .focusable(true)
                                    .tab_stop(true)
                                    .focus_visible(move |style| {
                                        style.border_2().border_color(p.primary)
                                    })
                                    .opacity(if creating { 0.5 } else { 1. })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.create_header_worktree(scope.clone(), cx)
                                    }))
                                    .child(mac::menu_ink(
                                        icon("plus", 13., p.muted),
                                        p.muted,
                                        false,
                                    ))
                                    .child(if zh {
                                        "新建工作树"
                                    } else {
                                        "Create worktree"
                                    }),
                                )
                                .with_animation(
                                    "header-branch-fade",
                                    Animation::new(std::time::Duration::from_millis(120)),
                                    |el, progress| el.opacity(progress),
                                ),
                        ),
                ))
                .into_any_element(),
        )
    }

    fn create_header_worktree(&mut self, scope: WbScope, cx: &mut Context<Self>) {
        let Some(menu) = self
            .header_branch
            .as_ref()
            .filter(|menu| menu.scope == scope)
        else {
            return;
        };
        let branch = menu.branch.read(cx).value().trim().to_owned();
        let path = menu.path.read(cx).value().trim().to_owned();
        let create_existing = menu.branches.iter().any(|(name, _)| name == &branch);
        let owner = menu.branch.entity_id();
        let base = self
            .header_git
            .as_ref()
            .filter(|g| g.scope == scope)
            .and_then(|g| g.head.clone())
            .or_else(|| menu.current.clone());
        if menu.creating {
            return;
        }
        if branch.is_empty() || path.is_empty() {
            if let Some(menu) = self.header_branch.as_mut() {
                menu.issue = Some(if self.zh {
                    "请填写分支名称和完整路径。".into()
                } else {
                    "Enter a branch name and full path.".into()
                });
            }
            cx.notify();
            return;
        }
        if !std::path::Path::new(&path).is_absolute() {
            if let Some(menu) = self.header_branch.as_mut() {
                menu.issue = Some(if self.zh {
                    "工作树路径必须是完整路径。".into()
                } else {
                    "The worktree path must be absolute.".into()
                });
            }
            cx.notify();
            return;
        }
        if let Some(menu) = self.header_branch.as_mut() {
            menu.creating = true;
            menu.issue = None;
        }
        let mut params = serde_json::json!({"projectId": scope.project_id, "path": path, "branch": branch, "createBranch": !create_existing, "operationId": crate::store::operation_id()});
        if !create_existing && let Some(base) = base {
            params["startPoint"] = base.into();
        }
        cx.notify();
        let request = self.store.read(cx).request("worktree.create", params);
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |shell, cx| match result {
                Ok(value) => {
                    if !shell
                        .header_branch
                        .as_ref()
                        .is_some_and(|menu| menu.branch.entity_id() == owner)
                    {
                        return;
                    }
                    shell.header_branch = None;
                    shell.store.update(cx, |store, cx| store.reload_soon(cx));
                    if let Some(path) = value["path"].as_str() {
                        shell.open_catalogue(
                            WbScope {
                                project_id: scope.project_id.clone(),
                                worktree_path: Some(path.into()),
                            },
                            cx,
                        );
                    }
                }
                Err(error) => {
                    if let Some(menu) = shell
                        .header_branch
                        .as_mut()
                        .filter(|menu| menu.branch.entity_id() == owner)
                    {
                        menu.creating = false;
                        menu.issue = Some(error.to_string());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}
