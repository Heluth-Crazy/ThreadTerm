use super::*;

/// The agent rows' action buttons share this width (安装说明 is the longest label).
const AGENT_ACTION_WIDTH: f32 = 76.;
const AGENT_CHECK_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(super) struct AgentCheck {
    requested: Option<u64>,
    completed: Option<(u64, bool)>,
}

impl AgentCheck {
    fn record(&mut self, generation: u64, failed: bool) {
        if self.completed.is_none_or(|(latest, _)| generation >= latest) {
            self.completed = Some((generation, failed));
        }
    }

    fn outcome(&self) -> Option<bool> {
        let requested = self.requested?;
        self.completed
            .and_then(|(generation, failed)| (generation >= requested).then_some(failed))
    }
}

const DEFAULT_MODELS_FILE: &str = "agent-default-models.json";
const DEFAULT_MODELS_LOCK: &str = "agent-default-models.lock";
static DEFAULT_MODELS_WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn read_default_models(root: &std::path::Path) -> Value {
    std::fs::read(root.join(DEFAULT_MODELS_FILE))
        .ok()
        .and_then(|contents| serde_json::from_slice::<Value>(&contents).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

fn persist_default_model(
    root: &std::path::Path,
    agent_id: &str,
    model: &str,
) -> anyhow::Result<Value> {
    use std::io::Write as _;
    std::fs::create_dir_all(root)?;
    // Detached native windows share this process lock. The file lock also
    // protects a second process during an upgrade/relaunch overlap.
    let _guard = DEFAULT_MODELS_WRITE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let file_lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(DEFAULT_MODELS_LOCK))?;
    file_lock.lock()?;
    let mut models = read_default_models(root);
    if !models[agent_id].is_object() {
        models[agent_id] = json!({});
    }
    models[agent_id]["model"] = json!(model);
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    file.write_all(&serde_json::to_vec_pretty(&models)?)?;
    file.flush()?;
    file.persist(root.join(DEFAULT_MODELS_FILE))?;
    Ok(models)
}

pub(crate) fn default_model(
    profile_root: Option<std::path::PathBuf>,
    agent_id: &str,
) -> Option<String> {
    let root = profile_root?;
    read_default_models(&root)[agent_id]["model"]
        .as_str()
        .filter(|model| !model.is_empty())
        .map(str::to_owned)
}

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
fn sign_in_status(installed: bool, auth: Option<&str>, zh: bool) -> &'static str {
    match (installed, auth) {
        (false, _) => tr(zh, "未安装", "Not installed"),
        (_, Some("authenticated")) => tr(zh, "已登录", "Signed in"),
        (_, Some("unauthenticated")) => tr(zh, "未登录", "Not signed in"),
        _ => tr(zh, "登录状态未知", "Sign-in status unknown"),
    }
}

fn sign_in_command(agent: &Value, peer: bool) -> &Value {
    let (preferred, fallback) = if peer {
        (&agent["remoteSignIn"], &agent["signIn"])
    } else {
        (&agent["signIn"], &agent["remoteSignIn"])
    };
    if preferred.is_object() {
        preferred
    } else {
        fallback
    }
}
fn model_choices(state: &Value) -> Option<Value> {
    state["options"].as_array().and_then(|options| {
        options
            .iter()
            .find(|option| {
                option["category"] == "model"
                    || option["id"]
                        .as_str()
                        .is_some_and(|id| id.to_ascii_lowercase().contains("model"))
            })
            .map(|option| option["choices"].clone())
    })
}

fn model_sessions(
    sessions: &[threadterm_client::protocol::Session],
    provider: &str,
) -> Vec<String> {
    let mut chats: Vec<_> = sessions
        .iter()
        .filter(|s| s.provider == provider && s.mode == "chat" && !s.archived)
        .collect();
    chats.sort_by_key(|s| {
        (
            s.read_only
                || !matches!(
                    s.status.as_str(),
                    "idle" | "running" | "waiting" | "starting"
                ),
            std::cmp::Reverse(&s.updated_at),
        )
    });
    chats.into_iter().map(|s| s.id.clone()).collect()
}

async fn discover_models<E>(
    requests: impl IntoIterator<Item = impl std::future::Future<Output = Result<Value, E>>>,
) -> (&'static str, Value) {
    let mut unavailable = false;
    for request in requests {
        match request.await {
            Ok(reply) => {
                if let Some(models) = model_choices(&reply)
                    && models.as_array().is_some_and(|choices| !choices.is_empty())
                {
                    return ("ready", models);
                }
            }
            Err(_) => unavailable = true,
        }
    }
    (
        if unavailable {
            "unavailable"
        } else {
            "unsupported"
        },
        Value::Null,
    )
}

fn detail_action(
    id: impl Into<SharedString>,
    label: &'static str,
    p: Palette,
) -> gpui_kit::base::Button {
    let id = id.into();
    threadterm_mac::style_button(
        gpui_kit::base::Button::new(id.clone()).accessibility_id(id).aria_label(label),
        p.into(),
        threadterm_mac::ButtonKind::Default,
    )
}
fn display_arguments(agent: &Value) -> String {
    for key in ["arguments", "args"] {
        if let Some(value) = agent[key].as_str().filter(|value| !value.is_empty()) {
            return value.to_owned();
        }
        if let Some(values) = agent[key].as_array() {
            let rendered = values
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ");
            if !rendered.is_empty() {
                return rendered;
            }
        }
    }
    "—".into()
}
impl Dialog {
    fn check_agents(&mut self, cx: &mut Context<Self>) {
        if self.agent_check.is_some() {
            return;
        }
        let attempt = Instant::now();
        self.agent_check = Some((attempt, AgentCheck::default()));
        self.issue = None;
        let request = self.store.read(cx).request("provider.refresh", json!({}));
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |s, cx| {
                let Some((_, check)) = s.agent_check.as_mut().filter(|(started, _)| *started == attempt) else {
                    return;
                };
                match result {
                    Ok(reply) => {
                        check.requested = reply["refreshId"].as_u64().filter(|id| *id > 0);
                        if check.requested.is_none() {
                            s.finish_agent_check(true, cx);
                        } else if let Some(failed) = check.outcome() {
                            s.finish_agent_check(failed, cx);
                        }
                    }
                    Err(error) => {
                        s.agent_check = None;
                        s.issue = Some(raw_issue(error));
                        cx.notify();
                    }
                }
            });
        }).detach();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AGENT_CHECK_TIMEOUT).await;
            let _ = this.update(cx, |s, cx| {
                if s.agent_check.as_ref().is_some_and(|(started, _)| *started == attempt) {
                    s.finish_agent_check(true, cx);
                }
            });
        }).detach();
        cx.notify();
    }

    pub(super) fn agent_check_event(&mut self, event: &threadterm_client::protocol::RuntimeEvent, cx: &mut Context<Self>) {
        if event.event != "state.changed" || event.data["kind"] != "providers" {
            return;
        }
        let Some((_, check)) = self.agent_check.as_mut() else { return; };
        if let Some(generation) = event.data["generation"].as_u64() {
            check.record(generation, event.data["outcome"] == "failed");
        }
        if let Some(failed) = check.outcome() {
            self.finish_agent_check(failed, cx);
        }
    }

    fn finish_agent_check(&mut self, failed: bool, cx: &mut Context<Self>) {
        self.agent_check = None;
        if failed && self.tab == "agents" {
            self.issue = Some(tr(self.store.read(cx).zh(), "未能更新智能体状态。", "Could not update agent status.").into());
        }
        cx.notify();
    }

    // ux-w3: use the same provider-supplied sign-in command as the Agents page.
    pub(crate) fn sign_in_to_chat_agent(&mut self, provider: String, cx: &mut Context<Self>) {
        self.run(
            "provider.list",
            json!({}),
            "chat-sign-in",
            move |dialog, list, cx| {
                let agent = items(&list).find(|agent| agent["id"] == provider);
                if let Some(agent) = agent.filter(|agent| {
                    agent["signIn"]["executable"].is_string()
                        || agent["remoteSignIn"]["executable"].is_string()
                }) {
                    dialog.agent_command(agent.clone(), "signIn", cx);
                } else {
                    dialog.issue = Some(
                        tr(
                            dialog.store.read(cx).zh(),
                            "智能体没有提供登录命令。",
                            "The agent has no sign-in command.",
                        )
                        .into(),
                    );
                }
            },
            cx,
        );
    }

    fn ensure_agent_models(&mut self, provider: &str, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let sessions = model_sessions(&store.sessions, provider);
        if self.draft["modelOptionsProvider"] == provider
            && self.draft["modelOptionsSessions"] == json!(sessions)
        {
            return;
        }
        self.draft["modelOptionsSessions"] = json!(sessions);
        self.draft["modelOptionsProvider"] = json!(provider);
        let generation = self.draft["modelOptionsGeneration"].as_u64().unwrap_or(0) + 1;
        self.draft["modelOptionsGeneration"] = json!(generation);
        if sessions.is_empty() {
            self.resources.insert(
                "agent-model-options",
                json!({"provider":provider,"generation":generation,"state":"no-session"}),
            );
            return;
        }
        self.resources.insert(
            "agent-model-options",
            json!({"provider":provider,"generation":generation,"state":"loading"}),
        );
        let requests: Vec<_> = sessions
            .iter()
            .map(|id| store.request("chat.options", json!({"sessionId":id})))
            .collect();
        let provider = provider.to_owned();
        cx.spawn(async move |this, cx| {
            let (state, models) = discover_models(requests).await;
            let _ = this.update(cx, |s, cx| {
                if s.draft["modelOptionsProvider"] != provider || s.draft["modelOptionsGeneration"].as_u64() != Some(generation) { return; }
                s.resources.insert("agent-model-options", json!({"provider":provider,"generation":generation,"state":state,"models":models}));
                cx.notify();
            });
        }).detach();
    }
    fn default_models(&mut self, cx: &App) -> Value {
        if self.draft["agentDefaults"].is_null() {
            self.draft["agentDefaults"] = self
                .store
                .read(cx)
                .browser_profile_root()
                .map_or_else(|| json!({}), |root| read_default_models(&root));
        }
        self.draft["agentDefaults"].clone()
    }

    fn save_default_model(&mut self, agent_id: &str, model: &str, cx: &App) {
        let Some(root) = self.store.read(cx).browser_profile_root() else {
            return;
        };
        match persist_default_model(&root, agent_id, model) {
            Ok(defaults) => {
                self.draft["agentDefaults"] = defaults;
                self.issue = None;
            }
            Err(error) => self.issue = Some(raw_issue(error)),
        }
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
            self.issue = Some(raw_issue(e));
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
        if let Some(selected) = self.detail.clone()
            && let Some(agent) = agents.iter().find(|agent| string(agent, "id") == selected)
        {
            return self.agent_settings_page(agent, zh, w, cx);
        }
        self.draft["modelOptionsProvider"] = Value::Null;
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
        let checking = self.agent_check.is_some();
        let check_label = if checking {
            tr(zh, "检查中", "Checking")
        } else {
            tr(zh, "检查", "Check")
        };
        let check_button = button("agents-check", check_label, p)
            .track_focus(&self.popup_trigger_focus("agents-check", cx))
            .when(checking, |button| {
                button.opacity(0.55).cursor_default().tab_stop(false)
            })
            .when(!checking, |button| {
                button.on_click(cx.listener(|s, _, _, cx| s.check_agents(cx)))
            });
        let mut rows = card(p).gap_0().child(
            row()
                .mb(px(12.))
                .child(hint(summary.join(" · "), p))
                .child(check_button),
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
                sign_in_status(installed, agent["auth"].as_str(), zh)
            };
            let expanded = false;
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
                    .h(px(48.))
                    .gap(px(6.))
                    .px(px(6.))
                    .border_t_1()
                    .border_color(p.border)
                    .child(
                        gpui_kit::base::Button::new(SharedString::from(format!("agent-row-{id}")))
                            .accessibility_id(format!("agent-row-{id}"))
                            .role(Role::Button)
                            .aria_label(name.to_owned())
                            .cursor_pointer()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(transparent_black())
                            .focus_visible(move |b| b.border_color(p.primary))
                            .hover(move |b| b.bg(p.fill_hover))
                            .h_full()
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.agent_list_offset = Some(s.body_scroll.offset());
                                s.detail = Some(details_id.clone());
                                cx.notify();
                            }))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_start()
                            .gap(px(9.))
                            .child(crate::tile(id, 16., &p))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(13.))
                                            // A truncated name clips to its line: room for p and y.
                                            .line_height(px(20.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(name.to_owned()),
                                    )
                                    .when(!string(agent, "version").is_empty(), |details| {
                                        details.child(
                                            div()
                                                .truncate()
                                                .text_size(px(11.))
                                                .line_height(px(16.))
                                                .text_color(p.muted)
                                                .child(string(agent, "version").to_owned()),
                                        )
                                    }),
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
            let signin = sign_in_command(agent, self.store.read(cx).is_peer());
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
                    // One width for every row action, so the status before it lines up down the list.
                    .min_w(px(AGENT_ACTION_WIDTH))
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
                    .min_w(px(AGENT_ACTION_WIDTH))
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
                    .min_w(px(AGENT_ACTION_WIDTH))
                    .on_click(cx.listener(move |s, _, _, cx| s.present_session(run.clone(), cx))),
                );
            }
            if failed {
                let retry = string(&run, "kind").to_owned();
                if agent[&retry].is_object() {
                    let agent = agent.clone();
                    line = line.child(
                        button(format!("agent-retry-{id}"), tr(zh, "重试", "Retry"), p).min_w(px(AGENT_ACTION_WIDTH)).on_click(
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
            let bounds = threadterm_mac::MenuTrigger::default();
            let trigger_focus = self.popup_trigger_focus(&menu_id, cx);
            let trigger = bounds.track(threadterm_mac::menu_trigger(
                threadterm_mac::icon_button(
                    menu_id.clone(),
                    format!("{name} {}", tr(zh, "的更多操作", "actions")),
                    p.into(),
                    icon("ellipsis", 14., p.muted),
                )
                    .track_focus(&trigger_focus)
                    .accessibility_id(menu_id.clone())
                    .size(px(28.)),
                opened,
            ));
            let mut menu = div().relative().child(trigger.on_click(cx.listener(move |s, _, _, cx| {
                s.popup_position = bounds.bounds();
                s.popup = (!opened).then(|| menu_key.clone());
                cx.notify()
            })));
            if let Some(position) = self.popup_position.filter(|_| opened) {
                let outside_id = menu_id.clone();
                let mut actions = threadterm_mac::menu(p.into())
                    .id(format!("agent-{id}-actions-menu"))
                    .w(px(176.))
                    .role(Role::Menu)
                    .aria_label(format!("{name} {}", tr(zh, "的更多操作", "actions")))
                    // Standard §6: an outside click closes it; a click on its own trigger is the trigger's toggle.
                    .on_mouse_down_out(cx.listener(move |s, event: &MouseDownEvent, w, cx| {
                        if s.popup.as_ref() == Some(&outside_id) && !position.contains(&event.position) {
                            s.popup = None;
                            s.popup_position = None;
                            s.popup_trigger_focus(&outside_id, cx).focus(w, cx);
                            cx.notify();
                        }
                    }));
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
                    let label = tr(zh, cn, en);
                    actions = actions.child(
                        threadterm_mac::menu_item(
                            format!("agent-{id}-menu-{kind}"),
                            label,
                            p.into(),
                            false,
                            false,
                        )
                        .accessibility_id(format!("agent-{id}-menu-{kind}"))
                        .justify_start()
                        .child(label)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.popup = None;
                            match kind {
                                "signIn" => s.agent_command(a.clone(), kind, cx),
                                "update" => s.confirmation = Some((kind.into(), a.clone())),
                                "homepage" => cx.open_url(string(&a, kind)),
                                "details" => {
                                    s.agent_list_offset = Some(s.body_scroll.offset());
                                    s.detail = Some(string(&a, "id").to_owned())
                                }
                                _ => cx.write_to_clipboard(ClipboardItem::new_string(
                                    string(&a[&kind[5..]], "display").into(),
                                )),
                            }
                            cx.notify()
                        })),
                    )
                }
                menu = menu.child(deferred(
                    threadterm_mac::menu_below(position, threadterm_mac::MenuAlignment::Trailing)
                        .child(actions),
                ).with_priority(2));
            }
            rows = rows.child(line.child(menu));
            // #95: when Codex is not signed in, or its sign-in check could not tell, the row says what the check found
            // and which config directory it read (the runtime's note, in the app's language); 检查 above runs it again.
            if id == "codex" && installed && !running && matches!(agent["auth"].as_str(), Some("unauthenticated" | "unknown")) {
                let note = string(agent, "reason");
                let note = note.split_once(" / ").map_or(note, |(en, cn)| if zh { cn } else { en }).trim().to_owned();
                if !note.is_empty() {
                    rows = rows.child(
                        div()
                            .id("agent-note-codex")
                            .accessibility_id("agent-note-codex")
                            .role(Role::Status)
                            .aria_label(note.clone())
                            // Under the name, past the agent's tile.
                            .pl(px(32.))
                            .pb(px(8.))
                            .child(hint(note, p).text_size(px(12.)).line_height(px(17.))),
                    );
                }
            }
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
                    .child(confirm_row().child(button("agent-confirm-cancel",tr(zh,"取消","Cancel"),p).on_click(cx.listener(|s,_,_,cx|{s.confirmation=None;cx.notify()})))
                        .child(button_as("agent-confirm-run",tr(zh,"运行","Run"),p,mac::ButtonKind::Primary).on_click(cx.listener(move|s,_,_,cx|s.agent_command(a.clone(),&kind,cx))))));
            }
        }
        column().child(self.indexed_card("agents-check", rows))
    }

    fn agent_settings_page(
        &mut self,
        agent: &Value,
        zh: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.p;
        let id = string(agent, "id").to_owned();
        let name = string(agent, "name").to_owned();
        let installed = agent["installed"] == true;
        let signed_in = agent["auth"] == "authenticated";
        let signin = sign_in_command(agent, self.store.read(cx).is_peer());
        let detail_menu = format!("agent-detail-menu-{id}");
        let detail_menu_action = detail_menu.clone();
        let mut status_actions = row().w_auto();
        if installed && signin.is_object() {
            let sign_in_agent = agent.clone();
            status_actions = status_actions.child(
                button(
                    format!("agent-detail-signin-{id}"),
                    if signed_in {
                        tr(zh, "重新登录", "Sign in again")
                    } else {
                        tr(zh, "登录", "Sign in")
                    },
                    p,
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.agent_command(sign_in_agent.clone(), "signIn", cx)
                })),
            );
        }
        status_actions = status_actions.child(
            threadterm_mac::icon_button(
                detail_menu.clone(),
                tr(zh, "更多操作", "More actions"),
                p.into(),
                crate::icon("ellipsis", 16., p.muted),
            )
                // The ⋯ shows the action row below and hides it again (Esc also hides it).
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.popup = if s.popup.as_deref() == Some(detail_menu_action.as_str()) {
                        None
                    } else {
                        Some(detail_menu_action.clone())
                    };
                    cx.notify()
                })),
        );
        let version = string(agent, "version");
        let path = crate::shell::menus::display_path(string(agent, "executablePath"));
        let state = sign_in_status(installed, agent["auth"].as_str(), zh);
        let mut status = card(p).child(
            row()
                .gap(px(10.))
                .child(crate::tile(&id, 28., &p))
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex_none()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(name.clone()),
                                )
                                .when(!version.is_empty(), |line| {
                                    line.child(hint(version.to_owned(), p).min_w_0().truncate())
                                }),
                        )
                        .child(hint(state, p)),
                )
                .child(status_actions),
        );
        if self.popup.as_deref() == Some(detail_menu.as_str()) {
            let diagnostics = format!(
                "{}\n{}\n{}",
                string(agent, "version"),
                string(agent, "executablePath"),
                string(agent, "reason")
            );
            status = status.child(
                row()
                    .child(
                        detail_action("agent-detail-refresh", tr(zh, "重新检测", "Check again"), p)
                            .px(px(10.))
                            .text_size(px(12.))
                            .child(tr(zh, "重新检测", "Check again"))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.popup = None;
                                s.draft["modelOptionsProvider"] = Value::Null;
                                s.run(
                                    "provider.refresh",
                                    json!({}),
                                    "agent-detail-refresh",
                                    |s, _, cx| s.load("provider.list", cx),
                                    cx,
                                );
                                cx.notify();
                            })),
                    )
                    .child(
                        button(
                            "agent-detail-copy-diagnostics",
                            tr(zh, "复制诊断", "Copy diagnostics"),
                            p,
                        )
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                diagnostics.clone().into(),
                            ))
                        }),
                    ),
            );
        }
        let status = self.indexed_card(&format!("agent-status-{id}"), status);
        let mut page = column().child(status);
        if id == "grok" {
            page = page.child(self.proxy(zh, w, cx));
        }
        if id == "antigravity" {
            page = page.children(self.provider_auth(zh, w, cx));
        }
        self.ensure_agent_models(&id, cx);
        let defaults = self.default_models(cx);
        let stored_model = defaults[&id]["model"]
            .as_str()
            .unwrap_or(string(agent, "defaultModel"));
        let discovered = self.resource("agent-model-options").clone();
        let mut models: Vec<(String, String)> =
            if discovered["provider"] == id && discovered["state"] == "ready" {
                items(&discovered["models"])
                    .filter_map(|model| {
                        let value = string(model, "value");
                        (!value.is_empty()).then(|| {
                            let name = string(model, "name");
                            (
                                value.to_owned(),
                                if name.is_empty() {
                                    value.to_owned()
                                } else {
                                    name.to_owned()
                                },
                            )
                        })
                    })
                    .collect()
            } else {
                Vec::new()
            };
        if !stored_model.is_empty() && !models.iter().any(|(model, _)| model == stored_model) {
            models.insert(0, (stored_model.into(), stored_model.into()));
        }
        let model_card = if discovered["provider"] == id && discovered["state"] == "loading" {
            card(p).child(labels(
                tr(zh, "新会话默认模型", "Default model for new sessions"),
                tr(
                    zh,
                    "正在从该智能体的现有聊天读取可用模型…",
                    "Reading available models from an existing chat…",
                ),
                p,
            ))
        } else if discovered["provider"] == id && discovered["state"] == "no-session" {
            card(p).child(labels(
                tr(zh, "新会话默认模型", "Default model for new sessions"),
                tr(
                    zh,
                    "先打开此智能体的任一聊天，以读取它提供的模型。",
                    "Open any chat for this agent first to read its available models.",
                ),
                p,
            ))
        } else if discovered["provider"] == id && discovered["state"] == "unsupported" {
            card(p).child(labels(
                tr(zh, "新会话默认模型", "Default model for new sessions"),
                tr(
                    zh,
                    "该智能体未提供可选择的模型。",
                    "This agent did not provide selectable models.",
                ),
                p,
            ))
        } else if discovered["provider"] == id && discovered["state"] == "unavailable" {
            card(p).child(labels(
                tr(zh, "新会话默认模型", "Default model for new sessions"),
                tr(
                    zh,
                    "暂时无法读取此智能体的模型。",
                    "The agent's models cannot be read right now.",
                ),
                p,
            ))
        } else if models.is_empty() {
            card(p).child(labels(
                tr(zh, "新会话默认模型", "Default model for new sessions"),
                tr(
                    zh,
                    "此智能体不提供可选择的模型。",
                    "This agent does not provide selectable models.",
                ),
                p,
            ))
        } else {
            let agent_id = id.clone();
            card(p).child(
                row()
                    .child(labels(
                        tr(zh, "新会话默认模型", "Default model for new sessions"),
                        tr(
                            zh,
                            "只影响之后创建的会话。",
                            "Only affects sessions created after this change.",
                        ),
                        p,
                    ))
                    .child(self.select(
                        format!("agent-default-model-picker-{id}"),
                        models,
                        stored_model,
                        move |s, model, _, cx| {
                            s.save_default_model(&agent_id, model, cx);
                            cx.notify()
                        },
                        cx,
                    )),
            )
        };
        let model_card = self.indexed_card(&format!("agent-default-model-{id}"), model_card);
        let arguments = display_arguments(agent);
        let reason = string(agent, "reason");
        let diagnostics = [
            (tr(zh, "可执行文件", "Executable"), path.as_str()),
            (tr(zh, "参数", "Arguments"), arguments.as_str()),
            (tr(zh, "版本诊断", "Version diagnostics"), reason),
        ]
        .into_iter()
        .filter(|(_, text)| !text.is_empty() && *text != "—")
        .map(|(label, text)| format!("{label}\n{text}"))
        .collect::<Vec<_>>()
        .join("\n\n");
        let advanced = card(p)
            .child(labels(
                tr(zh, "高级", "Advanced"),
                tr(
                    zh,
                    "可执行文件、参数和版本诊断。",
                    "Executable, arguments, and version diagnostics.",
                ),
                p,
            ))
            .when(!diagnostics.is_empty(), |card| {
                card.child(threadterm_mac::technical_details(
                    "agent-version-diagnostic",
                    diagnostics,
                    self.agent_diagnostics_open,
                    zh,
                    p.into(),
                    Some(&self.agent_diagnostics_focus),
                    cx,
                    cx.listener(|dialog, _, _, cx| {
                        dialog.agent_diagnostics_open = !dialog.agent_diagnostics_open;
                        cx.notify();
                    }),
                ))
            });
        let advanced = self.indexed_card(&format!("agent-advanced-{id}"), advanced);
        page.child(model_card).child(advanced)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AgentCheck, default_model, display_arguments, json, model_choices, persist_default_model,
        run_settled,
    };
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
    #[test]
    fn an_unreported_sign_in_state_stays_unknown() {
        assert_eq!(
            super::sign_in_status(true, Some("unknown"), true),
            "登录状态未知"
        );
        assert_eq!(
            super::sign_in_status(true, None, false),
            "Sign-in status unknown"
        );
        assert_eq!(
            super::sign_in_status(true, Some("unauthenticated"), true),
            "未登录"
        );
    }

    #[test]
    fn model_choices_uses_the_runtime_model_category() {
        let state = json!({"options":[
            {"id":"thinking","category":"thinking","choices":[{"value":"high"}]},
            {"id":"model","category":"model","choices":[{"value":"gpt-5","name":"GPT-5"}]}
        ]});
        assert_eq!(model_choices(&state).unwrap()[0]["value"], "gpt-5");
        assert!(model_choices(&json!({"options":[]})).is_none());
    }
    #[test]
    fn model_detection_prefers_live_chats_and_retries_after_failure() {
        let sessions = serde_json::from_value::<Vec<threadterm_client::protocol::Session>>(json!([
            {"id":"old","provider":"codex","mode":"chat","title":"old","status":"exited"},
            {"id":"other","provider":"pi","mode":"chat","title":"pi","status":"idle"},
            {"id":"archived","provider":"codex","mode":"chat","title":"shelf","status":"running","archived":true},
            {"id":"active","provider":"codex","mode":"chat","title":"live","status":"idle"}
        ])).unwrap();
        assert_eq!(super::model_sessions(&sessions, "codex"), ["active", "old"]);
        let detect = |replies: Vec<Result<serde_json::Value, ()>>| {
            futures::executor::block_on(super::discover_models(
                replies.into_iter().map(std::future::ready),
            ))
        };
        assert_eq!(detect(vec![Err(())]).0, "unavailable");
        let model = json!({"value":"chosen"});
        let (state, choices) = detect(vec![
            Err(()),
            Ok(json!({"options":[]})),
            Ok(json!({"options":[{"category":"model","choices":[model]}]})),
        ]);
        assert_eq!(state, "ready");
        assert_eq!(choices, json!([model]));
    }
    #[test]
    fn default_model_updates_merge_concurrent_agent_choices() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().to_owned();
        let second = first.clone();
        let a = std::thread::spawn(move || persist_default_model(&first, "grok", "grok-4"));
        let b = std::thread::spawn(move || persist_default_model(&second, "codex", "gpt-5"));
        a.join().unwrap().unwrap();
        b.join().unwrap().unwrap();
        assert_eq!(
            default_model(Some(root.path().to_owned()), "grok").as_deref(),
            Some("grok-4")
        );
        assert_eq!(
            default_model(Some(root.path().to_owned()), "codex").as_deref(),
            Some("gpt-5")
        );
    }
    #[test]
    fn advanced_arguments_do_not_mislabel_sign_in_commands() {
        assert_eq!(
            display_arguments(&json!({"arguments":["--foo","bar"]})),
            "--foo bar"
        );
        assert_eq!(
            display_arguments(&json!({"signIn":{"display":"login"}})),
            "—"
        );
    }
    #[test]
    fn provider_check_waits_for_its_generation_and_handles_early_events() {
        let mut check = AgentCheck::default();
        check.record(9, true);
        check.record(8, false);
        assert_eq!(check.outcome(), None);
        check.requested = Some(10);
        assert_eq!(check.outcome(), None);
        check.record(11, false);
        assert_eq!(check.outcome(), Some(false));

        let mut early = AgentCheck::default();
        early.record(9, true);
        early.requested = Some(9);
        assert_eq!(early.outcome(), Some(true));
    }
}
