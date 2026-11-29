use super::*;

pub enum FormTarget {
    Create {
        source: Option<(String, String)>,
    },
    Member {
        id: String,
        revision: u64,
        members: Vec<GroupMember>,
        member: Option<GroupMember>,
        handle: String,
    },
}

struct Seat {
    provider: String,
    handle: Entity<InputState>,
    read_only: bool,
    _subscription: Subscription,
}

pub struct Form {
    target: FormTarget,
    project: Option<String>,
    cwd: Entity<InputState>,
    title: Entity<InputState>,
    seats: Vec<Seat>,
    checks: Option<Prerequisites>,
    check_task: Option<Task<()>>,
    chooser: Option<usize>,
    notices: bool,
    issue: Option<String>,
    busy: bool,
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    p: Palette,
    _subscription: Subscription,
}

impl Form {
    pub fn new(
        target: FormTarget,
        location: (Option<String>, String),
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        p: Palette,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (project, cwd) = location;
        let zh = store.read(cx).zh();
        let cwd = field(&cwd, tr(zh, "Working folder", "工作目录"), w, cx);
        let title = field("", tr(zh, "Group chat", "群聊"), w, cx);
        let subscription = cx.subscribe(&cwd, |s: &mut Self, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                s.check(cx);
            }
        });
        let mut s = Self {
            target,
            project,
            cwd,
            title,
            seats: Vec::new(),
            checks: None,
            check_task: None,
            chooser: None,
            notices: false,
            issue: None,
            busy: false,
            store,
            shell,
            p,
            _subscription: subscription,
        };
        let (provider, handle, ro) = match &s.target {
            FormTarget::Member { member: Some(m), .. } => {
                (m.provider.clone(), m.handle.clone(), m.mode.as_deref() == Some("read_only"))
            }
            FormTarget::Member { handle, .. } => (String::new(), handle.clone(), false),
            FormTarget::Create { source, .. } => (
                source.as_ref().map(|(_, p)| p.clone()).unwrap_or_default(),
                String::new(),
                false,
            ),
        };
        s.add_seat(provider, handle, ro, w, cx);
        if let FormTarget::Create { source: Some((id, _)) } = &s.target
            && let Some(client) = s.store.read(cx).client()
        {
            let original = s.cwd.read(cx).value().to_string();
            let read = client.call::<Value>("session.config.read", json!({"sessionId": id}));
            cx.spawn_in(w, async move |this, cx| {
                let config = read.await;
                let _ = this.update_in(cx, |s, w, cx| {
                    if s.cwd.read(cx).value().as_ref() == original
                        && let Ok(config) = config
                        && let Some(cwd) = config["cwd"].as_str()
                    {
                        s.cwd.update(cx, |input, cx| input.set_value(cwd.to_owned(), w, cx));
                    }
                    s.check(cx);
                });
            })
            .detach();
        } else {
            s.check(cx);
        }
        s
    }

    fn add_seat(&mut self, provider: String, value: String, read_only: bool, w: &mut Window, cx: &mut Context<Self>) {
        let handle = field(
            &value,
            tr(self.store.read(cx).zh(), "Automatic handle", "自动生成昵称"),
            w,
            cx,
        );
        let sub = cx.subscribe(&handle, |_, _, _: &InputEvent, cx| cx.notify());
        self.seats.push(Seat {
            provider,
            handle,
            read_only,
            _subscription: sub,
        });
        cx.notify();
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        if matches!(self.target, FormTarget::Member { member: Some(_), .. }) {
            return;
        }
        self.checks = None;
        let store = self.store.read(cx);
        let providers: Vec<_> = store
            .providers
            .iter()
            .map(|p| p.id.as_str())
            .filter(|p| !matches!(*p, "shell" | "custom"))
            .collect();
        let cwd = self.cwd.read(cx).value().trim().to_owned();
        let Some(client) = store.client() else {
            return;
        };
        let mut params = json!({"providers":providers});
        if !cwd.is_empty() {
            params["cwd"] = json!(cwd);
        }
        self.check_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(180)).await;
            let result = client.call::<Prerequisites>("group.prerequisites", params).await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(checks) => {
                        if let Some(provider) = checks.providers.iter().find(|p| p.usable) {
                            for seat in &mut s.seats {
                                if seat.provider.is_empty() {
                                    seat.provider.clone_from(&provider.provider);
                                }
                            }
                        }
                        s.checks = Some(checks);
                    }
                    Err(e) => s.issue = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn handles(&self, cx: &App) -> Vec<String> {
        self.seats
            .iter()
            .map(|s| s.handle.read(cx).value().trim().trim_start_matches('@').to_ascii_lowercase())
            .collect()
    }

    fn handles_valid(&self, cx: &App) -> bool {
        let mut handles = self.handles(cx);
        if let FormTarget::Member { members, member, .. } = &self.target {
            handles.extend(
                members
                    .iter()
                    .filter(|m| member.as_ref().is_none_or(|old| old.session_id != m.session_id))
                    .map(|m| m.handle.clone()),
            );
        }
        model::valid_handles(&handles)
    }

    fn valid(&self, cx: &App) -> bool {
        !self.busy
            && self.store.read(cx).client().is_some()
            && !self.cwd.read(cx).value().trim().is_empty()
            && self.handles_valid(cx)
            && (matches!(self.target, FormTarget::Member { member: Some(_), .. })
                || self.checks.as_ref().is_some_and(|c| {
                    self.seats
                        .iter()
                        .all(|s| c.providers.iter().any(|p| p.provider == s.provider && p.usable))
                }))
    }

    fn submit(&mut self, remove: bool, cx: &mut Context<Self>) {
        if self.busy || !remove && !self.valid(cx) {
            return;
        }
        let handles = self.handles(cx);
        let members: Vec<_> = self
            .seats
            .iter()
            .zip(handles)
            .map(|(s, h)| {
                let mut v = json!({"provider":s.provider,"mode":if s.read_only{"read_only"}else{"default"}});
                if !h.is_empty() {
                    v["handle"] = json!(h);
                }
                v
            })
            .collect();
        let (method, mut params) = match &self.target {
            FormTarget::Create { source } => {
                let cwd = self.cwd.read(cx).value().trim().to_owned();
                let mut v = json!({"cwd":cwd,"members":members});
                let folder = crate::sidebar::canonical(&cwd);
                let project = self
                    .store
                    .read(cx)
                    .projects
                    .iter()
                    .filter_map(|project| {
                        let root = crate::sidebar::canonical(&project.path);
                        let suffix = folder.strip_prefix(&root)?;
                        (suffix.is_empty() || suffix.starts_with('/')).then_some((root.len(), &project.id))
                    })
                    .max_by_key(|(length, _)| *length)
                    .map(|(_, id)| id);
                if let Some(id) = project.or(self.project.as_ref()) {
                    v["projectId"] = json!(id);
                }
                if let Some((id, _)) = source {
                    v["fromSessionId"] = json!(id);
                }
                let title = self.title.read(cx).value().trim().to_owned();
                if !title.is_empty() {
                    v["title"] = json!(title);
                }
                ("group.create", v)
            }
            FormTarget::Member {
                id,
                revision,
                members: existing,
                member,
                ..
            } => {
                let mut v = members[0].clone();
                let method = if let Some(member) = member {
                    v.as_object_mut().unwrap().remove("provider");
                    v["sessionId"] = json!(member.session_id);
                    if remove {
                        if existing.len() < 2 {
                            return;
                        }
                        v = json!({"sessionId":member.session_id});
                        "group.member.remove"
                    } else {
                        "group.member.update"
                    }
                } else {
                    "group.member.add"
                };
                v["id"] = json!(id);
                v["expectedRevision"] = json!(revision);
                (method, v)
            }
        };
        params["operationId"] = json!(operation_id());
        let Some(client) = self.store.read(cx).client() else {
            return;
        };
        self.busy = true;
        self.issue = None;
        cx.spawn(async move |this, cx| {
            let group_id = params.get("id").cloned();
            let result = client.call::<Group>(method, params).await;
            let refreshed = match (&result, group_id) {
                (Err(error), Some(id)) if error.to_string().starts_with(&format!("{method}: revision_conflict:")) => {
                    client.call::<Group>("group.read", json!({"id":id})).await.ok()
                }
                _ => None,
            };
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(g) => {
                        s.store.update(cx, |store, cx| {
                            store.groups.retain(|r| r.id != g.summary.id);
                            store.groups.push(g.summary.clone());
                            store.reload_soon(cx);
                        });
                        let _ = s.shell.update(cx, |shell, cx| {
                            shell.close_picker(cx);
                            if method == "group.create" {
                                shell.created(super::tab_key(&g.summary.id), cx);
                            }
                        });
                    }
                    Err(e) => {
                        if let (Some(latest), FormTarget::Member { revision, members, .. }) = (refreshed, &mut s.target) {
                            *revision = latest.revision;
                            *members = latest.summary.members;
                        }
                        s.issue = Some(e.to_string());
                        if method == "group.create" || method == "group.member.add" {
                            s.check(cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for Form {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let t: mac::Tokens = p.into();
        let store = self.store.read(cx);
        let zh = store.zh();
        let create = matches!(self.target, FormTarget::Create { .. });
        let existing = match &self.target {
            FormTarget::Member { member, .. } => member.as_ref(),
            _ => None,
        };
        let heading = if create {
            tr(zh, "New group chat", "新建群聊").into()
        } else if let Some(m) = existing {
            format!("{} @{}", tr(zh, "Edit", "编辑"), m.handle)
        } else {
            tr(zh, "Add agent", "添加智能体").into()
        };
        let mut form = panel(p, heading.clone())
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(heading));
        if create {
            form = form
                .child(tr(zh, "Name", "名称"))
                .child(Input::new(&self.title).accessibility_id("group-title"))
                .child(tr(zh, "Working folder", "工作目录"))
                .child(Input::new(&self.cwd))
                .child(tr(zh, "Members", "成员"));
        }
        let checks = self.checks.as_ref();
        let valid = self.valid(cx);
        let locked_seed = matches!(self.target, FormTarget::Create { source: Some(_) });
        for (i, seat) in self.seats.iter().enumerate() {
            let locked = existing.is_some() || i == 0 && locked_seed;
            let provider_name = store
                .providers
                .iter()
                .find(|p| p.id == seat.provider)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| seat.provider.clone());
            let mut row = if create {
                line()
            } else {
                column().child(tr(zh, "Provider", "提供者"))
            };
            if create {
                row = row.child(tile(&seat.provider, 16., &p));
            }
            row = row
                .child(
                    button(
                        format!("provider-{i}"),
                        if provider_name.is_empty() {
                            tr(zh, "Provider", "提供者").into()
                        } else {
                            provider_name
                        },
                        p,
                        !locked,
                    )
                    .when(!locked, |b| {
                        b.on_click(cx.listener(move |s, _, _, cx| {
                            s.chooser = if s.chooser == Some(i) { None } else { Some(i) };
                            cx.notify();
                        }))
                    }),
                )
                .when(!create, |row| row.child(tr(zh, "Handle", "昵称")))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(Input::new(&seat.handle).accessibility_id(format!("handle-{i}"))),
                )
                .when(!create, |row| row.child(tr(zh, "Mode", "模式")))
                .child(
                    button(
                        format!("mode-{i}"),
                        if seat.read_only {
                            tr(zh, "Read-only", "只读")
                        } else {
                            tr(zh, "Normal", "普通")
                        },
                        p,
                        !self.busy,
                    )
                    .when(!self.busy, |b| {
                        b.on_click(cx.listener(move |s, _, _, cx| {
                            s.seats[i].read_only = !s.seats[i].read_only;
                            cx.notify();
                        }))
                    }),
                );
            if create && self.seats.len() > 1 && !(locked_seed && i == 0) {
                row = row.child(
                    mac::round_icon_button(
                        format!("remove-{i}"),
                        tr(zh, "Remove member", "移除成员"),
                        t,
                        icon("x", 12., p.muted),
                        mac::RoundButtonKind::Ghost,
                        26.,
                    )
                    .accessibility_id(format!("remove-{i}"))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.seats.remove(i);
                        s.chooser = None;
                        cx.notify();
                    })),
                );
            }
            form = form.child(row);
            if self.chooser == Some(i)
                && let Some(checks) = checks
            {
                form = form.child(threadterm_mac::menu(p.into()).children(checks.providers.iter().map(|c| {
                    let provider = c.provider.clone();
                    threadterm_mac::menu_item(SharedString::from(format!("choice-{i}-{provider}")), provider.clone(), p.into(), false, !c.usable)
                        .child(threadterm_mac::check(seat.provider == provider)).child(provider.clone()).when(c.usable, |b| {
                        b.on_click(cx.listener(move |s, _, _, cx| {
                            s.seats[i].provider.clone_from(&provider);
                            s.chooser = None;
                            cx.notify();
                        }))
                    })
                })));
            }
            if seat.read_only {
                let enforced = existing.and_then(|m| m.read_only.as_deref()).or_else(|| {
                    checks?
                        .providers
                        .iter()
                        .find(|p| p.provider == seat.provider)
                        .map(|p| p.read_only.as_str())
                }) == Some("enforced");
                form = form.child(if enforced {
                    tr(zh, "Read-only enforced", "已强制只读")
                } else {
                    tr(zh, "Read-only by instruction", "按说明只读")
                });
            }
        }
        if existing.is_none() {
            if let Some(checks) = checks {
                if create {
                    let first = checks.providers.iter().find(|p| p.usable).map(|p| p.provider.clone());
                    let add = self.seats.len() < 6 && first.is_some();
                    form = form.child(
                        button("add-seat", tr(zh, "＋ Add member", "＋ 添加成员"), p, add).when(add, |b| {
                            b.on_click(
                                cx.listener(move |s, _, w, cx| s.add_seat(first.clone().unwrap(), String::new(), false, w, cx)),
                            )
                        }),
                    );
                }
                if !checks.providers.iter().any(|p| p.usable) {
                    form = form.child(tr(
                        zh,
                        "A group needs at least one agent that can chat. Install or sign in to an agent.",
                        "群聊至少需要一个可以聊天的智能体。请安装或登录智能体。",
                    ));
                }
                if !checks.git.found || checks.folder.as_ref().is_some_and(|f| !f.repository) {
                    form = form.child(div().text_color(p.muted).child(tr(
                        zh,
                        "Changed-file checks are off for this folder.",
                        "此文件夹的变更文件检查已关闭。",
                    )));
                }
                let unavailable = checks.providers.iter().filter(|c| !c.usable).count();
                if unavailable > 0 {
                    form = form.child(
                        button(
                            "prereq-details",
                            if zh {
                                format!("另有 {unavailable} 个智能体不可用 ⌄")
                            } else {
                                format!("{unavailable} unavailable agents ⌄")
                            },
                            p,
                            true,
                        )
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.notices = !s.notices;
                            cx.notify();
                        })),
                    );
                    for check in checks
                        .providers
                        .iter()
                        .filter(|c| !c.usable && (self.notices || self.seats.iter().any(|s| s.provider == c.provider)))
                    {
                        form = form.child(div().text_color(p.muted).child(model::prerequisite_text(check, zh)));
                        if check
                            .fix
                            .as_ref()
                            .is_some_and(|fix| matches!(fix.kind.as_str(), "sign_in" | "configure"))
                        {
                            let shell = self.shell.clone();
                            form = form.child(
                                button(
                                    format!("settings-{}", check.provider),
                                    tr(zh, "Open Settings → Providers", "打开设置 → 提供者"),
                                    p,
                                    true,
                                )
                                .on_click(move |_, w, cx| {
                                    let _ = shell.update(cx, |s, cx| s.group_settings(w, cx));
                                }),
                            );
                        }
                        if let Some(url) = check
                            .fix
                            .as_ref()
                            .and_then(|f| f.homepage.clone())
                            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
                        {
                            form = form.child(
                                button(
                                    format!("homepage-{}", check.provider),
                                    tr(zh, "Open homepage", "打开主页"),
                                    p,
                                    true,
                                )
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                            );
                        }
                    }
                }
            } else {
                form = form.child(tr(zh, "Checking agent prerequisites…", "正在检查智能体前提条件…"));
            }
        } else {
            form = form.child(tr(
                zh,
                "Removing a member keeps its Chat and history available.",
                "移除成员会保留其对话及历史记录。",
            ));
        }
        if !self.handles_valid(cx) {
            form = form.child(div().text_color(p.muted).child(tr(
                zh,
                "Use a unique handle of 1–24 lowercase letters, digits or hyphens. All is reserved.",
                "请使用唯一昵称：1–24 个小写字母、数字或连字符。All 为保留名称。",
            )));
        }
        if let Some(issue) = &self.issue {
            form = form.child(model::issue_text(issue, zh).to_owned());
        }
        let mut actions = line();
        let shell = self.shell.clone();
        if let FormTarget::Member {
            member: Some(_),
            members,
            ..
        } = &self.target
        {
            let remove = members.len() > 1 && !self.busy;
            actions = actions.child(
                button("remove-member", tr(zh, "Remove member", "移除成员"), p, remove)
                    .when(remove, |b| b.on_click(cx.listener(|s, _, _, cx| s.submit(true, cx)))),
            );
        } else {
            actions = actions.child(
                button("refresh-prereq", tr(zh, "Refresh", "刷新检测"), p, true).on_click(cx.listener(|s, _, _, cx| s.check(cx))),
            );
        }
        let submit = if create {
            tr(zh, "Start group chat", "开始群聊")
        } else if existing.is_some() {
            tr(zh, "Save changes", "保存更改")
        } else {
            tr(zh, "Add agent", "添加智能体")
        };
        form.child(
            actions
                .child(div().flex_1())
                .child(
                    button("cancel-form", tr(zh, "Cancel", "取消"), p, !self.busy).when(!self.busy, |b| {
                        b.on_click(move |_, _, cx| {
                            let _ = shell.update(cx, |s, cx| s.close_picker(cx));
                        })
                    }),
                )
                .child(
                    mac::button("submit-form", submit, t, mac::ButtonKind::Primary)
                        .disabled(!valid)
                        .when(valid, |b| b.on_click(cx.listener(|s, _, _, cx| s.submit(false, cx)))),
                ),
        )
        .max_h(px(520.).min((_w.viewport_size().height - px(threadterm_mac::SHEET_TOP + 12.)).max(px(1.))))
        .overflow_y_scroll()
    }
}
