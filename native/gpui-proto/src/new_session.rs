//! Session creation with provider readiness guidance and explicit worktree selection.

use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use threadterm_client::protocol::{ProviderCapability, Session};

use crate::palette::Palette;
use crate::shell::Shell;
use crate::store::{Store, operation_id};
use crate::{icon, tile};

mod form;
mod group;
mod options;
use options::DraftOptions;

/// The context a new-session draft carries when it is opened from another surface.
/// Fields are deliberately optional because an unscoped session may begin by choosing
/// a project from the visible location row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DraftScope {
    pub machine: Option<String>,
    pub project_id: Option<String>,
    pub worktree_path: Option<String>,
    pub agent: Option<String>,
}

impl Shell {
    /// Common creation entry point for the sidebar, tab strip, command palette and landing.
    pub fn open_new_draft(
        &mut self,
        scope: DraftScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare_new_draft(scope, window, cx);
    }
}

pub(crate) fn resolve_draft_scope(
    explicit: DraftScope,
    current: Option<DraftScope>,
    saved: Option<DraftScope>,
) -> DraftScope {
    // A branch belongs to its project. Inheriting each field independently can
    // pair a newly chosen project with the previous session's worktree.
    let fallback = current.as_ref().or(saved.as_ref());
    let project_id = explicit
        .project_id
        .clone()
        .or_else(|| fallback?.project_id.clone());
    let inherited_path = [current.as_ref(), saved.as_ref()]
        .into_iter()
        .flatten()
        .filter(|scope| project_id.is_some() && scope.project_id == project_id)
        .find_map(|scope| scope.worktree_path.clone());
    DraftScope {
        machine: explicit.machine.or_else(|| fallback?.machine.clone()),
        project_id,
        worktree_path: explicit.worktree_path.or(inherited_path),
        agent: explicit
            .agent
            .or_else(|| current.as_ref()?.agent.clone())
            .or_else(|| saved?.agent),
    }
}

pub(crate) fn read_last_draft_scope(root: Option<&std::path::Path>) -> Option<DraftScope> {
    let value =
        serde_json::from_slice::<Value>(&std::fs::read(root?.join("last-draft-scope.json")).ok()?)
            .ok()?;
    Some(DraftScope {
        machine: value["machine"].as_str().map(str::to_owned),
        project_id: value["projectId"].as_str().map(str::to_owned),
        worktree_path: value["worktreePath"].as_str().map(str::to_owned),
        agent: value["agent"].as_str().map(str::to_owned),
    })
}

fn save_last_draft_scope(root: Option<&std::path::Path>, scope: &DraftScope) {
    let Some(root) = root else { return };
    if std::fs::create_dir_all(root).is_err() {
        return;
    }
    let path = root.join("last-draft-scope.json");
    let value = json!({"machine": scope.machine, "projectId": scope.project_id, "worktreePath": scope.worktree_path, "agent": scope.agent});
    if let Ok(mut temporary) = tempfile::NamedTempFile::new_in(root) {
        if serde_json::to_writer(temporary.as_file_mut(), &value).is_ok() {
            let _ = temporary.persist(path);
        }
    }
}

/// runtime.snapshot deliberately returns an empty provider list while its shared capability
/// probe runs. Keep the first Workbench usable without delaying the rest of the catalogue.
pub(crate) fn await_provider_detection(client: threadterm_client::Client, cx: &mut Context<Store>) {
    cx.spawn(async move |store, cx| {
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(1))
                .await;
            let current = store.read_with(cx, |s, _| {
                s.providers.is_empty()
                    && s.client()
                        .is_some_and(|c| c.epoch == client.epoch && c.principal == client.principal)
            });
            if !matches!(current, Ok(true)) {
                return;
            }
            let result = client
                .call::<Vec<ProviderCapability>>("provider.list", json!({}))
                .await;
            if matches!(&result, Ok(list) if list.is_empty()) {
                continue;
            }
            let _ = store.update(cx, |s, cx| {
                if s.providers.is_empty()
                    && s.client()
                        .is_some_and(|c| c.epoch == client.epoch && c.principal == client.principal)
                {
                    match result {
                        Ok(list) => s.providers = list,
                        Err(error) => s.provider_issue = Some(error.to_string()),
                    }
                    cx.emit(crate::store::StoreEvent::Changed);
                    cx.notify();
                }
            });
            break;
        }
    })
    .detach();
}

pub(crate) struct DraftModeChanged;

impl EventEmitter<DraftModeChanged> for NewSession {}

pub struct NewSession {
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    p: Palette,
    zh: bool,
    project: Option<String>,
    pub(crate) cwd: Option<String>,
    preferred_provider: Option<String>,
    draft: Option<String>,
    draft_input: Option<Entity<TextareaState>>,
    busy: bool,
    error: Option<String>,
    pending_created: Option<Session>,
    create_receipt: Option<(Value, String)>,
    send_receipt: Option<String>,
    initial_send_uncertain: bool,
    form: form::FormState,
    options: DraftOptions,
    option_generation: u64,
    group: Option<group::GroupDraft>,
    group_source: Option<Session>,
    /// The agent chosen before switching to a group chat; 单聊 returns to it.
    solo_provider: Option<String>,
}

/// A retry may use a new operation identity only when the runtime explicitly
/// confirms that the original request never entered admission. Transport and
/// malformed-response failures remain uncertain and must preserve their id.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SendRetryOperation {
    Reuse,
    Replace,
}

/// Shared with the existing-chat retry path. Runtime errors can arrive with a
/// structured code or only a diagnostic string, depending on the transport.
pub(crate) fn send_retry_operation(
    code: Option<&str>,
    message: &str,
) -> SendRetryOperation {
    let known_pre_admission = [
        "session_read_only_resume_required",
        "chat_not_open",
        "stale_lease",
        "turn_in_progress",
    ];
    let detail = message.rsplit_once(" · ").map_or(message, |(_, detail)| detail);
    let diagnostic = detail.split(':').next().unwrap_or_default().trim();
    if code.is_some_and(|code| known_pre_admission.contains(&code))
        || known_pre_admission.contains(&diagnostic)
    {
        SendRetryOperation::Replace
    } else {
        SendRetryOperation::Reuse
    }
}

impl NewSession {
    /// Defaults supplied by the Workbench landing composer.
    pub fn landing(
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        p: Palette,
        zh: bool,
        project: Option<String>,
        cwd: Option<String>,
        provider: Option<String>,
        draft: Option<String>,
    ) -> Self {
        Self {
            store,
            shell,
            p,
            zh,
            project,
            cwd,
            preferred_provider: provider,
            draft: draft.filter(|text| !text.trim().is_empty()),
            draft_input: None,
            busy: false,
            error: None,
            pending_created: None,
            create_receipt: None,
            send_receipt: None,
            initial_send_uncertain: false,
            form: form::FormState::default(),
            options: DraftOptions::default(),
            option_generation: 0,
            group: None,
            group_source: None,
            solo_provider: None,
        }
    }

    fn create(&mut self, provider: String, cx: &mut Context<Self>) {
        let mode = if provider == "shell" {
            "terminal"
        } else {
            self.store
                .read(cx)
                .providers
                .iter()
                .find(|capability| capability.id == provider)
                .map(|capability| if capability.chat { "chat" } else { "terminal" })
                .unwrap_or("chat")
        };
        self.create_request(provider, mode, None, false, cx);
    }

    fn send_and_start(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.preferred_provider.clone() else {
            self.error = Some(if self.zh {
                "请选择智能体".into()
            } else {
                "Choose an agent".into()
            });
            cx.notify();
            return;
        };
        let mode = if provider == "shell" {
            "terminal"
        } else {
            self.store
                .read(cx)
                .providers
                .iter()
                .find(|capability| capability.id == provider)
                .map(|capability| if capability.chat { "chat" } else { "terminal" })
                .unwrap_or("chat")
        };
        self.create_request(provider, mode, None, true, cx);
    }

    pub(crate) fn select_provider(&mut self, provider: String, cx: &mut Context<Self>) {
        if self.group.take().is_some() {
            self.form.model_menu = Default::default();
            cx.emit(DraftModeChanged);
        }
        self.group_source = None;
        self.preferred_provider = Some(provider.clone());
        self.option_generation = self.option_generation.wrapping_add(1);
        let generation = self.option_generation;
        self.options.begin_refresh();
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let options = DraftOptions::seed_from_provider(&store, &provider, cx).await;
            let _ = this.update(cx, |this, cx| {
                if this.option_generation == generation {
                    let mut options = options.retaining_compatible(&this.options);
                    if !options.has_explicit_model()
                        && let Some(model) = store
                            .read_with(cx, |store, _| {
                                crate::settings::default_model(
                                    store.browser_profile_root(),
                                    &provider,
                                )
                            })
                    {
                        options.show_preferred_model(&model);
                    }
                    this.options = options;
                    cx.notify();
                }
            });
        }).detach();
        cx.notify();
    }

    pub(crate) fn select_draft_option(
        &mut self,
        option_id: &str,
        value: &str,
        cx: &mut Context<Self>,
    ) {
        if self.options.select(option_id, value) {
            cx.notify();
        }
    }

    pub(crate) fn refresh_providers(&self, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let refresh = store.read(cx).request("provider.refresh", json!({}));
        cx.spawn(async move |_, cx| {
            if refresh.await.is_ok() { store.update(cx, |s,cx| s.reload(false,cx)); }
        }).detach();
    }

    pub(crate) fn remedy(
        &mut self,
        provider: &ProviderCapability,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let action = availability(provider, self.zh).1;
        let sign_in = sign_in_command(provider, self.store.read(cx).is_peer());
        let command = match action {
            "install" => provider.install.as_ref(),
            "signIn" => sign_in,
            _ => None,
        };
        if let Some(command) = command.filter(|cmd| valid_provider_command(cmd)) {
            let title = match (action, self.zh) {
                ("signIn", true) => "登录",
                ("signIn", false) => "sign-in",
                (_, true) => "安装",
                (_, false) => "install",
            };
            self.create_request(
                if action == "signIn" { "custom" } else { "shell" }.into(), "terminal",
                Some(json!({"title":format!("{} {title}",provider.name),
                    "executable":command["executable"],"args":command["args"],"cwd":command["cwd"]})),
                false, cx,
            );
        } else if action == "install"
            && let Some(url) = provider
                .homepage
                .as_deref()
                .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
        {
            self.form.awaiting_external_install = true;
            cx.open_url(url);
        } else {
            let _ = self
                .shell
                .update(cx, |s, cx| s.open_draft_settings(window, cx));
        }
    }

    fn create_request(
        &mut self,
        provider: String,
        mode: &'static str,
        command: Option<Value>,
        send_immediately: bool,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        if mode == "chat" && command.is_none() && self.options.reconciling_choices() {
            self.error = Some(if self.zh {
                "正在读取此智能体的可用选项".into()
            } else {
                "Reading this agent's available options".into()
            });
            cx.notify();
            return;
        }
        if let Some(input) = &self.draft_input {
            self.draft =
                Some(input.read(cx).value().to_string()).filter(|text| !text.trim().is_empty());
        }
        let store = self.store.read(cx);
        let project = self
            .project
            .as_ref()
            .and_then(|id| store.projects.iter().find(|project| &project.id == id))
            .cloned();
        let remedy = command.is_some();
        let cwd = command
            .as_ref()
            .and_then(|cmd| cmd["cwd"].as_str())
            .map(str::to_owned)
            .or_else(|| {
                project
                    .as_ref()
                    .map(|p| creation_cwd(self.cwd.as_deref(), &p.path))
            })
            .or_else(|| {
                remedy
                    .then(|| store.projects.first().map(|p| p.path.clone()))
                    .flatten()
            });
        let Some(cwd) = cwd else {
            self.error = Some(
                if self.zh {
                    "请先选择项目"
                } else {
                    "Choose a project first"
                }
                .into(),
            );
            cx.notify();
            return;
        };
        let mut params = json!({"cwd":cwd, "provider":provider, "mode":mode});
        let selected_scope = if remedy {
            None
        } else {
            let project = project.expect("a session location belongs to a project");
            params["projectId"] = json!(&project.id);
            Some(DraftScope {
                project_id: Some(project.id),
                worktree_path: Some(cwd),
                agent: Some(provider.clone()),
                ..Default::default()
            })
        };
        let draft = (mode == "chat").then(|| self.draft.clone()).flatten();
        // ux-w4: the preference belongs to the computer where this chat is created.
        let default_model = (mode == "chat")
            .then(|| crate::settings::default_model(store.browser_profile_root(), &provider))
            .flatten()
            .filter(|_| !self.options.has_explicit_model());
        if let Some(title) = command
            .as_ref()
            .and_then(|value| value.get("title"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| self.draft.as_deref().and_then(draft_title))
        {
            params["title"] = json!(title);
        }
        if let Some(command) = command {
            if valid_provider_command(&command) {
                params["executable"] = command["executable"].clone();
                params["args"] = command["args"].clone();
            } else {
                self.error = Some(if self.zh {
                    "登录命令无效。请在提供商设置中重试。".into()
                } else {
                    "The sign-in command is invalid. Retry from Provider settings.".into()
                });
                cx.notify();
                return;
            }
        }
        if self
            .create_receipt
            .as_ref()
            .is_none_or(|(previous, _)| previous != &params)
        {
            self.create_receipt = Some((params.clone(), operation_id()));
        }
        if let Some((_, receipt)) = &self.create_receipt {
            params["operationId"] = json!(receipt);
        }
        if send_immediately && self.send_receipt.is_none() {
            self.send_receipt = Some(operation_id());
        }
        let send_receipt = if send_immediately {
            self.send_receipt.clone()
        } else {
            None
        };
        let visit = self.shell.upgrade().map(|shell| shell.read(cx).draft_visit);
        self.busy = true;
        self.error = None;
        let existing = self.pending_created.clone();
        let is_chat = mode == "chat";
        let request = existing
            .is_none()
            .then(|| store.request("session.create", params));
        let (store, shell, picker, zh, options) = (
            self.store.clone(),
            self.shell.clone(),
            cx.entity_id(),
            self.zh,
            self.options.clone(),
        );
        cx.spawn(async move |this, cx| {
            let created = match (existing, request) {
                (Some(session), _) => Ok(session),
                (None, Some(request)) => request.await.and_then(|value| {
                    serde_json::from_value::<Session>(value).map_err(|error| {
                        threadterm_client::RequestError {
                            code: Some("invalid_session".into()),
                            message: error.to_string(),
                        }
                    })
                }),
                (None, None) => unreachable!(),
            };
            match created {
                Ok(session) => {
                    let id = session.id.clone();
                    store.update(cx, |store, cx| {
                        if store.session(&id).is_none() {
                            store.sessions.push(session.clone());
                        }
                        store.reload_soon(cx);
                        cx.notify();
                    });
                    let saved = if is_chat {
                        initialize_chat(
                            &store,
                            &id,
                            draft.as_deref(),
                            send_receipt.as_deref(),
                            &options,
                            default_model.as_deref(),
                            zh,
                            cx,
                        )
                        .await
                    } else {
                        Ok(())
                    };
                    match saved {
                        Ok(()) => {
                            if let Some(scope) = &selected_scope {
                                let root = store.read_with(cx, |s, _| s.browser_profile_root());
                                save_last_draft_scope(root.as_deref(), scope);
                            }
                            let _ = this.update(cx, |form, cx| {
                                form.busy = false;
                                form.pending_created = None;
                                form.create_receipt = None;
                                form.send_receipt = None;
                                form.initial_send_uncertain = false;
                                cx.notify();
                            });
                            let _ = shell.update(cx, |shell, cx| {
                                if remedy
                                    && visit == Some(shell.draft_visit)
                                    && let Some(form) = shell
                                        .visible_draft(cx)
                                        .filter(|form| form.entity_id() == picker)
                                {
                                    shell.register_draft_remedy(id, form, cx);
                                } else {
                                    shell.created_if_picker(picker, visit, id, cx);
                                }
                            });
                        }
                        Err(InitialChatFailure::SentCleanup(message)) => {
                            let _ = this.update(cx, |form, cx| {
                                form.busy = false;
                                form.pending_created = None;
                                form.create_receipt = None;
                                form.send_receipt = None;
                                form.initial_send_uncertain = false;
                                cx.notify();
                            });
                            let _ = shell.update(cx, |shell, cx| {
                                shell.created_notices.push((id.clone(), Some(message)));
                                shell.created_if_picker(picker, visit, id, cx);
                            });
                        }
                        Err(failure) => {
                            let (message, retry) = failure.into_parts();
                            let replace = matches!(&retry, Some((code, detail))
                                if send_retry_operation(code.as_deref(), detail) == SendRetryOperation::Replace);
                            let uncertain = send_immediately && retry.is_some() && !replace;
                            let shown_message = if uncertain {
                                initial_send_unknown(&message, zh)
                            } else {
                                message.clone()
                            };
                            let shown = this.update(cx, |this, cx| {
                                this.busy = false;
                                this.pending_created = Some(session);
                                // Only an explicit pre-admission rejection can receive a
                                // fresh operation id. An absent receipt remains unknown.
                                if replace {
                                    this.send_receipt = None;
                                }
                                this.initial_send_uncertain = uncertain;
                                this.error = Some(shown_message.clone());
                                cx.notify();
                            });
                            if shown.is_err()
                                || !shell
                                    .read_with(cx, |s, cx| {
                                        visit == Some(s.draft_visit)
                                            && s.visible_draft(cx)
                                                .is_some_and(|form| form.entity_id() == picker)
                                    })
                                    .unwrap_or(false)
                            {
                                let _ = shell.update(cx, |shell, cx| {
                                    shell.created_notices.push((id, Some(shown_message)));
                                    cx.notify();
                                });
                            }
                        }
                    }
                }
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.busy = false;
                        this.error = Some(localize_create_error(&error.message, this.zh));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
        cx.notify();
    }
}

/// Textarea limits in the desktop use UTF-16 code units. Never split a character on paste.
pub(crate) fn limited_input(value: &str, max: usize) -> Option<&str> {
    let mut units = 0;
    let (end, _) = value.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > max
    })?;
    Some(&value[..end])
}

pub(crate) fn offer_readiness(
    shell: &WeakEntity<Shell>,
    project: Option<String>,
    cwd: Option<String>,
    draft: String,
    provider: ProviderCapability,
    window: &mut Window,
    cx: &mut App,
) {
    let form = shell.update(cx, |shell, cx| {
        shell.provider_remedy_form(project, cwd, draft, &provider, window, cx)
    });
    if let Ok(Some(form)) = form {
        form.update(cx, |form, cx| form.remedy(&provider, window, cx));
    }
}

fn draft_title(draft: &str) -> Option<String> {
    let title = draft.split_whitespace().collect::<Vec<_>>().join(" ");
    (!title.is_empty()).then(|| title.chars().take(60).collect())
}

fn creation_cwd(selected_cwd: Option<&str>, project_path: &str) -> String {
    selected_cwd
        .filter(|path| !path.trim().is_empty())
        .unwrap_or(project_path)
        .to_owned()
}

/// The exact submitting form owns automatic navigation. A later form can be open in its place.
pub(crate) fn should_open_created<T: Eq>(active: Option<T>, submitted: T) -> bool {
    active == Some(submitted)
}

fn valid_provider_command(command: &Value) -> bool {
    command
        .get("executable")
        .and_then(Value::as_str)
        .is_some_and(|executable| !executable.trim().is_empty())
        && command
            .get("args")
            .and_then(Value::as_array)
            .is_some_and(|args| args.iter().all(Value::is_string))
}

fn localize_create_error(message: &str, zh: bool) -> String {
    if message.contains("cwd_not_in_registered_project") {
        return if zh {
            "工作目录不在所选项目内。".into()
        } else {
            "The working directory is not inside the selected project.".into()
        };
    }
    if message.contains("invalid_cwd") || message.contains("cwd must be") {
        return if zh {
            "请选择一个存在的本地文件夹。".into()
        } else {
            "Choose an existing local folder.".into()
        };
    }
    if message.contains("not installed") {
        return if zh {
            "提供商未安装。".into()
        } else {
            "The provider is not installed.".into()
        };
    }
    if message.contains("unauthenticated") || message.contains("sign in") {
        return if zh {
            "请先登录此提供商。".into()
        } else {
            "Sign in to this provider first.".into()
        };
    }
    if zh {
        "会话未创建。请重试。".into()
    } else {
        "The session was not created. Try again.".into()
    }
}

enum InitialChatFailure {
    Retryable(String),
    SendRejected { code: Option<String>, message: String },
    SentCleanup(String),
}

impl InitialChatFailure {
    fn into_parts(self) -> (String, Option<(Option<String>, String)>) {
        match self {
            Self::Retryable(message) => (message, None),
            Self::SendRejected { code, message } => (message.clone(), Some((code, message))),
            Self::SentCleanup(message) => (message, None),
        }
    }
}

/// Initializes a freshly-created chat under one lease. A supplied receipt means
/// the draft is sent. Without one, text stays a recoverable draft.
async fn initialize_chat(
    store: &Entity<Store>,
    id: &str,
    draft: Option<&str>,
    send_receipt: Option<&str>,
    options: &DraftOptions,
    default_model: Option<&str>,
    zh: bool,
    cx: &mut AsyncApp,
) -> Result<(), InitialChatFailure> {
    let needs_lease = draft.is_some()
        || send_receipt.is_some()
        || !options.selections().is_empty()
        || default_model.is_some();
    if !needs_lease {
        return Ok(());
    }
    let client = store
        .read_with(cx, |store, _| store.client())
        .ok_or_else(|| InitialChatFailure::Retryable(draft_error(DraftError::Disconnected, zh)))?;
    let id = id.to_owned();
    let claim = client
        .request(
            "session.claim",
            json!({"sessionId": id, "clientId": client.principal}),
        )
        .await
        .map_err(|error| InitialChatFailure::Retryable(initial_failure(DraftError::Claim, &error.message, zh)))?;
    let epoch = claim
        .get("leaseEpoch")
        .and_then(Value::as_i64)
        .ok_or_else(|| InitialChatFailure::Retryable(draft_error(DraftError::Claim, zh)))?;
    let outcome: Result<(), InitialChatFailure> = async {
        let must_connect = send_receipt.is_some()
            || !options.selections().is_empty()
            || default_model.is_some();
        if must_connect {
            store.read_with(cx, |store, _| store.request("chat.connect", json!({"sessionId": id, "leaseEpoch": epoch, "operationId": operation_id(), "resume": false})))
                .await.map_err(|error| InitialChatFailure::Retryable(initial_failure(DraftError::Connect, &error.message, zh)))?;
            if let Some(model) = default_model {
                apply_default_model(&client, &id, epoch, model, zh, cx)
                    .await
                    .map_err(InitialChatFailure::Retryable)?;
            }
            // A saved default model may replace the effort catalogue. Apply it
            // before the draft's explicit effort and permission selections.
            if !options.selections().is_empty() {
                options.apply_after_connect(&id, epoch, |method, params| {
                    store.read_with(cx, |s, _| s.request(method, params))
                }).await
                    .map_err(|detail| InitialChatFailure::Retryable(initial_failure(DraftError::Options, &detail, zh)))?;
            }
        }
        match (draft.filter(|text| !text.is_empty()), send_receipt) {
            (Some(text), Some(receipt)) => {
                let sent = store.read_with(cx, |store, _| store.request("chat.send", json!({"sessionId": id, "text": text, "leaseEpoch": epoch, "operationId": receipt}))).await;
                if let Err(error) = sent {
                    return Err(InitialChatFailure::SendRejected {
                        code: error.code,
                        message: initial_failure(DraftError::Send, &error.message, zh),
                    });
                }
                clear_matching_initial_draft(store, &id, text, epoch, cx).await;
            }
            (Some(text), None) => save_initial_draft(store, &id, text, epoch, cx).await
                .map_err(|detail| InitialChatFailure::Retryable(initial_failure(DraftError::Save, &detail, zh)))?,
            _ => {}
        }
        Ok(())
    }.await;
    if outcome.is_err() {
        if let Some(text) = draft.filter(|text| !text.is_empty()) {
            let _ = save_initial_draft(store, &id, text, epoch, cx).await;
        }
    }
    let release = store
        .read_with(cx, |store, _| {
            store.request(
                "session.release",
                json!({"sessionId": id, "leaseEpoch": epoch}),
            )
        })
        .await;
    if let Err(error) = outcome {
        return Err(error);
    }
    if release.is_err() {
        let message = draft_error(DraftError::Release, zh);
        return Err(if send_receipt.is_some() {
            InitialChatFailure::SentCleanup(message)
        } else {
            InitialChatFailure::Retryable(message)
        });
    }
    Ok(())
}

async fn save_initial_draft(
    store: &Entity<Store>,
    id: &str,
    draft: &str,
    epoch: i64,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let state = store
        .read_with(cx, |store, _| {
            store.request("chat.draft.read", json!({"sessionId": id}))
        })
        .await
        .map_err(|error| error.message)?;
    let existing = state["text"].as_str().unwrap_or_default();
    if existing == draft {
        return Ok(());
    }
    if !existing.is_empty() {
        return Err("draft_conflict".into());
    }
    let revision = state["revision"].as_i64().unwrap_or(0);
    store.read_with(cx, |store, _| store.request("chat.draft.save", json!({"sessionId": id, "text": draft, "expectedRevision": revision, "leaseEpoch": epoch, "operationId": operation_id()})))
        .await.map(|_| ()).map_err(|error| error.message)
}

async fn clear_matching_initial_draft(
    store: &Entity<Store>,
    id: &str,
    draft: &str,
    epoch: i64,
    cx: &mut AsyncApp,
) {
    let Ok(state) = store
        .read_with(cx, |store, _| {
            store.request("chat.draft.read", json!({"sessionId": id}))
        })
        .await
    else {
        return;
    };
    if state["text"].as_str() != Some(draft) {
        return;
    }
    let revision = state["revision"].as_i64().unwrap_or(0);
    let _ = store.read_with(cx, |store, _| store.request("chat.draft.save", json!({"sessionId": id, "text":"", "expectedRevision": revision, "leaseEpoch": epoch, "operationId": operation_id()}))).await;
}

fn initial_failure(kind: DraftError, detail: &str, zh: bool) -> String {
    format!("{} · {}", draft_error(kind, zh), detail)
}

fn initial_send_unknown(detail: &str, zh: bool) -> String {
    if zh {
        format!("首条消息的结果未知，草稿已保留。请打开空白聊天后检查草稿。 · {detail}")
    } else {
        format!("The first message outcome is unknown. Its draft was kept. Open the blank chat to review it. · {detail}")
    }
}

// ux-w4: only set an option actually advertised by this new agent connection.
fn advertised_model<'a>(options: &'a Value, wanted: &str) -> Option<(&'a str, bool)> {
    options["options"].as_array()?.iter().find_map(|row| {
        let id = row["id"].as_str()?;
        let category = row["category"].as_str().unwrap_or_default();
        let model = category == "model" || (category.is_empty() && id.to_ascii_lowercase().contains("model"));
        let available = row["choices"].as_array()?.iter().any(|choice| choice["value"].as_str() == Some(wanted));
        (model && available).then(|| (id, row["value"].as_str() == Some(wanted)))
    })
}

async fn apply_default_model(
    client: &threadterm_client::Client,
    session: &str,
    epoch: i64,
    model: &str,
    zh: bool,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    for _ in 0..20 {
        let state = client.request("chat.options", json!({"sessionId":session})).await
            .map_err(|error| localize_create_error(&error.message, zh))?;
        if let Some((id, already_selected)) = advertised_model(&state, model) {
            if !already_selected {
                client.request("chat.option.set", json!({"sessionId":session,"leaseEpoch":epoch,"optionId":id,"value":model,"operationId":operation_id()}))
                    .await.map_err(|error| localize_create_error(&error.message, zh))?;
            }
            return Ok(());
        }
        if matches!(state["loadState"].as_str(), Some("ready" | "loaded" | "error" | "failed")) { break; }
        cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
    }
    // Sign-in changes and provider upgrades can retire a model between sessions.
    // The agent's current default remains usable in this newly created chat.
    Ok(())
}

enum DraftError {
    Disconnected,
    Claim,
    Save,
    Connect,
    Options,
    Send,
    Release,
}

fn draft_error(error: DraftError, zh: bool) -> String {
    let (en, cn) = match error {
        DraftError::Disconnected => (
            "ThreadTerm runtime is disconnected.",
            "ThreadTerm 运行时未连接。",
        ),
        DraftError::Claim => (
            "Could not acquire the new chat. Try again.",
            "无法获取新聊天的控制权。请重试。",
        ),

        DraftError::Save => (
            "Could not save the chat draft. Try again.",
            "无法保存聊天草稿。请重试。",
        ),
        DraftError::Connect => (
            "Could not connect the new chat. Try again.",
            "无法连接新聊天。请重试。",
        ),
        DraftError::Options => (
            "Could not apply the selected chat options.",
            "无法应用所选聊天选项。",
        ),
        DraftError::Send => (
            "The first message was not sent. It was saved as a draft.",
            "首条消息未能发出，已保存为草稿。",
        ),
        DraftError::Release => (
            "Could not release the new chat. Try again.",
            "无法释放新聊天的控制权。请重试。",
        ),
    };
    if zh { cn.into() } else { en.into() }
}

fn sign_in_command(provider: &ProviderCapability, peer: bool) -> Option<&Value> {
    let (local, remote) = (provider.sign_in.as_ref(), provider.remote_sign_in.as_ref());
    let order = if peer { [remote, local] } else { [local, remote] };
    order.into_iter().flatten().find(|cmd| valid_provider_command(cmd))
}

pub(crate) fn availability(
    provider: &ProviderCapability,
    zh: bool,
) -> (&'static str, &'static str) {
    if provider.id == "shell" || provider.id == "custom" {
        return ("", "ready");
    }
    if !provider.installed {
        return (
            if zh { "未安装" } else { "Not installed" },
            if provider
                .install
                .as_ref()
                .is_some_and(valid_provider_command)
                || provider
                    .homepage
                    .as_deref()
                    .is_some_and(|url| url.starts_with("https://") || url.starts_with("http://"))
            {
                "install"
            } else {
                "settings"
            },
        );
    }
    if provider.auth.as_deref() == Some("unauthenticated") {
        return (
            if zh { "未登录" } else { "Signed out" },
            if sign_in_command(provider, false).is_some() {
                "signIn"
            } else {
                "settings"
            },
        );
    }
    if !provider.chat && !provider.terminal {
        return (if zh { "不可用" } else { "Unavailable" }, "settings");
    }
    ("", "ready")
}

#[cfg(test)]
mod tests {
    use super::{
        DraftScope, availability, creation_cwd, draft_title, read_last_draft_scope,
        resolve_draft_scope, save_last_draft_scope, send_retry_operation, should_open_created,
        valid_provider_command, SendRetryOperation,
    };
    use serde_json::json;
    use threadterm_client::protocol::ProviderCapability;

    #[test]
    fn pasted_text_respects_utf16_limits_at_character_boundaries() {
        assert_eq!(super::limited_input("你🙂a", 4), None);
        assert_eq!(super::limited_input("你🙂a", 3), Some("你🙂"));
        assert_eq!(super::limited_input("你🙂a", 2), Some("你"));
    }

    #[test]
    fn retry_replaces_an_operation_only_after_known_pre_admission_rejection() {
        for code in [
            "session_read_only_resume_required",
            "chat_not_open",
            "stale_lease",
            "turn_in_progress",
        ] {
            assert_eq!(
                send_retry_operation(Some(code), "runtime rejected request"),
                SendRetryOperation::Replace,
                "{code}",
            );
        }
        assert_eq!(
            send_retry_operation(None, "transport closed before a receipt"),
            SendRetryOperation::Reuse,
        );
        assert_eq!(
            send_retry_operation(None, "The first message was not sent. It was saved as a draft. · stale_lease"),
            SendRetryOperation::Replace,
        );
        assert_eq!(
            send_retry_operation(Some("operation_conflict"), "operationId was already used with different parameters"),
            SendRetryOperation::Reuse,
        );
        assert_eq!(
            send_retry_operation(None, "delivery acknowledgement lost after stale_lease"),
            SendRetryOperation::Reuse,
        );
        assert!(super::initial_send_unknown("operation_conflict", true).contains("结果未知"));
    }

    #[test]
    fn initial_chat_failures_distinguish_retryable_send_and_cleanup_paths() {
        let (message, send) = super::InitialChatFailure::Retryable("connect failed".into()).into_parts();
        assert_eq!(message, "connect failed");
        assert!(send.is_none());

        let (message, send) = super::InitialChatFailure::SendRejected {
            code: Some("stale_lease".into()),
            message: "send rejected".into(),
        }
        .into_parts();
        assert_eq!(message, "send rejected");
        assert_eq!(send, Some((Some("stale_lease".into()), "send rejected".into())));
    }

    #[test]
    fn saved_model_must_be_advertised_for_this_connection() {
        let state = json!({"options":[
            {"id":"level","category":"thinking","choices":[{"value":"quick"}]},
            {"id":"model_id","category":"model","value":"default","choices":[{"value":"default"},{"value":"quick"}]}
        ]});
        assert_eq!(super::advertised_model(&state, "quick"), Some(("model_id", false)));
        assert_eq!(super::advertised_model(&state, "default"), Some(("model_id", true)));
        assert_eq!(super::advertised_model(&state, "retired"), None);
    }

    fn capability(value: serde_json::Value) -> ProviderCapability {
        serde_json::from_value(value).expect("provider capability fixture")
    }

    #[test]
    fn draft_title_collapses_whitespace_and_limits_creation_default() {
        assert_eq!(
            draft_title("  Fix\n  the   issue  ").as_deref(),
            Some("Fix the issue")
        );
        assert!(draft_title(" \t ").is_none());
        assert_eq!(draft_title(&"a".repeat(80)).unwrap().chars().count(), 60);
    }

    #[test]
    fn selected_branch_cwd_wins_over_project_root() {
        assert_eq!(
            creation_cwd(Some("D:/project/app-feature"), "D:/project/app"),
            "D:/project/app-feature"
        );
        assert_eq!(creation_cwd(None, "D:/project/app"), "D:/project/app");
        assert_eq!(creation_cwd(Some("  "), "D:/project/app"), "D:/project/app");
    }

    #[test]
    fn displaced_form_routes_created_chat_to_identity_gated_notice() {
        assert!(should_open_created(Some(11), 11));
        assert!(!should_open_created(None, 11));
        assert!(!should_open_created(Some(12), 11));
    }

    #[test]
    fn draft_scope_prefers_explicit_then_current_then_persisted() {
        let resolved = resolve_draft_scope(
            DraftScope {
                agent: Some("shell".into()),
                ..Default::default()
            },
            Some(DraftScope {
                project_id: Some("current".into()),
                worktree_path: Some("D:/current".into()),
                agent: Some("codex".into()),
                ..Default::default()
            }),
            Some(DraftScope {
                project_id: Some("saved".into()),
                worktree_path: Some("D:/saved".into()),
                agent: Some("kimi".into()),
                ..Default::default()
            }),
        );
        assert_eq!(resolved.project_id.as_deref(), Some("current"));
        assert_eq!(resolved.worktree_path.as_deref(), Some("D:/current"));
        assert_eq!(resolved.agent.as_deref(), Some("shell"));
    }

    #[test]
    fn switching_project_never_inherits_another_projects_worktree() {
        let current = DraftScope {
            project_id: Some("a".into()),
            worktree_path: Some("D:/feature-a".into()),
            ..Default::default()
        };
        let explicit = DraftScope {
            project_id: Some("b".into()),
            ..Default::default()
        };
        assert_eq!(
            resolve_draft_scope(explicit, Some(current), None).worktree_path,
            None
        );
        assert!(!should_open_created(Some((11, 2)), (11, 1)));
    }

    #[test]
    fn native_profile_scope_survives_runtime_settings_rejection() {
        let root = tempfile::tempdir().unwrap();
        let scope = DraftScope {
            project_id: Some("project".into()),
            worktree_path: Some("D:/project/feature".into()),
            agent: Some("codex".into()),
            ..Default::default()
        };
        save_last_draft_scope(Some(root.path()), &scope);
        assert_eq!(read_last_draft_scope(Some(root.path())), Some(scope));
    }

    #[test]
    fn readiness_matches_desktop_for_shell_custom_and_remedies() {
        let shell = capability(
            json!({"id":"shell","name":"Shell","installed":false,"chat":false,"terminal":false}),
        );
        assert_eq!(availability(&shell, false), ("", "ready"));

        let missing = capability(
            json!({"id":"codex","name":"Codex","installed":false,"chat":true,"terminal":true}),
        );
        assert_eq!(availability(&missing, true), ("未安装", "settings"));

        let installable = capability(
            json!({"id":"codex","name":"Codex","installed":false,"chat":true,"terminal":true,"homepage":"https://example.test"}),
        );
        assert_eq!(
            availability(&installable, false),
            ("Not installed", "install")
        );

        let signed_out = capability(
            json!({"id":"codex","name":"Codex","installed":true,"chat":true,"terminal":true,"auth":"unauthenticated","signIn":{"executable":"codex","args":["login"]}}),
        );
        assert_eq!(availability(&signed_out, true), ("未登录", "signIn"));
        assert!(valid_provider_command(signed_out.sign_in.as_ref().unwrap()));

        let paired = capability(json!({"id":"codex","name":"Codex","installed":true,"auth":"unauthenticated",
            "signIn":{"executable":"codex","args":["login"]},
            "remoteSignIn":{"executable":"codex","args":["login","--device-auth"]}}));
        assert_eq!(super::sign_in_command(&paired, true).unwrap()["args"][1], "--device-auth");
        assert_eq!(super::sign_in_command(&paired, false).unwrap()["args"], json!(["login"]));

        let invalid = capability(
            json!({"id":"codex","name":"Codex","installed":true,"chat":true,"terminal":true,"auth":"unauthenticated","signIn":{"executable":"codex","args":"login"}}),
        );
        assert_eq!(availability(&invalid, false), ("Signed out", "settings"));
        assert!(!valid_provider_command(invalid.sign_in.as_ref().unwrap()));
    }
}
