use std::collections::{BTreeMap, BTreeSet};

use super::*;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};

#[derive(Clone, Debug)]
struct RunEntry {
    command_id: String,
    name: String,
    command: String,
    group: String,
}

fn detected_group(entry: &serde_json::Value) -> String {
    let kind = entry["source"]["kind"].as_str().unwrap_or("");
    let label = match kind {
        "node" => "Node",
        "cargo" => "Cargo",
        "python" => "Python",
        "maven" => "Maven",
        "gradle" => "Gradle",
        "make" => "Makefile",
        "compose" => "Compose",
        "just" => "Just",
        "procfile" => "Procfile",
        other => other,
    };
    match entry["group"].as_str() {
        Some(group) if !group.is_empty() && kind != "make" && kind != "compose" => {
            format!("{label} · {group}")
        }
        _ => label.to_owned(),
    }
}

fn catalogue_entries(
    saved: &[serde_json::Value],
    shared: &[serde_json::Value],
    detected: &[serde_json::Value],
    zh: bool,
) -> Vec<RunEntry> {
    let entry = |row: &serde_json::Value, command_id: String, group: String| RunEntry {
        command_id,
        group,
        name: row["name"].as_str().unwrap_or_default().into(),
        command: row["command"].as_str().unwrap_or_default().into(),
    };
    let mut rows: Vec<_> = saved
        .iter()
        .filter_map(|row| {
            Some(entry(
                row,
                row["id"].as_str()?.into(),
                if zh { "已固定" } else { "Pinned" }.into(),
            ))
        })
        .collect();
    rows.extend(shared.iter().filter_map(|row| {
        Some(entry(
            row,
            format!("repo:{}", row["id"].as_str()?),
            if zh {
                "共享 · run.json"
            } else {
                "Shared · run.json"
            }
            .into(),
        ))
    }));
    rows.extend(
        detected
            .iter()
            .filter(|row| {
                row["missingTool"].is_null()
                    && !saved.iter().any(|pinned| {
                        ["command", "cwd", "shell"]
                            .iter()
                            .all(|key| pinned[*key] == row[*key])
                    })
            })
            .filter_map(|row| {
                Some(entry(
                    row,
                    format!("detected:{}", row["key"].as_str()?),
                    detected_group(row),
                ))
            }),
    );
    rows
}

/// Picker state is addressed by project plus directory, preventing late replies
/// from one worktree changing another worktree's menu.
#[derive(Default)]
pub struct RunState {
    menu: Option<RunMenu>,
    last_entries: BTreeMap<RunScope, RunEntry>,
    default_entries: BTreeMap<RunScope, RunEntry>,
    available_catalogues: BTreeSet<RunScope>,
    default_lookup: Option<RunScope>,
    default_generation: u64,
    next_ticket: u64,
    search: Option<RunSearch>,
    start_ticket: u64,
    start: Option<(RunScope, u64)>,
    editor: Option<RunEditor>,
    recents: BTreeMap<RunScope, Vec<String>>,
    failures: BTreeMap<RunScope, (RunEntry, String)>,
    expanded_error: Option<(RunScope, String)>,
    /// A stop/restart is in flight for this scope.  Keeping it distinct from a
    /// launch prevents a double click from sending two ordered mutations.
    control: Option<(RunScope, u64)>,
    control_ticket: u64,
    needs_menu_focus: bool,
    opener: Option<FocusHandle>,
}

struct RunEditor {
    scope: RunScope,
    name: Entity<InputState>,
    command: Entity<TextareaState>,
    cwd: Entity<InputState>,
    kind: String,
    busy: bool,
    issue: Option<String>,
}

fn order_recent_entries(entries: &mut [RunEntry], recent_ids: &[String]) {
    entries.sort_by_key(|entry| {
        recent_ids
            .iter()
            .position(|id| id == &entry.command_id)
            .unwrap_or(usize::MAX)
    });
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct RunScope {
    pub(super) project: String,
    pub(super) cwd: String,
}
impl RunScope {
    fn current(shell: &Shell) -> Option<Self> {
        shell
            .run_scope()
            .map(|(project, cwd)| Self { project, cwd })
    }
}

pub(super) fn session_in_run_scope(
    session: &Session,
    scope: &RunScope,
    projects: &[ProjectRow],
) -> bool {
    if session.project_id.as_deref() != Some(scope.project.as_str()) {
        return false;
    }
    let Some(project) = projects.iter().find(|project| project.id == scope.project) else {
        return false;
    };
    let cwd = session.worktree_path.as_deref().unwrap_or(&project.path);
    sidebar::canonical(cwd) == sidebar::canonical(&scope.cwd)
}

#[derive(Clone)]
struct RunMenu {
    scope: RunScope,
    ticket: u64,
    view: RunMenuView,
}
#[derive(Clone)]
enum RunMenuView {
    Loading,
    Ready(Vec<RunEntry>),
    LookupFailed(String),
    RunFailed { entry: RunEntry, reason: String },
}

struct RunSearch {
    input: Entity<InputState>,
    active: usize,
    scroll: ScrollHandle,
    _sub: Subscription,
}

pub(super) fn run_outcome(session: &Session, zh: bool) -> String {
    let run = session.run.as_ref();
    let t = |en, cn| if zh { cn } else { en };
    let readiness = run.and_then(|r| r["readiness"].as_str());
    match session.status.as_str() {
        "starting" => t("Starting", "启动中").into(),
        "running" | "idle" | "waiting" => match readiness {
            Some("ready") => {
                let port = run
                    .and_then(|run| run["port"].as_u64())
                    .map(|port| format!(":{port}"))
                    .or_else(|| {
                        run.and_then(|run| run["url"].as_str())
                            .and_then(|url| url::Url::parse(url).ok())
                            .and_then(|url| url.port().map(|port| format!(":{port}")))
                    })
                    .unwrap_or_default();
                return format!("{} {port}", t("Ready", "就绪"));
            }
            Some("waiting") => t("Starting", "启动中"),
            _ => t("Running", "进行中"),
        }
        .into(),
        _ if run.is_some_and(|r| r["stopRequested"] == true) => t("Stopped", "已结束").into(),
        "interrupted" => t("Interrupted", "已中断").into(),
        _ if session.status == "error" || session.exit_code.is_some_and(|v| v != 0) => {
            match session.exit_code {
                Some(code) if zh => format!("出错（退出码 {code}）"),
                Some(code) => format!("Failed (exit {code})"),
                None => t("Failed to start", "启动出错").into(),
            }
        }
        _ if session.exit_code == Some(0) && run.is_some_and(|r| r["kind"] == "task") => {
            t("Completed", "已完成").into()
        }
        _ => t("Exited", "已退出").into(),
    }
}

fn run_failure_reason(error: &threadterm_client::RequestError, zh: bool) -> String {
    let messages = match error.code.as_deref().unwrap_or(&error.message) {
        "disconnected" => (
            "The ThreadTerm runtime is disconnected.",
            "ThreadTerm 运行时未连接。",
        ),
        "command_not_found" => (
            "This saved command no longer exists.",
            "此保存的命令已不存在。",
        ),
        "repo_entry_not_found" => (
            "This shared entry no longer exists.",
            "此共享条目已不存在。",
        ),
        "cwd_missing" => ("The working directory does not exist.", "工作目录不存在。"),
        "cwd_outside_root" => (
            "The working directory must stay inside this worktree.",
            "工作目录必须位于此工作树内。",
        ),
        "shell_unavailable" => (
            "This shell is not installed or available.",
            "此 Shell 未安装或不可用。",
        ),
        "repo_config_invalid" => (
            ".threadterm/run.json is invalid.",
            ".threadterm/run.json 无效。",
        ),
        "dependency_failed" => (
            "A required dependency failed to start.",
            "所需依赖启动失败。",
        ),
        _ => return error.message.clone(),
    };
    if zh { messages.1 } else { messages.0 }.to_owned()
}

fn next_run_index(current: usize, delta: isize, count: usize) -> usize {
    if count == 0 {
        0
    } else {
        (current as isize + delta).rem_euclid(count as isize) as usize
    }
}

fn needs_run_search(count: usize) -> bool {
    count > 8
}

/// Select only an explicitly named dev command. Catalogue order is stable, so
/// this never guesses an unrelated command when no history exists.
fn default_dev_entry(entries: &[RunEntry]) -> Option<RunEntry> {
    entries
        .iter()
        .find(|entry| entry.name.eq_ignore_ascii_case("dev"))
        .cloned()
}

fn run_label(name: Option<&str>, zh: bool) -> String {
    match (name, zh) {
        (Some(name), true) => format!("运行 {name}"),
        (Some(name), false) => format!("Run {name}"),
        (None, true) => "运行…".into(),
        (None, false) => "Run…".into(),
    }
}

fn is_live_run_session(session: &Session) -> bool {
    matches!(
        session.status.as_str(),
        "starting" | "running" | "idle" | "waiting"
    ) && !session
        .run
        .as_ref()
        .is_some_and(|run| run["stopRequested"] == true)
}

impl RunState {
    pub(super) fn covered(&self) -> bool {
        self.menu.is_some() || self.editor.is_some()
    }
    pub(super) fn dismiss(&mut self) {
        self.menu = None;
        self.expanded_error = None;
        self.search = None;
    }
    /// Scope changes invalidate every result whose user intent belonged to the
    /// former project/worktree, including an A → B → A return.
    pub(super) fn scope_changed(&mut self) {
        self.default_generation = self.default_generation.wrapping_add(1);
        self.default_lookup = None;
        self.default_entries.clear();
        self.available_catalogues.clear();
        self.next_ticket += 1;
        self.start_ticket += 1;
        self.control_ticket += 1;
        self.start = None;
        self.control = None;
        self.dismiss();
        self.editor = None;
    }

    fn remember_catalogue(&mut self, scope: &RunScope, entries: &[RunEntry]) {
        if entries.is_empty() {
            self.available_catalogues.remove(scope);
        } else {
            self.available_catalogues.insert(scope.clone());
        }
        if let Some(default) = default_dev_entry(entries).or_else(|| entries.first().cloned()) {
            self.default_entries.insert(scope.clone(), default);
        } else {
            self.default_entries.remove(scope);
        }
    }
    fn open(&mut self, scope: RunScope) -> bool {
        if self.menu.is_some() {
            self.dismiss();
            false
        } else {
            self.next_ticket += 1;
            self.menu = Some(RunMenu {
                scope,
                ticket: self.next_ticket,
                view: RunMenuView::Loading,
            });
            true
        }
    }
    fn matches(&self, scope: &RunScope, ticket: u64) -> bool {
        self.menu
            .as_ref()
            .is_some_and(|menu| &menu.scope == scope && menu.ticket == ticket)
    }
}

impl Shell {
    /// The compact Run row used by the session overview.  It retains the
    /// established run scope and mutation guards, while making an existing
    /// run output-first instead of treating the row as another launcher.
    pub(super) fn overview_run_control(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let scope = RunScope::current(self)?;
        let p = self.p;
        let t: threadterm_mac::Tokens = p.into();
        let zh = self.zh;
        let entry = self
            .runs
            .last_entries
            .get(&scope)
            .cloned()
            .or_else(|| self.last_run_from_sessions(&scope))
            .or_else(|| self.runs.default_entries.get(&scope).cloned());
        let name = entry.as_ref().map(|entry| entry.name.as_str());
        let command = name.unwrap_or(if zh { "命令" } else { "Command" });
        let starting = self
            .runs
            .start
            .as_ref()
            .is_some_and(|(running, _)| running == &scope);
        let failure = self.latest_run_failure(&scope, zh);
        let live = self.live_run_session_id(&scope);
        let ready_port = live.as_ref().and_then(|id| {
            self.sessions
                .iter()
                .find(|session| &session.id == id)
                .and_then(|session| session.run.as_ref())
                .filter(|run| run["readiness"].as_str() == Some("ready"))
                .and_then(|run| run["port"].as_u64())
        });
        let controlling = self
            .runs
            .control
            .as_ref()
            .is_some_and(|(running, _)| running == &scope);
        let (glyph, label, tip) = if starting || controlling {
            (
                "loader-circle",
                if zh { format!("{command} 启动中") } else { format!("{command} starting") },
                if zh {
                    "正在启动开发命令"
                } else {
                    "Starting development command"
                }
                .to_owned(),
            )
        } else if let Some((failed, reason)) = &failure {
            (
                "circle-alert",
                if zh { format!("{} 出错", failed.name) } else { format!("{} failed", failed.name) },
                if zh {
                    format!("查看失败原因和输出 · {reason}")
                } else {
                    format!("View failure reason and output · {reason}")
                },
            )
        } else if live.is_some() {
            (
                "square-terminal",
                if zh {
                    ready_port.map_or_else(
                        || format!("{command} 进行中"),
                        |port| format!("{command} 进行中 :{port}"),
                    )
                } else {
                    ready_port.map_or_else(
                        || format!("{command} running"),
                        |port| format!("{command} running :{port}"),
                    )
                },
                if zh {
                    format!("查看 {command} 输出")
                } else {
                    format!("View {command} output")
                },
            )
        } else {
            (
                "play",
                run_label(name, zh),
                if zh {
                    "运行开发命令"
                } else {
                    "Run development command"
                }
                .to_owned(),
            )
        };
        let expected_scope = scope.clone();
        let action_tip = tip.clone();
        let menu_tip = if zh {
            "选择运行命令"
        } else {
            "Choose run command"
        };
        let run_icon = crate::icon(glyph, 16., p.text);
        let show_split = entry.is_some() || failure.is_some() || live.is_some();
        let split_runs = entry.is_some() && !starting && !controlling && failure.is_none() && live.is_none();
        let separator = div().absolute().left_0().h(px(16.)).w(px(1.)).bg(t.hairline())
            .invisible().group_hover("overview-run-menu", |style| style.visible());
        let run_anchor = &self.run_anchor;
        Some(
            div()
                .id("overview-run")
                .h(px(mac::BUTTON_HEIGHT))
                .w_full()
                .flex()
                .items_center()
                .child(
                    {
                    let main = mac::menu_trigger(mac::style_button(
                        gpui_kit::base::Button::new("overview-run-main")
                            .accessibility_id("overview-run-main")
                            .accessibility_label(label.clone()),
                        t, threadterm_mac::ButtonKind::Default,
                    )
                    .relative().flex_1().min_w_0().justify_start().gap(px(9.))
                    .tooltip(move |window, cx| crate::tooltip(action_tip.clone(), window, cx))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        if RunScope::current(shell) == Some(expected_scope.clone()) {
                            shell.run_primary(window, cx);
                        }
                    }))
                    .child(run_icon)
                    .child(div().min_w_0().truncate().child(label)), self.overview.customize_open || !show_split && self.runs.menu.is_some());
                    if show_split { main } else { run_anchor.track(main.aria_expanded(self.runs.menu.is_some())) }
                    },
                )
                .when(show_split, |row| row.child(
                    run_anchor.track(mac::menu_trigger(
                    mac::icon_button("overview-run-menu", menu_tip, t, crate::icon(if split_runs { "chevron-down" } else { "ellipsis" }, 14., p.muted))
                        .accessibility_id("overview-run-menu")
                        .group("overview-run-menu")
                        .relative().size(px(22.))
                        .child(separator)
                        .on_click(cx.listener(|shell, _, window, cx| shell.open_run_menu(window, cx))),
                    self.runs.menu.is_some() || self.overview.customize_open,
                    )),
                ))
                .into_any_element(),
        )
    }

    pub(super) fn catalogue_has_run(&self) -> bool {
        RunScope::current(self).is_some_and(|scope| self.runs.available_catalogues.contains(&scope))
    }

    pub(super) fn open_run_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scope) = RunScope::current(self) else {
            return;
        };
        self.open_run_menu_for_scope(scope, window, cx);
    }

    pub(super) fn run_here(
        &mut self,
        project: String,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        self.open_run_menu_for_scope(RunScope { project, cwd: path }, window, cx);
    }

    fn open_run_menu_for_scope(
        &mut self,
        scope: RunScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.runs.open(scope.clone()) {
            cx.notify();
            return;
        }
        let zh = self.zh;
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(if zh {
                "搜索命令…"
            } else {
                "Search commands…"
            })
        });
        self.runs.opener = window.focused(cx);
        self.runs.needs_menu_focus = true;
        let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(search) = this.runs.search.as_mut() {
                    search.active = 0;
                }
                cx.notify();
            }
        });
        self.runs.search = Some(RunSearch {
            input,
            active: 0,
            scroll: ScrollHandle::new(),
            _sub: sub,
        });
        let ticket = self.runs.menu.as_ref().unwrap().ticket;
        self.load_run_entries(scope, Some(ticket), cx);
        // Recent command IDs reorder the catalogue when available. The
        // catalogue itself remains usable while this secondary request loads.
        self.load_recent_runs(self.runs.menu.as_ref().unwrap().scope.clone(), cx);
        cx.notify();
    }

    fn open_run_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scope = self
            .runs
            .menu
            .as_ref()
            .map(|menu| menu.scope.clone())
            .or_else(|| RunScope::current(self));
        let Some(scope) = scope else {
            return;
        };
        self.runs.dismiss();
        self.runs.editor = Some(RunEditor {
            scope,
            name: cx.new(|cx| {
                InputState::new(window, cx).placeholder(if self.zh {
                    "命令名称"
                } else {
                    "Command name"
                })
            }),
            command: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder(if self.zh {
                        "输入命令"
                    } else {
                        "Enter command"
                    })
                    .auto_grow(4, 8)
            }),
            cwd: cx.new(|cx| {
                InputState::new(window, cx).placeholder(if self.zh {
                    "工作目录，留空为根目录"
                } else {
                    "Working directory, blank for root"
                })
            }),
            kind: "task".into(),
            busy: false,
            issue: None,
        });
        if let Some(editor) = &self.runs.editor {
            editor.name.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    fn dismiss_run_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.runs.editor.as_ref().is_some_and(|form| !form.busy) {
            self.runs.editor = None;
            if let Some(opener) = self.runs.opener.take() {
                opener.focus(window, cx);
            }
            cx.notify();
        }
    }

    fn save_run_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.runs.editor.as_mut() else {
            return;
        };
        if editor.busy {
            return;
        }
        let name = editor.name.read(cx).value().trim().to_owned();
        let command = editor.command.read(cx).value().trim().to_owned();
        let cwd = editor.cwd.read(cx).value().trim().to_owned();
        if name.is_empty() || command.is_empty() {
            editor.issue = Some(
                if self.zh {
                    "请填写名称和命令。"
                } else {
                    "Enter a name and command."
                }
                .into(),
            );
            cx.notify();
            return;
        }
        let scope = editor.scope.clone();
        editor.busy = true;
        editor.issue = None;
        let kind = editor.kind.clone();
        let request = self.store.read(cx).request(
            "quickLaunch.save",
            serde_json::json!({
                "projectId": scope.project, "name": name, "command": command, "shell": "cmd",
                "cwd": cwd, "kind": kind, "env": [], "operationId": crate::store::operation_id()
            }),
        );
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                let Some(editor) = this.runs.editor.as_mut() else {
                    return;
                };
                if editor.scope != scope {
                    return;
                }
                match result {
                    Ok(_) => {
                        this.runs.editor = None;
                        this.store.update(cx, |store, cx| store.reload_soon(cx));
                    }
                    Err(error) => {
                        editor.busy = false;
                        editor.issue = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_recent_runs(&mut self, scope: RunScope, cx: &mut Context<Self>) {
        let request = self.store.read(cx).request(
            "quickLaunch.recent",
            serde_json::json!({"projectId": scope.project, "cwd": scope.cwd}),
        );
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                if RunScope::current(this).as_ref() != Some(&scope)
                    && !this
                        .runs
                        .menu
                        .as_ref()
                        .is_some_and(|menu| menu.scope == scope)
                {
                    return;
                }
                let Ok(value) = result else { return };
                let recent: Vec<String> = value["runs"].as_array().into_iter().flatten()
                    .filter_map(|row| row["entryId"].as_str().map(str::to_owned))
                    .collect();
                this.runs.recents.insert(scope.clone(), recent.clone());
                if let Some(menu) = this.runs.menu.as_mut().filter(|menu| menu.scope == scope)
                    && let RunMenuView::Ready(entries) = &mut menu.view
                {
                    order_recent_entries(entries, &recent);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn sync_default_run(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = RunScope::current(self) else {
            return;
        };
        let known_session_command = self.catalogue_scope.is_none()
            && (self.runs.last_entries.contains_key(&scope) || self.last_run_from_sessions(&scope).is_some());
        if self.runs.default_lookup.as_ref() == Some(&scope)
            || known_session_command
            || self.store.read(cx).client().is_none()
        {
            return;
        }
        self.runs.default_lookup = Some(scope.clone());
        self.load_run_entries(scope, None, cx);
    }

    fn load_run_entries(
        &mut self,
        scope: RunScope,
        menu_ticket: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let generation = self.runs.default_generation;
        let store = self.store.read(cx);
        let saved = store.request(
            "quickLaunch.list",
            serde_json::json!({"projectId": scope.project}),
        );
        let folder = serde_json::json!({"projectId": scope.project, "cwd": scope.cwd});
        let detected = store.request("quickLaunch.detect", folder.clone());
        let shared = store.request("quickLaunch.repo.list", folder);
        let zh = self.zh;
        cx.spawn(async move |this, cx| {
            let (saved, shared, detected) = futures::join!(saved, shared, detected);
            let result = match (saved, shared, detected) {
                (Ok(saved), Ok(shared), Ok(detected)) => {
                    if let Some(error) = shared["error"].as_str() {
                        Err(error.to_owned())
                    } else if let (Some(saved), Some(shared), Some(detected)) = (
                        saved.as_array(),
                        shared["entries"].as_array(),
                        detected["entries"].as_array(),
                    ) {
                        Ok(catalogue_entries(saved, shared, detected, zh))
                    } else {
                        Err(if zh {
                            "运行目录响应格式无效"
                        } else {
                            "Invalid run catalogue response"
                        }
                        .into())
                    }
                }
                (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => {
                    Err(run_failure_reason(&error, zh))
                }
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(ticket) = menu_ticket {
                    if !this.runs.matches(&scope, ticket) {
                        return;
                    }
                } else if generation != this.runs.default_generation
                    || this.runs.default_lookup.as_ref() != Some(&scope)
                {
                    return;
                }
                if let Ok(entries) = &result {
                    this.runs.remember_catalogue(&scope, entries);
                    if menu_ticket.is_some() && this.runs.default_lookup.as_ref() == Some(&scope) {
                        this.runs.default_generation = this.runs.default_generation.wrapping_add(1);
                    }
                }
                if menu_ticket.is_none() {
                    cx.notify();
                    return;
                }
                this.runs.menu.as_mut().unwrap().view = match result {
                    Err(reason) => RunMenuView::LookupFailed(reason),
                    Ok(mut entries) => {
                        if let Some(recent) = this.runs.recents.get(&scope) {
                            order_recent_entries(&mut entries, recent);
                        }
                        RunMenuView::Ready(entries)
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    // ux-w4: rerun exactly the verification entry displayed in this folder.
    pub(super) fn rerun_review(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        let Some(scope) = RunScope::current(self) else {
            return;
        };
        let entry = RunEntry {
            command_id: entry_id.to_owned(),
            name: if self.zh {
                "重跑验证"
            } else {
                "Rerun verification"
            }
            .to_owned(),
            command: String::new(),
            group: String::new(),
        };
        self.run(scope, entry, cx);
    }

    fn run_recent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scope) = RunScope::current(self) else {
            return;
        };
        match self
            .runs
            .last_entries
            .get(&scope)
            .cloned()
            .or_else(|| self.last_run_from_sessions(&scope))
            .or_else(|| self.runs.default_entries.get(&scope).cloned())
        {
            Some(entry) => self.run(scope, entry, cx),
            None => self.open_run_menu(window, cx),
        }
    }

    /// The split button's main target deliberately never restarts a live
    /// service. Open the existing output for a live or failed command. A
    /// failure before process creation can only show its recorded reason.
    fn run_primary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scope) = RunScope::current(self) else {
            return;
        };
        if self
            .runs
            .start
            .as_ref()
            .is_some_and(|(running, _)| running == &scope)
            || self
                .runs
                .control
                .as_ref()
                .is_some_and(|(running, _)| running == &scope)
        {
            return;
        }
        if let Some((entry, reason)) = self.latest_run_failure(&scope, self.zh) {
            if let Some(id) = self.current_run_session_id(&scope) {
                self.runs.dismiss();
                self.open_run_output(id, window, cx);
                return;
            }
            self.runs.dismiss();
            self.runs.next_ticket += 1;
            self.runs.needs_menu_focus = true;
            self.runs.opener = window.focused(cx);
            self.runs.menu = Some(RunMenu {
                scope,
                ticket: self.runs.next_ticket,
                view: RunMenuView::RunFailed { entry, reason },
            });
            cx.notify();
        } else if let Some(session_id) = self.live_run_session_id(&scope) {
            self.runs.dismiss();
            self.open_run_output(session_id, window, cx);
        } else {
            self.run_recent(window, cx);
        }
    }

    fn current_run_session_id(&self, scope: &RunScope) -> Option<String> {
        let entry = self
            .runs
            .last_entries
            .get(scope)
            .cloned()
            .or_else(|| self.last_run_from_sessions(scope))
            .or_else(|| self.runs.default_entries.get(scope).cloned())?;
        self.sessions
            .iter()
            .filter(|session| {
                !session.archived
                    && !session.read_only
                    && session_in_run_scope(session, scope, &self.projects)
                    && session
                        .run
                        .as_ref()
                        .and_then(|run| run["commandId"].as_str())
                        == Some(entry.command_id.as_str())
            })
            .max_by_key(|session| (&session.created_at, &session.updated_at))
            .map(|session| session.id.clone())
    }

    fn live_run_session_id(&self, scope: &RunScope) -> Option<String> {
        let entry = self
            .runs
            .last_entries
            .get(scope)
            .cloned()
            .or_else(|| self.last_run_from_sessions(scope))
            .or_else(|| self.runs.default_entries.get(scope).cloned())?;
        self.sessions
            .iter()
            .filter(|session| {
                is_live_run_session(session)
                    && !session.archived
                    && !session.read_only
                    && session_in_run_scope(session, scope, &self.projects)
                    && session
                        .run
                        .as_ref()
                        .and_then(|run| run["commandId"].as_str())
                        == Some(entry.command_id.as_str())
            })
            .max_by_key(|session| (&session.created_at, &session.updated_at))
            .map(|session| session.id.clone())
    }

    /// Ctrl+F5: runs the remembered command, or opens the picker when there
    /// is no scoped command. A live command remains output-first.
    pub(super) fn shortcut_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_primary(window, cx);
    }

    /// Ctrl+Shift+F5: asks the runtime to stop, wait and relaunch the exact
    /// scoped quick-launch run. It is intentionally not implemented as a
    /// client-side stop followed by `quickLaunch.run`.
    pub(super) fn shortcut_restart_run(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = RunScope::current(self) else {
            return;
        };
        self.restart_run(scope, cx);
    }

    /// Shift+F5: sends the runtime's session stop mutation for the scoped run.
    pub(super) fn shortcut_stop_run(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = RunScope::current(self) else {
            return;
        };
        self.stop_run(scope, cx);
    }

    fn begin_run_control(&mut self, scope: &RunScope) -> Option<u64> {
        if self
            .runs
            .start
            .as_ref()
            .is_some_and(|(running, _)| running == scope)
            || self
                .runs
                .control
                .as_ref()
                .is_some_and(|(running, _)| running == scope)
        {
            return None;
        }
        self.runs.control_ticket += 1;
        let ticket = self.runs.control_ticket;
        self.runs.control = Some((scope.clone(), ticket));
        self.runs.dismiss();
        Some(ticket)
    }

    fn restart_run(&mut self, scope: RunScope, cx: &mut Context<Self>) {
        let Some(session_id) = self.current_run_session_id(&scope) else {
            return;
        };
        let Some(ticket) = self.begin_run_control(&scope) else {
            return;
        };
        let entry = self
            .runs
            .last_entries
            .get(&scope)
            .cloned()
            .or_else(|| self.last_run_from_sessions(&scope));
        let request = self.store.read(cx).request(
            "quickLaunch.restart",
            serde_json::json!({"sessionId": session_id, "operationId": crate::store::operation_id()}),
        );
        let store = self.store.clone();
        let zh = self.zh;
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                if this.runs.control.as_ref() != Some(&(scope.clone(), ticket)) {
                    return;
                }
                this.runs.control = None;
                match result {
                    Ok(result) => {
                        if let Some(session) = result
                            .get("session")
                            .cloned()
                            .and_then(|value| serde_json::from_value::<Session>(value).ok())
                        {
                            let id = session.id.clone();
                            store.update(cx, |store, cx| {
                                if store.session(&id).is_none() {
                                    store.sessions.push(session);
                                }
                                store.reload_soon(cx);
                            });
                        } else {
                            store.update(cx, |store, cx| store.reload_soon(cx));
                        }
                    }
                    Err(error) => this.show_control_failure(
                        scope.clone(),
                        entry.clone(),
                        run_failure_reason(&error, zh),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn stop_run(&mut self, scope: RunScope, cx: &mut Context<Self>) {
        let Some(session_id) = self.live_run_session_id(&scope) else {
            return;
        };
        let Some(ticket) = self.begin_run_control(&scope) else {
            return;
        };
        let entry = self
            .runs
            .last_entries
            .get(&scope)
            .cloned()
            .or_else(|| self.last_run_from_sessions(&scope));
        let request = self.store.read(cx).request(
            "session.stop",
            serde_json::json!({"sessionId": session_id, "force": true, "operationId": crate::store::operation_id()}),
        );
        let store = self.store.clone();
        let zh = self.zh;
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                if this.runs.control.as_ref() != Some(&(scope.clone(), ticket)) {
                    return;
                }
                this.runs.control = None;
                match result {
                    Ok(_) => store.update(cx, |store, cx| store.reload_soon(cx)),
                    Err(error) => this.show_control_failure(
                        scope.clone(),
                        entry.clone(),
                        run_failure_reason(&error, zh),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn show_control_failure(
        &mut self,
        scope: RunScope,
        entry: Option<RunEntry>,
        reason: String,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = entry else { return };
        self.runs
            .failures
            .insert(scope.clone(), (entry.clone(), reason.clone()));
        self.runs.next_ticket += 1;
        self.runs.needs_menu_focus = true;
        self.runs.menu = Some(RunMenu {
            scope,
            ticket: self.runs.next_ticket,
            view: RunMenuView::RunFailed { entry, reason },
        });
        cx.notify();
    }

    /// Runtime snapshots retain run metadata, allowing the split button to keep
    /// the user's last command after the native window is reopened.
    fn last_run_from_sessions(&self, scope: &RunScope) -> Option<RunEntry> {
        self.sessions
            .iter()
            .filter(|session| session_in_run_scope(session, scope, &self.projects))
            .filter_map(|session| session.run.as_ref().map(|run| (session, run)))
            .max_by_key(|(session, _)| (&session.created_at, &session.updated_at))
            .and_then(|(_, run)| {
                let command_id = run.get("commandId")?.as_str()?.to_owned();
                let name = run
                    .get("name")
                    .and_then(|value| value.as_str())
                    .unwrap_or("Run")
                    .to_owned();
                let command = run
                    .get("command")
                    .and_then(|value| value.as_str())
                    .unwrap_or(&name)
                    .to_owned();
                Some(RunEntry {
                    name,
                    command,
                    command_id,
                    group: String::new(),
                })
            })
    }

    /// Scope is checked at click time and on completion. A failure remains in the
    /// picker, where it supplies a retry instead of only reaching stderr.
    fn run(&mut self, scope: RunScope, entry: RunEntry, cx: &mut Context<Self>) {
        if self
            .runs
            .start
            .as_ref()
            .is_some_and(|(running, _)| running == &scope)
        {
            return;
        }
        self.runs.start_ticket += 1;
        let start_ticket = self.runs.start_ticket;
        self.runs.start = Some((scope.clone(), start_ticket));
        self.runs.last_entries.insert(scope.clone(), entry.clone());
        self.runs.failures.remove(&scope);
        self.runs.dismiss();
        cx.notify();
        let mut params = serde_json::json!({"projectId": scope.project, "cwd": scope.cwd, "operationId": crate::store::operation_id()});
        let (field, value) = if let Some(key) = entry.command_id.strip_prefix("detected:") {
            ("detectedKey", key)
        } else if let Some(id) = entry.command_id.strip_prefix("repo:") {
            ("repoId", id)
        } else {
            ("commandId", entry.command_id.as_str())
        };
        params[field] = serde_json::json!(value);
        let zh = self.zh;
        let request = self.store.read(cx).request("quickLaunch.run", params);
        let store = self.store.clone();
        cx.spawn(async move |this, cx| match request.await {
            Ok(result) => {
                let session = result
                    .get("session")
                    .cloned()
                    .and_then(|value| serde_json::from_value::<Session>(value).ok());
                let _ = this.update(cx, |this, cx| {
                    if this.runs.start.as_ref() != Some(&(scope.clone(), start_ticket)) {
                        return;
                    }
                    this.runs.start = None;

                    if let Some(session) = session {
                        let id = session.id.clone();
                        store.update(cx, |store, cx| {
                            if store.session(&id).is_none() {
                                store.sessions.push(session);
                            }
                            store.reload_soon(cx);
                        });
                        if this.page == Page::Session
                            && this.active.is_some()
                            && RunScope::current(this).as_ref() == Some(&scope)
                        {
                            this.sync(cx);
                        } else {
                            this.created(id, cx);
                        }
                    }
                    cx.notify();
                });
            }
            Err(error) => {
                let reason = run_failure_reason(&error, zh);
                let _ = this.update(cx, |this, cx| {
                    if this.runs.start.as_ref() != Some(&(scope.clone(), start_ticket)) {
                        return;
                    }
                    this.runs.start = None;
                    this.runs
                        .failures
                        .insert(scope.clone(), (entry.clone(), reason.clone()));
                    this.runs.next_ticket += 1;
                    this.runs.needs_menu_focus = true;
                    this.runs.menu = Some(RunMenu {
                        scope,
                        ticket: this.runs.next_ticket,
                        view: RunMenuView::RunFailed { entry, reason },
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn move_run_active(&mut self, delta: isize, cx: &mut Context<Self>) {
        let query = self
            .runs
            .search
            .as_ref()
            .map(|search| search.input.read(cx).value().to_lowercase())
            .unwrap_or_default();
        let filtered = self
            .runs
            .menu
            .as_ref()
            .and_then(|menu| match &menu.view {
                RunMenuView::Ready(entries) => Some(
                    entries
                        .iter()
                        .cloned()
                        .filter(|entry| {
                            query.is_empty()
                                || format!("{} {} {}", entry.name, entry.command, entry.group)
                                    .to_lowercase()
                                    .contains(&query)
                        })
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .unwrap_or_default();
        let count = filtered.len();
        let failure_row = self
            .runs
            .menu
            .as_ref()
            .is_some_and(|menu| self.latest_run_failure(&menu.scope, self.zh).is_some());
        if let Some(search) = self.runs.search.as_mut() {
            search.active = next_run_index(search.active, delta, count);
            // The scroll list contains a 22px heading before each source group.
            // Count those headings so the selected command, rather than a prior
            // heading, is brought into view.
            let headings = filtered
                .iter()
                .take(search.active + 1)
                .enumerate()
                .filter(|(index, entry)| *index == 0 || entry.group != filtered[*index - 1].group)
                .count();
            search
                .scroll
                .scroll_to_item(search.active + headings + usize::from(failure_row));
        }
        cx.notify();
    }

    fn run_selected(&mut self, cx: &mut Context<Self>) {
        let query = self
            .runs
            .search
            .as_ref()
            .map(|search| search.input.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        let active = self
            .runs
            .search
            .as_ref()
            .map(|search| search.active)
            .unwrap_or(0);
        let item = self.runs.menu.as_ref().and_then(|menu| match &menu.view {
            RunMenuView::Ready(entries) => entries
                .iter()
                .filter(|entry| {
                    query.is_empty()
                        || format!("{} {} {}", entry.name, entry.command, entry.group)
                            .to_lowercase()
                            .contains(&query)
                })
                .nth(active)
                .cloned()
                .map(|entry| (menu.scope.clone(), entry)),
            _ => None,
        });
        if let Some((scope, entry)) = item {
            self.run(scope, entry, cx);
        }
    }

    pub(super) fn render_run_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.runs.menu.as_ref()?;
        let p = self.p;
        let zh = self.zh;
        let scope = &menu.scope;
        let search = self.runs.search.as_ref();
        let query = search
            .map(|search| search.input.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        let show_search =
            matches!(&menu.view, RunMenuView::Ready(rows) if needs_run_search(rows.len()));
        if self.runs.needs_menu_focus && !matches!(menu.view, RunMenuView::Loading) {
            self.runs.needs_menu_focus = false;
            if let Some(search) = search.filter(|_| show_search) {
                search.input.read(cx).focus_handle(cx).focus(window, cx);
            } else {
                self.run_list_focus.focus(window, cx);
            }
        }
        let menu_focus = self.run_list_focus.clone();
        let search_focus = search.map(|s| s.input.read(cx).focus_handle(cx));
        let mut list = div()
            .id("run-results")
            .accessibility_id("run-results")
            .role(Role::ListBox)
            .max_h(px(420.))
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .pr(px(9.))
            .when_some(search, |el, s| el.track_scroll(&s.scroll));
        let note = |text: &'static str| {
            div()
                .p(px(10.))
                .text_size(px(12.))
                .text_color(p.muted)
                .child(text)
        };
        match &menu.view {
            RunMenuView::Loading => {
                list = list.child(note(if zh {
                    "正在查找可运行的命令…"
                } else {
                    "Looking for commands…"
                }))
            }
            RunMenuView::LookupFailed(reason) => {
                list = list.child(self.run_error(
                    if zh { "检查失败" } else { "Check failed" },
                    reason.clone(),
                    scope.clone(),
                    None,
                    cx,
                ))
            }
            RunMenuView::RunFailed { entry, reason } => {
                list = list.child(self.run_error(
                    if zh { "启动失败" } else { "Start failed" },
                    reason.clone(),
                    scope.clone(),
                    Some(entry.clone()),
                    cx,
                ))
            }
            RunMenuView::Ready(rows) => {
                if let Some((entry, reason)) = self.latest_run_failure(scope, zh) {
                    list = list.child(self.run_error(
                        if zh { "运行失败" } else { "Run failed" },
                        reason,
                        scope.clone(),
                        Some(entry),
                        cx,
                    ));
                }
                let mut previous = None;
                let mut count = 0;
                for (i, entry) in rows
                    .iter()
                    .filter(|r| {
                        format!("{} {} {}", r.name, r.command, r.group)
                            .to_lowercase()
                            .contains(&query)
                    })
                    .enumerate()
                {
                    count += 1;
                    let group = if entry.group.is_empty() {
                        if zh { "已固定" } else { "Pinned" }
                    } else {
                        &entry.group
                    };
                    if previous != Some(group) {
                        list = list.child(
                            threadterm_mac::menu_header(group.to_owned(), p.into()),
                        );
                        previous = Some(group);
                    }
                    let run = entry.clone();
                    let destination = scope.clone();
                    let active = search.is_some_and(|s| s.active == i);
                    let latest = self
                        .sessions
                        .iter()
                        .filter(|s| {
                            !s.archived
                                && !s.read_only
                                && session_in_run_scope(s, scope, &self.projects)
                                && s.run.as_ref().is_some_and(|r| {
                                    r["commandId"].as_str() == Some(entry.command_id.as_str())
                                })
                        })
                        .max_by_key(|s| &s.created_at);
                    // Vector marks, never text glyphs (standard §3): a live dot, an error mark, or play in the label's ink.
                    let mark = match latest {
                        Some(s)
                            if matches!(
                                s.status.as_str(),
                                "starting" | "running" | "idle" | "waiting"
                            ) =>
                        {
                            div().size(px(7.)).rounded_full().bg(p.running).into_any_element()
                        }
                        Some(s)
                            if s.status == "error" || s.exit_code.is_some_and(|code| code != 0) =>
                        {
                            crate::icon("circle-x", 12., p.danger).into_any_element()
                        }
                        _ => crate::icon("play", 12., p.muted).into_any_element(),
                    };
                    list = list.child(
                        threadterm_mac::menu_item(SharedString::from(format!("run-{i}")), entry.name.clone(), p.into(), active, false)
                            .accessibility_id(format!("run-{i}")).role(Role::ListBoxOption)
                            .aria_selected(active).focusable(false)
                            .on_hover(cx.listener(move |s, on: &bool, _, cx| {
                                if *on
                                    && let Some(search) = &mut s.runs.search
                                    && search.active != i
                                {
                                    search.active = i;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.run(destination.clone(), run.clone(), cx)
                            }))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(14.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(mark),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .w(px(122.))
                                    .truncate()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(entry.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(crate::MONO_FONT)
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .child(entry.command.clone()),
                            ),
                    );
                }
                if count == 0 {
                    list = list.child(note(match (zh, rows.is_empty()) {
                        (true, true) => "没有可运行的命令",
                        (false, true) => "No runnable commands",
                        (true, false) => "没有匹配的命令",
                        (false, false) => "No matching commands",
                    }));
                }
            }
        }
        let footer_button = |id: &'static str, label: &'static str, glyph| {
            threadterm_mac::menu_item(id, label, p.into(), false, false)
                .flex_1()
                .child(threadterm_mac::menu_ink(icon(glyph, 12., p.muted), p.muted, false))
                .child(label)
        };
        // Operational actions sit ahead of the filtered picker.  A launch
        // failure intentionally omits this strip: its first actionable row is
        // Retry, followed immediately by View output.
        let show_actions = matches!(&menu.view, RunMenuView::Ready(_))
            && self.latest_run_failure(scope, zh).is_none();
        let action_scope = scope.clone();
        let output_session = self.current_run_session_id(scope);
        let action_button = |id: &'static str, label: String| {
            let shortcut = match id {
                "run-menu-restart" => Some("Ctrl+Shift+F5"),
                "run-menu-stop" => Some("Shift+F5"),
                _ => None,
            };
            let tip = shortcut
                .map(|key| format!("{label} · {key}"))
                .unwrap_or_else(|| label.clone());
            threadterm_mac::button(id, label, p.into(), threadterm_mac::ButtonKind::Ghost)
                .accessibility_id(id).accessibility_label(tip.clone()).flex_1().px(px(4.)).text_size(px(11.))
                .tooltip(move |w, cx| crate::tooltip(tip.clone(), w, cx))
        };
        let position = self
            .run_anchor
            .bounds()
            .map(|bounds| threadterm_mac::MenuPosition::Below(
                bounds,
                threadterm_mac::MenuAlignment::Leading,
            ))
            .unwrap_or_else(|| threadterm_mac::MenuPosition::Context(point(px(8.), px(46.))));
        let card = threadterm_mac::menu(p.into())
            .id("run-menu").role(Role::Menu)
            .accessibility_id("run-menu")
            .track_focus(&menu_focus)
            .tab_stop(true)
            .w(px(360.).min(window.viewport_size().width - px(16.)))
            .max_h((window.viewport_size().height - px(16.)).min(px(488.)))
            .text_size(px(12.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                let key = e.keystroke.key.as_str();
                if key != "escape"
                    && !(menu_focus.is_focused(w)
                        || search_focus
                            .as_ref()
                            .is_some_and(|handle| handle.is_focused(w)))
                {
                    return;
                }
                match key {
                    "up" => s.move_run_active(-1, cx),
                    "down" => s.move_run_active(1, cx),
                    "enter" => s.run_selected(cx),
                    "escape" => {
                        s.runs.dismiss();
                        if let Some(opener) = s.runs.opener.take() {
                            opener.focus(w, cx);
                        }
                        cx.notify();
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .when(show_search, |card| {
                card.when_some(search, |card, search| {
                    card.child(
                        threadterm_mac::field(p.into()).flex_none().mb(px(5.))
                            .when(window.last_input_was_keyboard() && search.input.read(cx).focus_handle(cx).is_focused(window),
                                |el| threadterm_mac::focus_ring(el, p.into()))
                            .child(
                                Input::new(&search.input)
                                    .appearance(false)
                                    .h(px(20.))
                                    .px(px(5.))
                                    .py_0()
                                    .text_size(px(12.))
                                    .accessibility_id("run-search"),
                            ),
                    )
                })
            })
            .when(show_actions, |card| {
                let output_scope = action_scope.clone();
                let restart_scope = action_scope.clone();
                let stop_scope = action_scope.clone();
                let output = output_session.clone();
                card.child(
                    div()
                        .flex_none()
                        .mb(px(4.))
                        .flex()
                        .gap(px(3.))
                        .child(
                            action_button(
                                "run-menu-output",
                                if zh {
                                    "查看输出".into()
                                } else {
                                    "Output".into()
                                },
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    if let Some(session_id) = output.clone() {
                                        this.runs.dismiss();
                                        this.open_run_output(session_id, window, cx);
                                    } else {
                                        this.runs.dismiss();
                                        this.open_run_menu_for_scope(output_scope.clone(), window, cx);
                                    }
                                },
                            )),
                        )
                        .child(
                            action_button(
                                "run-menu-restart",
                                if zh {
                                    "重启".into()
                                } else {
                                    "Restart".into()
                                },
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| this.restart_run(restart_scope.clone(), cx),
                            )),
                        )
                        .child(
                            action_button(
                                "run-menu-stop",
                                if zh { "停止".into() } else { "Stop".into() },
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| this.stop_run(stop_scope.clone(), cx),
                            )),
                        )
                        .child(
                            action_button(
                                "run-switch-command",
                                if zh {
                                    "切换命令".into()
                                } else {
                                    "Switch".into()
                                },
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    if let Some(search) =
                                        this.runs.search.as_ref().filter(|_| show_search)
                                    {
                                        search.input.read(cx).focus_handle(cx).focus(window, cx);
                                    } else {
                                        this.run_list_focus.focus(window, cx);
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                )
            })
            .child(list)
            .child(
                div()
                    .flex_none()
                    .mt(px(4.))
                    .pt(px(3.))
                    .border_t_1()
                    .border_color(p.border)
                    .flex()
                    .child(
                        footer_button("run-new-command", if zh { "新建命令…" } else { "New command…" }, "plus")
                            .on_click(cx.listener(|s, _, w, cx| s.open_run_editor(w, cx))),
                    )
                    .child(
                        footer_button("run-open-view", if zh { "选择命令" } else { "Choose command" }, "play")
                            .on_click(cx.listener(|s, _, w, cx| s.open_run_menu(w, cx))),
                    ),
            );
        Some(
            div()
                .id("run-scrim")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, _, cx| {
                        s.runs.dismiss();
                        cx.notify();
                    }),
                )
                .child(deferred(
                    position.anchor()
                        .child(card.with_animation(
                            "run-menu-fade",
                            Animation::new(std::time::Duration::from_millis(120)),
                            |el, progress| el.opacity(progress),
                        )),
                ))
                .into_any_element(),
        )
    }

    fn latest_run_failure(&self, scope: &RunScope, zh: bool) -> Option<(RunEntry, String)> {
        if let Some(failure) = self.runs.failures.get(scope) {
            return Some(failure.clone());
        }
        let entry = self.last_run_from_sessions(scope)?;
        let session = self
            .sessions
            .iter()
            .filter(|s| session_in_run_scope(s, scope, &self.projects))
            .filter(|s| {
                s.run
                    .as_ref()
                    .is_some_and(|r| r["commandId"] == entry.command_id)
            })
            .max_by_key(|s| (&s.created_at, &s.updated_at))?;
        (session
            .run
            .as_ref()
            .is_some_and(|r| r["stopRequested"] != true)
            && (session.status == "error" || session.exit_code.is_some_and(|code| code != 0)))
        .then(|| (entry, run_outcome(session, zh)))
    }

    fn run_error(
        &self,
        label: &'static str,
        reason: String,
        scope: RunScope,
        retry: Option<RunEntry>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let output_session = retry
            .as_ref()
            .and_then(|entry| {
                self.sessions
                    .iter()
                    .filter(|session| {
                        session_in_run_scope(session, &scope, &self.projects)
                            && session
                                .run
                                .as_ref()
                                .and_then(|run| run["commandId"].as_str())
                                == Some(entry.command_id.as_str())
                    })
                    .max_by_key(|session| &session.created_at)
            })
            .map(|session| session.id.clone());
        let has_output_session = output_session.is_some();
        let detail = (scope.clone(), reason.clone());
        let expanded = self.runs.expanded_error.as_ref() == Some(&detail);
        let summary = if zh {
            format!("{label}，请重试或查看输出。")
        } else {
            format!("{label}. Retry or view the output.")
        };
        div()
            .id("run-error")
            .accessibility_id("run-error")
            .role(Role::Alert)
            .aria_label(summary.clone())
            .px(px(10.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(p.danger)
                    .child(summary),
            )
            .child(
                threadterm_mac::button(
                    "run-error-details",
                    if zh { "详情" } else { "Details" },
                    p.into(),
                    threadterm_mac::ButtonKind::Ghost,
                )
                .aria_expanded(expanded)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.runs.expanded_error = if expanded { None } else { Some(detail.clone()) };
                    cx.notify();
                })),
            )
            .when(expanded, |el| {
                el.child(div().text_color(p.muted).text_size(px(12.)).child(reason))
            })
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(
                        threadterm_mac::button(
                            "run-retry",
                            if zh { "重试" } else { "Retry" },
                            p.into(),
                            threadterm_mac::ButtonKind::Default,
                        )
                        .flex_1()
                        .on_click(cx.listener(move |this, _, _, cx| match retry.clone() {
                            Some(entry) => this.run(scope.clone(), entry, cx),
                            None => {
                                this.runs.next_ticket += 1;
                                let ticket = this.runs.next_ticket;
                                this.runs.menu = Some(RunMenu {
                                    scope: scope.clone(),
                                    ticket,
                                    view: RunMenuView::Loading,
                                });
                                this.load_run_entries(scope.clone(), Some(ticket), cx);
                                cx.notify();
                            }
                        })),
                    )
                    .child(
                        threadterm_mac::button(
                            "run-view-output",
                            if zh { "查看输出" } else { "View output" },
                            p.into(),
                            threadterm_mac::ButtonKind::Default,
                        )
                        .flex_1()
                        .when_some(output_session, |button, session_id| {
                            button.on_click(cx.listener(move |this, _, window, cx| {
                                this.runs.dismiss();
                                this.open_run_output(session_id.clone(), window, cx);
                            }))
                        })
                        .when(!has_output_session, |button| {
                            button.on_click(cx.listener(|this, _, window, cx| {
                                this.runs.dismiss();
                                this.open_run_menu(window, cx);
                            }))
                        }),
                    ),
            )
            .into_any_element()
    }
    pub(super) fn render_run_editor(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let editor = self.runs.editor.as_ref()?;
        let p = self.p;
        let zh = self.zh;
        let kinds = [
            ("task", if zh { "任务" } else { "Task" }),
            ("service", if zh { "服务" } else { "Service" }),
        ];
        let title = if zh { "新建命令" } else { "New command" };
        let save = match (zh, editor.busy) {
            (true, true) => "正在保存…",
            (false, true) => "Saving…",
            (true, false) => "保存",
            (false, false) => "Save",
        };
        let actions = threadterm_mac::dialog_footer()
            .p_0()
            .child(
                threadterm_mac::button(
                    "run-editor-cancel",
                    if zh { "取消" } else { "Cancel" },
                    p.into(),
                    threadterm_mac::ButtonKind::Default,
                )
                .disabled(editor.busy)
                .on_click(cx.listener(|this, _, window, cx| this.dismiss_run_editor(window, cx))),
            )
            .child(
                threadterm_mac::button(
                    "run-editor-save",
                    save,
                    p.into(),
                    threadterm_mac::ButtonKind::Primary,
                )
                .disabled(editor.busy)
                .on_click(cx.listener(|this, _, _, cx| this.save_run_editor(cx))),
            );
        let form = threadterm_mac::dialog("run-editor", title, p.into())
            .w(px(480.))
            .max_w_full()
            .max_h(
                (window.viewport_size().height - px(threadterm_mac::SHEET_TOP + 12.)).max(px(1.)),
            )
            .p(px(16.))
            .on_click(|_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(if zh {
                "新建命令"
            } else {
                "New command"
            }))
            // Standard §7: the fields scroll, the title and the buttons stay in view.
            .child(div().id("run-editor-body").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(8.))
                .child(div().text_size(px(12.)).text_color(p.muted).child(if zh {
                    "名称"
                } else {
                    "Name"
                }))
                .child(threadterm_mac::inline_control(Input::new(&editor.name)))
                .child(div().text_size(px(12.)).text_color(p.muted).child(if zh {
                    "命令"
                } else {
                    "Command"
                }))
                .child(Textarea::new(&editor.command))
                .child(div().text_size(px(12.)).text_color(p.muted).child(if zh {
                    "工作目录"
                } else {
                    "Working directory"
                }))
                .child(threadterm_mac::inline_control(Input::new(&editor.cwd)))
                .child(
                    threadterm_mac::segment_track(p.into()).children(kinds.into_iter().map(
                        |(kind, label)| {
                            threadterm_mac::segment(
                                SharedString::from(format!("run-kind-{kind}")),
                                label,
                                p.into(),
                                editor.kind == kind,
                            )
                            .disabled(editor.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(editor) = this.runs.editor.as_mut() {
                                    editor.kind = kind.into();
                                }
                                cx.notify();
                            }))
                        },
                    )),
                )
            )
            .when_some(editor.issue.clone(), |el, issue| {
                el.child(div().text_size(px(12.)).text_color(p.danger).child(issue))
            })
            .child(actions);
        Some(
            threadterm_mac::scrim()
                .id("run-editor-scrim")
                .flex()
                .items_start()
                .justify_center()
                .pt(px(threadterm_mac::SHEET_TOP))
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        if !event.is_held {
                            this.dismiss_run_editor(window, cx);
                        }
                        cx.stop_propagation();
                    }
                }))
                .on_click(cx.listener(|this, _, window, cx| this.dismiss_run_editor(window, cx)))
                .child(threadterm_mac::sheet_slide("run-editor-in", form))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{RunScope, RunState, catalogue_entries, next_run_index, session_in_run_scope};
    use crate::sidebar::ProjectRow;
    use threadterm_client::protocol::Session;

    fn scope(project: &str, cwd: &str) -> RunScope {
        RunScope {
            project: project.into(),
            cwd: cwd.into(),
        }
    }

    #[test]
    fn vanished_command_explains_the_retry_and_unknown_errors_keep_the_runtime_reason() {
        let mut error = threadterm_client::RequestError {
            code: Some("command_not_found".into()),
            message: "command_not_found".into(),
        };
        assert_eq!(
            super::run_failure_reason(&error, true),
            "此保存的命令已不存在。"
        );
        error.code = None;
        error.message = "Cannot open build manifest".into();
        assert_eq!(super::run_failure_reason(&error, false), error.message);
    }

    #[test]
    fn close_and_reopen_uses_a_new_lookup_ticket() {
        let mut state = RunState::default();
        assert!(state.open(scope("a", "C:/a")));
        let first = state.menu.as_ref().unwrap().ticket;
        state.dismiss();
        assert!(state.open(scope("a", "C:/a")));
        assert_ne!(first, state.menu.as_ref().unwrap().ticket);
    }

    #[test]
    fn scope_change_invalidates_returning_scope_requests() {
        let mut state = RunState::default();
        let a = scope("a", "C:/a");
        assert!(state.open(a.clone()));
        let old = state.menu.as_ref().unwrap().ticket;
        state.scope_changed();
        assert!(!state.matches(&a, old));
        assert!(state.open(a.clone()));
        assert_ne!(old, state.menu.as_ref().unwrap().ticket);
    }

    #[test]
    fn a_scoped_stop_or_restart_is_invalidated_before_another_worktree_can_use_it() {
        let mut state = RunState::default();
        let a = scope("project", "C:/project/a");
        let b = scope("project", "C:/project/b");
        state.control_ticket = 7;
        state.control = Some((a.clone(), state.control_ticket));
        assert_ne!(state.control.as_ref().map(|(scope, _)| scope), Some(&b));

        state.scope_changed();

        assert!(state.control.is_none());
        assert!(state.control_ticket > 7);
    }

    #[test]
    fn keyboard_selection_wraps_and_handles_an_empty_filter() {
        assert_eq!(next_run_index(0, -1, 0), 0);
        assert_eq!(next_run_index(0, -1, 3), 2);
        assert_eq!(next_run_index(2, 1, 3), 0);
    }

    #[test]
    fn search_appears_only_after_eight_commands() {
        assert!(!super::needs_run_search(8));
        assert!(super::needs_run_search(9));
    }

    #[test]
    fn default_run_requires_an_explicit_dev_catalogue_entry() {
        let build = super::RunEntry {
            command_id: "build".into(),
            name: "Build".into(),
            command: "npm run build".into(),
            group: "Pinned".into(),
        };
        let dev = super::RunEntry {
            command_id: "dev".into(),
            name: "DEV".into(),
            command: "npm run dev".into(),
            group: "Pinned".into(),
        };
        assert!(super::default_dev_entry(&[build.clone()]).is_none());
        assert_eq!(
            super::default_dev_entry(&[build, dev]).unwrap().command_id,
            "dev"
        );
    }

    #[test]
    fn branch_run_uses_an_actual_catalogue_entry_without_a_dev_command() {
        let mut runs = RunState::default();
        let folder = scope("project", "D:/build");
        let command = super::RunEntry {
            command_id: "build".into(),
            name: "Build".into(),
            command: "npm run build".into(),
            group: "Pinned".into(),
        };
        runs.remember_catalogue(&folder, &[command]);
        assert!(runs.available_catalogues.contains(&folder));
        assert_eq!(runs.default_entries.get(&folder).unwrap().name, "Build");
        assert_eq!(super::run_label(Some("audit"), true), "运行 audit");
        assert_eq!(super::run_label(None, true), "运行…");
        runs.scope_changed();
        assert!(!runs.available_catalogues.contains(&folder));
    }

    #[test]
    fn recent_command_ids_move_known_catalogue_rows_first_without_duplicates() {
        let mut rows = vec![
            super::RunEntry {
                command_id: "saved".into(),
                name: "Saved".into(),
                command: "a".into(),
                group: "Pinned".into(),
            },
            super::RunEntry {
                command_id: "detected:x".into(),
                name: "Detected".into(),
                command: "b".into(),
                group: "Node".into(),
            },
        ];
        super::order_recent_entries(&mut rows, &["detected:x".into(), "stale".into()]);
        assert_eq!(
            rows.iter()
                .map(|row| row.command_id.as_str())
                .collect::<Vec<_>>(),
            ["detected:x", "saved"]
        );
    }

    #[test]
    fn picker_groups_shared_and_detected_commands_and_suppresses_only_exact_pinned_twins() {
        use serde_json::json;
        let saved =
            json!({"id":"mine","name":"Build","command":"npm run build","cwd":".","shell":"cmd"});
        let shared = json!({"id":"tests","name":"Tests","command":"npm test"});
        let detect = json!({"key":"node:dev","source":{"kind":"node"},"group":"demo","name":"Dev","command":"npm run dev","cwd":".","shell":"cmd"});
        let mut twin = detect.clone();
        twin["command"] = saved["command"].clone();
        let mut missing = detect.clone();
        missing["missingTool"] = json!("node");
        let rows = catalogue_entries(&[saved], &[shared], &[twin, detect, missing], false);
        assert_eq!(
            rows.iter()
                .map(|r| (r.command_id.as_str(), r.group.as_str()))
                .collect::<Vec<_>>(),
            [
                ("mine", "Pinned"),
                ("repo:tests", "Shared · run.json"),
                ("detected:node:dev", "Node · demo")
            ]
        );
    }

    #[test]
    fn root_run_history_matches_a_session_without_an_explicit_worktree() {
        let project = ProjectRow {
            id: "p".into(),
            name: "Project".into(),
            path: r"C:\Project".into(),
            git: true,
            pinned: false,
        };
        let session: Session = serde_json::from_value(serde_json::json!({
            "id": "s", "title": "Run", "provider": "shell", "mode": "terminal",
            "status": "exited", "projectId": "p"
        }))
        .unwrap();
        assert!(session_in_run_scope(
            &session,
            &scope("p", "c:/project/"),
            &[project]
        ));
        assert!(!session_in_run_scope(
            &session,
            &scope("p", "c:/other"),
            &[]
        ));
    }

    #[test]
    fn ready_service_status_includes_its_runtime_port() {
        let session: Session = serde_json::from_value(serde_json::json!({
            "id": "run", "title": "Dev", "provider": "shell", "mode": "terminal",
            "status": "running", "run": {"kind": "service", "readiness": "ready", "port": 5173}
        }))
        .unwrap();
        assert_eq!(super::run_outcome(&session, true), "就绪 :5173");
    }

    #[test]
    fn only_a_live_non_stopped_run_routes_the_main_control_to_output() {
        let session = |status: &str, stopped: bool| {
            serde_json::from_value::<Session>(serde_json::json!({
                "id": "run", "title": "Dev", "provider": "shell", "mode": "terminal",
                "status": status,
                "run": {"commandId": "dev", "stopRequested": stopped}
            }))
            .unwrap()
        };
        assert!(super::is_live_run_session(&session("running", false)));
        assert!(super::is_live_run_session(&session("waiting", false)));
        assert!(!super::is_live_run_session(&session("exited", false)));
        assert!(!super::is_live_run_session(&session("running", true)));
    }
}
