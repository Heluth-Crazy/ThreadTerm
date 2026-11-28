use super::*;

fn agents_from(list: &Value) -> Vec<&Value> {
    let order = [
        "codex", "claude", "kimi", "gemini", "opencode", "grok", "pi",
    ];
    let mut agents: Vec<_> = items(list)
        .filter(|v| !matches!(string(v, "id"), "shell" | "custom"))
        .collect();
    agents.sort_by_key(|v| {
        (
            order
                .iter()
                .position(|k| *k == string(v, "id"))
                .unwrap_or(order.len()),
            string(v, "name").to_lowercase(),
            string(v, "id"),
        )
    });
    agents
}
fn run_settled(agent: &Value, kind: &str, exit: Option<i64>) -> bool {
    exit.is_some()
        && match kind {
            "update" => exit == Some(0),
            "nodeInstall" => {
                agent["installed"] == true || agent["installBlocked"] != "node_missing"
            }
            _ => agent["installed"] == true,
        }
}
impl Dialog {
    // ux-w3: use the same provider-supplied sign-in command as the Agents page.
    pub(crate) fn sign_in_to_chat_agent(&mut self, provider: String, cx: &mut Context<Self>) {
        self.run("provider.list", json!({}), "chat-sign-in", move |dialog, list, cx| {
            let agent = items(&list).find(|agent| agent["id"] == provider);
            if let Some(agent) = agent.filter(|agent| {
                agent["signIn"]["executable"].is_string() || agent["remoteSignIn"]["executable"].is_string()
            }) {
                dialog.agent_command(agent.clone(), "signIn", cx);
            } else {
                dialog.issue = Some(tr(dialog.store.read(cx).zh(), "智能体没有提供登录命令。", "The agent has no sign-in command.").into());
            }
        }, cx);
    }
    pub(super) fn load_install_runs(&mut self, cx: &App) {
        if self.draft["installRuns"].is_null() {
            self.draft["installRuns"] = self
                .store
                .read(cx)
                .browser_profile_root()
                .and_then(|p| std::fs::read(p.join("agent-installs.json")).ok())
                .and_then(|v| serde_json::from_slice::<Value>(&v).ok())
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({}));
        }
    }
    fn persist_installs(&mut self, cx: &App) {
        use std::io::Write;
        let Some(root) = self.store.read(cx).browser_profile_root() else {
            return;
        };
        let result = (|| -> anyhow::Result<()> {
            std::fs::create_dir_all(&root)?;
            let mut file = tempfile::NamedTempFile::new_in(&root)?;
            file.write_all(&serde_json::to_vec(&self.draft["installRuns"])?)?;
            file.persist(root.join("agent-installs.json"))?;
            Ok(())
        })();
        if let Err(e) = result {
            self.issue = Some(e.to_string());
        }
    }
    pub(super) fn check_installs(&mut self, cx: &mut Context<Self>) {
        let runs = self.draft["installRuns"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        let mut changed = false;
        for (agent, run) in runs {
            let Some(session) = self
                .store
                .read(cx)
                .session(string(&run, "sessionId"))
                .cloned()
            else {
                continue;
            };
            let Some(exit) = session.exit_code else {
                continue;
            };
            if run["exitCode"].as_i64() != Some(i64::from(exit)) {
                self.draft["installRuns"][&agent]["exitCode"] = json!(exit);
                changed = true;
                if exit == 0 {
                    if !session.archived {
                        self.store.update(cx,|st,cx|st.write("session.organize",json!({"sessionId":session.id,"archived":true,"expectedRevision":session.organization_revision,"operationId":operation_id()}),cx));
                    }
                    self.run(
                        "provider.refresh",
                        json!({}),
                        "post-install-refresh",
                        |s, _, cx| s.load("provider.list", cx),
                        cx,
                    );
                }
            }
            let settled = items(self.resource("provider.list"))
                .find(|v| v["id"] == agent)
                .is_some_and(|cap| run_settled(cap, string(&run, "kind"), Some(i64::from(exit))));
            if settled {
                self.draft["installRuns"]
                    .as_object_mut()
                    .unwrap()
                    .remove(&agent);
                changed = true;
            }
        }
        if changed {
            self.persist_installs(cx);
            cx.notify();
        }
    }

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
        let kind = kind.to_owned();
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
                    s.draft["installRuns"][agent_id] = json!({"sessionId":id,"kind":kind});
                    s.persist_installs(cx);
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
        let agents = agents_from(&list);
        let installed = agents
            .iter()
            .filter(|v| v["installed"] == true && v["auth"] != "unauthenticated")
            .count();
        let signed_out = agents
            .iter()
            .filter(|v| v["installed"] == true && v["auth"] == "unauthenticated")
            .count();
        let missing = agents.len() - installed - signed_out;
        let mut summary = vec![if zh {
            format!("{installed} 个可用")
        } else {
            format!("{installed} ready")
        }];
        if signed_out > 0 {
            summary.push(if zh {
                format!("{signed_out} 个需要登录")
            } else {
                format!("{signed_out} need sign-in")
            })
        }
        if missing > 0 {
            summary.push(if zh {
                format!("{missing} 个未安装")
            } else {
                format!("{missing} not installed")
            })
        }
        let mut rows =
            card(p).gap_0().child(
                row()
                    .mb(px(12.))
                    .child(labels(tr(zh, "智能体", "Agents"), summary.join(" · "), p))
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
        for agent in agents {
            let id = string(agent, "id");
            let name = string(agent, "name");
            let installed = agent["installed"] == true;
            let run = self.draft["installRuns"][id].clone();
            let running = run.is_object() && run["exitCode"].as_i64().unwrap_or(0) == 0;
            let failed = run["exitCode"].as_i64().is_some_and(|c| c != 0);
            let state = if running {
                match run["kind"].as_str() {
                    Some("update") => tr(zh, "正在更新…", "Updating…"),
                    Some("nodeInstall") => tr(zh, "正在安装 Node.js…", "Installing Node.js…"),
                    _ => tr(zh, "正在安装…", "Installing…"),
                }
            } else if failed && run["kind"] != "update" {
                tr(zh, "安装失败", "Install failed")
            } else {
                match (installed, agent["auth"].as_str()) {
                    (false, _) => tr(zh, "未安装", "Not installed"),
                    (_, Some("authenticated")) => tr(zh, "已登录", "Signed in"),
                    (_, Some("unauthenticated")) => tr(zh, "未登录", "Not signed in"),
                    _ => tr(zh, "登录状态未知", "Sign-in status unknown"),
                }
            };
            let expanded = self.detail.as_deref() == Some(id);
            let details_id = id.to_owned();
            let active_sessions = self
                .store
                .read(cx)
                .sessions
                .iter()
                .filter(|s| {
                    s.provider == id
                        && !s.archived
                        && matches!(
                            s.status.as_str(),
                            "starting" | "running" | "idle" | "waiting"
                        )
                })
                .count();
            let mut line =
                row()
                    .h(px(42.))
                    .gap(px(6.))
                    .px(px(6.))
                    .border_t_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .id(format!("agent-row-{id}"))
                            .accessibility_id(format!("agent-row-{id}"))
                            .role(Role::Button)
                            .aria_label(name.to_owned())
                            .cursor_pointer()
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.detail = (!expanded).then(|| details_id.clone());
                                cx.notify();
                            }))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(12.))
                            .child(crate::tile(id, 22., &p))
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
            let primary = if running || failed {
                None
            } else if !installed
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
                    .bg(p.primary)
                    .text_color(p.on_accent)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if kind == "signIn" {
                            s.agent_command(a.clone(), kind, cx)
                        } else {
                            s.confirmation = Some((kind.into(), a.clone()));
                            cx.notify()
                        }
                    })),
                );
            } else if !installed
                && !running
                && !failed
                && let Some(url) = agent["homepage"].as_str()
            {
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
            if let Some(run) = run["sessionId"].as_str() {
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
            if failed {
                let retry = string(&run, "kind").to_owned();
                if agent[&retry].is_object() {
                    let agent = agent.clone();
                    line = line.child(
                        button(format!("agent-retry-{id}"), tr(zh, "重试", "Retry"), p).on_click(
                            cx.listener(move |s, _, _, cx| {
                                s.confirmation = Some((retry.clone(), agent.clone()));
                                cx.notify()
                            }),
                        ),
                    );
                }
                let key = id.to_owned();
                line = line.child(
                    button(format!("agent-dismiss-{id}"), tr(zh, "忽略", "Dismiss"), p).on_click(
                        cx.listener(move |s, _, _, cx| {
                            if let Some(runs) = s.draft["installRuns"].as_object_mut() {
                                runs.remove(&key);
                            }
                            s.persist_installs(cx);
                            cx.notify()
                        }),
                    ),
                );
            }
            let menu_id = format!("agent-menu-{id}");
            let opened = self.popup.as_ref() == Some(&menu_id);
            let menu_key = menu_id.clone();
            let mut menu = div().relative().child(crate::tip(
                div()
                    .id(menu_id.clone())
                    .accessibility_id(menu_id.clone())
                    .role(Role::Button)
                    .tab_stop(true)
                    .aria_label(format!("{name} {}", tr(zh, "的更多操作", "actions")))
                    .size(px(28.))
                    .flex_none()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.))
                    .rounded(px(5.))
                    .hover(move |d| d.bg(p.fill_hover))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.popup = (!opened).then(|| menu_key.clone());
                        cx.notify()
                    }))
                    .child("⋯"),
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
                    (
                        "signIn",
                        if agent["auth"] == "authenticated" {
                            "重新登录"
                        } else {
                            "登录"
                        },
                        if agent["auth"] == "authenticated" {
                            "Sign in again"
                        } else {
                            "Sign in"
                        },
                    ),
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
            if id == "gemini" && agent["source"] == "plugin" && self.store.read(cx).is_peer() {
                rows = rows.child(hint(tr(zh, "Google 登录无法在 ThreadTerm 浏览器中完成。请使用 API 密钥，或在那台电脑上登录。", "Google sign-in can’t run in ThreadTerm’s browser. Use an API key, or sign in on that computer."), p));
            }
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
                if agent["source"] == "plugin" {
                    details = details.child(row().child(tr(zh, "来源", "Source")).child(hint(
                        format!("{} {}", tr(zh, "插件", "Plugin"), string(agent, "pluginId")),
                        p,
                    )));
                }
                let works = [
                    (agent["chat"] == true, tr(zh, "聊天", "Chat")),
                    (agent["terminal"] == true, tr(zh, "终端", "Terminal")),
                ]
                .into_iter()
                .filter_map(|(enabled, name)| enabled.then_some(name))
                .collect::<Vec<_>>()
                .join(" · ");
                let count = active_sessions;
                details = details
                    .child(row().child(tr(zh, "可用于", "Works in")).child(hint(
                        if works.is_empty() {
                            "—".into()
                        } else {
                            works
                        },
                        p,
                    )))
                    .child(
                        row()
                            .child(tr(zh, "运行中的会话", "Running sessions"))
                            .child(hint(count.to_string(), p)),
                    );
                rows = rows.child(details);
            }
            if let Some((kind, a)) = self.confirmation.clone().filter(|(_, a)| a["id"] == id) {
                let title = match kind.as_str() {
                    "nodeInstall" => tr(zh, "先安装 Node.js", "Install Node.js first").to_owned(),
                    "update" => format!("{} {name}", tr(zh, "更新", "Update")),
                    _ => format!("{} {name}", tr(zh, "安装", "Install")),
                };
                let warn = kind == "update" && active_sessions > 0;
                rows=rows.child(card(p).child(labels(title,string(&a[&kind],"display").to_owned(),p))
                    .when(warn, |c| c.child(hint(if zh { format!("{active_sessions} 个 {name} 会话正在运行，Windows 可能无法替换正在使用的文件。") } else { format!("{active_sessions} {name} session(s) are running; Windows may not be able to replace files in use.") },p)))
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

#[cfg(test)]
mod tests {
    use super::{json, run_settled};
    #[test]
    fn failed_updates_remain_actionable_and_installs_follow_detection() {
        let cap = json!({"installed":true});
        assert!(!run_settled(&cap, "update", Some(1)));
        assert!(run_settled(&cap, "install", Some(1)));
        assert!(!run_settled(&cap, "install", None));
        assert!(!run_settled(
            &json!({"installBlocked":"node_missing"}),
            "nodeInstall",
            Some(0)
        ));
    }
}
