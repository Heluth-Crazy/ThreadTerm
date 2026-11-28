use super::*;

impl Dialog {
    fn agent_command(&mut self, agent: Value, kind: &str, cx: &mut Context<Self>) {
        let zh = self.store.read(cx).zh();
        let signin = kind == "signIn";
        let cmd = if signin && self.store.read(cx).is_peer() {
            agent.get("remoteSignIn").unwrap_or(&agent[kind])
        } else {
            &agent[kind]
        };
        let Some(cwd) = cmd["cwd"].as_str().or_else(|| {
            self.store
                .read(cx)
                .projects
                .first()
                .map(|p| p.path.as_str())
        }) else {
            self.issue = Some(tr(zh, "请选择工作目录。", "Choose a working directory.").into());
            cx.notify();
            return;
        };
        let title = format!(
            "{} {}",
            string(&agent, "name"),
            match kind {
                "signIn" => tr(zh, "登录", "sign-in"),
                "update" => tr(zh, "更新", "Update"),
                _ => tr(zh, "安装", "Install"),
            }
        );
        let params = json!({"provider":if signin{"custom"}else{"shell"},"mode":"terminal","cwd":cwd,"title":title,"executable":cmd["executable"],"args":cmd["args"],"operationId":operation_id()});
        let agent_id = string(&agent, "id").to_owned();
        self.confirmation = None;
        self.run(
            "session.create",
            params,
            "agent-command",
            move |s, session, cx| {
                let id = string(&session, "id").to_owned();
                if signin {
                    s.present_session(id, cx)
                } else {
                    s.draft["installRuns"][agent_id] = json!(id);
                    s.store.update(cx, |s, cx| s.reload(false, cx))
                }
            },
            cx,
        )
    }
    fn present_session(&mut self, id: String, cx: &mut Context<Self>) {
        self.run("session.config.read",json!({"sessionId":id}),"present-config",move|s,config,cx|{
            let cwd=s.store.read(cx).session(&id).and_then(|s|s.worktree_path.as_deref()).or(config["cwd"].as_str());
            s.run("session.present",json!({"sessionId":id,"workspacePath":cwd,"placement":"workspace","presentation":"focused","operationId":operation_id()}),"present-session",move|s,_,cx|{
                let _=s.shell.update(cx,|sh,cx|sh.present_settings_session(id,cx));
            },cx)
        },cx)
    }
    pub(super) fn agents(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let list = self.resource("provider.list").clone();
        let installed = items(&list).filter(|v| v["installed"] == true).count();
        let missing = items(&list).count() - installed;
        let mut rows =
            card(p).child(
                row()
                    .child(labels(
                        tr(zh, "智能体", "Agents"),
                        if zh {
                            format!("{installed} 个已安装 · {missing} 个未安装")
                        } else {
                            format!("{installed} installed · {missing} not installed")
                        },
                        p,
                    ))
                    .child(button("agents-check", tr(zh, "检查", "Check"), p).on_click(
                        cx.listener(|s, _, _, cx| {
                            s.run(
                                "provider.refresh",
                                json!({}),
                                "agents-check",
                                |s, _, cx| {
                                    s.load("provider.list", cx);
                                    s.store.update(cx, |s, cx| s.reload(false, cx));
                                },
                                cx,
                            )
                        }),
                    )),
            );
        for agent in
            items(&list).filter(|v| string(v, "id") != "shell" && string(v, "id") != "custom")
        {
            let id = string(agent, "id");
            let name = string(agent, "name");
            let installed = agent["installed"] == true;
            let state = match (installed, agent["auth"].as_str()) {
                (false, _) => tr(zh, "未安装", "Not installed"),
                (_, Some("authenticated")) => tr(zh, "已登录", "Signed in"),
                (_, Some("unauthenticated")) => tr(zh, "未登录", "Not signed in"),
                _ => tr(zh, "登录状态未知", "Sign-in status unknown"),
            };
            let expanded = self.detail.as_deref() == Some(id);
            let mut line =
                row()
                    .h(px(42.))
                    .gap(px(6.))
                    .px(px(6.))
                    .border_t_1()
                    .border_color(p.border)
                    .child(crate::tile(id, 22., &p))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(12.))
                            .child(name.to_owned())
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(p.muted)
                                    .child(string(agent, "version").to_owned()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(5.))
                            .items_center()
                            .child(div().size(px(8.)).rounded_full().bg(
                                match agent["auth"].as_str() {
                                    Some("authenticated") => p.running,
                                    Some("unauthenticated") if installed => rgb(0xb18b00).into(),
                                    _ => p.muted,
                                },
                            ))
                            .child(div().text_size(px(12.)).text_color(p.muted).child(state)),
                    );
            let signin = if self.store.read(cx).is_peer() {
                agent.get("remoteSignIn").unwrap_or(&agent["signIn"])
            } else {
                &agent["signIn"]
            };
            let primary = if !installed
                && agent["installBlocked"] == "node_missing"
                && agent["nodeInstall"].is_object()
            {
                Some("nodeInstall")
            } else if !installed && agent["install"].is_object() {
                Some("install")
            } else if installed && agent["auth"] == "unauthenticated" && signin.is_object() {
                Some("signIn")
            } else {
                None
            };
            if let Some(kind) = primary {
                let a = agent.clone();
                line = line.child(
                    button(
                        format!("agent-{kind}-{id}"),
                        if kind == "signIn" {
                            tr(zh, "登录", "Sign in")
                        } else {
                            tr(zh, "安装", "Install")
                        },
                        p,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if kind == "signIn" {
                            s.agent_command(a.clone(), kind, cx)
                        } else {
                            s.confirmation = Some((kind.into(), a.clone()));
                            cx.notify()
                        }
                    })),
                );
            } else if !installed && let Some(url) = agent["homepage"].as_str() {
                let url = url.to_owned();
                line = line.child(
                    button(
                        format!("install-help-{id}"),
                        tr(zh, "安装说明", "How to install"),
                        p,
                    )
                    .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            }
            if let Some(run) = self.draft["installRuns"][id].as_str() {
                let run = run.to_owned();
                line = line.child(
                    button(
                        format!("agent-output-{id}"),
                        tr(zh, "查看输出", "View output"),
                        p,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| s.present_session(run.clone(), cx))),
                );
            }
            let menu_id = format!("agent-menu-{id}");
            let opened = self.popup.as_ref() == Some(&menu_id);
            let menu_key = menu_id.clone();
            let mut menu = div().relative().child(crate::tip(
                button(menu_id.clone(), "⋯", p)
                    .aria_label(format!("{name} {}", tr(zh, "的更多操作", "actions")))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.popup = (!opened).then(|| menu_key.clone());
                        cx.notify()
                    })),
                tr(zh, "更多操作", "Actions"),
            ));
            if opened {
                let mut actions = column()
                    .gap(px(0.))
                    .absolute()
                    .right_0()
                    .top(px(27.))
                    .w(px(176.))
                    .bg(p.control)
                    .rounded(px(7.))
                    .shadow_md()
                    .border_1()
                    .border_color(p.border)
                    .p(px(4.));
                for (kind, cn, en) in [
                    ("signIn", "登录", "Sign in"),
                    ("update", "更新", "Update"),
                    ("copy-install", "复制安装命令", "Copy install command"),
                    ("copy-signIn", "复制登录命令", "Copy sign-in command"),
                    ("homepage", "打开主页", "Open homepage"),
                    (
                        "details",
                        if expanded { "收起详情" } else { "详情" },
                        if expanded { "Hide details" } else { "Details" },
                    ),
                ] {
                    if match kind {
                        "signIn" => !installed || !signin.is_object(),
                        "update" => !agent[kind].is_object(),
                        "homepage" => !agent[kind].is_string(),
                        k if k.starts_with("copy-") => !agent[&k[5..]].is_object(),
                        _ => false,
                    } {
                        continue;
                    }
                    let a = agent.clone();
                    actions = actions.child(
                        button(format!("agent-{id}-menu-{kind}"), tr(zh, cn, en), p)
                            .border_0()
                            .justify_start()
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.popup = None;
                                match kind {
                                    "signIn" => s.agent_command(a.clone(), kind, cx),
                                    "update" => s.confirmation = Some((kind.into(), a.clone())),
                                    "homepage" => cx.open_url(string(&a, kind)),
                                    "details" => {
                                        s.detail = (!expanded).then(|| string(&a, "id").to_owned())
                                    }
                                    _ => cx.write_to_clipboard(ClipboardItem::new_string(
                                        string(&a[&kind[5..]], "display").into(),
                                    )),
                                }
                                cx.notify()
                            })),
                    )
                }
                menu = menu.child(deferred(actions.occlude()).with_priority(2));
            }
            rows = rows.child(line.child(menu));
            if expanded {
                let mut details = column().gap(px(5.)).bg(p.soft).rounded(px(6.)).p(px(12.));
                for (cn, en, value) in [
                    ("可执行文件", "Executable", string(agent, "executablePath")),
                    ("安装方式", "Installed with", string(agent, "installSource")),
                    (
                        "登录命令",
                        "Sign-in command",
                        string(&agent["signIn"], "display"),
                    ),
                    (
                        "安装命令",
                        "Install command",
                        string(&agent["install"], "display"),
                    ),
                    ("说明", "Note", string(agent, "reason")),
                ] {
                    if !value.is_empty() {
                        details = details
                            .child(row().child(tr(zh, cn, en)).child(hint(value.to_owned(), p)))
                    }
                }
                rows = rows.child(details);
            }
            if let Some((kind, a)) = self.confirmation.clone().filter(|(_, a)| a["id"] == id) {
                rows=rows.child(card(p).child(labels(name.to_owned(),string(&a[&kind],"display").to_owned(),p))
                    .child(hint(tr(zh,"会在后台终端里运行，随时可以查看输出。","Runs in a background terminal. You can open its output at any time."),p))
                    .child(row().child(button("agent-confirm-cancel",tr(zh,"取消","Cancel"),p).on_click(cx.listener(|s,_,_,cx|{s.confirmation=None;cx.notify()})))
                        .child(button("agent-confirm-run",tr(zh,"运行","Run"),p).on_click(cx.listener(move|s,_,_,cx|s.agent_command(a.clone(),&kind,cx))))));
            }
        }
        column()
            .child(rows)
            .children(self.provider_auth(zh, w, cx))
            .child(self.proxy(zh, w, cx))
    }
}
