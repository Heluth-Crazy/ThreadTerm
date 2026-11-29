//! Session creation with provider readiness guidance and explicit worktree selection.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use threadterm_client::protocol::{ProviderCapability, Session};

use crate::palette::Palette;
use crate::shell::Shell;
use crate::store::{Store, operation_id};
use crate::{icon, tile};

// ux-stub: W3 owns the new-session draft.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DraftScope {
    pub machine: Option<String>,
    pub project_id: Option<String>,
    pub worktree_path: Option<String>,
    pub agent: Option<String>,
}

impl Shell {
    pub fn open_new_draft(&mut self, scope: DraftScope, window: &mut Window, cx: &mut Context<Self>) {
        self.open_landing_draft(scope, window, cx);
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

pub struct NewSession {
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    p: Palette,
    zh: bool,
    project: Option<String>,
    pub(crate) cwd: Option<String>,
    preferred_provider: Option<String>,
    draft: Option<String>,
    busy: bool,
    error: Option<String>,
    pending_created: Option<Session>,
    create_receipt: Option<(Value, String)>,
    install_link: Option<String>,
}

impl NewSession {
    pub fn new(
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        p: Palette,
        zh: bool,
        project: Option<String>,
    ) -> Self {
        Self {
            store,
            shell,
            p,
            zh,
            project,
            cwd: None,
            preferred_provider: None,
            draft: None,
            busy: false,
            error: None,
            pending_created: None,
            create_receipt: None,
            install_link: None,
        }
    }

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
            busy: false,
            error: None,
            pending_created: None,
            create_receipt: None,
            install_link: None,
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
        self.create_request(provider, mode, None, cx);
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
        match availability(provider, self.zh).1 {
            "install"
                if provider.homepage.as_deref().is_some_and(|url| {
                    url.starts_with("https://") || url.starts_with("http://")
                }) =>
            {
                self.install_link = provider.homepage.clone();
                cx.notify();
            }
            "signIn"
                if provider
                    .sign_in
                    .as_ref()
                    .is_some_and(valid_provider_command) =>
            {
                let command = provider
                    .sign_in
                    .as_ref()
                    .expect("validated sign-in command");
                let title = format!(
                    "{} {}",
                    provider.name,
                    if self.zh { "登录" } else { "sign-in" }
                );
                self.create_request(
                    "custom".into(),
                    "terminal",
                    Some(json!({
                        "title": title,
                        "executable": command["executable"],
                        "args": command["args"],
                    })),
                    cx,
                );
            }
            _ => {
                let _ = self.shell.update(cx, |s, cx| s.group_settings(window, cx));
            }
        }
    }

    fn create_request(
        &mut self,
        provider: String,
        mode: &'static str,
        command: Option<Value>,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let store = self.store.read(cx);
        let project = self
            .project
            .as_ref()
            .and_then(|id| store.projects.iter().find(|project| &project.id == id))
            .cloned()
            .or_else(|| {
                self.project
                    .is_none()
                    .then(|| store.projects.first().cloned())
                    .flatten()
            });
        let Some(project) = project else {
            self.error = Some(if self.zh {
                "先添加一个项目".into()
            } else {
                "Add a project first".into()
            });
            cx.notify();
            return;
        };
        let cwd = creation_cwd(self.cwd.as_deref(), &project.path);
        let mut params =
            json!({"projectId": project.id, "cwd": cwd, "provider": provider, "mode": mode});
        let draft = (mode == "chat").then(|| self.draft.clone()).flatten();
        // ux-w4: the preference belongs to the computer where this chat is created.
        let default_model = (mode == "chat")
            .then(|| crate::settings::default_model(store.browser_profile_root(), &provider))
            .flatten();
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
        self.busy = true;
        self.error = None;
        let existing = self.pending_created.clone();
        let request = existing
            .is_none()
            .then(|| store.request("session.create", params));
        let (store, shell, picker, zh) = (
            self.store.clone(),
            self.shell.clone(),
            cx.entity_id(),
            self.zh,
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
                    // The landing composer carries a draft. Claim briefly, write it with a receipt, then release before opening the chat.
                    let saved = if draft.is_some() || default_model.is_some() {
                        prepare_created_chat(&store, &id, draft.as_deref(), default_model.as_deref(), zh, cx).await
                    } else { Ok(()) }; // ux-w4
                    match saved {
                        Ok(()) => {
                            let _ = shell
                                .update(cx, |shell, cx| shell.created_if_picker(picker, id, cx));
                        }
                        Err(message) => {
                            let shown = this.update(cx, |this, cx| {
                                this.busy = false;
                                this.pending_created = Some(session);
                                this.error = Some(message.clone());
                                cx.notify();
                            });
                            if shown.is_err() {
                                let _ = shell.update(cx, |shell, cx| {
                                    shell.created_notices.push((id, Some(message)));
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

async fn prepare_created_chat(
    store: &Entity<Store>,
    session_id: &str,
    draft: Option<&str>,
    model: Option<&str>,
    zh: bool,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let session_id = session_id.to_owned();
    let client = store
        .read_with(cx, |store, _| store.client())
        .ok_or_else(|| draft_error(DraftError::Disconnected, zh))?;
    let claim = client
        .request(
            "session.claim",
            json!({"sessionId": session_id, "clientId": client.principal}),
        )
        .await
        .map_err(|_| draft_error(DraftError::Claim, zh))?;
    let epoch = claim
        .get("leaseEpoch")
        .and_then(Value::as_i64)
        .ok_or_else(|| draft_error(DraftError::Claim, zh))?;
    let outcome = async {
        if let Some(model) = model {
            apply_default_model(&client, &session_id, epoch, model, zh, cx).await?;
        }
        let Some(draft) = draft else { return Ok(()) };
        let read = store
            .read_with(cx, |store, _| store.request("chat.draft.read", json!({"sessionId": session_id})))
            .await
            .map_err(|_| draft_error(DraftError::Read, zh))?;
        let existing = read.get("text").and_then(Value::as_str).unwrap_or_default();
        if existing == draft { return Ok(()); }
        if !existing.is_empty() { return Err(draft_error(DraftError::AlreadyExists, zh)); }
        let revision = read.get("revision").and_then(Value::as_i64).unwrap_or(0);
        store
            .read_with(cx, |store, _| store.request("chat.draft.save", json!({"sessionId": session_id, "text": draft, "expectedRevision": revision, "leaseEpoch": epoch, "operationId": operation_id()})))
            .await
            .map_err(|_| draft_error(DraftError::Save, zh))?;
        Ok(())
    }.await;
    let release = store
        .read_with(cx, |store, _| {
            store.request(
                "session.release",
                json!({"sessionId": session_id, "leaseEpoch": epoch}),
            )
        })
        .await;
    if release.is_err() {
        return Err(draft_error(DraftError::Release, zh));
    }
    outcome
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
    client.request("chat.connect", json!({"sessionId":session,"leaseEpoch":epoch,"resume":false,"operationId":operation_id()}))
        .await.map_err(|error| localize_create_error(&error.message, zh))?;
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
    Read,
    Save,
    Release,
    AlreadyExists,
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
        DraftError::Read => (
            "Could not read the chat draft. Try again.",
            "无法读取聊天草稿。请重试。",
        ),
        DraftError::Save => (
            "Could not save the chat draft. Try again.",
            "无法保存聊天草稿。请重试。",
        ),
        DraftError::Release => (
            "Could not release the new chat. Try again.",
            "无法释放新聊天的控制权。请重试。",
        ),
        DraftError::AlreadyExists => (
            "This chat already has a draft. Open it to replace the draft.",
            "此聊天已有草稿。请先打开聊天再替换草稿。",
        ),
    };
    if zh { cn.into() } else { en.into() }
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
            if provider
                .sign_in
                .as_ref()
                .is_some_and(valid_provider_command)
            {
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

impl Render for NewSession {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let store = self.store.read(cx);
        let projects: Vec<(String, String)> = store
            .projects
            .iter()
            .map(|project| (project.id.clone(), project.name.clone()))
            .collect();
        let current = self
            .project
            .clone()
            .or_else(|| projects.first().map(|(id, _)| id.clone()));
        let selected_cwd = self.cwd.clone().or_else(|| {
            current.as_ref().and_then(|id| {
                store
                    .projects
                    .iter()
                    .find(|project| &project.id == id)
                    .map(|project| project.path.clone())
            })
        });
        let branches = current
            .as_ref()
            .and_then(|id| store.trees.get(id))
            .cloned()
            .unwrap_or_default();
        let shell = self.shell.clone();
        let locked = self.busy || self.pending_created.is_some();
        div()
            .id("new-session-form")
            .role(Role::Dialog)
            .w(px(448.))
            .max_w(px((f32::from(window.viewport_size().width) - 32.).max(260.)))
            .max_h(px((f32::from(window.viewport_size().height) - 146.)
                .max(160.)
                .min(720.)))
            .overflow_y_scroll()
            .p(px(18.))
            .rounded(px(12.))
            .bg(p.raised)
            .border_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child(if zh { "新建会话" } else { "New session" }),
                    )
                    .child(
                        div()
                            .id("close-new")
                            .accessibility_id("new-session-close")
                            .role(Role::Button)
                            .aria_label(if zh {
                                "关闭新建会话"
                            } else {
                                "Close new session"
                            })
                            .size(px(24.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.fill_hover))
                            .on_click(move |_, _, cx| {
                                let _ = shell.update(cx, |shell, cx| shell.close_picker(cx));
                            })
                            .child(icon("x", 14., p.muted)),
                    ),
            )
            .when_some(self.install_link.clone(), |form, url| {
                form.child(
                    div()
                        .flex_none()
                        .p(px(12.))
                        .rounded(px(8.))
                        .bg(p.soft)
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(if zh {
                            "在浏览器中打开此提供商的网站？"
                        } else {
                            "Open this provider website in your browser?"
                        })
                        .child(div().text_color(p.muted).child(url.clone()))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .id("cancel-provider-link")
                                        .accessibility_id("provider-link-cancel")
                                        .role(Role::Button)
                                        .cursor_pointer()
                                        .child(if zh { "取消" } else { "Cancel" })
                                        .on_click(cx.listener(|s, _, _, cx| {
                                            s.install_link = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .id("open-provider-link")
                                        .accessibility_id("provider-link-open")
                                        .role(Role::Button)
                                        .cursor_pointer()
                                        .text_color(p.primary)
                                        .child(if zh { "打开链接" } else { "Open link" })
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            cx.open_url(&url);
                                            s.install_link = None;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .child(div().text_size(px(12.)).text_color(p.muted).child(if zh {
                "项目"
            } else {
                "Project"
            }))
            .child(div().flex().flex_wrap().flex_none().gap(px(6.)).children(
                projects.into_iter().map(|(id, name)| {
                    let selected = current.as_deref() == Some(id.as_str());
                    div()
                        .id(SharedString::from(format!("project-choice-{id}")))
                        .accessibility_id(SharedString::from(format!("project-choice-{id}")))
                        .role(Role::Button)
                        .aria_label(format!("{} {name}", if zh { "项目" } else { "Project" }))
                        .h(px(28.))
                        .px(px(10.))
                        .rounded(px(7.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.5))
                        .cursor_pointer()
                        .when(selected, |this| {
                            this.bg(p.primary.opacity(0.16)).text_color(p.primary)
                        })
                        .when(!selected, |this| this.bg(p.soft).text_color(p.text))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if locked {
                                return;
                            }
                            this.cwd = None;
                            this.project = Some(id.clone());
                            cx.notify();
                        }))
                        .child(icon(
                            "folder",
                            13.,
                            if selected { p.primary } else { p.muted },
                        ))
                        .child(SharedString::from(name))
                }),
            ))
            .when(!branches.is_empty(), |root| {
                root.child(div().text_size(px(12.)).text_color(p.muted).child(if zh {
                    "工作目录"
                } else {
                    "Working directory"
                }))
                .child(
                    div().flex().flex_wrap().flex_none().gap(px(6.)).children(
                        branches
                            .into_iter()
                            .filter(|tree| !tree.missing)
                            .map(|tree| {
                                let selected = selected_cwd.as_deref() == Some(tree.path.as_str());
                                let path = tree.path.clone();
                                let label =
                                    tree.branch.clone().unwrap_or_else(|| tree.path.clone());
                                div()
                                    .id(SharedString::from(format!("worktree-choice-{}", tree.id)))
                                    .accessibility_id(SharedString::from(format!(
                                        "worktree-choice-{}",
                                        tree.id
                                    )))
                                    .role(Role::Button)
                                    .aria_label(format!(
                                        "{} {label}",
                                        if zh {
                                            "工作目录"
                                        } else {
                                            "Working directory"
                                        }
                                    ))
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(7.))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_size(px(12.5))
                                    .cursor_pointer()
                                    .when(selected, |this| {
                                        this.bg(p.primary.opacity(0.16)).text_color(p.primary)
                                    })
                                    .when(!selected, |this| this.bg(p.soft).text_color(p.text))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if locked {
                                            return;
                                        }
                                        this.cwd = Some(path.clone());
                                        cx.notify();
                                    }))
                                    .child(icon(
                                        "git-branch",
                                        13.,
                                        if selected { p.primary } else { p.muted },
                                    ))
                                    .child(SharedString::from(label))
                            }),
                    ),
                )
            })
            .child(div().text_size(px(12.)).text_color(p.muted).child(if zh {
                "智能体"
            } else {
                "Agent"
            }))
            .child(div().flex().flex_col().flex_none().gap(px(4.)).children(
                store.providers.iter().map(|provider| {
                    let provider = provider.clone();
                    let provider_id = provider.id.clone();
                    let (state, action) = availability(&provider, zh);
                    let busy = locked;
                    let preferred =
                        self.preferred_provider.as_deref() == Some(provider.id.as_str());
                    let ready = action == "ready";
                    div()
                        .id(SharedString::from(format!("agent-choice-{}", provider.id)))
                        .accessibility_id(SharedString::from(format!(
                            "agent-choice-{}",
                            provider.id
                        )))
                        .role(Role::Button)
                        .aria_label(format!(
                            "{} {}",
                            if zh { "智能体" } else { "Agent" },
                            provider.name
                        ))
                        .min_h(px(42.))
                        .flex_none()
                        .px(px(10.))
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .when(ready && !busy, |this| {
                            this.cursor_pointer().hover(move |s| s.bg(p.fill_hover))
                        })
                        .when(busy, |this| this.opacity(0.5))
                        .when(preferred, |this| this.border_1().border_color(p.primary))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.busy && this.pending_created.is_none() && ready {
                                this.create(provider_id.clone(), cx);
                            }
                        }))
                        .child(tile(&provider.id, 20., &p))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(p.text)
                                        .child(SharedString::from(provider.name.clone())),
                                )
                                .when(!state.is_empty(), |line| {
                                    line.child(
                                        div().text_size(px(11.)).text_color(p.muted).child(state),
                                    )
                                }),
                        )
                        .when(!ready, |row| {
                            row.child({
                                let provider = provider.clone();
                                div()
                                    .id(SharedString::from(format!("agent-remedy-{}", provider.id)))
                                    .accessibility_id(SharedString::from(format!(
                                        "agent-remedy-{}",
                                        provider.id
                                    )))
                                    .role(Role::Button)
                                    .h(px(26.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .bg(p.soft)
                                    .text_size(px(11.5))
                                    .text_color(p.primary)
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(p.fill_hover))
                                    .child(if action == "install" {
                                        if zh { "安装" } else { "Install" }
                                    } else if action == "signIn" {
                                        if zh { "登录" } else { "Sign in" }
                                    } else if zh {
                                        "设置"
                                    } else {
                                        "Settings"
                                    })
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        cx.stop_propagation();
                                        if this.pending_created.is_none() {
                                            this.remedy(&provider, w, cx);
                                        }
                                    }))
                            })
                        })
                        .when(ready, |row| row.child(icon("chevron-right", 13., p.faint)))
                }),
            ))
            .child(
                div()
                    .id("agent-choice-shell")
                    .accessibility_id("agent-choice-shell")
                    .role(Role::Button)
                    .aria_label(if zh { "终端" } else { "Terminal" })
                    .h(px(42.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.fill_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !locked {
                            this.create("shell".into(), cx);
                        }
                    }))
                    .child(tile("shell", 20., &p))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .text_color(p.text)
                            .child(if zh { "终端" } else { "Terminal" }),
                    )
                    .child(icon("chevron-right", 13., p.faint)),
            )
            .child({
                let project = current.clone();
                let shell = self.shell.clone();
                div()
                    .id("new-group")
                    .accessibility_id("new-group")
                    .role(Role::Button)
                    .aria_label(if zh { "群聊" } else { "Group chat" })
                    .h(px(38.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.fill_hover))
                    .on_click(move |_, window, cx| {
                        if locked {
                            return;
                        }
                        let _ = shell.update(cx, |shell, cx| {
                            shell.start_group(project.clone(), None, window, cx)
                        });
                    })
                    .child(icon("users", 20., p.primary))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .text_color(p.text)
                            .child(if zh { "群聊" } else { "Group chat" }),
                    )
                    .child(icon("chevron-right", 13., p.faint))
            })
            .child(
                div()
                    .id("agent-choice-custom")
                    .accessibility_id("agent-choice-custom")
                    .role(Role::Button)
                    .tab_stop(true)
                    .h(px(42.))
                    .flex_none()
                    .px(px(10.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.fill_hover))
                    .child(tile("custom", 20., &p))
                    .child(div().flex_1().child(if zh { "预设" } else { "Preset" }))
                    .child(icon("chevron-down", 13., p.faint))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !locked {
                            s.preferred_provider = Some("custom".into());
                            cx.notify();
                        }
                    })),
            )
            .when(
                self.preferred_provider.as_deref() == Some("custom"),
                |root| {
                    root.child(
                        div().flex_none().flex().flex_wrap().gap(px(4.)).children(
                            [
                                "npm run dev",
                                "yarn dev",
                                "pnpm dev",
                                "docker compose up",
                                "python -m http.server",
                                "node server.js",
                            ]
                            .into_iter()
                            .map(|command| {
                                div()
                                    .id(SharedString::from(format!("preset-{command}")))
                                    .role(Role::Button)
                                    .aria_label(command)
                                    .tab_stop(true)
                                    .h(px(28.))
                                    .px(px(8.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .text_size(px(12.))
                                    .bg(p.soft)
                                    .child(command)
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if locked {
                                            return;
                                        }
                                        let (executable, args) = if cfg!(windows) {
                                            ("cmd.exe", vec!["/D", "/S", "/K", command])
                                        } else {
                                            ("/bin/sh", vec!["-ic", command])
                                        };
                                        s.create_request(
                                            "custom".into(),
                                            "terminal",
                                            Some(json!({"executable":executable,"args":args})),
                                            cx,
                                        )
                                    }))
                            }),
                        ),
                    )
                },
            )
            .when_some(self.pending_created.clone(), |root, session| {
                root.child(
                    div()
                        .id("retry-session-draft")
                        .accessibility_id("retry-session-draft")
                        .role(Role::Button)
                        .aria_label(if zh {
                            "重试保存草稿"
                        } else {
                            "Retry saving draft"
                        })
                        .cursor_pointer()
                        .text_color(p.primary)
                        .child(if zh {
                            "聊天已创建 · 重试保存草稿"
                        } else {
                            "Chat created · Retry saving draft"
                        })
                        .on_click(
                            cx.listener(move |s, _, _, cx| s.create(session.provider.clone(), cx)),
                        ),
                )
            })
            .when_some(self.error.clone(), |root, error| {
                root.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(0xff6961))
                        .child(SharedString::from(error)),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pasted_text_respects_utf16_limits_at_character_boundaries() {
        assert_eq!(super::limited_input("你🙂a", 4), None);
        assert_eq!(super::limited_input("你🙂a", 3), Some("你🙂"));
        assert_eq!(super::limited_input("你🙂a", 2), Some("你"));
    }

    use super::{
        availability, creation_cwd, draft_title, should_open_created, valid_provider_command,
    };
    use serde_json::json;
    use threadterm_client::protocol::ProviderCapability;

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

        let invalid = capability(
            json!({"id":"codex","name":"Codex","installed":true,"chat":true,"terminal":true,"auth":"unauthenticated","signIn":{"executable":"codex","args":"login"}}),
        );
        assert_eq!(availability(&invalid, false), ("Signed out", "settings"));
        assert!(!valid_provider_command(invalid.sign_in.as_ref().unwrap()));
    }
}
