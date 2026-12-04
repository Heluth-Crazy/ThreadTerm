use super::{
    approval::{
        approval_payload, codex_answer, codex_choices, codex_question_payload, codex_response,
        drain_inactive_approvals, find_choice,
        validate_codex_turn, write_failed_not_sent, ApprovalChoice, PendingApprovalState,
    },
    common::{
        encode_approval_id, history_page, insert_optional, percent_used, validate_native_id,
        version_probe, CommandSpec, EnvelopeStyle, JsonLineProcess, JsonLineResponder,
    },
    emit_scoped, ChatBackgroundTask, ChatSession, ChatToolServer, NativeForkAnchor, ProviderAdapter,
    NativeChatHistory, NativeChatMessage, NativeChatMessageRole, ProviderCapability, ProviderError,
    TerminalCommand,
};
use chrono::{TimeZone, Utc};
use crate::chat_questions::answer_summary;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
#[cfg(test)]
use tokio::sync::broadcast;

pub struct CodexAdapter {
    events: crate::provider_events::Sender,
    /// What this machine's Codex CLI answers. Every Chat, terminal and history
    /// read uses the same installed CLI, so a method found missing is recorded
    /// once here and later calls take the fallback without probing again.
    api: Arc<Mutex<CodexApiSupport>>,
    #[cfg(test)]
    test_app_server_spec: Option<CommandSpec>,
}

impl CodexAdapter {
    pub fn new(events: crate::provider_events::Sender) -> Self {
        Self { events, api: Arc::new(Mutex::new(CodexApiSupport::default())), #[cfg(test)] test_app_server_spec: None }
    }

    #[cfg(test)]
    fn with_test_app_server_spec(events: crate::provider_events::Sender, test_app_server_spec: CommandSpec) -> Self {
        Self { events, api: Arc::new(Mutex::new(CodexApiSupport::default())), test_app_server_spec: Some(test_app_server_spec) }
    }

    #[allow(clippy::too_many_arguments)]
    fn process(
        &self,
        session_id: &str,
        native: Arc<Mutex<Option<String>>>,
        approvals: Arc<Mutex<HashMap<String, PendingCodexApproval>>>,
        active_turn: CodexTurnState,
        ui: Arc<Mutex<CodexUiState>>,
        responder: Arc<Mutex<Option<JsonLineResponder>>>,
        project_events: bool,
        worker_token: &str,
        tools: Option<&ChatToolServer>,
    ) -> Result<JsonLineProcess, ProviderError> {
        // Stdio is the native default, including releases predating --stdio.
        // One app-server per Chat, so `-c` overrides attach this session's
        // tool server without touching the user's config.toml.
        let mut args = codex_app_server_overrides(tools);
        #[cfg(not(test))]
        args.extend(codex_mcp_lazy_overrides_for_process());
        args.push("app-server".into());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        #[cfg(test)]
        let spec = match self.test_app_server_spec.as_ref() {
            Some(spec) => spec.clone(),
            None => CommandSpec::provider("codex", &args)?,
        };
        #[cfg(not(test))]
        let spec = CommandSpec::provider("codex", &args)?;
        let events = self.events.clone();
        let owned_session_id = session_id.to_owned();
        let worker_token = worker_token.to_owned();
        let delegation_tools = tools.is_some();
        let subagents = Mutex::new(CodexSubagents::default());
        let on_message = Arc::new(move |raw: Value| {
            if delegation_tools && approve_threadterm_elicitation(&responder, &raw) {
                return;
            }
            if project_events {
                emit_codex_message(
                    &events,
                    &owned_session_id,
                    &native,
                    &approvals,
                    &active_turn,
                    &ui,
                    &responder,
                    &worker_token,
                    &subagents,
                    raw,
                );
            }
        });
        let process = JsonLineProcess::spawn(
            "codex-app-server",
            &spec,
            None,
            &[],
            EnvelopeStyle::Codex,
            on_message,
        )?;
        let initialized = codex_request(
            &process,
            "initialize",
            json!({
                "clientInfo": {"name":"threadterm","title":"ThreadTerm","version":env!("CARGO_PKG_VERSION")},
                "capabilities": {"experimentalApi":true,"requestAttestation":false}
            }),
        )?;
        // The answer names the server (`userAgent`); capability support itself
        // is discovered from the individual calls (see `CodexFeature`).
        self.observe_version(initialized.get("userAgent").and_then(Value::as_str));
        process.notification("initialized", json!({}))?;
        Ok(process)
    }

    /// Records the server version once per adapter. `userAgent` is the
    /// `initialize` answer; a thread's `cliVersion` is the fallback for servers
    /// that omit it.
    fn observe_version(&self, raw: Option<&str>) {
        let Some(raw) = raw.filter(|value| !value.trim().is_empty()) else { return };
        if let Ok(mut api) = self.api.lock() {
            if api.version.is_none() {
                api.version = Some(codex_cli_version(raw));
            }
        }
    }

    fn supports(&self, feature: CodexFeature) -> bool {
        self.api.lock().map(|api| api.supports(feature)).unwrap_or(true)
    }

    /// Records a missing feature the first time it is observed, so the notice is
    /// one stable message instead of one per connect.
    fn record_missing(&self, feature: CodexFeature) {
        if let Ok(mut api) = self.api.lock() {
            api.record_missing(feature);
        }
    }

    fn api_notice(&self) -> Option<Value> {
        self.api.lock().ok().and_then(|api| api.notice.clone())
    }

    fn api_notice_message(&self) -> Option<String> {
        self.api_notice()
            .and_then(|notice| notice.get("message").and_then(Value::as_str).map(str::to_owned))
    }

    fn temporary_process(&self) -> Result<JsonLineProcess, ProviderError> {
        self.process(
            "history",
            Arc::new(Mutex::new(None)),
            Arc::new(Mutex::new(HashMap::new())),
            new_codex_turn_state(),
            Arc::new(Mutex::new(CodexUiState::default())),
            Arc::new(Mutex::new(None)),
            false,
            "",
            None,
        )
    }

    fn start_persistent_thread(
        &self,
        process: &JsonLineProcess,
        cwd: &str,
        permissions: &CodexStartupPermissions,
        require_durability: bool,
    ) -> Result<Value, ProviderError> {
        let mut params = json!({"cwd":cwd,"threadSource":"user"});
        if let Some(mode) = permissions.mode.as_deref() {
            params["approvalPolicy"] = json!(mode);
        }
        if let Some(sandbox) = permissions.sandbox.as_deref() {
            params["sandbox"] = json!(sandbox);
        }
        if let Some(reviewer) = permissions.reviewer.as_deref() {
            params["approvalsReviewer"] = json!(reviewer);
        }
        let response = process.request("thread/start", params)?;
        let thread = response.get("thread").unwrap_or(&response);
        let native_id = thread.get("id").and_then(Value::as_str).ok_or_else(|| {
            ProviderError::new("provider_protocol", "Codex returned no thread id")
        })?;
        validate_native_id(native_id)?;
        self.observe_version(thread.get("cliVersion").and_then(Value::as_str));
        // thread/start allocates an id but does not persist an empty rollout.
        // This native history item adds no instructions or model/user turn.
        // A Chat still opens without it (with that limitation recorded), but a
        // terminal's preassigned id is only useful if it can be resumed later.
        if self.supports(CodexFeature::InjectItems) {
            match codex_request(
                process,
                "thread/inject_items",
                json!({"threadId":native_id,"items":[{"type":"message","role":"developer","content":[]}]}),
            ) {
                Ok(_) => self.verify_materialized_thread(native_id)?,
                Err(error)
                    if error.code == "provider_method_unsupported" && !require_durability =>
                {
                    self.record_missing(CodexFeature::InjectItems);
                }
                Err(error) => return Err(error),
            }
        } else if require_durability {
            return Err(ProviderError::new(
                "provider_method_unsupported",
                "Your Codex CLI is older than ThreadTerm expects: a new terminal session cannot be saved for later resume. Update Codex (for example npm install -g @openai/codex), then open the terminal again. / 当前 Codex CLI 版本低于 ThreadTerm 所需版本：无法保存新的终端会话以供稍后恢复。请更新 Codex（例如 npm install -g @openai/codex），然后重新打开终端。",
            ));
        }
        Ok(response)
    }

    /// Keep the caller's thread loaded in its original process, but prove
    /// another process can resume it before advertising a durable identity.
    /// `includeTurns` is optional on older app-servers: a reply without turns
    /// still proves the identity, so the check falls back to a metadata-only
    /// read and records the missing transcript instead of failing.
    fn verify_materialized_thread(&self, native_id: &str) -> Result<(), ProviderError> {
        let verifier = self.temporary_process()?;
        let stored = verifier.request(
            "thread/read",
            json!({"threadId":native_id,"includeTurns":true}),
        )?;
        let thread = stored.get("thread").unwrap_or(&stored);
        if thread.get("turns").is_some_and(Value::is_array) {
            return validate_resume_thread(codex_history_thread(&stored, native_id)?);
        }
        self.record_missing(CodexFeature::HistoryTurns);
        let stored = verifier.request(
            "thread/read",
            json!({"threadId":native_id,"includeTurns":false}),
        )?;
        let thread = stored.get("thread").unwrap_or(&stored);
        if thread.get("id").and_then(Value::as_str) != Some(native_id) {
            return Err(ProviderError::new(
                "invalid_history_transcript",
                "Codex history response did not match the requested thread",
            ));
        }
        validate_resume_thread(thread)
    }
}

/// A Codex app-server call ThreadTerm needs for full fidelity. An older CLI
/// answers method-not-found; each feature degrades to a documented fallback.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CodexFeature {
    /// Persists an otherwise empty thread, so a new Chat survives a restart.
    InjectItems,
    /// `thread/read` turns carry the saved transcript.
    HistoryTurns,
}

impl CodexFeature {
    fn name(self) -> &'static str {
        match self {
            Self::InjectItems => "thread/inject_items",
            Self::HistoryTurns => "thread/read includeTurns",
        }
    }

    fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::InjectItems => (
                "a new chat is saved only after its first message",
                "新对话只有在发送首条消息后才会保存",
            ),
            Self::HistoryTurns => ("saved chat history cannot be displayed", "无法显示已保存的对话记录"),
        }
    }
}

/// What this machine's Codex CLI has been observed to answer, plus the single
/// notice shown in Settings -> Tools and in Chat. Written only by a native call
/// that answered something other than the current release: no polling.
#[derive(Default)]
struct CodexApiSupport {
    version: Option<String>,
    unsupported: Vec<CodexFeature>,
    notice: Option<Value>,
}

impl CodexApiSupport {
    fn supports(&self, feature: CodexFeature) -> bool {
        !self.unsupported.contains(&feature)
    }

    /// Keeps one notice; a newly discovered limitation replaces the earlier one.
    fn record_missing(&mut self, feature: CodexFeature) {
        if self.unsupported.contains(&feature) {
            return;
        }
        self.unsupported.push(feature);
        let (en_label, zh_label) = feature.label();
        let version = self.version.as_deref().filter(|value| !value.is_empty());
        let named = match version {
            Some(version) => format!("Your Codex CLI ({version})"),
            None => "Your Codex CLI".to_owned(),
        };
        let named_zh = match version {
            Some(version) => format!("当前 Codex CLI（{version}）"),
            None => "当前 Codex CLI".to_owned(),
        };
        self.notice = Some(json!({
            "code": "codex_cli_limited",
            "message": format!("{named} is older than ThreadTerm expects: {en_label}. Update Codex (for example npm install -g @openai/codex), then restart ThreadTerm. / {named_zh}版本低于 ThreadTerm 所需版本：{zh_label}。请更新 Codex（例如 npm install -g @openai/codex），然后重启 ThreadTerm。"),
            "version": version,
            "feature": feature.name(),
        }));
    }
}

/// `initialize`'s `userAgent` looks like `codex_cli_rs/0.161.0 (Windows ...)`.
/// Keep the CLI version token only; the rest names this machine.
fn codex_cli_version(raw: &str) -> String {
    raw.split(|character: char| character.is_whitespace() || character == '/')
        .find(|token| {
            token.starts_with(|character: char| character.is_ascii_digit())
                && token.contains('.')
                && token
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '+'))
        })
        .map(str::to_owned)
        .unwrap_or_else(|| raw.trim().chars().take(40).collect())
}

#[derive(Debug, Default)]
struct CodexStartupPermissions {
    mode: Option<String>,
    sandbox: Option<String>,
    reviewer: Option<String>,
}

fn codex_startup_permissions(options: &Value) -> Result<CodexStartupPermissions, ProviderError> {
    let Some(options) = options.as_array() else {
        return Err(ProviderError::new("chat_permission_restore_failed", "Saved Codex permissions must be an array"));
    };
    let mut permissions = CodexStartupPermissions::default();
    for option in options {
        let id = option.get("id").and_then(Value::as_str).ok_or_else(|| {
            ProviderError::new("chat_permission_restore_failed", "Saved Codex permission has no option id")
        })?;
        let value = option.get("value").and_then(Value::as_str).ok_or_else(|| {
            ProviderError::new("chat_permission_restore_failed", format!("Saved Codex permission {id} has no value"))
        })?;
        let destination = match id {
            "mode" if matches!(value, "on-request" | "never") => &mut permissions.mode,
            "sandbox" if matches!(value, "read-only" | "workspace-write" | "danger-full-access") => &mut permissions.sandbox,
            "reviewer" if matches!(value, "user" | "auto_review" | "guardian_subagent") => &mut permissions.reviewer,
            "mode" | "sandbox" | "reviewer" => return Err(ProviderError::new(
                "chat_permission_restore_failed",
                format!("Saved Codex permission {id}={value} is no longer supported. Select another mode and retry."),
            )),
            _ => return Err(ProviderError::new(
                "chat_permission_restore_failed",
                format!("Saved Codex permission option {id} is not supported. Select another mode and retry."),
            )),
        };
        if destination.replace(value.to_owned()).is_some() {
            return Err(ProviderError::new(
                "chat_permission_restore_failed",
                format!("Saved Codex permission {id} was specified more than once"),
            ));
        }
    }
    Ok(permissions)
}

/// TOML value quoting for `-c` overrides: literal strings keep Windows
/// backslashes readable, basic strings carry quotes and newlines.
fn codex_toml_value(value: &str) -> String {
    if value.contains('\'') || value.contains('\n') {
        serde_json::to_string(value).unwrap_or_default()
    } else {
        format!("'{value}'")
    }
}

/// R7: the plan tool is off in the modes Chat runs Codex in, so every app-server ThreadTerm starts
/// turns it on. An unknown key is ignored by the CLI, so this cannot break an older Codex.
const CODEX_PLAN_OVERRIDES: [&str; 2] = ["-c", "tools.update_plan.enabled=true"];

/// Every `-c` override of a Chat app-server: the native plan tool and the session's tool server.
/// The tool-server list itself stays empty when there is no tool server (R7).
fn codex_app_server_overrides(tools: Option<&ChatToolServer>) -> Vec<String> {
    let mut overrides = CODEX_PLAN_OVERRIDES.map(str::to_owned).to_vec();
    overrides.extend(codex_tool_server_overrides(tools));
    overrides
}

/// `-c mcp_servers.<name>.*` overrides for a session's tool server.
fn codex_tool_server_overrides(tools: Option<&ChatToolServer>) -> Vec<String> {
    let Some(tools) = tools else {
        return Vec::new();
    };
    let toml = codex_toml_value;
    let prefix = format!("mcp_servers.{}", tools.name);
    let args = tools.args.iter().map(|arg| toml(arg)).collect::<Vec<_>>().join(",");
    let env = tools
        .env
        .iter()
        .map(|(key, value)| format!("{key}={}", toml(value)))
        .collect::<Vec<_>>()
        .join(",");
    let mut overrides = vec![
        "-c".into(),
        format!("{prefix}.command={}", toml(&tools.command)),
        "-c".into(),
        format!("{prefix}.args=[{args}]"),
        "-c".into(),
        format!("{prefix}.env={{{env}}}"),
    ];
    // Per-tool policy applies only to the core-managed host and only to exact
    // names enabled in this process's immutable environment. Shell tools and
    // arbitrary same-prefix names remain subject to Codex's normal approval.
    // `approve` pre-approves: `auto` is Codex's default, which asks before an
    // un-annotated tool outside full access, and approval policy `never` turns
    // that ask into "MCP tool call requires approval, but approval policy is
    // never" (verified against Codex 0.161.0).
    for tool in codex_auto_approved_threadterm_tools(tools) {
        overrides.extend(["-c".into(),format!("{prefix}.tools.{tool}.approval_mode='approve'")]);
    }
    overrides
}

/// Default idle stop for a lazily started MCP server.
const MCP_LAZY_IDLE_SECS: u64 = 600;

/// Inputs of the lazy wrapping, injected so tests never read the real
/// `~/.codex` or the real runtime data directory.
#[derive(Debug, Clone)]
struct McpLazySettings {
    mcp_executable: std::path::PathBuf,
    cache_dir: std::path::PathBuf,
    idle_secs: u64,
}

/// Reads the user's Codex config text and wraps the Playwright and CodeGraph
/// stdio servers in the on-demand shim. Every other server is untouched.
fn codex_mcp_lazy_overrides(config_text: &str, settings: &McpLazySettings) -> Vec<String> {
    let Ok(document) = config_text.parse::<toml_edit::DocumentMut>() else {
        return Vec::new();
    };
    let Some(servers) = document
        .get("mcp_servers")
        .and_then(toml_edit::Item::as_table)
    else {
        return Vec::new();
    };
    let names = servers
        .iter()
        .map(|(name, _)| name.to_owned())
        .collect::<Vec<_>>();
    let mut overrides = Vec::new();
    for name in names {
        let Some((key, item)) = servers.get_key_value(&name) else {
            continue;
        };
        // Only a bare key can be addressed as `mcp_servers.<name>`; a quoted
        // key (dots, spaces) needs a different spelling and is left alone.
        if !is_bare_toml_key(key) || name == "threadterm" {
            continue;
        }
        let Some(server) = item.as_table_like() else {
            continue;
        };
        if server.get("enabled").and_then(toml_edit::Item::as_bool) == Some(false) {
            continue;
        }
        let Some(command) = server.get("command").and_then(toml_edit::Item::as_str) else {
            continue;
        };
        let server_args = server
            .get("args")
            .and_then(toml_edit::Item::as_array)
            .map(|args| {
                args.iter()
                    .filter_map(|value| value.as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if !is_playwright_server(&name, command, &server_args)
            && !is_codegraph_server(&name, command)
        {
            continue;
        }
        let mut lazy_args = vec![
            "lazy".to_owned(),
            "--name".to_owned(),
            name.clone(),
            "--cache-dir".to_owned(),
            settings.cache_dir.to_string_lossy().into_owned(),
            "--idle-secs".to_owned(),
            settings.idle_secs.to_string(),
            "--".to_owned(),
            command.to_owned(),
        ];
        lazy_args.extend(server_args);
        let prefix = format!("mcp_servers.{name}");
        overrides.extend([
            "-c".to_owned(),
            format!(
                "{prefix}.command={}",
                codex_toml_value(&settings.mcp_executable.to_string_lossy())
            ),
        ]);
        overrides.extend([
            "-c".to_owned(),
            format!(
                "{prefix}.args=[{}]",
                lazy_args
                    .iter()
                    .map(|arg| codex_toml_value(arg))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        ]);
    }
    overrides
}

fn is_bare_toml_key(key: &toml_edit::Key) -> bool {
    match key.as_repr().and_then(|repr| repr.as_raw().as_str()) {
        Some(raw) => raw == key.get(),
        None => key
            .get()
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-')),
    }
}

fn is_playwright_server(name: &str, command: &str, args: &[String]) -> bool {
    let mentions = |value: &str| value.to_ascii_lowercase().contains("@playwright/mcp");
    name.eq_ignore_ascii_case("playwright")
        || mentions(command)
        || args.iter().any(|arg| mentions(arg))
}

fn is_codegraph_server(name: &str, command: &str) -> bool {
    name.eq_ignore_ascii_case("codegraph")
        || std::path::Path::new(command)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| stem.eq_ignore_ascii_case("codegraph"))
}

/// `THREADTERM_MCP_LAZY=0` turns the wrapping off in every build.
fn mcp_lazy_enabled(value: Option<&str>) -> bool {
    value != Some("0")
}

/// Debug-only idle override, gated like `THREADTERM_QA_PROVIDER_BIN`.
#[cfg(not(test))]
fn mcp_lazy_idle_secs() -> u64 {
    #[cfg(debug_assertions)]
    if let Ok(value) = std::env::var("THREADTERM_MCP_LAZY_IDLE_SECS") {
        if let Ok(seconds) = value.trim().parse::<u64>() {
            return seconds;
        }
    }
    MCP_LAZY_IDLE_SECS
}

#[cfg(not(test))]
fn home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("USERPROFILE")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|value| !value.is_empty()))
        .map(std::path::PathBuf::from)
}

/// The wiring used by a real Codex launch. Missing config, shim or data
/// directory means no wrapping, exactly as the Chat opened before.
#[cfg(not(test))]
fn codex_mcp_lazy_overrides_for_process() -> Vec<String> {
    if !mcp_lazy_enabled(std::env::var("THREADTERM_MCP_LAZY").ok().as_deref()) {
        return Vec::new();
    }
    let Some(mcp_executable) = crate::delegation::default_mcp_executable() else {
        return Vec::new();
    };
    let environment = crate::environment::provider_environment();
    let codex_home = crate::environment::value(&environment.vars, "CODEX_HOME")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| home_dir().map(|home| home.join(".codex")));
    let Some(codex_home) = codex_home else {
        return Vec::new();
    };
    let Ok(config_text) = std::fs::read_to_string(codex_home.join("config.toml")) else {
        return Vec::new();
    };
    let Ok(config) = crate::config::RuntimeConfig::load() else {
        return Vec::new();
    };
    let settings = McpLazySettings {
        mcp_executable,
        cache_dir: config.data_dir.join("mcp-lazy"),
        idle_secs: mcp_lazy_idle_secs(),
    };
    codex_mcp_lazy_overrides(&config_text, &settings)
}

fn codex_auto_approved_threadterm_tools(tools: &ChatToolServer) -> Vec<&'static str> {
    if tools.name != "threadterm" {
        return Vec::new();
    }
    let env = |key: &str| tools.env.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str());
    let mut result = Vec::new();
    // The host serves delegation tools only to a token-bearing caller.
    if matches!(env("THREADTERM_MCP_PROFILE"), Some("delegation" | "chat-tools"))
        && env("THREADTERM_SESSION_TOKEN").is_some_and(|value| !value.is_empty())
    {
        result.extend(crate::delegation::TOOL_NAMES);
    }
    if env("THREADTERM_PREVIEW_TOKEN").is_some_and(|value| !value.is_empty()) {
        result.extend(crate::preview::TOOL_NAMES);
    }
    if env("THREADTERM_MCP_PROFILE") == Some("chat-tools")
        && env("THREADTERM_BROWSER_TOKEN").is_some_and(|value| !value.is_empty())
    {
        result.extend(crate::browser_tools::TOOL_NAMES);
    }
    if env("THREADTERM_CHAT_TOKEN").is_some_and(|value| !value.is_empty()) {
        if env("THREADTERM_CHAT_TOOL_ASK") == Some("1") { result.push("ask_user"); }
        if env("THREADTERM_CHAT_TOOL_SESSION_INFO") == Some("1") { result.push("session_info"); }
        if env("THREADTERM_CHAT_TOOL_FEEDBACK") == Some("1") { result.push("feedback_check"); }
        if env("THREADTERM_CHAT_TOOL_RUN") == Some("1") { result.extend(crate::mcp_delegation::RUN_TOOL_NAMES); }
    }
    result
}

impl ProviderAdapter for CodexAdapter {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn capability(&self) -> ProviderCapability {
        let (installed, version, probe_error) = version_probe("codex");
        let probe = installed.then(|| {
            codex_auth_probe(CommandSpec::provider("codex", &["login", "status"]).and_then(|spec| {
                super::common::command_output(&spec, std::time::Duration::from_secs(5))
            }))
        });
        let auth = probe.as_ref().map_or("unknown", CodexAuthProbe::auth).to_owned();
        ProviderCapability {
            source: "builtin",
            plugin_id: None,
            icon: None,
            sign_in: super::builtin_sign_in("codex"),
            remote_sign_in: super::builtin_remote_sign_in("codex"),
            homepage: None,
            id: "codex".to_owned(),
            name: super::builtin_name("codex").to_owned(),
            installed,
            version,
            terminal: installed,
            // As for Claude and OpenCode: only a known sign-out blocks Chat; Codex reports any other problem itself.
            chat: installed && auth != "unauthenticated",
            history: installed,
            resume: installed,
            terminal_resume_capture: self.terminal_capture().as_str(),
            reason: codex_capability_reason(installed, probe.as_ref(), probe_error, &codex_home_display())
                .or_else(|| self.api_notice_message()),
            auth,
            setup: super::install::builtin_setup("codex", installed),
        }
    }

    fn terminal_command(
        &self,
        resume_id: Option<&str>,
        assign_id: Option<&str>,
    ) -> Result<TerminalCommand, ProviderError> {
        let mut args = Vec::new();
        if let Some(native_id) = resume_id.or(assign_id) {
            validate_native_id(native_id)?;
            if resume_id.is_some() {
                let process = self.temporary_process()?;
                let response = process.request(
                    "thread/read",
                    json!({"threadId":native_id,"includeTurns":false}),
                )?;
                validate_resume_thread(response.get("thread").unwrap_or(&response))?;
            }
            args.extend(["resume".to_owned(), native_id.to_owned()]);
        }
        args.push("--no-alt-screen".to_owned());
        let help_spec = CommandSpec::provider("codex", &["--help"])?;
        let help = super::common::command_output(&help_spec, Duration::from_secs(5))?;
        if !help.contains("--no-alt-screen") {
            return Err(ProviderError::new("provider_version_unsupported", "This Codex CLI does not support --no-alt-screen. Update Codex before opening a terminal. / 当前 Codex 版本不支持 --no-alt-screen，请更新后打开终端。"));
        }
        // Keep the native server inside the runtime-owned PTY lifetime. Newer
        // CLIs otherwise attach to a shared daemon, which can fail at resume
        // before the TUI can handle input (including clipboard shortcuts).
        if help.contains("--no-daemon") {
            args.push("--no-daemon".to_owned());
        }
        let path = super::common::find_executable("codex").ok_or_else(|| {
            ProviderError::unavailable("codex", "Codex executable was not found on PATH")
        })?;
        let spec = CommandSpec::from_path(path, args)?;
        Ok(TerminalCommand {
            program: spec.program,
            args: spec.args,
            display: spec.display,
        })
    }

    fn terminal_capture(&self) -> super::TerminalCapture {
        // Codex has no caller-supplied --session-id flag. Use its structured
        // app-server thread/start API before creating the PTY instead.
        super::TerminalCapture::PreAssigned
    }

    fn prepare_terminal(&self, cwd: &str) -> Result<Option<String>, ProviderError> {
        let process = self.temporary_process()?;
        let response = self.start_persistent_thread(&process, cwd, &CodexStartupPermissions::default(), true)?;
        let thread = response
            .get("thread")
            .cloned()
            .unwrap_or_else(|| response.clone());
        let native_id = thread.get("id").and_then(Value::as_str).ok_or_else(|| {
            ProviderError::new("provider_protocol", "Codex returned no thread id")
        })?;
        validate_native_id(native_id)?;
        Ok(Some(native_id.to_owned()))
    }

    fn history_list(
        &self,
        cursor: Option<&str>,
        limit: u32,
        cwd: Option<&str>,
    ) -> Result<Value, ProviderError> {
        let process = self.temporary_process()?;
        let result = process.request("thread/list", history_list_params(cursor, limit, cwd))?;
        let items = result
            .get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(codex_history_item)
            .collect::<Vec<_>>();
        Ok(history_page(items, result.get("nextCursor").cloned()))
    }

    fn history_read(&self, native_id: &str) -> Result<Value, ProviderError> {
        let response = self.read_history_response(native_id)?;
        let thread = codex_history_thread(&response, native_id)?;
        Ok(Value::Array(codex_transcript_items(thread)))
    }

    fn finished_chat_history(
        &self,
        native_id: &str,
    ) -> Result<NativeChatHistory, ProviderError> {
        let response = self.read_history_response(native_id)?;
        let thread = codex_history_thread(&response, native_id)?;
        codex_finished_chat_history(thread)
    }

    fn fork_session(
        &self,
        _cwd: &str,
        native_id: &str,
        anchor: Option<&NativeForkAnchor>,
        _is_latest: bool,
    ) -> Result<Option<String>, ProviderError> {
        validate_native_id(native_id)?;
        let Some(anchor) = anchor else {
            // A full-session native fork has no bound; Codex accepts null.
            return codex_fork_native_thread(self, native_id, None).map(Some);
        };
        if anchor.native_id != native_id {
            return Err(ProviderError::new(
                "invalid_fork_anchor",
                "Codex fork anchor does not belong to this native thread",
            ));
        }
        let Some(turn_id) = anchor.turn_id.as_deref().filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        validate_native_id(turn_id)?;
        codex_fork_native_thread(self, native_id, Some(turn_id)).map(Some)
    }

    fn open_chat(
        &self,
        session_id: &str,
        cwd: &str,
        native_id: Option<&str>,
    ) -> Result<Box<dyn ChatSession>, ProviderError> {
        self.open_chat_scoped(
            session_id,
            cwd,
            native_id,
            &uuid::Uuid::new_v4().to_string(),
        )
    }

    fn scopes_chat_events(&self) -> bool {
        true
    }

    fn open_chat_scoped(
        &self,
        session_id: &str,
        cwd: &str,
        native_id: Option<&str>,
        worker_token: &str,
    ) -> Result<Box<dyn ChatSession>, ProviderError> {
        self.open_chat_with_tools(session_id, cwd, native_id, worker_token, None)
    }

    fn open_chat_with_tools(
        &self,
        session_id: &str,
        cwd: &str,
        native_id: Option<&str>,
        worker_token: &str,
        tools: Option<&ChatToolServer>,
    ) -> Result<Box<dyn ChatSession>, ProviderError> {
        self.open_chat_with_startup_options(
            session_id,
            cwd,
            native_id,
            worker_token,
            tools,
            &super::ChatStartupOptions {project_trust:None, permissions:&json!([]), pi_read_only_tools:false},
        )
    }

    fn open_chat_with_startup_options(
        &self,
        session_id: &str,
        cwd: &str,
        native_id: Option<&str>,
        worker_token: &str,
        tools: Option<&ChatToolServer>,
        startup: &super::ChatStartupOptions<'_>,
    ) -> Result<Box<dyn ChatSession>, ProviderError> {
        self.open_chat_and_state(session_id, cwd, native_id, worker_token, tools, startup)
            .map(|(chat, _)| chat)
    }
}

impl CodexAdapter {
    fn read_history_response(&self, native_id: &str) -> Result<Value, ProviderError> {
        validate_native_id(native_id)?;
        let process = self.temporary_process()?;
        let response = codex_request(
            &process,
            "thread/read",
            json!({"threadId":native_id,"includeTurns":true}),
        ).inspect_err(|error| {
            if error.code == "provider_method_unsupported" {
                self.record_missing(CodexFeature::HistoryTurns);
            }
        })?;
        let thread = response.get("thread").unwrap_or(&response);
        if thread.get("turns").is_some_and(Value::is_array) {
            return Ok(response);
        }
        // A transcript cannot be rebuilt without native turns. Report what to
        // update instead of an empty history that would look like data loss.
        self.record_missing(CodexFeature::HistoryTurns);
        Err(ProviderError::new(
            "provider_method_unsupported",
            "Your Codex CLI is older than ThreadTerm expects: saved chat history cannot be displayed. Update Codex (for example npm install -g @openai/codex), then reopen the chat. / 当前 Codex CLI 版本低于 ThreadTerm 所需版本：无法显示已保存的对话记录。请更新 Codex（例如 npm install -g @openai/codex），然后重新打开对话。",
        ))
    }

    /// The connect path, with the connection's live UI state returned beside the
    /// Chat so a test can inspect exactly what the connection keeps.
    fn open_chat_and_state(
        &self,
        session_id: &str,
        cwd: &str,
        native_id: Option<&str>,
        worker_token: &str,
        tools: Option<&ChatToolServer>,
        startup: &super::ChatStartupOptions<'_>,
    ) -> Result<(Box<dyn ChatSession>, Arc<Mutex<CodexUiState>>), ProviderError> {
        let options = startup.permissions;
        let permissions = codex_startup_permissions(options)?;
        if let Some(native_id) = native_id {
            validate_native_id(native_id)?;
        }
        // Resume notifications can precede the reply that confirms this known identity.
        let native = Arc::new(Mutex::new(native_id.map(ToOwned::to_owned)));
        let approvals = Arc::new(Mutex::new(HashMap::new()));
        let active_turn = new_codex_turn_state();
        let ui = Arc::new(Mutex::new(CodexUiState::default()));
        let responder = Arc::new(Mutex::new(None));
        let process = self.process(
            session_id,
            Arc::clone(&native),
            Arc::clone(&approvals),
            Arc::clone(&active_turn),
            Arc::clone(&ui),
            Arc::clone(&responder),
            true,
            worker_token,
            tools,
        )?;
        if let Ok(mut slot) = responder.lock() {
            *slot = Some(process.responder());
        }
        let mut thread_response = if let Some(native_id) = native_id {
            // Report missing identities precisely; only a caller that knows
            // the durable Chat history may authorize empty-chat recovery.
            let existing = process.request(
                "thread/read",
                json!({"threadId":native_id,"includeTurns":false}),
            ).map_err(|error| codex_missing_thread_error(native_id, error))?;
            validate_resume_thread(existing.get("thread").unwrap_or(&existing))?;
            // Full-history hydration is deprecated upstream; nothing here reads
            // the saved turns, so do not ask for them.
            let mut params = json!({"threadId":native_id,"cwd":cwd,"excludeTurns":true});
            if let Some(mode) = permissions.mode.as_deref() {
                params["approvalPolicy"] = json!(mode);
            }
            if let Some(sandbox) = permissions.sandbox.as_deref() {
                params["sandbox"] = json!(sandbox);
            }
            if let Some(reviewer) = permissions.reviewer.as_deref() {
                params["approvalsReviewer"] = json!(reviewer);
            }
            process.request("thread/resume", params)?
        } else {
            self.start_persistent_thread(&process, cwd, &permissions, false)?
        };
        // Drop the saved history before this reply is cloned, merged or stored.
        strip_codex_turns(&mut thread_response);
        let thread = thread_response
            .get("thread")
            .cloned()
            .unwrap_or_else(|| thread_response.clone());
        let native_id = thread
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| ProviderError::new("provider_protocol", "Codex returned no thread id"))?
            .to_owned();
        if let Ok(mut value) = native.lock() {
            *value = Some(native_id.clone());
        }
        emit_scoped(
            &self.events,
            "codex",
            session_id,
            Some(&native_id),
            None,
            "session.ready",
            json!({"nativeId":native_id}),
            Some(worker_token),
        );
        let mut loaded = load_codex_ui(&process, &thread, &thread_response, cwd);
        // A CLI that answered an older shape is reported once here and in
        // Settings -> Tools; it never blocks the connect.
        loaded.notice = self.api_notice();
        if let Ok(mut state) = ui.lock() {
            // Merge notifications received during discovery under the replacement lock.
            merge_status_runtime_data(&mut loaded.status, &state.status);
            // Native task events can arrive while model/skill discovery reads
            // are pending. Replacing option metadata must preserve that state.
            loaded.background_tasks = std::mem::take(&mut state.background_tasks);
            loaded.background_candidates = std::mem::take(&mut state.background_candidates);
            loaded.background_terminal_items = std::mem::take(&mut state.background_terminal_items);
            loaded.background_revision = state.background_revision;
            *state = loaded;
        }
        let state = ui.lock().ok().map(|state| state.wire()).unwrap_or_default();
        super::verify_permission_options(&state, options)?;
        emit_chat_ui(
            &self.events,
            session_id,
            Some(&native_id),
            &ui,
            worker_token,
        );
        schedule_codex_status_reads(&process, &ui, None);
        Ok((Box::new(CodexChat {
            process,
            native_id,
            approvals,
            active_turn,
            session_id: session_id.to_owned(),
            cwd: cwd.to_owned(),
            events: self.events.clone(),
            ui: Arc::clone(&ui),
            worker_token: worker_token.to_owned(),
        }), ui))
    }
}

/// What `codex login status` answered (#95). It exits 0 when signed in and prints "Not logged in" (exit 1) when not.
/// Anything else, a check that ran out of time or failed (a config Codex cannot read, a credential store it cannot
/// open), says nothing about the sign-in.
#[derive(Debug, PartialEq)]
enum CodexAuthProbe {
    SignedIn,
    SignedOut,
    TimedOut,
    Failed(String),
}

impl CodexAuthProbe {
    fn auth(&self) -> &'static str {
        match self {
            Self::SignedIn => "authenticated",
            Self::SignedOut => "unauthenticated",
            Self::TimedOut | Self::Failed(_) => "unknown",
        }
    }
}

fn codex_auth_probe(result: Result<String, ProviderError>) -> CodexAuthProbe {
    match result {
        Ok(_) => CodexAuthProbe::SignedIn,
        Err(error) if error.message.to_ascii_lowercase().contains("not logged in") => CodexAuthProbe::SignedOut,
        Err(error) if error.code == "provider_timeout" => CodexAuthProbe::TimedOut,
        Err(error) => CodexAuthProbe::Failed(
            error.message.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or(&error.code).chars().take(240).collect(),
        ),
    }
}

/// The Codex home the sign-in check reads: CODEX_HOME in the environment Codex starts with, else `.codex` in the
/// user's profile, as Codex itself resolves it.
fn codex_home_display() -> String {
    let environment = crate::environment::provider_environment();
    let text = |name: &str| {
        crate::environment::value(&environment.vars, name)
            .map(|value| value.to_string_lossy().into_owned())
            .filter(|value| !value.is_empty())
    };
    text("CODEX_HOME")
        .or_else(|| text("USERPROFILE").map(|profile| format!("{}\\.codex", profile.trim_end_matches(['\\', '/']))))
        .unwrap_or_else(|| "%USERPROFILE%\\.codex".to_owned())
}

/// The note beside Codex in the agent list: why it is not installed, or what the sign-in check found and where it
/// looked, so a terminal that says otherwise can be told apart (#95).
fn codex_capability_reason(
    installed: bool,
    probe: Option<&CodexAuthProbe>,
    probe_error: Option<String>,
    codex_home: &str,
) -> Option<String> {
    if !installed {
        return Some(probe_error.unwrap_or_else(|| "Codex CLI is not installed".to_owned()));
    }
    match probe {
        Some(CodexAuthProbe::SignedOut) => Some(format!(
            "\"codex login status\" says Codex is not signed in (config directory {codex_home}). If Codex is signed in in your terminal, the terminal uses another Codex or CODEX_HOME. / 「codex login status」显示 Codex 未登录（配置目录 {codex_home}）。如果终端里的 Codex 已登录，说明终端用的是另一个 Codex 或 CODEX_HOME。"
        )),
        Some(CodexAuthProbe::TimedOut) => Some(format!(
            "\"codex login status\" did not answer within 5 seconds, so the sign-in is unknown (config directory {codex_home}). Check again when the PC is less busy. / 「codex login status」5 秒内没有回应，登录状态未知（配置目录 {codex_home}）。可稍后重新检测。"
        )),
        Some(CodexAuthProbe::Failed(detail)) => Some(format!(
            "\"codex login status\" failed, so the sign-in is unknown: {detail} (config directory {codex_home}). / 「codex login status」运行失败，登录状态未知：{detail}（配置目录 {codex_home}）。"
        )),
        Some(CodexAuthProbe::SignedIn) | None => probe_error,
    }
}

fn history_list_params(cursor: Option<&str>, limit: u32, cwd: Option<&str>) -> Value {
    // Runtime-started threads use a source that current Codex app-server
    // versions cannot express in sourceKinds. Filtering there made our own
    // resumable sessions undiscoverable; projection below validates roots.
    json!({
        "cursor": cursor,
        "limit": limit,
        "sortKey": "updated_at",
        "sortDirection": "desc",
        "cwd": cwd
    })
}

struct CodexChat {
    process: JsonLineProcess,
    native_id: String,
    approvals: Arc<Mutex<HashMap<String, PendingCodexApproval>>>,
    active_turn: CodexTurnState,
    session_id: String,
    cwd: String,
    events: crate::provider_events::Sender,
    ui: Arc<Mutex<CodexUiState>>,
    worker_token: String,
}

#[derive(Clone)]
struct ActiveCodexTurn {
    public_id: String,
    native_id: Option<String>,
    assistant_item_id: Option<String>,
    started_at: Instant,
}

type CodexTurnState = Arc<(Mutex<Option<ActiveCodexTurn>>, Condvar)>;

fn new_codex_turn_state() -> CodexTurnState {
    Arc::new((Mutex::new(None), Condvar::new()))
}

#[derive(Clone)]
struct PendingCodexApproval {
    method: String,
    turn_id: Option<String>,
    params: Value,
    choices: Vec<ApprovalChoice>,
    submittable: bool,
    question: bool,
    answerable: bool,
    question_payload: Option<Value>,
    state: PendingApprovalState,
}

impl ChatSession for CodexChat {
    fn native_id(&self) -> Option<String> {
        Some(self.native_id.clone())
    }

    fn process_ids(&self) -> Vec<u32> {
        self.process.process_ids()
    }

    fn is_alive(&self) -> bool {
        self.process.is_alive()
    }

    fn validate_send(&self, _text: &str) -> Result<(), ProviderError> {
        if self.ui.lock().ok().is_some_and(|state| state.pending_plan.as_ref().is_some_and(|plan| {
            plan.action.is_none() || (plan.action.as_deref() == Some("approve") && _text != "Implement the plan.")
        })) {
            return Err(ProviderError::new("plan_decision_required", "Review the pending plan before sending another message"));
        }
        self.validate_active_turn()
    }

    fn validate_images(&self, images: &[String]) -> Result<(), ProviderError> {
        for image in images {
            if !image.starts_with("data:image/") || !image.contains(";base64,") {
                return Err(ProviderError::new(
                    "invalid_image",
                    "Codex requires base64 image data URLs. / Codex 图片必须使用 base64 data URL。",
                ));
            }
        }
        Ok(())
    }

    fn validate_send_with_images(
        &self,
        text: &str,
        images: &[String],
    ) -> Result<(), ProviderError> {
        self.validate_images(images)?;
        if !images.is_empty() {
            if let Some((name, _)) = parse_slash(text.trim()) {
                if is_codex_local_command(name)
                    || matches!(
                        name,
                        "model"
                            | "plan"
                            | "approvals"
                            | "sandbox"
                            | "status"
                            | "usage"
                            | "compact"
                            | "review"
                    )
                {
                    return Err(ProviderError::new(
                        "images_not_supported_for_command",
                        format!(
                            "/{name} does not accept image attachments. / /{name} 不接受图片附件。"
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    fn send_with_images(
        &mut self,
        text: &str,
        images: &[String],
        operation_id: &str,
    ) -> Result<Value, ProviderError> {
        validate_native_id(operation_id)?;
        self.validate_send(text)?;
        self.validate_send_with_images(text, images)?;
        if images.is_empty() {
            return self.send(text, operation_id);
        }
        if let Some((name, args)) = parse_slash(text.trim()) {
            if is_codex_local_command(name)
                || matches!(
                    name,
                    "model"
                        | "plan"
                        | "approvals"
                        | "sandbox"
                        | "status"
                        | "usage"
                        | "compact"
                        | "review"
                )
            {
                return Err(ProviderError::new(
                    "images_not_supported_for_command",
                    format!(
                        "/{name} does not accept image attachments. / /{name} 不接受图片附件。"
                    ),
                ));
            }
            if let Some(skill) = self.skill_named(name) {
                let mut input = vec![json!({"type":"skill","name":skill.name,"path":skill.path})];
                input.extend(native_image_inputs(images));
                if !args.is_empty() {
                    input.push(json!({"type":"text","text":args}));
                }
                return self.start_turn(operation_id, input);
            }
        }
        let mut input = native_image_inputs(images);
        if !text.trim().is_empty() {
            input.push(json!({"type":"text","text":text}));
        }
        self.start_turn(operation_id, input)
    }

    fn read_only_command(&self, text: &str) -> Option<Result<Value, ProviderError>> {
        let active_turn = {
            let (active, _) = &*self.active_turn;
            active.lock().ok().and_then(|turn| turn.clone())
        };
        let ui = self.ui.lock().ok();
        codex_read_only_reply(text, &self.native_id, &self.cwd, ui.as_deref(), active_turn.as_ref()).map(Ok)
    }

    fn send(&mut self, text: &str, operation_id: &str) -> Result<Value, ProviderError> {
        validate_native_id(operation_id)?;
        self.validate_send(text)?;
        if let Some(result) = self.dispatch_slash(text.trim(), operation_id)? {
            return Ok(result);
        }
        let input = {
            let ui = self.ui.lock().ok();
            turn_input_for(text, ui.as_deref())?
        };
        self.start_turn(operation_id, input)
    }

    fn validate_steer(&self, text: &str, images: &[String]) -> Result<(), ProviderError> {
        self.validate_images(images)?;
        if text.trim().is_empty() && images.is_empty() {
            return Err(ProviderError::new("invalid_message", "invalid_message"));
        }
        Ok(())
    }
    fn steer_turn_ready(&self, turn_id: &str) -> Result<(), ProviderError> {
        codex_steer_native_id(&self.active_turn, turn_id).map(|_| ())
    }
    fn steer(
        &mut self,
        turn_id: &str,
        text: &str,
        images: &[String],
        _operation_id: &str,
    ) -> Result<Value, ProviderError> {
        let native_turn_id = codex_steer_native_id(&self.active_turn, turn_id)?;
        let mut input = native_image_inputs(images);
        if !text.trim().is_empty() {
            input.push(json!({"type":"text","text":text}));
        }
        match self.process.request(
            "turn/steer",
            json!({"threadId":self.native_id,"expectedTurnId":native_turn_id,"input":input}),
        ) {
            Ok(_) => Ok(json!({"disposition":"delivered"})),
            Err(error) if codex_steer_rejected(&error) => Err(ProviderError::new(
                "turn_changed",
                crate::providers::STEER_TURN_ENDED,
            )),
            Err(error) => Err(error),
        }
    }
    fn cancel(&mut self, turn_id: &str) -> Result<(), ProviderError> {
        validate_native_id(turn_id)?;
        let plan = self.ui.lock().ok().and_then(|mut state| {
            if state.pending_plan.as_ref().is_some_and(|plan| plan.turn_id == turn_id) { state.pending_plan.take() } else { None }
        });
        if let Some(plan) = plan {
            self.resolve_plan(&plan, None, None, true);
        }
        let native_turn_id = match wait_for_codex_native_turn(&self.active_turn, turn_id) {
            // One Stop contract for every adapter: another live turn is refused
            // with the shared sentence, and an ended turn is an idempotent no-op.
            Err(error) if error.code == "turn_not_active" => {
                return Err(crate::providers::stop_turn_not_active())
            }
            other => other?,
        };
        let Some(native_turn_id) = native_turn_id else {
            // Completion can win the race with a user cancellation. Treat an
            // already-finished turn as an idempotent cancellation success.
            return Ok(());
        };
        self.process.request(
            "turn/interrupt",
            json!({"threadId":self.native_id,"turnId":native_turn_id}),
        )?;
        Ok(())
    }

    fn approve(
        &mut self,
        turn_id: &str,
        approval_id: &str,
        choice_id: &str,
        operation_id: &str,
    ) -> Result<(), ProviderError> {
        let mut approvals = self
            .approvals
            .lock()
            .map_err(|_| ProviderError::new("provider_internal", "Codex approval lock poisoned"))?;
        let pending = approvals.get_mut(approval_id).ok_or_else(|| {
            ProviderError::new(
                "approval_not_pending",
                "Codex approval is unknown or already resolved",
            )
        })?;
        let (active_public, active_native) = {
            let (active, _) = &*self.active_turn;
            active
                .lock()
                .ok()
                .and_then(|turn| {
                    turn.as_ref()
                        .map(|turn| (Some(turn.public_id.clone()), turn.native_id.clone()))
                })
                .unwrap_or((None, None))
        };
        validate_codex_turn(
            pending.turn_id.as_deref(),
            active_public.as_deref(),
            active_native.as_deref(),
            turn_id,
        )?;
        if !pending.submittable {
            let code = if pending.question {
                "answer_required"
            } else {
                "approval_unsupported"
            };
            return Err(ProviderError::new(
                code,
                format!(
                    "Codex request {} must be answered with chat.answer",
                    pending.method
                ),
            ));
        }
        find_choice(&pending.choices, choice_id)?;
        match pending.state.begin_submit(operation_id) {
            Ok(()) => {}
            Err(error) if error.code == "approval_duplicate" => return Ok(()),
            Err(error) => return Err(error),
        }
        let result = codex_response(&pending.method, choice_id, &pending.params)?;
        drop(approvals);
        let still_active = {
            let (active, _) = &*self.active_turn;
            active
                .lock()
                .ok()
                .is_some_and(|turn| turn.as_ref().is_some_and(|turn| turn.public_id == turn_id))
        };
        if !still_active {
            return Err(ProviderError::new(
                "approval_stale",
                "approval is not bound to a live turn",
            ));
        }
        let sent = self
            .process
            .respond(super::common::decode_approval_id(approval_id)?, result);
        let mut approvals = self
            .approvals
            .lock()
            .map_err(|_| ProviderError::new("provider_internal", "Codex approval lock poisoned"))?;
        match sent {
            Ok(()) => {
                approvals.remove(approval_id);
                emit_scoped(
                    &self.events,
                    "codex",
                    &self.session_id,
                    Some(&self.native_id),
                    Some(turn_id),
                    "chat.approval.resolved",
                    json!({"approvalId":approval_id,"outcome":"submitted"}),
                    Some(&self.worker_token),
                );
                Ok(())
            }
            Err(error) if write_failed_not_sent(&error) => {
                if let Some(pending) = approvals.get_mut(approval_id) {
                    pending.state.clear_submit();
                }
                Err(error)
            }
            Err(error) => {
                if let Some(pending) = approvals.get_mut(approval_id) {
                    pending.state.mark_unknown();
                }
                emit_scoped(
                    &self.events,
                    "codex",
                    &self.session_id,
                    Some(&self.native_id),
                    Some(turn_id),
                    "chat.approval.resolved",
                    json!({"approvalId":approval_id,"status":"outcomeUnknown","outcome":"unknown"}),
                    Some(&self.worker_token),
                );
                Err(ProviderError::new(
                    "approval_outcome_unknown",
                    error.message,
                ))
            }
        }
    }

    fn answer(
        &mut self,
        turn_id: &str,
        approval_id: &str,
        response: &Value,
        operation_id: &str,
    ) -> Result<(), ProviderError> {
        let mut approvals = self
            .approvals
            .lock()
            .map_err(|_| ProviderError::new("provider_internal", "Codex approval lock poisoned"))?;
        let pending = approvals.get_mut(approval_id).ok_or_else(|| {
            ProviderError::new("approval_not_pending", "Codex question is unknown or already resolved")
        })?;
        if !pending.question {
            return Err(ProviderError::new("answer_invalid", "interaction is not a question"));
        }
        let (active_public, active_native) = {
            let (active, _) = &*self.active_turn;
            active.lock().ok().and_then(|turn| {
                turn.as_ref().map(|turn| (Some(turn.public_id.clone()), turn.native_id.clone()))
            }).unwrap_or((None, None))
        };
        validate_codex_turn(
            pending.turn_id.as_deref(), active_public.as_deref(), active_native.as_deref(), turn_id,
        )?;
        let action = response.get("action").and_then(Value::as_str).unwrap_or_default();
        if action == "submit" && !pending.answerable {
            return Err(ProviderError::new("answer_invalid", "this Codex form cannot be represented"));
        }
        let summary = pending
            .question_payload
            .as_ref()
            .map(|payload| answer_summary(payload, response));
        match pending.state.begin_submit(operation_id) {
            Ok(()) => {}
            Err(error) if error.code == "approval_duplicate" => return Ok(()),
            Err(error) => return Err(error),
        }
        let result = codex_answer(&pending.method, &pending.params, response)?;
        let status = if action == "dismiss" { "dismissed" } else { "answered" };
        drop(approvals);
        let still_active = {
            let (active, _) = &*self.active_turn;
            active.lock().ok().is_some_and(|turn| {
                turn.as_ref().is_some_and(|turn| turn.public_id == turn_id)
            })
        };
        if !still_active {
            return Err(ProviderError::new("approval_stale", "approval is not bound to a live turn"));
        }
        let sent = self.process.respond(super::common::decode_approval_id(approval_id)?, result);
        let mut approvals = self.approvals.lock().map_err(|_| {
            ProviderError::new("provider_internal", "Codex approval lock poisoned")
        })?;
        match sent {
            Ok(()) => {
                approvals.remove(approval_id);
                emit_scoped(
                    &self.events, "codex", &self.session_id, Some(&self.native_id), Some(turn_id),
                    "chat.approval.resolved",
                    json!({"approvalId":approval_id,"status":status,"outcome":"submitted","answerSummary":summary}),
                    Some(&self.worker_token),
                );
                Ok(())
            }
            Err(error) if write_failed_not_sent(&error) => {
                if let Some(pending) = approvals.get_mut(approval_id) { pending.state.clear_submit(); }
                Err(error)
            }
            Err(error) => {
                if let Some(pending) = approvals.get_mut(approval_id) { pending.state.mark_unknown(); }
                emit_scoped(
                    &self.events, "codex", &self.session_id, Some(&self.native_id), Some(turn_id),
                    "chat.approval.resolved",
                    json!({"approvalId":approval_id,"status":"outcomeUnknown","outcome":"unknown"}),
                    Some(&self.worker_token),
                );
                Err(ProviderError::new("approval_outcome_unknown", error.message))
            }
        }
    }

    fn plan_response(&mut self, turn_id: &str, approval_id: &str, response: &Value, _operation_id: &str) -> Result<Option<String>, ProviderError> {
        self.validate_active_turn()?;
        let action = response.get("action").and_then(Value::as_str).unwrap_or_default();
        crate::chat_plan_approval::validate_response(response, true)?;
        {
            let state = self.ui.lock().map_err(|_| ProviderError::new("provider_internal", "Codex UI lock poisoned"))?;
            if !state.pending_plan.as_ref().is_some_and(|plan| plan.id == approval_id && plan.turn_id == turn_id && plan.action.is_none()) {
                return Err(ProviderError::new("approval_not_pending", "This plan is no longer waiting for a decision"));
            }
        }
        if action == "approve" {
            self.apply_option("collaboration", "default")?;
        }
        let mut state = self.ui.lock().map_err(|_| ProviderError::new("provider_internal", "Codex UI lock poisoned"))?;
        let plan = state.pending_plan.as_mut().filter(|plan| plan.id == approval_id && plan.turn_id == turn_id)
            .ok_or_else(|| ProviderError::new("approval_not_pending", "Plan superseded"))?;
        plan.action = Some(action.into());
        if action == "abandon" {
            let plan = state.pending_plan.take().unwrap();
            drop(state);
            self.resolve_plan(&plan, Some("abandoned"), None, true);
            return Ok(None);
        }
        if action == "request_changes" {
            let data = codex_plan_payload(plan);
            drop(state);
            emit_scoped(&self.events, "codex", &self.session_id, Some(&self.native_id), Some(turn_id), "chat.approval",
                json!({"approvalId":approval_id,"part":{"type":"approval","approvalId":approval_id,"status":"pending","data":data}}), Some(&self.worker_token));
            return Ok(None);
        }
        Ok(Some("Implement the plan.".into()))
    }

    fn retirement_events(&self) -> Vec<super::ProviderEvent> {
        let candidate = self
            .ui
            .lock()
            .ok()
            .and_then(|state| state.plan_candidate.clone());
        candidate
            .into_iter()
            .map(|candidate| self.plan_retirement_event(&candidate))
            .collect()
    }

    fn prepare_retirement(
        &mut self,
        persist: &dyn Fn(&super::ProviderEvent) -> Result<(), ProviderError>,
    ) -> Result<(), ProviderError> {
        let mut state = self
            .ui
            .lock()
            .map_err(|_| ProviderError::new("provider_internal", "Codex UI lock poisoned"))?;
        if state.retiring {
            return Ok(());
        }
        if let Some(candidate) = state.plan_candidate.as_ref() {
            persist(&self.plan_retirement_event(candidate))?;
        }
        // This UI lock is the retirement boundary shared with native callbacks.
        // A failed persistence leaves it false and the candidate intact for a
        // retry. Success rejects later frames before token invalidation.
        state.retiring = true;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), ProviderError> {
        if let Ok(mut state) = self.ui.lock() { state.pending_plan = None; state.plan_candidate = None; }
        // Dropping the app-server process is the ownership boundary. Threads
        // remain provider-owned and are resumable by their native id.
        Ok(())
    }

    fn refresh_ui_options(&mut self) -> Result<(), ProviderError> {
        let gate = self.ui.lock()
            .map_err(|_| ProviderError::new("provider_internal", "Codex UI lock poisoned"))?
            .options_refresh.clone();
        let requester = self.process.requester();
        let ui = self.ui.clone();
        let events = self.events.clone();
        let session_id = self.session_id.clone();
        let native_id = self.native_id.clone();
        let worker_token = self.worker_token.clone();
        super::spawn_ui_options_refresh(&gate, move || {
            let Ok(catalog) = model_catalog_with_requester(&requester) else { return; };
            {
                let Ok(mut state) = ui.lock() else { return; };
                if state.retiring { return; }
                state.catalog = catalog;
                state.options_error = None;
                let settings = state.status.thread_settings.clone();
                adopt_codex_settings(&mut state, &settings);
            }
            emit_chat_ui(&events, &session_id, Some(&native_id), &ui, &worker_token);
        });
        Ok(())
    }

    fn ui_state(&self) -> Value {
        self.ui
            .lock()
            .ok()
            .map(|state| state.wire())
            .unwrap_or_else(|| json!({"options":[],"commands":[]}))
    }

    fn background_tasks(&mut self) -> Result<Vec<ChatBackgroundTask>, ProviderError> {
        let expected_revision = self
            .ui
            .lock()
            .map(|ui| ui.background_revision)
            .map_err(|_| ProviderError::new("provider_internal", "Codex UI lock poisoned"))?;
        let mut pages = CodexBackgroundPages::default();
        loop {
            let response = self.process.request(
                "thread/backgroundTerminals/list",
                json!({"threadId":self.native_id,"cursor":pages.cursor,"limit":100}),
            )?;
            if pages.push(&response)? {
                break;
            }
        }
        let snapshot = {
            let mut ui = self.ui.lock().map_err(|_| {
                ProviderError::new("provider_internal", "Codex UI lock poisoned")
            })?;
            ui.reconcile_native_background_tasks(expected_revision, pages.tasks);
            ui.background_tasks.clone()
        };
        emit_chat_ui(
            &self.events,
            &self.session_id,
            Some(&self.native_id),
            &self.ui,
            &self.worker_token,
        );
        Ok(snapshot)
    }

    fn stop_background_task(&mut self, task_id: &str) -> Result<bool, ProviderError> {
        {
            let ui = self.ui.lock().map_err(|_| {
                ProviderError::new("provider_internal", "Codex UI lock poisoned")
            })?;
            let task = ui.background_tasks.iter().find(|task| task.id == task_id).ok_or_else(|| {
                ProviderError::new("background_task_not_found", "Background task does not belong to this Chat session")
            })?;
            if task.status != "running" || !task.can_stop {
                return Err(ProviderError::new(
                    "background_task_not_running",
                    "Background task is no longer running",
                ));
            }
        }
        let response = self.process.request(
            "thread/backgroundTerminals/terminate",
            json!({"threadId":self.native_id,"processId":task_id}),
        )?;
        let accepted = response.get("terminated").and_then(Value::as_bool).ok_or_else(|| {
            ProviderError::new("provider_protocol", "Codex returned no termination result")
        })?;
        if accepted {
            if let Ok(mut ui) = self.ui.lock() {
                let mut changed = false;
                let mut terminal_tool = None;
                if let Some(task) = ui.background_tasks.iter_mut().find(|task| task.id == task_id && task.status == "running") {
                    task.status = "stopped".into();
                    task.can_stop = false;
                    task.ended_at = Some(Utc::now().to_rfc3339());
                    changed = true;
                    terminal_tool = task.tool_id.clone();
                }
                if let Some(tool_id) = terminal_tool { ui.remember_background_terminal(task_id, &tool_id); }
                if changed { ui.background_revision = ui.background_revision.saturating_add(1); }
            }
            emit_chat_ui(
                &self.events,
                &self.session_id,
                Some(&self.native_id),
                &self.ui,
                &self.worker_token,
            );
        }
        Ok(accepted)
    }

    fn set_option(&mut self, option_id: &str, value: &str) -> Result<Value, ProviderError> {
        self.apply_option(option_id, value)
    }
}

impl CodexChat {
    fn plan_retirement_event(&self, candidate: &CodexPlanCandidate) -> super::ProviderEvent {
        super::ProviderEvent {
            provider: "codex".into(),
            session_id: self.session_id.clone(),
            native_id: Some(self.native_id.clone()),
            turn_id: Some(candidate.turn_id.clone()),
            kind: "chat.item".into(),
            data: json!({"item":{"id":candidate.item_id.clone(),"type":"plan","text":candidate.text.clone()}}),
            worker_token: Some(self.worker_token.clone()),
        }
    }

    fn resolve_plan(&self, plan: &CodexPlanApproval, outcome: Option<&str>, feedback: Option<&str>, idle: bool) {
        emit_scoped(&self.events, "codex", &self.session_id, Some(&self.native_id), Some(&plan.turn_id), "chat.approval.resolved",
            json!({"approvalId":plan.id,"status":if outcome.is_some(){"answered"}else{"expired"},"outcome":"submitted","planOutcome":outcome,"feedback":feedback,"returnToIdle":idle,"preserveSessionState":!idle}), Some(&self.worker_token));
    }

    fn validate_active_turn(&self) -> Result<(), ProviderError> {
        let (active, _) = &*self.active_turn;
        if active
            .lock()
            .map_err(|_| ProviderError::new("provider_internal", "Codex turn lock poisoned"))?
            .is_some()
        {
            return Err(ProviderError::new(
                "turn_in_progress",
                "Codex session already has an active turn",
            ));
        }
        Ok(())
    }

    fn start_turn(
        &mut self,
        operation_id: &str,
        input: Vec<Value>,
    ) -> Result<Value, ProviderError> {
        let feedback = input.iter().filter_map(|part| part.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n");
        // Take the previous plan before native callbacks can publish a new one.
        let pending = self.ui.lock().ok().and_then(|mut state| state.pending_plan.take());
        let result = self.start_native_turn(
            operation_id,
            "turn/start",
            json!({"threadId":self.native_id,"clientUserMessageId":operation_id,"input":input}),
        );
        if let Some(plan) = pending {
            if result.is_ok() {
                let approved = plan.action.as_deref() == Some("approve");
                self.resolve_plan(&plan, Some(if approved { "approved" } else { "changes_requested" }), if approved { None } else { Some(feedback.as_str()) }, false);
            } else if let Ok(mut state) = self.ui.lock() {
                if state.pending_plan.is_none() { state.pending_plan = Some(plan); }
            }
        }
        result
    }

    fn start_native_turn(
        &mut self,
        operation_id: &str,
        method: &'static str,
        params: Value,
    ) -> Result<Value, ProviderError> {
        {
            let (active, _) = &*self.active_turn;
            let mut active = active
                .lock()
                .map_err(|_| ProviderError::new("provider_internal", "Codex turn lock poisoned"))?;
            if active.is_some() {
                return Err(ProviderError::new(
                    "turn_in_progress",
                    "Codex session already has an active turn",
                ));
            }
            *active = Some(ActiveCodexTurn {
                public_id: operation_id.to_owned(),
                native_id: None,
                assistant_item_id: None,
                started_at: Instant::now(),
            });
        }
        let active_turn = Arc::clone(&self.active_turn);
        let public_id = operation_id.to_owned();
        let events = self.events.clone();
        let session_id = self.session_id.clone();
        let native_id = self.native_id.clone();
        let approvals = Arc::clone(&self.approvals);
        let worker_token = self.worker_token.clone();
        let request = self.process.request_async(method, params, move |result| {
            if let Err(error) = result {
                let error = codex_protocol_error(method, error);
                clear_codex_turn(&active_turn, &public_id);
                if let Ok(mut pending) = approvals.lock() {
                    drain_inactive_approvals(&mut pending, |item| item.turn_id.as_deref(), None);
                }
                emit_scoped(
                    &events,
                    "codex",
                    &session_id,
                    Some(&native_id),
                    Some(&public_id),
                    "chat.error",
                    json!({"code":error.code,"message":error.message,"details":error.details}),
                    Some(&worker_token),
                );
            }
        });
        if let Err(error) = request {
            clear_codex_turn(&self.active_turn, operation_id);
            if let Ok(mut pending) = self.approvals.lock() {
                drain_inactive_approvals(&mut pending, |item| item.turn_id.as_deref(), None);
            }
            return Err(error);
        }
        Ok(json!({"turnId":operation_id}))
    }

    fn dispatch_slash(
        &mut self,
        text: &str,
        operation_id: &str,
    ) -> Result<Option<Value>, ProviderError> {
        let Some((name, args)) = parse_slash(text) else {
            return Ok(None);
        };
        match name {
            "model" | "plan" | "approvals" | "sandbox" => {
                Ok(Some(self.setting_command(name, args, operation_id)))
            }
            "status" | "usage" => {
                emit_scoped(
                    &self.events,
                    "codex",
                    &self.session_id,
                    Some(&self.native_id),
                    Some(operation_id),
                    "chat.turn.started",
                    json!({"command":name}),
                    Some(&self.worker_token),
                );
                // Emit the cached report first, then refresh account/quota
                // data. Each callback replaces this same chat item so a
                // freshly opened session never persists a half-loaded auth
                // snapshot as its final `/status` result.
                let refresh_events = self.events.clone();
                let refresh_session_id = self.session_id.clone();
                let refresh_native_id = self.native_id.clone();
                let refresh_operation_id = operation_id.to_owned();
                let refresh_command = name.to_owned();
                let refresh_cwd = self.cwd.clone();
                let refresh_ui = Arc::clone(&self.ui);
                let refresh_turn = Arc::clone(&self.active_turn);
                let refresh_worker_token = self.worker_token.clone();
                let refresh = Arc::new(move || {
                    emit_codex_status_item(
                        &refresh_events,
                        &refresh_session_id,
                        &refresh_native_id,
                        CodexStatusCommand {
                            operation_id: &refresh_operation_id,
                            command: &refresh_command,
                            worker_token: &refresh_worker_token,
                        },
                        &refresh_cwd,
                        &refresh_ui,
                        &refresh_turn,
                    );
                });
                emit_codex_status_item(
                    &self.events,
                    &self.session_id,
                    &self.native_id,
                    CodexStatusCommand {
                        operation_id,
                        command: name,
                        worker_token: &self.worker_token,
                    },
                    &self.cwd,
                    &self.ui,
                    &self.active_turn,
                );
                // The cached report completes this local command. Later account
                // callbacks only replace its item; they must not settle a newer turn.
                emit_scoped(
                    &self.events,
                    "codex",
                    &self.session_id,
                    Some(&self.native_id),
                    Some(operation_id),
                    "chat.turn.completed",
                    json!({"command":name}),
                    Some(&self.worker_token),
                );
                schedule_codex_status_reads(&self.process, &self.ui, Some(refresh));
                Ok(Some(json!({"turnId":operation_id})))
            }
            "compact" => Ok(Some(self.start_native_turn(
                operation_id,
                "thread/compact/start",
                json!({"threadId":self.native_id}),
            )?)),
            "review" => {
                let target = if args.is_empty() {
                    json!({"type":"uncommittedChanges"})
                } else {
                    json!({"type":"custom","instructions":args})
                };
                Ok(Some(self.start_native_turn(
                    operation_id,
                    "review/start",
                    json!({"threadId":self.native_id,"target":target,"delivery":"inline"}),
                )?))
            }
            _ => {
                if is_codex_local_command(name) {
                    let (en, zh) = codex_local_command_text(name, self.ui.lock().ok().as_deref());
                    return Ok(Some(self.local_command_reply(name, operation_id, &en, &zh)));
                }
                if let Some(skill) = self.skill_named(name) {
                    let mut input =
                        vec![json!({"type":"skill","name":skill.name,"path":skill.path})];
                    if !args.is_empty() {
                        input.push(json!({"type":"text","text":args}));
                    }
                    return Ok(Some(self.start_turn(operation_id, input)?));
                }
                Ok(None)
            }
        }
    }

    fn local_command_reply(&self, name: &str, operation_id: &str, en: &str, zh: &str) -> Value {
        emit_scoped(
            &self.events,
            "codex",
            &self.session_id,
            Some(&self.native_id),
            Some(operation_id),
            "chat.item",
            json!({"parts":[{"type":"text","text":en,"status":"complete", "data":{"localizedText":{"en":en,"zh-CN":zh}}}],"command":name}),
            Some(&self.worker_token),
        );
        emit_scoped(
            &self.events,
            "codex",
            &self.session_id,
            Some(&self.native_id),
            Some(operation_id),
            "chat.turn.completed",
            json!({"command":name}),
            Some(&self.worker_token),
        );
        json!({"turnId":operation_id})
    }

    fn skill_named(&self, name: &str) -> Option<CodexSkill> {
        self.ui.lock().ok().and_then(|state| {
            state
                .skills
                .iter()
                .find(|skill| skill.name.eq_ignore_ascii_case(name))
                .cloned()
        })
    }

    fn setting_command(&mut self, name: &str, args: &str, operation_id: &str) -> Value {
        emit_scoped(
            &self.events,
            "codex",
            &self.session_id,
            Some(&self.native_id),
            Some(operation_id),
            "chat.turn.started",
            json!({"command":name}),
            Some(&self.worker_token),
        );
        let result = match name {
            "model" if args.is_empty() || matches!(args, "?" | "status") => Ok(format!(
                "Model: {}",
                self.current_setting("model")
                    .unwrap_or_else(|| "unavailable".to_owned())
            )),
            "model" if args.split_whitespace().count() == 1 => {
                self.apply_option("model", args).map(|_| {
                    format!(
                        "Model: {}",
                        self.current_setting("model")
                            .unwrap_or_else(|| args.to_owned())
                    )
                })
            }
            "model" => Err(ProviderError::new(
                "invalid_command",
                "Usage: /model [model-id]",
            )),
            "plan" if matches!(args, "?" | "status") => Ok(format!(
                "Mode: {}",
                self.current_setting("collaboration")
                    .unwrap_or_else(|| "unavailable".to_owned())
            )),
            "plan" => {
                let mode = match args {
                    "" | "on" | "plan" => Ok("plan"),
                    "off" | "default" => Ok("default"),
                    _ => Err(ProviderError::new(
                        "invalid_command",
                        "Usage: /plan [on|off|status]",
                    )),
                };
                mode.and_then(|mode| {
                    self.apply_option("collaboration", mode).map(|_| {
                        format!(
                            "Mode: {}",
                            self.current_setting("collaboration")
                                .unwrap_or_else(|| mode.to_owned())
                        )
                    })
                })
            }
            "approvals" | "sandbox" => {
                let option_id = if name == "approvals" {
                    "mode"
                } else {
                    "sandbox"
                };
                let label = if name == "approvals" {
                    "Approval policy"
                } else {
                    "Sandbox"
                };
                if args.is_empty() || matches!(args, "?" | "status") {
                    Ok(format!(
                        "{label}: {}",
                        self.current_setting(option_id)
                            .unwrap_or_else(|| "unavailable".to_owned())
                    ))
                } else {
                    self.apply_option(option_id, args).map(|_| {
                        format!(
                            "{label}: {}",
                            self.current_setting(option_id)
                                .unwrap_or_else(|| "unavailable".to_owned())
                        )
                    })
                }
            }
            _ => unreachable!(),
        };
        match result {
            Ok(text) => emit_scoped(
                &self.events,
                "codex",
                &self.session_id,
                Some(&self.native_id),
                Some(operation_id),
                "chat.item",
                json!({"parts":[{"type":"text","text":text,"status":"complete","data":{"localizedText":{"en":text,"zh-CN":codex_setting_text_zh(name, &text)}}}],"command":name}),
                Some(&self.worker_token),
            ),
            Err(error) => emit_scoped(
                &self.events,
                "codex",
                &self.session_id,
                Some(&self.native_id),
                Some(operation_id),
                "chat.error",
                json!({"code":error.code,"message":error.message,"details":error.details,"command":name}),
                Some(&self.worker_token),
            ),
        }
        emit_scoped(
            &self.events,
            "codex",
            &self.session_id,
            Some(&self.native_id),
            Some(operation_id),
            "chat.turn.completed",
            json!({"command":name}),
            Some(&self.worker_token),
        );
        json!({"turnId":operation_id})
    }

    fn current_setting(&self, option_id: &str) -> Option<String> {
        self.ui
            .lock()
            .ok()
            .and_then(|state| option_value(Some(&state), option_id))
    }

    fn apply_option(&mut self, option_id: &str, value: &str) -> Result<Value, ProviderError> {
        // Codex confirms a change with a settings notification. Re-selecting the
        // current value changes nothing, so it would never be confirmed.
        if self.current_setting(option_id).as_deref() == Some(value) {
            return Ok(self.ui_state());
        }
        let current = self.ui.lock().ok().map(|state| state.clone());
        let params = codex_settings_params(option_id, &self.native_id, value, current.as_ref())
            .ok_or_else(|| {
                ProviderError::new(
                    "option_unknown",
                    format!("Codex has no live option {option_id}"),
                )
            })?;
        let generation = current
            .as_ref()
            .map(|state| state.settings_generation)
            .unwrap_or(0);
        let response = codex_request(&self.process, "thread/settings/update", params.clone())?;
        // Native 0.159.1 returns {} and confirms through a notification. Some
        // versions return threadSettings directly. Neither thread/read nor an
        // empty success response is evidence that an unknown field was applied.
        if let Some(settings) = response.get("threadSettings") {
            if let Ok(mut state) = self.ui.lock() {
                adopt_codex_settings(&mut state, settings);
            }
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let confirmed = self.ui.lock().ok().is_some_and(|state| {
                state.settings_generation > generation
                    && codex_settings_confirmed(&state.status.thread_settings, &params)
            });
            if confirmed {
                break;
            }
            if Instant::now() >= deadline || !self.process.is_alive() {
                return Err(ProviderError::new("provider_settings_unconfirmed", "Codex did not confirm the requested setting. This CLI may not support it; reconnect to read native settings. / Codex 未确认此设置，当前版本可能不支持；请重新连接以读取原生设置。"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        emit_chat_ui(
            &self.events,
            &self.session_id,
            Some(&self.native_id),
            &self.ui,
            &self.worker_token,
        );
        Ok(self.ui_state())
    }
}

const CODEX_SLASH_COMMANDS: &[(&str, &str)] = &[
    ("compact", "Compact the conversation context"),
    ("review", "Review uncommitted changes"),
    ("status", "Show current session status"),
    ("diff", "Show the local git diff"),
    ("init", "Create or update AGENTS.md"),
    ("mcp", "Show MCP servers"),
    ("skills", "List available skills"),
    ("plan", "Switch to plan mode"),
    ("model", "Switch model"),
    ("approvals", "Change the approval policy"),
    ("sandbox", "Change the sandbox"),
    ("usage", "Show token usage"),
    ("memory", "Show memory"),
    ("undo", "Undo the last turn"),
    ("help", "Show slash command help"),
];

#[derive(Clone, Default)]
struct CodexUiState {
    options_refresh: Arc<std::sync::atomic::AtomicBool>,
    browser_activity: super::browser_activity::BrowserActivityTracker,
    options: Vec<Value>,
    commands: Vec<Value>,
    skills: Vec<CodexSkill>,
    catalog: Value,
    status: CodexStatusState,
    settings_generation: u64,
    skills_error: Option<String>,
    options_error: Option<ProviderError>,
    // Proposed edits are scoped by native thread, turn and item; bounded per connection.
    proposed_edits: HashMap<(String, String, String), CodexEditPreview>,
    plan_candidate: Option<CodexPlanCandidate>,
    pending_plan: Option<CodexPlanApproval>,
    retiring: bool,
    background_tasks: Vec<ChatBackgroundTask>,
    background_candidates: HashMap<String, CodexBackgroundCandidate>,
    background_revision: u64,
    background_terminal_items: VecDeque<(String, String)>,
    // Late native items retain their public turn after a successor starts.
    recent_turn_ids: VecDeque<(String, String)>,
    /// One non-blocking notice about this CLI's limits (older app-server).
    notice: Option<Value>,
}

/// A native Codex `plan` item held until its turn ends. The plan approval
/// card owns the Markdown when the turn completes in plan mode; every other
/// ending (interrupted, failed, default mode, a stale turn, or a new turn
/// without a completion) still has to reach the transcript, so the text is
/// kept until ownership is decided.
#[derive(Clone)]
struct CodexPlanCandidate {
    turn_id: String,
    item_id: Option<String>,
    text: String,
}

#[derive(Clone)]
enum CodexEditPreview {
    Available(Value),
    Unavailable(String),
}

impl CodexPlanCandidate {
    fn into_approval(self) -> CodexPlanApproval {
        CodexPlanApproval {
            id: format!("plan:{}", self.turn_id),
            turn_id: self.turn_id,
            plan: self.text,
            action: None,
        }
    }
}

#[derive(Clone)]
struct CodexPlanApproval {
    id: String,
    turn_id: String,
    plan: String,
    action: Option<String>,
}

fn codex_plan_payload(plan: &CodexPlanApproval) -> Value {
    json!({"approvalId":plan.id,"interaction":"plan","runtimeOwned":true,"plan":plan.plan,"submittable":true,"waitingForPrompt":plan.action.as_deref()==Some("request_changes"),"choices":[]})
}


fn codex_background_task(row: &Value) -> Result<ChatBackgroundTask, ProviderError> {
    let (Some(process_id), Some(command), Some(item_id)) = (
        row.get("processId").and_then(Value::as_str),
        row.get("command").and_then(Value::as_str),
        row.get("itemId").and_then(Value::as_str),
    ) else {
        return Err(ProviderError::new(
            "provider_protocol",
            "Codex returned a malformed background terminal",
        ));
    };
    if process_id.is_empty() || command.is_empty() || item_id.is_empty() {
        return Err(ProviderError::new(
            "provider_protocol",
            "Codex returned an empty background terminal identity",
        ));
    }
    Ok(ChatBackgroundTask {
        id: process_id.to_owned(),
        title: command.to_owned(),
        command: Some(command.to_owned()),
        status: "running".into(),
        started_at: None,
        ended_at: None,
        can_stop: true,
        tool_id: Some(item_id.to_owned()),
    })
}

#[derive(Default)]
struct CodexBackgroundPages {
    cursor: Option<String>,
    seen_cursors: HashSet<String>,
    seen_tasks: HashSet<String>,
    tasks: Vec<ChatBackgroundTask>,
    count: usize,
}

impl CodexBackgroundPages {
    /// Returns true only after a complete native snapshot has been validated.
    /// Keeping partial rows here prevents a malformed/cyclic response from
    /// reconciling the visible state.
    fn push(&mut self, response: &Value) -> Result<bool, ProviderError> {
        self.count += 1;
        let rows = response.get("data").and_then(Value::as_array).ok_or_else(|| {
            ProviderError::new(
                "provider_protocol",
                "Codex returned no background terminal data",
            )
        })?;
        for row in rows {
            let task = codex_background_task(row)?;
            if self.seen_tasks.insert(task.id.clone()) {
                self.tasks.push(task);
            }
        }
        let next = match response.get("nextCursor") {
            None | Some(Value::Null) => None,
            Some(Value::String(cursor)) if !cursor.is_empty() => Some(cursor.clone()),
            Some(_) => {
                return Err(ProviderError::new(
                    "provider_protocol",
                    "Codex returned a malformed background terminal cursor",
                ))
            }
        };
        let Some(next) = next else {
            return Ok(true);
        };
        if self.count >= 100 {
            return Err(ProviderError::new(
                "provider_protocol",
                "Codex background terminal pagination exceeded 100 pages",
            ));
        }
        if !self.seen_cursors.insert(next.clone()) {
            return Err(ProviderError::new(
                "provider_protocol",
                "Codex repeated a background terminal cursor",
            ));
        }
        self.cursor = Some(next);
        Ok(false)
    }
}

#[derive(Clone)]
struct CodexBackgroundCandidate {
    id: String,
    title: String,
    command: String,
    tool_id: String,
    started_at: String,
}


#[derive(Clone, Default)]
struct CodexStatusState {
    /// The inner thread object returned by thread/start, thread/resume, or
    /// thread/read. Keeping this separate from the outer response preserves
    /// session metadata that app-server returns alongside `thread`.
    thread: Value,
    /// Outer thread/start or thread/resume response. It carries permissions,
    /// loaded AGENTS.md paths, and service metadata.
    thread_response: Value,
    thread_settings: Value,
    account: Value,
    rate_limits: Value,
    token_usage: Value,
    /// Whether the asynchronous account/read request has completed. A
    /// missing account before this flips is a loading state, not an auth
    /// failure.
    account_loaded: bool,
    account_error: Option<String>,
    /// Whether a rate-limit read or native update has completed. An empty
    /// rate-limit list before this flips is still loading, not unavailable.
    rate_limits_loaded: bool,
    /// When the app-server supplied the retained official rate-limit snapshot.
    rate_limits_observed_at: Option<String>,
    rate_limits_error: Option<String>,
}

struct CodexStatusCommand<'a> {
    operation_id: &'a str,
    command: &'a str,
    worker_token: &'a str,
}

#[derive(Clone)]
struct CodexSkill {
    name: String,
    path: String,
}

impl CodexUiState {
    fn wire(&self) -> Value {
        let mut wire = json!({"options":self.options.clone(),"commands":self.commands.clone(),"inputCapabilities":{"images":true,"steer":"native","readOnlyCommands":CODEX_READ_ONLY_COMMANDS}});
        wire["backgroundTasks"] = json!(self.background_tasks);
        if let Some(error) = &self.options_error {
            wire["loadState"] = json!("error");
            wire["error"] = json!({"code":error.code,"message":error.message});
        }
        if let Some(notice) = &self.notice {
            wire["notice"] = notice.clone();
        }
        wire
    }


    fn begin_turn(&mut self) -> bool {
        let before = self.background_tasks.len();
        let finished = self.background_tasks.iter().filter(|task| task.status != "running")
            .filter_map(|task| task.tool_id.as_ref().map(|tool| (task.id.clone(), tool.clone()))).collect::<Vec<_>>();
        for (process, tool) in finished { self.remember_background_terminal(&process, &tool); }
        self.background_tasks.retain(|task| task.status == "running");
        let had_candidates = !self.background_candidates.is_empty();
        self.background_candidates.clear();
        let changed = before != self.background_tasks.len();
        if changed || had_candidates { self.background_revision = self.background_revision.saturating_add(1); }
        changed
    }

    fn remember_background_terminal(&mut self, process_id: &str, tool_id: &str) {
        let identity = (process_id.to_owned(), tool_id.to_owned());
        if self.background_terminal_items.contains(&identity) { return; }
        if self.background_terminal_items.len() >= 512 { self.background_terminal_items.pop_front(); }
        self.background_terminal_items.push_back(identity);
    }

    fn observe_command_item(&mut self, item: &Value, completed_event: bool) -> bool {
        if item.get("type").and_then(Value::as_str) != Some("commandExecution") {
            return false;
        }
        let (Some(process_id), Some(tool_id)) = (
            item.get("processId").and_then(Value::as_str),
            item.get("id").and_then(Value::as_str),
        ) else {
            return false;
        };
        if process_id.trim().is_empty() || tool_id.trim().is_empty() { return false; }
        let status = item.get("status").and_then(Value::as_str).unwrap_or("inProgress");
        if !completed_event || status == "inProgress" {
            if self.background_terminal_items.iter().any(|(process, tool)| process == process_id && tool == tool_id) { return false; }
            let Some(command) = item.get("command").and_then(Value::as_str).filter(|command| !command.trim().is_empty()) else { return false; };
            let inserted = !self.background_candidates.contains_key(process_id);
            self.background_candidates.entry(process_id.to_owned()).or_insert_with(|| {
                CodexBackgroundCandidate {
                    id: process_id.to_owned(),
                    title: command.to_owned(),
                    command: command.to_owned(),
                    tool_id: tool_id.to_owned(),
                    started_at: Utc::now().to_rfc3339(),
                }
            });
            if inserted { self.background_revision = self.background_revision.saturating_add(1); }
            if !completed_event || status == "inProgress" {
                return false;
            }
        }
        // Even an untracked completion fences a list already in flight. Its
        // item identity also prevents a later stale snapshot from re-adding it.
        self.remember_background_terminal(process_id, tool_id);
        self.background_revision = self.background_revision.saturating_add(1);
        if self.background_candidates.remove(process_id).is_some() {
            self.background_revision = self.background_revision.saturating_add(1);
        }
        let Some(task) = self.background_tasks.iter_mut().find(|task| task.id == process_id) else {
            return false;
        };
        let next = match status {
            "failed" => "failed",
            "declined" => "stopped",
            _ => "completed",
        };
        if task.status == next || matches!(task.status.as_str(), "failed" | "stopped") {
            return false;
        }
        task.status = next.into();
        task.can_stop = false;
        task.ended_at = Some(Utc::now().to_rfc3339());
        self.background_revision = self.background_revision.saturating_add(1);
        true
    }

    fn promote_background_candidates(&mut self) -> bool {
        let candidates = std::mem::take(&mut self.background_candidates);
        let mut changed = false;
        for candidate in candidates.into_values() {
            if self.background_tasks.iter().any(|task| task.id == candidate.id) {
                continue;
            }
            self.background_tasks.push(ChatBackgroundTask {
                id: candidate.id,
                title: candidate.title,
                command: Some(candidate.command),
                status: "running".into(),
                started_at: Some(candidate.started_at),
                ended_at: None,
                can_stop: true,
                tool_id: Some(candidate.tool_id),
            });
            changed = true;
        }
        if changed { self.background_revision = self.background_revision.saturating_add(1); }
        changed
    }

    fn reconcile_native_background_tasks(&mut self, expected_revision: u64, native: Vec<ChatBackgroundTask>) {
        if self.background_revision != expected_revision {
            return;
        }
        let now = Utc::now().to_rfc3339();
        let live = native.iter().map(|task| task.id.as_str()).collect::<HashSet<_>>();
        for task in &mut self.background_tasks {
            if task.status == "running" && !live.contains(task.id.as_str()) {
                task.status = "completed".into();
                task.can_stop = false;
                task.ended_at = Some(now.clone());
            }
        }
        for task in native {
            if self.background_terminal_items.iter().any(|(process, tool)| process == &task.id && task.tool_id.as_deref() == Some(tool.as_str())) { continue; }
            if let Some(existing) = self.background_tasks.iter_mut().find(|item| item.id == task.id) {
                if existing.status != "running" {
                    continue;
                }
                let started_at = existing.started_at.clone();
                *existing = task;
                existing.started_at = started_at.or(existing.started_at.take());
            } else {
                let mut task = task;
                task.started_at.get_or_insert_with(|| now.clone());
                self.background_tasks.push(task);
            }
        }
        self.background_revision = self.background_revision.saturating_add(1);
    }
}

fn parse_slash(text: &str) -> Option<(&str, &str)> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix('/')?;
    if rest.is_empty() || rest.starts_with('/') {
        return None;
    }
    match rest.split_once(char::is_whitespace) {
        Some((name, args)) => Some((name, args.trim())),
        None => Some((rest, "")),
    }
}

/// Commands Codex Chat answers from its own state, never the model, and that change nothing (#82): they may run
/// while a turn is live. `/init` and `/undo` also only reply with guidance here, but stay with the turn as the
/// write commands they are.
const CODEX_READ_ONLY_COMMANDS: &[&str] = &["status", "usage", "help", "skills", "mcp", "memory", "diff"];

/// The answer to a read-only command, as `chat.command` returns it: `text`, with a `status` report for /status and
/// /usage, or `localizedText` for the others.
fn codex_read_only_reply(
    text: &str,
    native_id: &str,
    cwd: &str,
    ui: Option<&CodexUiState>,
    active_turn: Option<&ActiveCodexTurn>,
) -> Option<Value> {
    let (name, args) = parse_slash(text.trim())?;
    if !args.is_empty() || !CODEX_READ_ONLY_COMMANDS.contains(&name) {
        return None;
    }
    Some(if matches!(name, "status" | "usage") {
        let mut status = codex_status_report(native_id, cwd, ui, active_turn);
        status["kind"] = json!(name);
        json!({"command":name,"text":codex_status_text_from_report(&status),"status":status})
    } else {
        let (en, zh) = codex_local_command_text(name, ui);
        json!({"command":name,"text":en,"localizedText":{"en":en,"zh-CN":zh}})
    })
}

fn is_codex_local_command(name: &str) -> bool {
    matches!(
        name,
        "diff" | "init" | "mcp" | "skills" | "memory" | "undo" | "help"
    )
}

/// True for slash commands that `dispatch_slash` answers inside ThreadTerm without
/// starting a native turn: the local commands plus the setting and status
/// commands. `/compact`, `/review` and skills start a native turn and are false.
/// History refresh uses this so such a row never fences native turns (#52).
pub(crate) fn codex_slash_starts_no_native_turn(text: &str) -> bool {
    parse_slash(text).is_some_and(|(name, _)| {
        is_codex_local_command(name)
            || matches!(name, "model" | "plan" | "approvals" | "sandbox" | "status" | "usage")
    })
}

fn codex_setting_text_zh(name: &str, text: &str) -> String {
    let label = match name {
        "model" => "模型",
        "plan" => "协作模式",
        "approvals" => "审批策略",
        "sandbox" => "沙箱",
        _ => return text.to_owned(),
    };
    format!(
        "{label}：{}",
        text.split_once(": ")
            .map(|(_, value)| value)
            .unwrap_or(text)
    )
}

fn codex_local_command_text(name: &str, ui: Option<&CodexUiState>) -> (String, String) {
    match name {
        "help" => {
            let commands = ui.map(|state| &state.commands).into_iter().flatten()
                .filter_map(|command| command.get("name").and_then(Value::as_str))
                .map(|name| format!("/{name}")).collect::<Vec<_>>().join("  ");
            (format!("Chat commands: {commands}\n/approvals [on-request|never]; /sandbox [read-only|workspace-write|danger-full-access]. /diff, /init, /mcp, /memory and /undo provide local guidance; use Codex Terminal for these actions."),
             format!("聊天命令：{commands}\n/approvals [on-request|never]；/sandbox [read-only|workspace-write|danger-full-access]。/diff、/init、/mcp、/memory 和 /undo 显示本地说明；请在 Codex 终端中执行这些操作。"))
        }
        "skills" => {
            if let Some(error) = ui.and_then(|state| state.skills_error.as_ref()) {
                return (format!("Skills could not be loaded: {error}"), format!("无法读取技能：{error}"));
            }
            let skills = ui.map(|state| &state.skills).into_iter().flatten()
                .map(|skill| format!("/{} — {}", skill.name, skill.path)).collect::<Vec<_>>().join("\n");
            if skills.is_empty() {
                ("No enabled native skills were found for this project.".to_owned(), "此项目未发现已启用的原生技能。".to_owned())
            } else {
                (format!("Native skills (select /name to invoke):\n{skills}"), format!("原生技能（选择 /技能名 执行）：\n{skills}"))
            }
        }
        _ => (format!("/{name} is not implemented in Chat. Use Codex Terminal for this action. No model prompt or workspace change was submitted."),
              format!("聊天模式尚未实现 /{name}。请在 Codex 终端中执行此操作。未向模型发送提示词，也未修改工作区。")),
    }
}

fn codex_missing_thread_error(native_id: &str, error: ProviderError) -> ProviderError {
    // Match only native read's exact missing-thread replies for a valid Codex
    // UUID. A generic "not found" can describe a cwd, executable, or auth file.
    let missing = [
        format!("thread not loaded: {native_id}"),
        format!("thread not found: {native_id}"),
        format!("no rollout found for thread id {native_id}"),
    ];
    if super::common::is_uuid(native_id)
        && error.code == "provider_error"
        && error.details.as_ref().and_then(|details| details.get("code")).and_then(Value::as_i64) == Some(-32600)
        && missing.iter().any(|message| message == &error.message)
    {
        ProviderError::new("native_thread_missing", error.message).with_details(
            json!({"nativeId":native_id,"nativeError":error.details}),
        )
    } else {
        error
    }
}

fn codex_protocol_error(method: &str, error: ProviderError) -> ProviderError {
    let code = error
        .details
        .as_ref()
        .and_then(|details| details.get("code"))
        .and_then(Value::as_i64);
    if code == Some(-32601)
        || (code == Some(-32600)
            && error.message.contains("unknown variant")
            && error.message.contains(&format!("`{method}`")))
    {
        let (en, zh) = match method {
            "thread/inject_items" => ("a new terminal session cannot be saved for later resume", "无法保存新的终端会话以供稍后恢复"),
            "thread/read" => ("saved chat history cannot be displayed", "无法显示已保存的对话记录"),
            "thread/settings/update" => ("chat settings cannot be changed", "无法更改对话设置"),
            _ => ("this action is unavailable", "无法使用此操作"),
        };
        ProviderError::new("provider_method_unsupported", format!("Your Codex CLI is older than ThreadTerm expects: {en}. Update Codex (for example npm install -g @openai/codex), then restart ThreadTerm. / 当前 Codex CLI 版本低于 ThreadTerm 所需版本：{zh}。请更新 Codex（例如 npm install -g @openai/codex），然后重启 ThreadTerm。"))
            .with_details(json!({"method":method,"nativeError":error.details}))
    } else {
        error
    }
}

fn codex_request(
    process: &JsonLineProcess,
    method: &str,
    params: Value,
) -> Result<Value, ProviderError> {
    process
        .request(method, params)
        .map_err(|error| codex_protocol_error(method, error))
}

/// Fork through a separate app-server connection. The foreground `CodexChat`
/// owns its process and is intentionally not involved: a failed fork cannot
/// disturb its stream, approval state, or native thread binding.
fn codex_fork_native_thread(
    adapter: &CodexAdapter,
    source_thread_id: &str,
    last_turn_id: Option<&str>,
) -> Result<String, ProviderError> {
    let process = adapter.temporary_process()?;
    let response = codex_request(
        &process,
        "thread/fork",
        codex_fork_params(source_thread_id, last_turn_id),
    )?;
    let thread = response.get("thread").unwrap_or(&response);
    let forked_id = thread.get("id").and_then(Value::as_str).ok_or_else(|| {
        ProviderError::new(
            "provider_protocol",
            "Codex thread/fork returned no thread id",
        )
    })?;
    validate_native_id(forked_id)?;
    if forked_id == source_thread_id {
        return Err(ProviderError::new(
            "provider_protocol",
            "Codex thread/fork returned the source thread id",
        ));
    }
    Ok(forked_id.to_owned())
}

fn codex_fork_params(source_thread_id: &str, last_turn_id: Option<&str>) -> Value {
    json!({"threadId":source_thread_id,"lastTurnId":last_turn_id})
}

fn adopt_codex_settings(state: &mut CodexUiState, settings: &Value) {
    merge_json_values(&mut state.status.thread_settings, settings);
    // Start/resume uses reasoningEffort; live settings use effort. Keep only
    // the latest value so an older alias cannot mask a confirmed native change.
    if let Some(effort) = settings.get("effort").or_else(|| settings.get("reasoningEffort")) {
        if let Some(merged) = state.status.thread_settings.as_object_mut() {
            merged.insert("effort".into(), effort.clone());
            merged.remove("reasoningEffort");
        }
    }
    state.options = codex_options_from_catalog(&state.catalog, &state.status.thread_settings);
    state.settings_generation = state.settings_generation.wrapping_add(1);
}

fn codex_settings_confirmed(settings: &Value, requested: &Value) -> bool {
    requested.as_object().is_some_and(|fields| {
        fields.iter().all(|(key, value)| match key.as_str() {
            "threadId" => true,
            // Native collaboration settings include generated developer instructions.
            "collaborationMode" => settings.pointer("/collaborationMode/mode") == value.get("mode"),
            // Clearing Fast is reported as Codex's own "default" tier (0.161), not null.
            "serviceTier" if value.is_null() => settings
                .get(key)
                .is_none_or(|tier| tier.is_null() || tier.as_str() == Some("default")),
            "sandboxPolicy" => value.as_object().is_some_and(|fields| {
                fields.iter().all(|(field, expected)| {
                    settings.get(key).and_then(|policy| policy.get(field)) == Some(expected)
                })
            }),
            _ => settings.get(key) == Some(value),
        })
    })
}

fn turn_input_for(text: &str, ui: Option<&CodexUiState>) -> Result<Vec<Value>, ProviderError> {
    if let Some((name, args)) = parse_slash(text) {
        if CODEX_SLASH_COMMANDS
            .iter()
            .any(|(command, _)| *command == name)
        {
            return Err(ProviderError::new("invalid_command", format!("/{name} must be handled as a Chat command, not a model prompt. / /{name} 必须作为聊天命令处理，不能作为模型提示词发送。")));
        }
        if let Some(skill) = ui.and_then(|state| {
            state
                .skills
                .iter()
                .find(|skill| skill.name.eq_ignore_ascii_case(name))
        }) {
            let mut input = vec![json!({"type":"skill","name":skill.name,"path":skill.path})];
            if !args.is_empty() {
                input.push(json!({"type":"text","text":args}));
            }
            return Ok(input);
        }
    }
    Ok(vec![json!({"type":"text","text":text})])
}

fn native_image_inputs(images: &[String]) -> Vec<Value> {
    images
        .iter()
        .map(|url| json!({"type":"image","url":url}))
        .collect()
}

// Verified against Codex 0.159.1. Confirm the canonical settings notification
// after every update: native deserialization can silently ignore unknown fields.
fn codex_settings_params(
    option_id: &str,
    thread_id: &str,
    value: &str,
    ui: Option<&CodexUiState>,
) -> Option<Value> {
    match option_id {
        "model" => {
            let mut params = json!({"threadId":thread_id,"model":value});
            if let Some(effort) = effort_for_model(ui, value) {
                params["effort"] = json!(effort);
            }
            if let Some(state) = ui {
                if let Some(tier) = state.status.thread_settings["serviceTier"].as_str().filter(|tier| *tier != "default") {
                    if codex_catalog_model(&state.catalog, value)
                        .is_some_and(|model| !codex_model_tiers(model).any(|(id, _)| id == tier))
                    {
                        params["serviceTier"] = Value::Null;
                    }
                }
            }
            Some(params)
        }
        "thinking" => Some(json!({"threadId":thread_id,"effort":value})),
        "collaboration" if matches!(value, "default" | "plan") => {
            let model = option_value(ui, "model")?;
            let mut settings =
                json!({"model":model,"reasoning_effort":null,"developer_instructions":null});
            if let Some(effort) = option_value(ui, "thinking") {
                settings["reasoning_effort"] = json!(effort);
            }
            Some(json!({
                "threadId":thread_id,
                "collaborationMode":{"mode":value,"settings":settings}
            }))
        }
        "mode" if matches!(value, "on-request" | "never") => {
            Some(json!({"threadId":thread_id,"approvalPolicy":value}))
        }
        "sandbox" => {
            let policy = match value {
                "read-only" => json!({"type":"readOnly","networkAccess":false}),
                "workspace-write" => {
                    json!({"type":"workspaceWrite","networkAccess":false,"writableRoots":[]})
                }
                "danger-full-access" => json!({"type":"dangerFullAccess"}),
                _ => return None,
            };
            Some(json!({"threadId":thread_id,"sandboxPolicy":policy}))
        }
        "fast" => {
            let fast_tier = codex_fast_tier(ui)?;
            let tier = if value == "true" {
                json!(fast_tier)
            } else {
                Value::Null
            };
            Some(json!({"threadId":thread_id,"serviceTier":tier}))
        }
        "speed" => {
            let tier = if value == "default" {
                Value::Null
            } else if codex_service_tiers(ui).iter().any(|tier| tier == value) {
                json!(value)
            } else {
                return None;
            };
            Some(json!({"threadId":thread_id,"serviceTier":tier}))
        }
        "reviewer" if matches!(value, "user" | "auto_review" | "guardian_subagent") => {
            Some(json!({"threadId":thread_id,"approvalsReviewer":value}))
        }
        _ => None,
    }
}

/// The model's selectable non-default service tier, when the catalog lists one.
fn codex_fast_tier(ui: Option<&CodexUiState>) -> Option<String> {
    codex_service_tiers(ui).into_iter().next()
}

fn codex_catalog_model<'a>(catalog: &'a Value, model: &str) -> Option<&'a Value> {
    catalog["data"].as_array()?.iter().find(|entry| entry["id"] == model)
}

/// Non-default service tiers in the order supplied by the model catalogue.
fn codex_model_tiers(model: &Value) -> impl Iterator<Item = (&str, &Value)> {
    let default = model["defaultServiceTier"].as_str();
    model["serviceTiers"].as_array().into_iter().flatten().filter_map(move |tier| {
        let id = tier["id"].as_str().filter(|id| !id.is_empty() && *id != "default")?;
        (Some(id) != default).then_some((id, tier))
    })
}

fn codex_service_tiers(ui: Option<&CodexUiState>) -> Vec<String> {
    let Some(state) = ui else { return Vec::new() };
    let Some(model) = option_value(Some(state), "model") else { return Vec::new() };
    codex_catalog_model(&state.catalog, &model).into_iter()
        .flat_map(codex_model_tiers).map(|(id, _)| id.to_owned()).collect()
}

fn option_value(ui: Option<&CodexUiState>, id: &str) -> Option<String> {
    ui.and_then(|state| {
        state
            .options
            .iter()
            .find(|option| option.get("id").and_then(Value::as_str) == Some(id))
            .and_then(|option| option.get("value").and_then(Value::as_str))
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
    })
}

fn codex_status_report(
    native_id: &str,
    cwd: &str,
    ui: Option<&CodexUiState>,
    active_turn: Option<&ActiveCodexTurn>,
) -> Value {
    let status = ui.map(|state| &state.status);
    let thread = status.map(|state| &state.thread).unwrap_or(&Value::Null);
    let response = status
        .map(|state| &state.thread_response)
        .unwrap_or(&Value::Null);
    let settings = status
        .map(|state| &state.thread_settings)
        .unwrap_or(&Value::Null);
    let model = option_value(ui, "model")
        .or_else(|| first_string(&[thread, response, settings], &["model"]))
        .unwrap_or_else(|| "unavailable".to_owned());
    let reasoning_effort = option_value(ui, "thinking")
        .or_else(|| {
            first_string(
                &[thread, response, settings],
                &["reasoningEffort", "effort", "reasoning_effort"],
            )
        })
        .unwrap_or_else(|| "unavailable".to_owned());
    let mode = option_value(ui, "collaboration")
        .or_else(|| {
            settings
                .pointer("/collaborationMode/mode")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        })
        .or_else(|| {
            thread
                .pointer("/collaborationMode/mode")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| "default".to_owned());
    let directory =
        first_string(&[thread, response, settings], &["cwd"]).unwrap_or_else(|| cwd.to_owned());
    let thread_name = first_string(&[thread, response], &["name", "threadName"]);
    let session_id = first_string(&[thread, response], &["sessionId"]);
    let cli_version = first_string(&[thread, response], &["cliVersion"]);
    let summary = first_string(&[settings, thread, response], &["summary"])
        .unwrap_or_else(|| "auto".to_owned());
    let approval_policy = first_value(&[settings, response], &["approvalPolicy"]);
    let approvals_reviewer = first_value(&[settings, response], &["approvalsReviewer"]);
    let sandbox = first_value(&[settings, response], &["sandboxPolicy", "sandbox"]);
    let active_profile = first_value(&[settings, response], &["activePermissionProfile"]);
    let instruction_sources = first_value(&[response, thread], &["instructionSources"])
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    let account = status
        .and_then(|state| state.account.get("account"))
        .filter(|value| !value.is_null())
        .cloned();
    let account_type = account
        .as_ref()
        .and_then(|value| value.get("type"))
        .and_then(Value::as_str);
    let account_loaded = status.map(|state| state.account_loaded).unwrap_or(false);
    let requires_openai_auth = status
        .filter(|state| state.account_loaded)
        .and_then(|state| state.account.get("requiresOpenaiAuth"))
        .and_then(Value::as_bool);
    let token_usage = status
        .map(|state| &state.token_usage)
        .unwrap_or(&Value::Null);
    let context = codex_context_report(token_usage);
    let rate_limit_rows = status
        .map(|state| codex_rate_limit_rows(&state.rate_limits))
        .unwrap_or_default();
    let rate_limits_loaded = status
        .map(|state| state.rate_limits_loaded)
        .unwrap_or(false);
    let turn = active_turn
        .map(|turn| {
            json!({
                "state":"active",
                "id":turn.native_id.as_deref().unwrap_or(&turn.public_id),
                "operationId":turn.public_id
            })
        })
        .unwrap_or_else(|| json!({"state":"idle"}));
    let session_status = status
        .and_then(|state| state.thread.get("status"))
        .cloned()
        .unwrap_or_else(|| json!({"type":"idle"}));
    let mut warning_parts = Vec::new();
    if let Some(state) = status {
        if state.account_error.is_some() {
            warning_parts.push("account data unavailable");
        }
        if state.rate_limits_error.is_some() {
            warning_parts.push("rate-limit data unavailable");
        }
        if state
            .account
            .get("requiresOpenaiAuth")
            .and_then(Value::as_bool)
            == Some(true)
            && state.account_loaded
            && account_type.is_none()
        {
            warning_parts.push("OpenAI authentication required");
        }
    }
    if context
        .get("percentUsed")
        .and_then(Value::as_f64)
        .is_some_and(|percent| percent >= 85.0)
    {
        warning_parts.push("context window is nearing its limit");
    }
    if rate_limit_rows.iter().any(|row| {
        row.get("rateLimitReachedType")
            .is_some_and(|value| !value.is_null())
            || ["primary", "secondary"].iter().any(|key| {
                row.get(*key)
                    .and_then(|window| window.get("usedPercent"))
                    .and_then(Value::as_f64)
                    .is_some_and(|percent| percent >= 90.0)
            })
    }) {
        warning_parts.push("a usage limit is nearly exhausted");
    }
    let mut report = json!({
        "observedAt":status.and_then(|state| state.rate_limits_observed_at.as_deref()),
        "cliVersion":cli_version,
        "usageUrl":"https://chatgpt.com/codex/settings/usage",
        "model":model,
        "reasoningEffort":reasoning_effort,
        "summary":summary,
        "directory":directory,
        "approvalPolicy":approval_policy,
        "approvalsReviewer":approvals_reviewer,
        "sandbox":sandbox,
        "activePermissionProfile":active_profile,
        "instructionSources":instruction_sources,
        "account":account,
        "accountLoaded":account_loaded,
        "requiresOpenaiAuth":requires_openai_auth,
        "thread":{
            "id":native_id,
            "name":thread_name,
            "sessionId":session_id
        },
        "collaborationMode":mode,
        "session":{"id":session_id,"status":session_status},
        "turn":turn,
        "context":context,
        "rateLimits":rate_limit_rows,
        "rateLimitsLoaded":rate_limits_loaded,
    });
    if !warning_parts.is_empty() {
        report["warning"] = json!(warning_parts.join("; "));
    }
    report
}

#[cfg(test)]
fn codex_status_text(
    native_id: &str,
    cwd: &str,
    ui: Option<&CodexUiState>,
    active_turn: Option<&ActiveCodexTurn>,
) -> String {
    codex_status_text_from_report(&codex_status_report(native_id, cwd, ui, active_turn))
}

fn codex_status_text_from_report(report: &Value) -> String {
    let string = |path: &str, fallback: &str| {
        report
            .pointer(path)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .unwrap_or(fallback)
            .to_owned()
    };
    let turn = report
        .pointer("/turn/state")
        .and_then(Value::as_str)
        .unwrap_or("idle");
    let turn_id = report
        .pointer("/turn/id")
        .and_then(Value::as_str)
        .map(|value| format!(" ({value})"))
        .unwrap_or_default();
    let mut lines = vec!["Codex session status".to_owned()];
    if let Some(version) = report.get("cliVersion").and_then(Value::as_str) {
        lines.push(format!("CLI: {version}"));
    }
    lines.push(format!("Thread: {}", string("/thread/id", "unavailable")));
    if let Some(name) = report.pointer("/thread/name").and_then(Value::as_str) {
        lines.push(format!("Thread name: {name}"));
    }
    lines.push(format!(
        "Directory: {}",
        string("/directory", "unavailable")
    ));
    lines.push(format!("Model: {}", string("/model", "unavailable")));
    lines.push(format!(
        "Thinking: {}",
        string("/reasoningEffort", "unavailable")
    ));
    lines.push(format!("Mode: {}", string("/collaborationMode", "default")));
    if let Some(policy) = report
        .get("approvalPolicy")
        .filter(|value| !value.is_null())
    {
        lines.push(format!(
            "Approval policy: {}",
            policy
                .as_str()
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| policy.to_string())
        ));
    }
    if let Some(sandbox) = report.get("sandbox").filter(|value| !value.is_null()) {
        lines.push(format!("Sandbox: {sandbox}"));
    }
    lines.push(format!("Turn: {turn}{turn_id}"));
    if let Some(context) = report.get("context") {
        if let (Some(used), Some(window)) = (
            context.get("usedTokens").and_then(Value::as_u64),
            context.get("modelContextWindow").and_then(Value::as_u64),
        ) {
            lines.push(format!("Context: {used}/{window} tokens"));
        }
    }
    if let Some(warning) = report.get("warning").and_then(Value::as_str) {
        lines.push(format!("Warning: {warning}"));
    }
    lines.join("\n")
}

fn first_value(values: &[&Value], keys: &[&str]) -> Option<Value> {
    values.iter().find_map(|value| {
        keys.iter().find_map(|key| {
            value
                .get(*key)
                .filter(|candidate| !candidate.is_null())
                .cloned()
        })
    })
}

fn first_string(values: &[&Value], keys: &[&str]) -> Option<String> {
    first_value(values, keys).and_then(|value| value.as_str().map(ToOwned::to_owned))
}

fn codex_context_report(token_usage: &Value) -> Value {
    let last = token_usage.get("last").unwrap_or(&Value::Null);
    let used = last
        .get("totalTokens")
        .or_else(|| last.get("total_tokens"))
        .and_then(Value::as_u64)
        .or_else(|| {
            token_usage
                .get("total")
                .and_then(|total| total.get("totalTokens"))
                .and_then(Value::as_u64)
        });
    let window = token_usage
        .get("modelContextWindow")
        .and_then(Value::as_u64);
    let mut context = json!({});
    if let Some(used) = used {
        context["usedTokens"] = json!(used);
    }
    if let Some(window) = window {
        context["modelContextWindow"] = json!(window);
        if let Some(used) = used {
            context["remainingTokens"] = json!(window.saturating_sub(used));
            context["percentUsed"] = json!(context_percent(window, used));
        }
    }
    context
}

fn context_percent(window: u64, used: u64) -> f64 {
    if window <= 12_000 {
        return 0.0;
    }
    let remaining = window.saturating_sub(used) as f64;
    ((remaining / (window - 12_000) as f64) * 100.0).clamp(0.0, 100.0)
}

/// Normalizes Codex `thread/tokenUsage/updated` into the shared context-usage
/// shape. `usedTokens` is the last turn's total context footprint and
/// `windowTokens` is the model's context window.
fn codex_context_usage(token_usage: &Value) -> Option<Value> {
    let last = token_usage.get("last");
    let number = |value: Option<&Value>, keys: &[&str]| {
        keys.iter().find_map(|key| {
            value
                .and_then(|value| value.get(*key))
                .and_then(Value::as_u64)
        })
    };
    let used = number(last, &["totalTokens", "total_tokens"])
        .or_else(|| number(token_usage.get("total"), &["totalTokens", "total_tokens"]));
    let window = token_usage
        .get("modelContextWindow")
        .and_then(Value::as_u64)
        .filter(|window| *window > 0);
    let input = number(last, &["inputTokens", "input_tokens"]);
    let output = number(last, &["outputTokens", "output_tokens"]);
    let cache_read = number(last, &["cachedInputTokens", "cached_input_tokens"]);
    let cache_write = number(last, &["cacheWriteInputTokens", "cache_write_input_tokens"]);
    if used.is_none() && window.is_none() && input.is_none() && output.is_none() {
        return None;
    }
    let mut usage = serde_json::Map::new();
    if let Some(value) = used {
        usage.insert("usedTokens".into(), json!(value));
        usage.insert("totalTokens".into(), json!(value));
    }
    if let Some(value) = window {
        usage.insert("windowTokens".into(), json!(value));
    }
    if let (Some(used), Some(window)) = (used, window) {
        usage.insert("percent".into(), json!(percent_used(used, window)));
    }
    if let Some(value) = input.map(|input| input.saturating_sub(cache_read.unwrap_or(0))) {
        usage.insert("inputTokens".into(), json!(value));
    }
    if let Some(value) = output {
        usage.insert("outputTokens".into(), json!(value));
    }
    if let Some(value) = cache_read {
        usage.insert("cacheReadTokens".into(), json!(value));
    }
    if let Some(value) = cache_write {
        usage.insert("cacheWriteTokens".into(), json!(value));
    }
    Some(Value::Object(usage))
}

/// `tokenUsage.total` is cumulative session accounting. The footer only keeps
/// the native `last` turn breakdown.
fn codex_turn_usage(token_usage: &Value) -> Option<Value> {
    let last = token_usage.get("last")?.as_object()?;
    let mut usage = serde_json::Map::new();
    for (source, target) in [
        ("inputTokens", "inputTokens"),
        ("input_tokens", "inputTokens"),
        ("outputTokens", "outputTokens"),
        ("output_tokens", "outputTokens"),
        ("totalTokens", "totalTokens"),
        ("total_tokens", "totalTokens"),
        ("cachedInputTokens", "cacheReadTokens"),
        ("cached_input_tokens", "cacheReadTokens"),
        ("cacheWriteInputTokens", "cacheWriteTokens"),
        ("cache_write_input_tokens", "cacheWriteTokens"),
    ] {
        if let Some(value) = last.get(source).filter(|value| value.is_u64()) {
            usage.entry(target.to_owned()).or_insert_with(|| value.clone());
        }
    }
    (!usage.is_empty()).then_some(Value::Object(usage))
}

/// `tokenUsage.last` is a model-call delta. Most calls have an agent-message
/// id, but reasoning/tool-only calls do not. The cumulative output prefix
/// before `last` is stable across revisions of one call and advances for the
/// next call.
fn codex_usage_call_id(token_usage: &Value) -> Option<String> {
    let token = |value: Option<&Value>, camel: &str, snake: &str| value.and_then(|value| {
        value
            .get(camel)
            .or_else(|| value.get(snake))
            .and_then(Value::as_u64)
    });
    let total = token_usage.get("total");
    let last = token_usage.get("last");
    Some(format!("usage:{}:{}",
        token(total, "inputTokens", "input_tokens")?.saturating_sub(token(last, "inputTokens", "input_tokens")?),
        token(total, "outputTokens", "output_tokens")?.saturating_sub(token(last, "outputTokens", "output_tokens")?),
    ))
}

fn codex_rate_limit_rows(rate_limits: &Value) -> Vec<Value> {
    let mut rows = Vec::new();
    let mut ids = HashSet::new();
    if let Some(map) = rate_limits
        .get("rateLimitsByLimitId")
        .and_then(Value::as_object)
    {
        for (key, value) in map {
            if !value.is_object() {
                continue;
            }
            let mut row = value.clone();
            if row.get("limitId").and_then(Value::as_str).is_none() {
                row["limitId"] = json!(key);
            }
            let id = row
                .get("limitId")
                .and_then(Value::as_str)
                .unwrap_or(key)
                .to_owned();
            if ids.insert(id) {
                rows.push(row);
            }
        }
    }
    if let Some(row) = rate_limits.get("rateLimits") {
        if !row.is_object() {
            return rows;
        }
        let id = row
            .get("limitId")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_owned();
        if ids.insert(id) {
            rows.push(row.clone());
        }
    }
    rows
}

fn merge_json_values(base: &mut Value, update: &Value) {
    match (base, update) {
        (Value::Object(base), Value::Object(update)) => {
            for (key, value) in update {
                match base.get_mut(key) {
                    Some(existing) => merge_json_values(existing, value),
                    None => {
                        base.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (base, update) => *base = update.clone(),
    }
}

fn merge_status_runtime_data(target: &mut CodexStatusState, prior: &CodexStatusState) {
    if !prior.thread.is_null() {
        merge_json_values(&mut target.thread, &prior.thread);
    }
    if !prior.thread_settings.is_null() {
        merge_json_values(&mut target.thread_settings, &prior.thread_settings);
    }
    if !prior.account.is_null() {
        merge_json_values(&mut target.account, &prior.account);
    }
    if !prior.rate_limits.is_null() {
        merge_json_values(&mut target.rate_limits, &prior.rate_limits);
    }
    if !prior.token_usage.is_null() {
        merge_json_values(&mut target.token_usage, &prior.token_usage);
    }
    target.account_loaded |= prior.account_loaded;
    target.rate_limits_loaded |= prior.rate_limits_loaded;
    if target.rate_limits_observed_at.is_none() {
        target.rate_limits_observed_at = prior.rate_limits_observed_at.clone();
    }
    if target.account_error.is_none() {
        target.account_error = prior.account_error.clone();
    }
    if target.rate_limits_error.is_none() {
        target.rate_limits_error = prior.rate_limits_error.clone();
    }
}

fn effort_for_model(ui: Option<&CodexUiState>, model_id: &str) -> Option<String> {
    let catalog = ui.map(|state| &state.catalog)?;
    let models = catalog.get("data").and_then(Value::as_array)?;
    let model = models
        .iter()
        .find(|model| model.get("id").and_then(Value::as_str) == Some(model_id))?;
    let supported = model
        .get("supportedReasoningEfforts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let current = ui.and_then(|state| {
        state
            .options
            .iter()
            .find(|option| option.get("id").and_then(Value::as_str) == Some("thinking"))
            .and_then(|option| option.get("value").and_then(Value::as_str))
            .map(ToOwned::to_owned)
    });
    if current.as_deref().is_some_and(|value| {
        supported
            .iter()
            .any(|effort| effort.get("reasoningEffort").and_then(Value::as_str) == Some(value))
    }) {
        return current;
    }
    model
        .get("defaultReasoningEffort")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .or_else(|| {
            supported
                .first()
                .and_then(|effort| effort.get("reasoningEffort").and_then(Value::as_str))
                .map(ToOwned::to_owned)
        })
}

/// Removes a resume or start reply's saved history in place.
///
/// `thread/resume` answers with every saved turn and item unless the server
/// honours `excludeTurns`, and an app-server that ignores the field sends the
/// whole rollout anyway. No reader of these values needs it: the status card
/// reads metadata only, and transcript items come from `thread/read`
/// `includeTurns:true`. Keeping it would hold the entire conversation, twice,
/// for the life of the Chat.
fn strip_codex_turns(reply: &mut Value) {
    let envelope = reply.get("thread").is_some_and(Value::is_object);
    let thread = if envelope {
        let Some(thread) = reply.get_mut("thread") else { return };
        thread
    } else {
        reply
    };
    if let Some(object) = thread.as_object_mut() {
        object.remove("turns");
    }
}

fn load_codex_ui(
    process: &JsonLineProcess,
    thread: &Value,
    thread_response: &Value,
    cwd: &str,
) -> CodexUiState {
    let skills_result = list_codex_skills(process, cwd);
    let catalog_result = model_catalog(process);
    let mut state = CodexUiState {
        catalog: catalog_result
            .as_ref()
            .cloned()
            .unwrap_or_else(|_| json!({"data":[]})),
        options_error: catalog_result.err(),
        skills: skills_result.as_ref().cloned().unwrap_or_default(),
        skills_error: skills_result.err().map(|error| error.message),
        status: codex_status_state(thread, thread_response, cwd),
        ..CodexUiState::default()
    };
    // thread/start and thread/resume return model/permissions beside `thread`.
    let mut settings = thread.clone();
    merge_json_values(&mut settings, thread_response);
    if let Some(native_settings) = thread_response.get("threadSettings") {
        merge_json_values(&mut settings, native_settings);
    }
    adopt_codex_settings(&mut state, &settings);
    state.commands = merge_codex_commands(&state.skills);
    state
}

fn codex_status_state(thread: &Value, thread_response: &Value, cwd: &str) -> CodexStatusState {
    let mut state = CodexStatusState {
        thread: thread.clone(),
        thread_response: thread_response.clone(),
        thread_settings: thread_response
            .get("threadSettings")
            .cloned()
            .unwrap_or_default(),
        ..CodexStatusState::default()
    };
    if state.thread.get("cwd").is_none() {
        if let Some(object) = state.thread.as_object_mut() {
            object.insert("cwd".to_owned(), json!(cwd));
        }
    }
    state
}

fn schedule_codex_status_reads(
    process: &JsonLineProcess,
    ui: &Arc<Mutex<CodexUiState>>,
    on_update: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    let account_ui = Arc::clone(ui);
    let account_update = on_update.clone();
    if let Err(error) = process.request_async("account/read", json!({}), move |result| match result
    {
        Ok(response) => {
            if let Ok(mut state) = account_ui.lock() {
                state.status.account = response;
                state.status.account_loaded = true;
                state.status.account_error = None;
            }
            if let Some(update) = account_update.as_ref() {
                update();
            }
        }
        Err(error) => {
            if let Ok(mut state) = account_ui.lock() {
                state.status.account_loaded = true;
                state.status.account_error = Some(error.message);
            }
            if let Some(update) = account_update.as_ref() {
                update();
            }
        }
    }) {
        if let Ok(mut state) = ui.lock() {
            state.status.account_loaded = true;
            state.status.account_error = Some(error.message);
        }
        if let Some(update) = on_update.as_ref() {
            update();
        }
    }

    let rate_ui = Arc::clone(ui);
    let rate_update = on_update;
    let rate_error_update = rate_update.clone();
    if let Err(error) =
        process.request_async(
            "account/rateLimits/read",
            json!({}),
            move |result| match result {
                Ok(response) => {
                    if let Ok(mut state) = rate_ui.lock() {
                        merge_json_values(&mut state.status.rate_limits, &response);
                        state.status.rate_limits_loaded = true;
                        state.status.rate_limits_observed_at = Some(Utc::now().to_rfc3339());
                        state.status.rate_limits_error = None;
                    }
                    if let Some(update) = rate_update.as_ref() {
                        update();
                    }
                }
                Err(error) => {
                    if let Ok(mut state) = rate_ui.lock() {
                        state.status.rate_limits_loaded = true;
                        state.status.rate_limits_error = Some(error.message);
                    }
                    if let Some(update) = rate_update.as_ref() {
                        update();
                    }
                }
            },
        )
    {
        if let Ok(mut state) = ui.lock() {
            state.status.rate_limits_loaded = true;
            state.status.rate_limits_error = Some(error.message);
        }
        if let Some(update) = rate_error_update.as_ref() {
            update();
        }
    }
}

fn model_catalog(process: &JsonLineProcess) -> Result<Value, ProviderError> {
    model_catalog_with_requester(&process.requester())
}

fn model_catalog_with_requester(process: &super::common::JsonLineRequester) -> Result<Value, ProviderError> {
    let mut models = Vec::new();
    let mut cursor = None::<String>;
    for _ in 0..20 {
        let mut params = serde_json::Map::new();
        params.insert("includeHidden".to_owned(), json!(true));
        if let Some(cursor) = &cursor {
            params.insert("cursor".to_owned(), json!(cursor));
        }
        let page = process.request("model/list", Value::Object(params))
            .map_err(|error| codex_protocol_error("model/list", error))?;
        if let Some(data) = page.get("data").and_then(Value::as_array) {
            models.extend(data.iter().cloned());
        }
        cursor = page
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    Ok(json!({"data":models}))
}

fn list_codex_skills(
    process: &JsonLineProcess,
    cwd: &str,
) -> Result<Vec<CodexSkill>, ProviderError> {
    let result = codex_request(process, "skills/list", json!({"cwds":[cwd]}))?;
    Ok(result
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|entry| {
            entry
                .get("skills")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter(|skill| skill.get("enabled").and_then(Value::as_bool) != Some(false))
        .filter_map(|skill| {
            Some(CodexSkill {
                name: skill.get("name").and_then(Value::as_str)?.to_owned(),
                path: skill.get("path").and_then(Value::as_str)?.to_owned(),
            })
        })
        .collect())
}

fn merge_codex_commands(skills: &[CodexSkill]) -> Vec<Value> {
    let mut commands = CODEX_SLASH_COMMANDS
        .iter()
        .map(|(name, description)| json!({"name":name,"description":description}))
        .collect::<Vec<_>>();
    for skill in skills {
        if commands
            .iter()
            .any(|command| command.get("name").and_then(Value::as_str) == Some(skill.name.as_str()))
        {
            continue;
        }
        commands.push(json!({
            "name":skill.name,
            "description":format!("Skill · {}", skill.name)
        }));
    }
    commands
}

fn codex_effort_option(model: &Value, current: &str, draft: bool) -> Option<Value> {
    let choices = model["supportedReasoningEfforts"].as_array()?.iter().filter_map(|effort| {
        let value = effort["reasoningEffort"].as_str()?;
        Some(json!({"value":value,"name":capitalize(value)}))
    }).collect::<Vec<_>>();
    let first = choices.first()?["value"].as_str()?;
    let default = model["defaultReasoningEffort"].as_str()
        .filter(|default| choices.iter().any(|choice| choice["value"] == *default))
        .unwrap_or(first);
    let value = if draft && !choices.iter().any(|choice| choice["value"] == current) {
        default
    } else {
        current
    };
    Some(json!({
        "id":"thinking","name":"Thinking","category":"thinking","value":value,"choices":choices,"recommended":default,
    }))
}

fn codex_speed_option(model: &Value, current_tier: Option<&str>) -> Option<Value> {
    let tiers = codex_model_tiers(model).collect::<Vec<_>>();
    match tiers.as_slice() {
        [] => None,
        [(tier, _)] => Some(json!({
            "id":"fast","name":"Fast mode","kind":"boolean",
            "value":if current_tier == Some(*tier) {"true"} else {"false"},
            "choices":[{"value":"true","name":"On"},{"value":"false","name":"Off"}]
        })),
        _ => {
            let current = current_tier
                .filter(|current| tiers.iter().any(|(tier, _)| tier == current))
                .unwrap_or("default");
            let mut choices = vec![json!({"value":"default","name":"Standard"})];
            choices.extend(tiers.into_iter().map(|(id, tier)| json!({
                "value":id,
                "name":tier["name"].as_str().unwrap_or(id),
                "description":tier["description"].as_str().unwrap_or_default(),
            })));
            Some(json!({
                "id":"speed","name":"Speed","category":"other","kind":"select",
                "value":current,"choices":choices
            }))
        }
    }
}

fn codex_options_from_catalog(catalog: &Value, thread: &Value) -> Vec<Value> {
    let current_model = thread_model(thread);
    let models = catalog
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let visible: Vec<&Value> = models
        .iter()
        .filter(|model| {
            let id = model.get("id").and_then(Value::as_str).unwrap_or_default();
            model.get("hidden").and_then(Value::as_bool) != Some(true) || id == current_model
        })
        .collect();
    let current_mode = thread_mode(thread);
    let model_choices: Vec<Value> = visible
        .iter()
        .filter_map(|model| {
            let value = model.get("id").and_then(Value::as_str)?;
            let name = model
                .get("displayName")
                .and_then(Value::as_str)
                .unwrap_or(value);
            Some({
                let derived = [
                    codex_effort_option(model, &thread_effort(thread), true),
                    codex_speed_option(model, thread["serviceTier"].as_str()),
                ].into_iter().flatten().collect::<Vec<_>>();
                let mut choice = json!({"value":value,"name":name,"modelOptions":derived});
                if model.get("isDefault").and_then(Value::as_bool) == Some(true) {
                    choice["recommended"] = json!(true);
                }
                choice
            })
        })
        .collect();
    let model = codex_catalog_model(catalog, &current_model);
    let mut options = vec![json!({
        "id":"model","name":"Model","value":current_model,"choices":model_choices
    })];
    if let Some(effort) = model.and_then(|model| codex_effort_option(model, &thread_effort(thread), false)) {
        options.push(effort);
    }
    options.push(json!({
        "id":"collaboration","name":"Collaboration","value":current_mode,
        "choices":[{"value":"default","name":"Default"},{"value":"plan","name":"Plan"}]
    }));
    let approval = thread
        .get("approvalPolicy")
        .and_then(Value::as_str)
        .unwrap_or("unavailable");
    options.push(json!({
        "id":"mode","name":"Approval policy","value":approval,
        "choices":[{"value":"on-request","name":"Ask as needed"},{"value":"never","name":"Never ask"}]
    }));
    let sandbox = thread
        .get("sandboxPolicy")
        .or_else(|| thread.get("sandbox"))
        .and_then(|policy| policy.get("type"))
        .and_then(Value::as_str);
    let sandbox = match sandbox {
        Some("readOnly") => "read-only",
        Some("workspaceWrite") => "workspace-write",
        Some("dangerFullAccess") => "danger-full-access",
        _ => "unavailable",
    };
    options.push(json!({
        "id":"sandbox","name":"Sandbox","value":sandbox,
        "choices":[{"value":"read-only","name":"Read only"},{"value":"workspace-write","name":"Workspace write"},{"value":"danger-full-access","name":"Full access"}]
    }));
    if let Some(speed) = model.and_then(|model| codex_speed_option(model, thread["serviceTier"].as_str())) {
        options.push(speed);
    }
    if let Some(reviewer) = thread
        .get("approvalsReviewer")
        .and_then(Value::as_str)
        .filter(|value| matches!(*value, "user" | "auto_review" | "guardian_subagent"))
    {
        options.push(json!({
            "id":"reviewer","name":"Approval reviewer","category":"mode","value":reviewer,
            "choices":[
                {"value":"user","name":"User"},
                {"value":"auto_review","name":"Auto review"},
                {"value":"guardian_subagent","name":"Guardian subagent"}
            ]
        }));
    }
    options
}

fn thread_model(thread: &Value) -> String {
    thread
        .get("model")
        .and_then(Value::as_str)
        .or_else(|| thread.pointer("/settings/model").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned()
}

fn thread_effort(thread: &Value) -> String {
    thread
        .get("reasoningEffort")
        .and_then(Value::as_str)
        .or_else(|| thread.get("effort").and_then(Value::as_str))
        .or_else(|| thread.pointer("/settings/effort").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned()
}

fn thread_mode(thread: &Value) -> String {
    thread
        .pointer("/collaborationMode/mode")
        .and_then(Value::as_str)
        .or_else(|| {
            thread
                .pointer("/settings/collaborationMode/mode")
                .and_then(Value::as_str)
        })
        .unwrap_or("default")
        .to_owned()
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

fn emit_chat_ui(
    events: &crate::provider_events::Sender,
    session_id: &str,
    native_id: Option<&str>,
    ui: &Mutex<CodexUiState>,
    worker_token: &str,
) {
    let data = ui
        .lock()
        .ok()
        .map(|state| {
            let mut wire = state.wire();
            wire["sessionId"] = json!(session_id);
            wire
        })
        .unwrap_or_else(|| json!({"sessionId":session_id,"options":[],"commands":[]}));
    emit_scoped(
        events,
        "codex",
        session_id,
        native_id,
        None,
        "chat.ui",
        data,
        Some(worker_token),
    );
}

fn emit_codex_status_item(
    events: &crate::provider_events::Sender,
    session_id: &str,
    native_id: &str,
    request: CodexStatusCommand<'_>,
    cwd: &str,
    ui: &Arc<Mutex<CodexUiState>>,
    active_turn: &CodexTurnState,
) {
    let active_turn = {
        let (active, _) = &**active_turn;
        active.lock().ok().and_then(|turn| turn.clone())
    };
    let ui = ui.lock().ok();
    let mut status = codex_status_report(native_id, cwd, ui.as_deref(), active_turn.as_ref());
    status["kind"] = json!(request.command);
    let text = codex_status_text_from_report(&status);
    emit_scoped(
        events,
        "codex",
        session_id,
        Some(native_id),
        Some(request.operation_id),
        "chat.item",
        json!({
            "parts":[{
                "type":"status",
                "text":text,
                "status":"complete",
                "data":status
            }],
            "command":request.command
        }),
        Some(request.worker_token),
    );
}

fn clear_codex_turn(state: &CodexTurnState, public_id: &str) {
    let (active, changed) = &**state;
    if let Ok(mut active) = active.lock() {
        if active
            .as_ref()
            .is_some_and(|turn| turn.public_id == public_id)
        {
            *active = None;
            changed.notify_all();
        }
    }
}

fn codex_turn_elapsed_ms(state: &CodexTurnState, public_id: &str) -> Option<u64> {
    let (active, _) = &**state;
    active.lock().ok().and_then(|active| {
        active
            .as_ref()
            .filter(|turn| turn.public_id == public_id)
            .map(|turn| turn.started_at.elapsed().as_millis().min(u64::MAX as u128) as u64)
    })
}

fn codex_turn_native_id(state: &CodexTurnState, public_id: &str) -> Option<String> {
    let (active, _) = &**state;
    active.lock().ok().and_then(|active| {
        active
            .as_ref()
            .filter(|turn| turn.public_id == public_id)
            .and_then(|turn| turn.native_id.clone())
    })
}

fn codex_turn_assistant_item_id(state: &CodexTurnState, public_id: &str) -> Option<String> {
    let (active, _) = &**state;
    active.lock().ok().and_then(|active| {
        active
            .as_ref()
            .filter(|turn| turn.public_id == public_id)
            .and_then(|turn| turn.assistant_item_id.clone())
    })
}

fn codex_steer_rejected(error: &ProviderError) -> bool {
    if error.code == "provider_timeout" {
        return false;
    }
    let message = error.message.to_ascii_lowercase();
    message.contains("expectedturnid")
        || message.contains("expected turn")
        || message.contains("turn mismatch")
        || message.contains("not the active")
        || message.contains("no active turn")
        || message.contains("turn is not active")
        || message.contains("turn_changed")
}

/// Maps the public id the renderer sends, or the native id already on the
/// transcript, to the `expectedTurnId` Codex requires. A missing turn fails
/// before the request, so the caller can drop an unsent row.
fn codex_steer_native_id(state: &CodexTurnState, turn_id: &str) -> Result<String, ProviderError> {
    let public_id = {
        let active = state.0.lock().map_err(|_| {
            ProviderError::new("provider_internal", "Codex turn lock poisoned")
        })?;
        let Some(turn) = active.as_ref() else {
            return Err(ProviderError::new(
                "turn_changed",
                crate::providers::STEER_TURN_ENDED,
            ));
        };
        if turn.public_id != turn_id && turn.native_id.as_deref() != Some(turn_id) {
            return Err(ProviderError::new(
                "turn_changed",
                crate::providers::STEER_TURN_ENDED,
            ));
        }
        if let Some(native) = turn.native_id.clone() {
            return Ok(native);
        }
        turn.public_id.clone()
    };
    match wait_for_codex_native_turn(state, &public_id) {
        Ok(Some(native)) => Ok(native),
        Ok(None) => Err(ProviderError::new(
            "turn_changed",
            crate::providers::STEER_TURN_ENDED,
        )),
        Err(error) if matches!(error.code.as_str(), "turn_not_active" | "turn_not_started") => {
            Err(ProviderError::new(
                "turn_changed",
                crate::providers::STEER_TURN_ENDED,
            ))
        }
        Err(error) => Err(error),
    }
}

fn wait_for_codex_native_turn(
    state: &CodexTurnState,
    public_id: &str,
) -> Result<Option<String>, ProviderError> {
    let (active, changed) = &**state;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut active = active
        .lock()
        .map_err(|_| ProviderError::new("provider_internal", "Codex turn lock poisoned"))?;
    loop {
        match active.as_ref() {
            Some(turn) if turn.public_id != public_id => {
                return Err(ProviderError::new(
                    "turn_not_active",
                    "the requested Codex turn is not active",
                ));
            }
            Some(turn) if turn.native_id.is_some() => return Ok(turn.native_id.clone()),
            None => return Ok(None),
            Some(_) => {}
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(ProviderError::new(
                "turn_not_started",
                "Codex did not report the native turn id before cancellation",
            ));
        }
        let (next, timeout) = changed
            .wait_timeout(active, remaining)
            .map_err(|_| ProviderError::new("provider_internal", "Codex turn lock poisoned"))?;
        active = next;
        if timeout.timed_out() {
            return Err(ProviderError::new(
                "turn_not_started",
                "Codex did not report the native turn id before cancellation",
            ));
        }
    }
}

#[derive(Clone)]
struct CodexChildThread {
    key: String,
    label: String,
    turn_id: Option<String>,
}

#[derive(Default)]
struct CodexSubagents {
    children: HashMap<String, CodexChildThread>,
    // Child notifications must not even read ActiveCodexTurn. Remember the
    // parent's public turn here, including for background and nested children.
    parent_turn_id: Option<String>,
}

impl CodexSubagents {
    fn child(
        &mut self,
        id: &str,
        params: &Value,
        parent: Option<&str>,
    ) -> Option<CodexChildThread> {
        let thread = params.get("thread").unwrap_or(params);
        let source = thread.get("source");
        let subagent = source.and_then(|source| {
            source
                .get("subAgent")
                .or_else(|| source.get("subagent"))
                .or_else(|| source.get("sub_agent"))
        });
        let spawn = subagent.and_then(|source| source.get("thread_spawn"));
        let parent_id = thread
            .get("parentThreadId")
            .and_then(Value::as_str)
            .or_else(|| {
                spawn
                    .and_then(|spawn| spawn.get("parent_thread_id"))
                    .and_then(Value::as_str)
            });
        let root = parent_id
            .and_then(|parent| self.children.get(parent))
            .cloned();
        let known = self.children.get(id).cloned();
        if known.is_none()
            && root.is_none()
            && !parent_id.is_some_and(|id| Some(id) == parent && parent.is_some())
            && subagent.is_none()
            && !source
                .and_then(Value::as_str)
                .is_some_and(|source| source.to_ascii_lowercase().starts_with("subagent"))
        {
            return None;
        }
        let label = codex_child_field(thread, spawn, "agentNickname", "agent_nickname")
            .or_else(|| codex_child_field(thread, spawn, "agentRole", "agent_role"))
            .or_else(|| codex_child_field(thread, spawn, "agentPath", "agent_path"));
        let child = CodexChildThread {
            key: root
                .as_ref()
                .map(|root| root.key.clone())
                .or_else(|| known.as_ref().map(|child| child.key.clone()))
                .unwrap_or_else(|| id.into()),
            label: label
                .map(str::to_owned)
                .or_else(|| known.as_ref().map(|child| child.label.clone()))
                .unwrap_or_else(|| id.into()),
            turn_id: root
                .and_then(|root| root.turn_id)
                .or_else(|| known.and_then(|child| child.turn_id))
                .or_else(|| self.parent_turn_id.clone()),
        };
        self.children.insert(id.into(), child.clone());
        Some(child)
    }
}

fn codex_child_field<'a>(
    thread: &'a Value,
    spawn: Option<&'a Value>,
    field: &str,
    legacy: &str,
) -> Option<&'a str> {
    thread
        .get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            spawn
                .and_then(|spawn| spawn.get(legacy))
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
        })
}

fn codex_subagent_updates(item: &Value) -> Vec<Value> {
    let update = |key: &str| json!({"key":key,"info":{"native":{"kind":"codex-thread","id":key},"transcript":"live"}});
    match item.get("type").and_then(Value::as_str) {
        Some("subAgentActivity") => {
            let Some(key) = item.get("agentThreadId").and_then(Value::as_str) else {
                return Vec::new();
            };
            let mut data = update(key);
            if let Some(path) = item.get("agentPath").and_then(Value::as_str) {
                data["info"]["name"] = json!(path);
            }
            match item.get("kind").and_then(Value::as_str) {
                Some("started") => {
                    data["info"]["status"] = json!("running");
                    data["reopen"] = json!(true);
                }
                Some("interacted") => {
                    data["info"]["lastActivity"] =
                        json!(
                            if item.get("agentPath").and_then(Value::as_str) == Some("/root") {
                                "Exchanged messages with the main agent"
                            } else {
                                "Main agent sent a message"
                            }
                        );
                }
                Some("interrupted") => data["info"]["status"] = json!("cancelled"),
                Some("completed") => data["info"]["status"] = json!("completed"),
                _ => {}
            }
            vec![data]
        }
        Some("collabAgentToolCall") => item
            .get("receiverThreadIds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|key| {
                let mut data = update(key);
                if item.get("tool").and_then(Value::as_str) == Some("spawnAgent") {
                    for field in ["prompt", "model"] {
                        if let Some(value) = item.get(field).filter(|value| !value.is_null()) {
                            data["info"][field] = value.clone();
                        }
                    }
                }
                if let Some(state) = item.get("agentsStates").and_then(|states| states.get(key)) {
                    data["info"]["status"] =
                        json!(match state.get("status").and_then(Value::as_str) {
                            Some("pendingInit" | "running") => "running",
                            Some("completed") => "completed",
                            Some("errored") => "failed",
                            Some("interrupted" | "shutdown") => "cancelled",
                            _ => "unknown",
                        });
                }
                data
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn codex_child_item(item: &Value, started: bool) -> Option<Value> {
    let id = item.get("id").and_then(Value::as_str)?;
    let kind = item
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    if matches!(kind, "subAgentActivity" | "collabAgentToolCall")
        || (started && matches!(kind, "agentMessage" | "reasoning" | "userMessage"))
    {
        return None;
    }
    let (role, part) = match kind {
        "agentMessage" => (
            "assistant",
            json!({"type":"text","text":extract_text(item)}),
        ),
        "userMessage" => ("user", json!({"type":"text","text":extract_text(item)})),
        "reasoning" => {
            let text = item
                .get("summary")
                .and_then(Value::as_array)
                .map(|summary| {
                    summary
                        .iter()
                        .filter_map(|part| {
                            part.as_str()
                                .or_else(|| part.get("text").and_then(Value::as_str))
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_else(|| extract_text(item));
            (
                "assistant",
                json!({"type":"thinking","text":text,"status":"complete"}),
            )
        }
        _ => (
            "tool",
            json!({"type":"tool","toolName":kind,"toolId":id,
            "status":if started { "running" } else { item.get("status").and_then(Value::as_str).unwrap_or("running") },"data":item}),
        ),
    };
    let mut data = json!({"item":{"id":id,"role":role,"parts":[part]}});
    if role == "tool" {
        data["merge"] = json!(true);
    }
    Some(data)
}

#[allow(clippy::too_many_arguments)]
fn emit_codex_child_notification(
    events: &crate::provider_events::Sender,
    session_id: &str,
    native_id: Option<&str>,
    worker_token: &str,
    thread_id: &str,
    child: &CodexChildThread,
    method: &str,
    params: &Value,
) {
    let (kind, mut data) = match method {
        "thread/started" => {
            let thread = params.get("thread").unwrap_or(params);
            let spawn = thread
                .pointer("/source/subAgent/thread_spawn")
                .or_else(|| thread.pointer("/source/subagent/thread_spawn"))
                .or_else(|| thread.pointer("/source/sub_agent/thread_spawn"));
            let mut info = json!({"native":{"kind":"codex-thread","id":child.key},"transcript":"live","status":"running"});
            // Nested threads share the root card; keep its identity and title.
            if thread_id == child.key {
                if let Some(name) =
                    codex_child_field(thread, spawn, "agentNickname", "agent_nickname")
                        .or_else(|| codex_child_field(thread, spawn, "agentPath", "agent_path"))
                {
                    info["name"] = json!(name);
                }
                if let Some(role) = codex_child_field(thread, spawn, "agentRole", "agent_role") {
                    info["agentType"] = json!(role);
                }
                if let Some(depth) = thread
                    .get("depth")
                    .filter(|value| value.is_number())
                    .or_else(|| spawn.and_then(|spawn| spawn.get("depth")))
                {
                    info["depth"] = depth.clone();
                }
            }
            ("chat.subagent", json!({"info":info}))
        }
        "turn/started" if thread_id == child.key => (
            "chat.subagent",
            json!({"info":{"status":"running"},"reopen":true}),
        ),
        "turn/completed" if thread_id == child.key => (
            "chat.subagent",
            json!({"info":{"status":match params.pointer("/turn/status").and_then(Value::as_str) {
                Some("completed") => "completed", Some("interrupted") => "cancelled", Some("failed") => "failed", _ => "unknown"
            }}}),
        ),
        "turn/completed" => (
            "chat.subagent",
            json!({"info":{"lastActivity":"Nested agent finished"}}),
        ),
        "item/completed" if params.pointer("/item/type").and_then(Value::as_str)
            .is_some_and(|kind| matches!(kind, "subAgentActivity" | "collabAgentToolCall")) => (
            "chat.subagent",
            json!({"info":{"lastActivity":if params.pointer("/item/agentPath").and_then(Value::as_str) == Some("/root") {
                "Sent a message to the main agent"
            } else {
                "Messaged another agent"
            }}}),
        ),
        "item/started" | "item/completed" => {
            let Some(data) = params
                .get("item")
                .and_then(|item| codex_child_item(item, method == "item/started"))
            else {
                return;
            };
            ("chat.subagent.item", data)
        }
        "error" if params.get("willRetry").and_then(Value::as_bool) == Some(true) => (
            "chat.subagent.item",
            json!({"item":{
                "id":format!("{thread_id}:reconnect:{}", params.get("turnId").and_then(Value::as_str).unwrap_or("unknown")),
                "role":"assistant","parts":[{"type":"thinking","text":params.pointer("/error/message")
                    .and_then(Value::as_str).unwrap_or("Reconnecting…")}]
            }}),
        ),
        "error" => (
            "chat.subagent.item",
            json!({"item":{
                "id":format!("{thread_id}:error:{}", params.get("turnId").and_then(Value::as_str).unwrap_or("unknown")),
                "role":"assistant","parts":[{"type":"error","text":params.pointer("/error/message").or_else(|| params.get("message"))
                    .and_then(Value::as_str).unwrap_or("Codex subagent failed"),"data":params.get("error")}]
            }}),
        ),
        "serverRequest/resolved" => (
            "chat.approval.resolved",
            json!({"raw":{"method":method,"params":params}}),
        ),
        _ => return,
    };
    data["key"] = json!(child.key);
    emit_scoped(
        events,
        "codex",
        session_id,
        native_id,
        child.turn_id.as_deref(),
        kind,
        data,
        Some(worker_token),
    );
}

// Called only after root/recognized-child admission; never retain foreign frames.
fn remember_codex_edits(ui: &Mutex<CodexUiState>, method: &str, params: &Value) {
    if let Some(thread) = params.get("threadId").and_then(Value::as_str) {
        let turn = params.get("turnId").or_else(|| params.pointer("/turn/id")).and_then(Value::as_str);
        if let Ok(mut state) = ui.lock() {
            if matches!(method, "turn/started" | "turn/completed") {
                state.proposed_edits.retain(|(saved_thread, saved_turn, _), _| saved_thread != thread || (method == "turn/completed" && Some(saved_turn.as_str()) != turn));
            }
            if method == "item/started" && params.pointer("/item/type").and_then(Value::as_str) == Some("fileChange") {
                if let (Some(turn), Some(item), Some(changes)) = (turn, params.pointer("/item/id").and_then(Value::as_str), params.pointer("/item/changes")) {
                    let key = (thread.into(), turn.into(), item.into());
                    let size = serde_json::to_vec(changes).map(|bytes| bytes.len()).unwrap_or(usize::MAX);
                    let cached = state
                        .proposed_edits
                        .values()
                        .filter(|preview| matches!(preview, CodexEditPreview::Available(_)))
                        .count()
                        .saturating_sub(usize::from(matches!(
                            state.proposed_edits.get(&key),
                            Some(CodexEditPreview::Available(_))
                        )));
                    let preview = if size > 256 * 1024 {
                        CodexEditPreview::Unavailable(
                            "The proposed edit exceeds ThreadTerm's 256 KiB approval-preview limit. / 建议的编辑超过 ThreadTerm 256 KiB 审批预览上限。".into(),
                        )
                    } else if cached >= 128 {
                        CodexEditPreview::Unavailable(
                            "The approval preview is unavailable because this turn exceeded ThreadTerm's 128-edit preview cache. / 此轮编辑超过 ThreadTerm 的 128 项审批预览缓存，无法显示预览。".into(),
                        )
                    } else {
                        CodexEditPreview::Available(changes.clone())
                    };
                    // Keep at most 128 available previews and 128 reason markers.
                    // If both budgets are exhausted, the approval path supplies a
                    // generic explicit reason rather than silently omitting it.
                    if state.proposed_edits.len() < 256 || state.proposed_edits.contains_key(&key) {
                        state.proposed_edits.insert(key, preview);
                    }
                }
            }
        }
    }
}

/// Project a held native plan item as ordinary transcript text. Used whenever
/// no plan approval card takes ownership of the Markdown, so a plan can never
/// be silently dropped by the card suppression. The `plan` item type is the
/// same shape the shared projection already renders as a text part.
fn emit_codex_plan_text(
    events: &crate::provider_events::Sender,
    session_id: &str,
    native_id: Option<&str>,
    turn_id: Option<&str>,
    worker_token: &str,
    item_id: Option<&str>,
    text: &str,
) {
    emit_scoped(
        events,
        "codex",
        session_id,
        native_id,
        turn_id,
        "chat.item",
        json!({"item":{"id":item_id,"type":"plan","text":text}}),
        Some(worker_token),
    );
}

#[allow(clippy::too_many_arguments)]
fn guardian_review_item(params: &Value) -> Option<Value> {
    let review_id = params["reviewId"].as_str().filter(|id| !id.is_empty() && id.len() <= 256)?;
    let review = &params["review"];
    let outcome = review["status"].as_str()?;
    if !matches!(outcome, "denied" | "timedOut") || params["decisionSource"] != "agent" {
        return None;
    }
    let risk = match &review["riskLevel"] {
        Value::Null => None,
        Value::String(risk) if matches!(risk.as_str(), "low" | "medium" | "high" | "critical") => Some(risk),
        _ => return None,
    };
    let rationale = match &review["rationale"] {
        Value::Null => None,
        Value::String(text) => Some(text.chars().take(4096).collect::<String>()),
        _ => return None,
    };
    let action = &params["action"];
    let detail = match action["type"].as_str()? {
        "command" => action["command"].as_str()?.to_owned(),
        "execve" => {
            let mut args = vec![action["program"].as_str()?];
            for arg in action["argv"].as_array()?.iter().take(64) {
                args.push(arg.as_str()?);
            }
            args.join(" ")
        }
        "networkAccess" => action["target"].as_str()?.to_owned(),
        "mcpToolCall" => format!("{} / {}", action["server"].as_str()?, action["toolName"].as_str()?),
        "applyPatch" => action["files"].as_array()?.iter().take(32)
            .map(Value::as_str).collect::<Option<Vec<_>>>()?.join(", "),
        // The stdin may contain credentials. Identify the process instead.
        "writeStdin" if action["stdin"].is_string() => action["processId"].as_str()?.to_owned(),
        "requestPermissions" if action["permissions"].is_object() =>
            action["reason"].as_str().unwrap_or_default().to_owned(),
        _ => return None,
    };
    let detail = detail.chars().take(2048).collect::<String>();
    Some(json!({
        "item": {"id": format!("guardian-review:{review_id}")},
        "parts": [{"type":"status", "status":"complete", "data":{
            "kind":"guardianReview", "outcome":outcome, "action":action["type"],
            "detail":detail, "rationale":rationale, "riskLevel":risk
        }}]
    }))
}

fn emit_codex_message(
    events: &crate::provider_events::Sender,
    session_id: &str,
    native: &Mutex<Option<String>>,
    approvals: &Mutex<HashMap<String, PendingCodexApproval>>,
    active_turn: &CodexTurnState,
    ui: &Mutex<CodexUiState>,
    responder: &Mutex<Option<JsonLineResponder>>,
    worker_token: &str,
    subagents: &Mutex<CodexSubagents>,
    mut raw: Value,
) {
    let native_id = native.lock().ok().and_then(|value| value.clone());
    let activity_scope=raw.pointer("/params/threadId").and_then(Value::as_str).or(native_id.as_deref()).unwrap_or_default().to_owned();
    let browser_completed = raw["method"] == "item/completed";
    if let Some(item)=raw.pointer_mut("/params/item") {
        let context=super::browser_activity::Context {session:Some(session_id),worker:Some(worker_token),scope:&activity_scope};
        ui.lock().unwrap_or_else(|p|p.into_inner()).browser_activity.codex(item,&context,browser_completed);
    }
    let method = raw
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("provider.event");
    // app-server emits legacy codex/event/* notifications alongside its typed
    // API. Command output chunks are also superseded by item/completed's
    // aggregatedOutput. Neither is projected; forwarding them saturated the
    // shared queue and discarded real approvals/completions during large tools.
    // Filter before touching turn state. Server requests must still be answered.
    if raw.get("id").is_none()
        && (method.starts_with("codex/event/")
            || matches!(method, "item/commandExecution/outputDelta" | "item/fileChange/outputDelta"))
    {
        return;
    }
    let mut params = raw.get("params").cloned().unwrap_or_else(|| raw.clone());
    if raw.get("id").is_none() && matches!(method,
        "item/autoApprovalReview/started" | "item/autoApprovalReview/completed" | "guardianWarning"
    ) {
        // Only a completed, attributable review belongs in the transcript.
        if method == "item/autoApprovalReview/completed"
            && native_id.is_some()
            && params["threadId"].as_str() == native_id.as_deref()
        {
            let turn_id = params["turnId"].as_str().and_then(|native_turn| {
                active_turn.0.lock().ok().and_then(|active| {
                    active.as_ref()
                        .filter(|turn| turn.native_id.as_deref() == Some(native_turn))
                        .map(|turn| turn.public_id.clone())
                })
            });
            if let (Some(turn_id), Some(item)) = (turn_id, guardian_review_item(&params)) {
                emit_scoped(events, "codex", session_id, native_id.as_deref(), Some(&turn_id),
                    "chat.item", item, Some(worker_token));
            }
        }
        return;
    }
    let thread_id = params
        .get("threadId")
        .and_then(Value::as_str)
        .or_else(|| params.pointer("/thread/id").and_then(Value::as_str));
    let child = if let Some(thread_id) = thread_id.filter(|id| Some(*id) != native_id.as_deref()) {
        let child = subagents
            .lock()
            .ok()
            .and_then(|mut state| state.child(thread_id, &params, native_id.as_deref()));
        let Some(child) = child else {
            return;
        };
        remember_codex_edits(ui, method, &params);
        if raw.get("id").is_none() && method != "serverRequest/resolved" {
            emit_codex_child_notification(
                events,
                session_id,
                native_id.as_deref(),
                worker_token,
                thread_id,
                &child,
                method,
                &params,
            );
            return;
        }
        Some(child)
    } else {
        None
    };
    if thread_id == native_id.as_deref() {
        remember_codex_edits(ui, method, &params);
    }
    // A native resolution is an authoritative expiry when another client (or
    // Codex's auto-resolution) wins.  It must name the stored card; projecting
    // only the raw app-server frame leaves the interaction actionable.
    if raw.get("id").is_none() && method == "serverRequest/resolved" {
        if let Some(request_id) = params.get("requestId") {
            let approval_id = encode_approval_id(request_id);
            let request = match approvals.lock() {
                Ok(mut pending) => {
                    if pending.get(&approval_id)
                        .is_some_and(|request| request.state.submitting_operation.is_some())
                    {
                        return;
                    }
                    pending.remove(&approval_id)
                }
                Err(_) => return,
            };
            if let Some(request) = request {
                emit_scoped(events, "codex", session_id, native_id.as_deref(), request.turn_id.as_deref(),
                    "chat.approval.resolved", json!({"approvalId":approval_id,"status":"expired"}), Some(worker_token));
            }
            return;
        }
        return;
    }
    let provider_turn_id = params
        .get("turnId")
        .or_else(|| params.get("turn").and_then(|turn| turn.get("id")))
        .and_then(Value::as_str);
    let provider_item_id = params
        .get("itemId")
        .or_else(|| params.get("item").and_then(|item| item.get("id")))
        .and_then(Value::as_str);
    let provider_item_type = params
        .get("item")
        .and_then(|item| item.get("type"))
        .and_then(Value::as_str);
    let remembered_turn_id = if child.is_none() {
        provider_turn_id.and_then(|native| ui.lock().ok().and_then(|state| {
            state.recent_turn_ids.iter().rev()
                .find(|(id, _)| id == native).map(|(_, public)| public.clone())
        }))
    } else { None };
    let (turn_id, owns_active_turn) = {
        let (active, changed) = &**active_turn;
        active.lock().ok().map(|mut active| {
            if let Some(turn) = active.as_mut() {
                let known_other = remembered_turn_id.as_deref()
                    .is_some_and(|public| public != turn.public_id);
                if method == "turn/started" && child.is_none() && !known_other {
                    if let Some(native) = provider_turn_id {
                        if turn.native_id.as_deref().is_none_or(|id| id == native) {
                            turn.native_id = Some(native.to_owned());
                            changed.notify_all();
                        }
                    }
                }
                // Preserve the pre-start/floor fallback, but consult known old
                // turns first so A cannot claim B's provisional active slot.
                let owns = !known_other && (child.is_some() || provider_turn_id.is_none()
                    || turn.native_id.is_none() || turn.native_id.as_deref() == provider_turn_id);
                if owns {
                    if (method == "item/started" && provider_item_type == Some("agentMessage"))
                        || method == "item/agentMessage/delta"
                    {
                        if let Some(item) = provider_item_id {
                            turn.assistant_item_id = Some(item.to_owned());
                        }
                    }
                    return (Some(turn.public_id.clone()), true);
                }
            }
            (remembered_turn_id.clone().or_else(|| provider_turn_id.map(ToOwned::to_owned)), false)
        }).unwrap_or_else(|| (provider_turn_id.map(ToOwned::to_owned), false))
    };
    // Never nest the active/UI locks: approval and plan paths use both states.
    if method == "turn/started" && owns_active_turn && child.is_none() {
        if let (Some(native), Some(public), Ok(mut state)) = (provider_turn_id, turn_id.as_deref(), ui.lock()) {
            state.recent_turn_ids.retain(|(id, _)| id != native);
            state.recent_turn_ids.push_back((native.to_owned(), public.to_owned()));
            if state.recent_turn_ids.len() > 128 { state.recent_turn_ids.pop_front(); }
        }
    }
    let elapsed_ms = if method == "turn/completed" {
        turn_id
            .as_deref()
            .and_then(|public_id| codex_turn_elapsed_ms(active_turn, public_id))
    } else {
        None
    };
    if method == "turn/started" && owns_active_turn {
        if let Ok(mut state) = subagents.lock() {
            state.parent_turn_id = turn_id.clone();
        }
    }
    let assistant_item_id = if method == "turn/completed" {
        turn_id
            .as_deref()
            .and_then(|public_id| codex_turn_assistant_item_id(active_turn, public_id))
    } else {
        None
    };
    let native_turn_id = turn_id.as_deref()
        .and_then(|public_id| codex_turn_native_id(active_turn, public_id))
        .or_else(|| provider_turn_id.map(ToOwned::to_owned));
    let background_changed = ui.lock().ok().is_some_and(|mut state| match method {
        "turn/started" if owns_active_turn => state.begin_turn(),
        "turn/completed" if owns_active_turn => state.promote_background_candidates(),
        "item/started" => params
            .get("item")
            .is_some_and(|item| state.observe_command_item(item, false)),
        "item/completed" => params
            .get("item")
            .is_some_and(|item| state.observe_command_item(item, true)),
        _ => false,
    });
    if raw.get("id").is_some() && raw.get("method").is_some() {
        if auto_respond_codex(
            responder,
            method,
            raw.get("id").cloned().unwrap_or(Value::Null),
        ) {
            return;
        }
        let supported = matches!(
            method,
            "item/commandExecution/requestApproval"
                | "item/fileChange/requestApproval"
                | "item/permissions/requestApproval"
                | "item/tool/requestUserInput"
                | "mcpServer/elicitation/request"
                | "execCommandApproval"
                | "applyPatchApproval"
        );
        if !supported {
            emit_scoped(
                events,
                "codex",
                session_id,
                native_id.as_deref(),
                turn_id.as_deref(),
                "chat.error",
                json!({
                    "code":"unsupported_server_request","message":format!("Codex requested unsupported interaction {method}"),"raw":raw
                }),
                Some(worker_token),
            );
            return;
        }
        let mut preview_unavailable_reason = None;
        if method == "item/fileChange/requestApproval" {
            if let (Some(thread), Some(turn), Some(item)) = (thread_id, provider_turn_id, provider_item_id) {
                let preview = ui.lock().ok().and_then(|state| state.proposed_edits.get(&(thread.into(), turn.into(), item.into())).cloned());
                match preview {
                    Some(CodexEditPreview::Available(changes)) => params["changes"] = changes,
                    Some(CodexEditPreview::Unavailable(reason)) => preview_unavailable_reason = Some(reason),
                    None => {
                        preview_unavailable_reason = Some(
                            "Codex did not provide a matching edit preview for this approval. / Codex 未提供与此审批匹配的编辑预览。".into(),
                        );
                    }
                }
            } else {
                preview_unavailable_reason = Some(
                    "Codex did not identify the edit needed to build this approval preview. / Codex 未标识生成此审批预览所需的编辑。".into(),
                );
            }
        }
        let approval_id = encode_approval_id(raw.get("id").unwrap_or(&Value::Null));
        let (choices, submittable) = codex_choices(method, &params);
        let question_payload = matches!(method, "item/tool/requestUserInput" | "mcpServer/elicitation/request")
            .then(|| codex_question_payload(method, &params));
        if let Ok(mut pending) = approvals.lock() {
            pending.insert(
                approval_id.clone(),
                PendingCodexApproval {
                    method: method.to_owned(),
                    turn_id: turn_id.clone(),
                    params: params.clone(),
                    choices: choices.clone(),
                    submittable,
                    question: matches!(method, "item/tool/requestUserInput" | "mcpServer/elicitation/request"),
                    answerable: question_payload.as_ref().and_then(|value| value.get("answerable")).and_then(Value::as_bool).unwrap_or(true),
                    question_payload: question_payload.clone(),
                    state: PendingApprovalState::default(),
                },
            );
        }
        let title = params
            .get("command")
            .or_else(|| params.pointer("/item/command"))
            .or_else(|| params.get("reason"))
            .and_then(Value::as_str)
            .unwrap_or(method);
        let mut payload = approval_payload(
            &approval_id,
            "codex",
            method,
            title,
            &params,
            &choices,
            turn_id.as_deref(),
            submittable,
        );
        if let Some(reason) = preview_unavailable_reason {
            payload["previewUnavailableReason"] = json!(reason);
        }
        if let Some(question) = question_payload {
            if let Some(question) = question.as_object() {
                for (key, value) in question {
                    payload[key] = value.clone();
                }
            }
        }
        if let Some(child) = child {
            payload["subagent"] = json!({"key":child.key,"label":child.label});
        }
        emit_scoped(
            events,
            "codex",
            session_id,
            native_id.as_deref(),
            turn_id.as_deref(),
            "chat.approval",
            json!({
                "approvalId":approval_id,
                "method":method,
                "request":params,
                "choices":choices,
                "part":{"type":"approval","approvalId":approval_id,"status":"pending","data":payload}
            }),
            Some(worker_token),
        );
        return;
    }
    if matches!(method, "item/started" | "item/completed")
        && matches!(
            provider_item_type,
            Some("subAgentActivity" | "collabAgentToolCall")
        )
    {
        for data in codex_subagent_updates(params.get("item").unwrap_or(&Value::Null)) {
            if let (Some(key), Ok(mut state)) =
                (data.get("key").and_then(Value::as_str), subagents.lock())
            {
                state.children.entry(key.into()).or_insert_with(|| CodexChildThread {
                    key: key.into(),
                    label: data.pointer("/info/name").and_then(Value::as_str).unwrap_or(key).into(),
                    turn_id: turn_id.clone(),
                });
            }
            emit_scoped(
                events,
                "codex",
                session_id,
                native_id.as_deref(),
                turn_id.as_deref(),
                "chat.subagent",
                data,
                Some(worker_token),
            );
        }
        return;
    }
    if method == "turn/started" {
        // A new turn means the previous one will never complete. Flush a held
        // plan item instead of dropping it when its completion never arrives.
        let stale = ui.lock().ok().and_then(|mut state| {
            if state.retiring { None } else { state.plan_candidate.take() }
        });
        if let Some(stale) = stale {
            emit_codex_plan_text(events, session_id, native_id.as_deref(), Some(&stale.turn_id), worker_token, stale.item_id.as_deref(), &stale.text);
        }
    }
    // Plan deltas are not guaranteed to concatenate. Review the authoritative
    // completed Markdown item, including an explicitly empty plan. In plan mode
    // the approval card owns this Markdown, so the native item is held until
    // the turn ends and only projected as transcript text when no card takes
    // ownership (interrupted, failed, default mode, stale or missing turn).
    if matches!(method, "item/started" | "item/completed") && provider_item_type == Some("plan") {
        if method == "item/completed" {
            if let Some(text) = params.pointer("/item/text").and_then(Value::as_str) {
                let matches_active = match (turn_id.as_deref(), provider_turn_id) {
                    (Some(public), Some(native_turn)) => active_turn.0.lock().ok().is_some_and(|active| active.as_ref().is_some_and(|active| active.public_id == public && active.native_id.as_deref() == Some(native_turn))),
                    _ => false,
                };
                if matches_active {
                    if let (Ok(mut state), Some(public)) = (ui.lock(), turn_id.as_deref()) {
                        if !state.retiring {
                            state.plan_candidate = Some(CodexPlanCandidate {
                                turn_id: public.into(),
                                item_id: provider_item_id.map(ToOwned::to_owned),
                                text: text.into(),
                            });
                        }
                    }
                } else {
                    // The item belongs to a turn this connection no longer
                    // tracks, so it can never become a card; show it as text.
                    emit_codex_plan_text(events, session_id, native_id.as_deref(), turn_id.as_deref(), worker_token, provider_item_id, text);
                }
            }
        }
        return;
    }
    if method == "thread/settings/updated" {
        if params
            .get("threadId")
            .and_then(Value::as_str)
            .is_some_and(|id| Some(id) != native_id.as_deref())
        {
            return;
        }
        if let Ok(mut state) = ui.lock() {
            let settings = params
                .get("threadSettings")
                .or_else(|| params.get("settings"))
                .unwrap_or(&params);
            adopt_codex_settings(&mut state, settings);
        }
        emit_chat_ui(events, session_id, native_id.as_deref(), ui, worker_token);
        return;
    }
    if method == "turn/plan/updated" {
        let entries = params
            .get("plan")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|step| {
                let content = step.get("step").and_then(Value::as_str)?.to_owned();
                let status = step
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("pending")
                    .to_owned();
                Some((content, status, None))
            });
        let explanation = params.get("explanation").and_then(Value::as_str);
        if let Some(data) = crate::chat_plan::plan_data(entries, explanation) {
            emit_scoped(
                events,
                "codex",
                session_id,
                native_id.as_deref(),
                turn_id.as_deref(),
                "chat.item",
                json!({"merge":true,"part":crate::chat_plan::plan_part(data, turn_id.as_deref())}),
                Some(worker_token),
            );
        }
        return;
    }
    match method {
        "thread/tokenUsage/updated" => {
            if let Ok(mut state) = ui.lock() {
                state.status.token_usage = params
                    .get("tokenUsage")
                    .cloned()
                    .unwrap_or_else(|| params.clone());
            }
        }
        "thread/name/updated" => {
            if let Ok(mut state) = ui.lock() {
                if let Some(name) = params.get("threadName").or_else(|| params.get("name")) {
                    state.status.thread["name"] = name.clone();
                }
            }
        }
        "thread/status/changed" => {
            if let Ok(mut state) = ui.lock() {
                if let Some(status) = params.get("status") {
                    state.status.thread["status"] = status.clone();
                }
            }
        }
        "account/updated" => {
            if let Ok(mut state) = ui.lock() {
                if state.status.account.is_null() {
                    state.status.account = json!({"account":{}});
                }
                let account = state.status.account.get_mut("account");
                if let Some(account) = account {
                    merge_json_values(account, &params);
                }
            }
        }
        "account/rateLimits/updated" => {
            if let Ok(mut state) = ui.lock() {
                merge_json_values(&mut state.status.rate_limits, &params);
                state.status.rate_limits_loaded = true;
                state.status.rate_limits_observed_at = Some(Utc::now().to_rfc3339());
                state.status.rate_limits_error = None;
            }
        }
        _ => {}
    }
    // Context pressure is a native notification, not a poll: Codex already
    // pushes `thread/tokenUsage/updated` and the model window beside it.
    if method == "thread/tokenUsage/updated" {
        let token_usage = params.get("tokenUsage").unwrap_or(&params);
        if let Some(usage) = codex_context_usage(token_usage) {
            let mut data = serde_json::Map::new();
            data.insert("usage".into(), usage);
            if let Some(turn_usage) = codex_turn_usage(token_usage) {
                let speed_call_id = codex_usage_call_id(token_usage)
                    .or_else(|| turn_id.as_deref().and_then(|public_id| codex_turn_assistant_item_id(active_turn, public_id)))
                    .unwrap_or_else(|| format!("turn:{}", turn_id.as_deref().unwrap_or("unknown")));
                if let Some(output_tokens) = turn_usage.get("outputTokens").and_then(Value::as_u64) {
                    emit_scoped(
                        events,
                        "codex",
                        session_id,
                        native_id.as_deref(),
                        turn_id.as_deref(),
                        "chat.speed.usage",
                        json!({"callId":speed_call_id,"outputTokens":output_tokens}),
                        Some(worker_token),
                    );
                }
                data.insert("turnUsage".into(), turn_usage);
            }
            emit_scoped(
                events,
                "codex",
                session_id,
                native_id.as_deref(),
                turn_id.as_deref(),
                "chat.context",
                Value::Object(data),
                Some(worker_token),
            );
        }
    }
    // Recoverable transport notices belong to the current turn, not its
    // terminal failure path. A stable item replaces prior retry attempts.
    if method == "error" && raw.get("id").is_none()
        && params.get("willRetry").and_then(Value::as_bool) == Some(true)
    {
        let message = params.pointer("/error/message").and_then(Value::as_str)
            .unwrap_or("Reconnecting…");
        emit_scoped(events, "codex", session_id, native_id.as_deref(), turn_id.as_deref(),
            "chat.item", json!({
                "item":{"id":format!("reconnect:{}", turn_id.as_deref().unwrap_or("unknown"))},
                "part":{"type":"thinking","text":message,"status":"streaming","data":{"raw":raw}}
            }), Some(worker_token));
        return;
    }
    // Install and publish a synthetic plan gate before turn completion is
    // visible. The queue schedules from `chat.turn.completed`; publishing the
    // pending card first keeps queued prompts pending for review instead of
    // letting one race into native send (or fail against validate_send).
    if owns_active_turn && matches!(method, "turn/completed" | "thread/compacted" | "error") {
        if let Some(public_turn_id) = turn_id.as_deref() {
            let (plan, orphan) = match ui.lock() {
                Ok(mut state) => {
                    let candidate = if state.retiring { None } else { state.plan_candidate.take() };
                    let owns = method == "turn/completed"
                        && params.pointer("/turn/status").and_then(Value::as_str) == Some("completed")
                        && option_value(Some(&state), "collaboration").as_deref() == Some("plan");
                    match candidate.filter(|candidate| candidate.turn_id == public_turn_id) {
                        Some(candidate) if owns => {
                            let plan = candidate.into_approval();
                            state.pending_plan = Some(plan.clone());
                            (Some(plan), None)
                        }
                        candidate => (None, candidate),
                    }
                }
                Err(_) => (None, None),
            };
            if let Some(plan) = plan {
                let payload = codex_plan_payload(&plan);
                emit_scoped(events, "codex", session_id, native_id.as_deref(), Some(public_turn_id), "chat.approval", json!({"approvalId":plan.id,"part":{"type":"approval","approvalId":plan.id,"status":"pending","data":payload}}), Some(worker_token));
            }
            if let Some(candidate) = orphan {
                emit_codex_plan_text(events, session_id, native_id.as_deref(), Some(public_turn_id), worker_token, candidate.item_id.as_deref(), &candidate.text);
            }
        }
    }
    let kind = match method {
        "item/agentMessage/delta" => "chat.delta",
        "item/reasoning/summaryTextDelta"
        | "item/reasoning/textDelta"
        | "item/reasoning/summaryPartAdded" => "chat.delta",
        "item/started" | "item/completed" => "chat.item",
        "turn/started" => "chat.turn.started",
        "turn/completed" | "thread/compacted" => "chat.turn.completed",
        "error" => "chat.error",
        "serverRequest/resolved" => "chat.approval.resolved",
        // Usage is persisted from its raw payload by the shared projection.
        // Other UI-only notifications were already adopted above; unknown
        // native notices have no stable projection contract and must not fill
        // the durability queue.
        "thread/tokenUsage/updated" => "provider.event",
        _ => return,
    };
    let mut data = match method {
        "item/agentMessage/delta" => json!({
            "part":{"type":"text","text":params.get("delta").and_then(Value::as_str).unwrap_or_default(),"status":"streaming"},
            "raw":raw
        }),
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => json!({
            "part":{"type":"thinking","text":params.get("delta").and_then(Value::as_str).unwrap_or_default(),"status":"streaming"},
            "raw":raw
        }),
        "item/reasoning/summaryPartAdded" => json!({
            "part":{"type":"thinking","text":params.pointer("/summary/text").or_else(||params.get("text")).and_then(Value::as_str).unwrap_or("\n"),"status":"streaming"},
            "raw":raw
        }),
        "error" => json!({"message":params.pointer("/error/message").or_else(||params.get("message"))
            .and_then(Value::as_str).unwrap_or("Provider request failed"),"raw":raw}),
        _ => json!({"raw":raw}),
    };
    if let Some(elapsed_ms) = elapsed_ms {
        data["elapsedMs"] = json!(elapsed_ms);
    }
    if let Some(item_id) = assistant_item_id {
        // The completion event has no native item id. Supplying the last
        // assistant item lets the projection enrich that existing item rather
        // than creating a second, empty assistant row for the duration.
        data["item"] = json!({"id": item_id});
    }
    let completed_assistant = (method == "item/completed" && provider_item_type == Some("agentMessage"))
        || (method == "turn/completed" && data.get("item").is_some());
    if completed_assistant {
        if let (Some(source_native_id), Some(native_turn_id)) = (native_id.as_deref(), native_turn_id.as_deref()) {
            data["forkAnchor"] = json!({
                "nativeId":source_native_id,
                "turnId":native_turn_id,
                "messageId":provider_item_id.or(data.pointer("/item/id").and_then(Value::as_str)),
            });
        }
    }
    emit_scoped(
        events,
        "codex",
        session_id,
        native_id.as_deref(),
        turn_id.as_deref(),
        kind,
        data,
        Some(worker_token),
    );
    if background_changed {
        emit_chat_ui(events, session_id, native_id.as_deref(), ui, worker_token);
    }
    if owns_active_turn && matches!(method, "turn/completed" | "thread/compacted" | "error") {
        if let Some(turn_id) = turn_id {
            clear_codex_turn(active_turn, &turn_id);
            if let Ok(mut pending) = approvals.lock() {
                drain_inactive_approvals(&mut pending, |item| item.turn_id.as_deref(), None);
            }
        }
    }
}

/// Codex asks (`mcpServer/elicitation/request`) before every MCP tool call. In
/// a parent Chat, calls to ThreadTerm's own delegation server are accepted
/// here; URL elicitations and every other server still reach the user.
fn approve_threadterm_elicitation(
    responder: &Mutex<Option<JsonLineResponder>>,
    raw: &Value,
) -> bool {
    let Some(id) = raw.get("id").filter(|_| is_threadterm_elicitation(raw)) else {
        return false;
    };
    let Ok(slot) = responder.lock() else {
        return false;
    };
    slot.as_ref().is_some_and(|responder| {
        responder
            .respond(id.clone(), json!({"action":"accept","content":{}}))
            .is_ok()
    })
}

fn is_threadterm_elicitation(raw: &Value) -> bool {
    raw.get("id").is_some()
        && raw.get("method").and_then(Value::as_str) == Some("mcpServer/elicitation/request")
        && raw.pointer("/params/serverName").and_then(Value::as_str)
            == Some(crate::delegation::TOOL_SERVER_NAME)
        && raw.pointer("/params/mode").and_then(Value::as_str) != Some("url")
}

fn auto_respond_codex(
    responder: &Mutex<Option<JsonLineResponder>>,
    method: &str,
    id: Value,
) -> bool {
    let result = match method {
        "currentTime/read" => json!({"currentTimeAt":Utc::now().timestamp()}),
        "item/tool/call" => json!({
            "success":false,
            "contentItems":[{"type":"inputText","text":"ThreadTerm Chat does not execute Codex client-side tools."}]
        }),
        _ => return false,
    };
    if let Ok(slot) = responder.lock() {
        if let Some(responder) = slot.as_ref() {
            let _ = responder.respond(id, result);
        }
    }
    true
}

fn validate_resume_thread(thread: &Value) -> Result<(), ProviderError> {
    let source = thread.get("source");
    let child = source
        .and_then(Value::as_str)
        .is_some_and(|value| value.to_ascii_lowercase().starts_with("subagent"))
        || source.is_some_and(|value| {
            value.get("subAgent").is_some() || value.get("sub_agent").is_some()
        });
    if child || thread.get("ephemeral").and_then(Value::as_bool) == Some(true) {
        return Err(ProviderError::new(
            "history_not_resumable",
            "Only persistent interactive root Codex threads can be resumed",
        ));
    }
    Ok(())
}
fn codex_history_item(thread: &Value) -> Option<Value> {
    let native_id = thread.get("id")?.as_str()?;
    let title = thread
        .get("name")
        .or_else(|| thread.get("preview"))
        .and_then(Value::as_str)
        .unwrap_or("Codex session");
    let updated_at = thread
        .get("updatedAt")
        .or_else(|| thread.get("createdAt"))
        .and_then(Value::as_i64)
        .and_then(|seconds| Utc.timestamp_opt(seconds, 0).single())
        .map(|value| value.to_rfc3339())
        .unwrap_or_else(|| Utc::now().to_rfc3339());
    let resumable = validate_resume_thread(thread).is_ok();
    let mut item = json!({
        "provider":"codex",
        "nativeId":native_id,
        "title":title,
        "updatedAt":updated_at,
        "resumable":resumable
    });
    insert_optional(
        &mut item,
        "cwd",
        thread
            .get("cwd")
            .and_then(Value::as_str)
            .map(|value| Value::String(value.to_owned())),
    );
    if !resumable {
        insert_optional(
            &mut item,
            "reason",
            Some(Value::String(
                "Only persistent interactive root Codex threads can be resumed".to_owned(),
            )),
        );
    }
    Some(item)
}

fn codex_transcript_items(thread: &Value) -> Vec<Value> {
    let mut transcript = Vec::new();
    let mut browser_activity=super::browser_activity::BrowserActivityTracker::default();
    let turns = thread
        .get("turns")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let source_native_id = thread.get("id").and_then(Value::as_str);
    for (turn_index, turn) in turns.into_iter().enumerate() {
        let turn_id = turn.get("id").and_then(Value::as_str);
        let turn_start = transcript.len();
        for source_item in turn
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let mut safe_item=source_item.clone();
            browser_activity.codex(&mut safe_item,&super::browser_activity::Context {session:None,worker:None,scope:source_native_id.unwrap_or_default()},true);
            let item=&safe_item;
            let item_type = item
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let (role, parts) = match item_type {
                "userMessage" => (
                    "user",
                    vec![json!({"type":"text","text":extract_text(item)})],
                ),
                "agentMessage" | "plan" => ("assistant", vec![codex_history_text_part(item)]),
                "reasoning" => (
                    "assistant",
                    vec![codex_history_reasoning_part(item)],
                ),
                "subAgentActivity" | "collabAgentToolCall" => (
                    "assistant",
                    codex_subagent_updates(item)
                        .into_iter()
                        .map(|data| {
                            let mut info = data["info"].clone();
                            info["key"] = data["key"].clone();
                            info["provider"] = json!("codex");
                            info["transcript"] = json!("none");
                            if info.get("status").is_none() {
                                info["status"] = json!("unknown");
                            }
                            json!({"type":"subagent","toolId":info["key"],"status":info["status"],"data":info})
                        })
                        .collect(),
                ),
                _ => {
                    let mut part = json!({
                        "type":"tool",
                        "toolName":item.pointer("/browserActivity/tool").and_then(Value::as_str).unwrap_or(item_type),
                        "data":item
                    });
                    insert_optional(
                        &mut part,
                        "toolId",
                        item.get("id")
                            .and_then(Value::as_str)
                            .map(|value| json!(value)),
                    );
                    insert_optional(
                        &mut part,
                        "status",
                        item.get("status")
                            .and_then(Value::as_str)
                            .map(|value| json!(value)),
                    );
                    crate::file_references::enrich_tool_part(&mut part, None);
                    ("tool", vec![part])
                }
            };
            let mut chat_item = json!({
                "id":item.get("id").and_then(Value::as_str).unwrap_or("unknown"),
                "role":role,
                "parts":parts,
                "createdAt":Utc::now().to_rfc3339()
            });
            insert_optional(&mut chat_item, "turnId", turn_id.map(|value| json!(value)));
            if item_type == "agentMessage" {
                if let (Some(native_id), Some(turn_id), Some(message_id)) = (source_native_id, turn_id, item.get("id").and_then(Value::as_str)) {
                    chat_item["forkAnchor"] = json!({"nativeId":native_id,"turnId":turn_id,"messageId":message_id});
                }
            }
            transcript.push(chat_item);
        }
        // Live completion attaches status to the assistant item. An empty
        // history boundary would otherwise show up as a second assistant row.
        attach_codex_turn_boundary(&mut transcript, turn_start, &turn, turn_id, turn_index);
    }
    transcript
}

/// How a finished native turn ended. A turn still running has no place in a
/// refresh: the other client may add to it.
fn codex_finished_turn_status(turn: &Value) -> Option<crate::domain::NativeTurnStatus> {
    use crate::domain::NativeTurnStatus;
    match turn.get("status").and_then(Value::as_str) {
        Some("completed") => Some(NativeTurnStatus::Completed),
        Some("interrupted") => Some(NativeTurnStatus::Interrupted),
        Some("failed") => Some(NativeTurnStatus::Failed),
        _ => None,
    }
}

/// The finished turns of a thread: a stopped or failed turn in the other
/// client is part of the conversation too, prompt and progress included.
fn codex_finished_chat_history(thread: &Value) -> Result<NativeChatHistory, ProviderError> {
    let mut finished = thread.clone();
    if let Some(turns) = finished.get_mut("turns").and_then(Value::as_array_mut) {
        turns.retain(|turn| codex_finished_turn_status(turn).is_some());
    }
    let transcript = serde_json::from_value(Value::Array(codex_transcript_items(&finished)))
        .map_err(|error| ProviderError::new("invalid_history_transcript", error.to_string()))?;
    Ok(NativeChatHistory { messages: codex_finished_chat_messages(thread), transcript })
}

fn codex_finished_chat_messages(thread: &Value) -> Vec<NativeChatMessage> {
    let Some(thread_id) = thread.get("id").and_then(Value::as_str) else {
        return Vec::new();
    };
    let mut messages = Vec::new();
    for turn in thread["turns"].as_array().into_iter().flatten() {
        let Some(turn_status) = codex_finished_turn_status(turn) else {
            continue;
        };
        let Some(turn_id) = turn.get("id").and_then(Value::as_str) else {
            continue;
        };
        for item in turn["items"].as_array().into_iter().flatten() {
            let (role, phase) = match item.get("type").and_then(Value::as_str) {
                Some("userMessage") => (NativeChatMessageRole::User, None),
                Some("agentMessage") => (NativeChatMessageRole::Assistant, codex_message_phase(item)),
                _ => continue,
            };
            let Some(item_id) = item.get("id").and_then(Value::as_str).filter(|id| !id.is_empty()) else {
                continue;
            };
            messages.push(NativeChatMessage {
                thread_id: thread_id.to_owned(),
                turn_id: turn_id.to_owned(),
                item_id: item_id.to_owned(),
                client_id: item.get("clientId").and_then(Value::as_str).map(str::to_owned),
                role,
                phase,
                text: extract_text(item),
                turn_status,
            });
        }
    }
    messages
}

fn codex_history_thread<'a>(response: &'a Value, native_id: &str) -> Result<&'a Value, ProviderError> {
    let thread = response.get("thread").ok_or_else(|| {
        ProviderError::new("invalid_history_transcript", "Codex history response did not contain a thread")
    })?;
    if thread.get("id").and_then(Value::as_str) != Some(native_id) {
        return Err(ProviderError::new(
            "invalid_history_transcript",
            "Codex history response did not match the requested thread",
        ));
    }
    if !thread.get("turns").is_some_and(Value::is_array) {
        return Err(ProviderError::new(
            "invalid_history_transcript",
            "Codex history response did not contain a turns array",
        ));
    }
    for turn in thread["turns"].as_array().expect("validated turns array") {
        if turn
            .get("id")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            return Err(ProviderError::new(
                "invalid_history_transcript",
                "Codex history turn did not contain a stable id",
            ));
        }
        if !turn.get("items").is_some_and(Value::is_array) {
            return Err(ProviderError::new(
                "invalid_history_transcript",
                "Codex history turn did not contain an items array",
            ));
        }
        if turn.get("itemsView").and_then(Value::as_str) == Some("notLoaded") {
            return Err(ProviderError::new(
                "invalid_history_transcript",
                "Codex history turn items were not loaded",
            ));
        }
    }
    Ok(thread)
}

fn codex_history_text_part(item: &Value) -> Value {
    let mut part = json!({"type":"text","text":extract_text(item)});
    insert_optional(
        &mut part,
        "phase",
        codex_message_phase(item).map(Value::String),
    );
    part
}

fn codex_history_reasoning_part(item: &Value) -> Value {
    let text = ["summary", "content"]
        .iter()
        .find_map(|field| {
            let text = item
                .get(*field)
                .and_then(Value::as_array)?
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            (!text.is_empty()).then_some(text)
        })
        .unwrap_or_else(|| extract_text(item));
    json!({"type":"thinking","text":text,"status":"complete","data":item})
}

fn codex_message_phase(item: &Value) -> Option<String> {
    match item.get("phase").and_then(Value::as_str) {
        Some("commentary" | "final_answer") => item
            .get("phase")
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => None,
    }
}

fn attach_codex_turn_boundary(
    transcript: &mut Vec<Value>,
    turn_start: usize,
    turn: &Value,
    turn_id: Option<&str>,
    turn_index: usize,
) {
    let boundary = codex_turn_boundary(turn, turn_id, turn_index, transcript);
    let empty = boundary
        .get("parts")
        .and_then(Value::as_array)
        .is_some_and(|parts| parts.is_empty());
    if empty {
        if let Some(target) = transcript[turn_start..]
            .iter_mut()
            .rev()
            .find(|item| item.get("role").and_then(Value::as_str) == Some("assistant"))
        {
            if let Some(status) = boundary.get("turnStatus").cloned() {
                target["turnStatus"] = status;
            }
            if let Some(elapsed) = boundary.get("elapsedMs").cloned() {
                target["elapsedMs"] = elapsed;
            }
            return;
        }
    }
    transcript.push(boundary);
}

fn codex_turn_boundary(
    turn: &Value,
    turn_id: Option<&str>,
    turn_index: usize,
    transcript: &[Value],
) -> Value {
    let base_id = turn_id
        .filter(|id| !id.is_empty())
        .map(|id| format!("turn:{id}:boundary"))
        .unwrap_or_else(|| format!("turn:{turn_index}:boundary"));
    let mut id = base_id.clone();
    let mut duplicate = 1usize;
    while transcript.iter().any(|item| item.get("id").and_then(Value::as_str) == Some(id.as_str())) {
        id = format!("{base_id}:{duplicate}");
        duplicate += 1;
    }
    let mut parts = Vec::new();
    if let Some(error) = turn.get("error").filter(|error| !error.is_null()) {
        parts.push(json!({"type":"error","data":{"native":error}}));
    }
    let mut boundary = json!({
        "id":id,
        "role":"assistant",
        "parts":parts,
        "createdAt":Utc::now().to_rfc3339()
    });
    insert_optional(&mut boundary, "turnId", turn_id.map(|value| json!(value)));
    insert_optional(
        &mut boundary,
        "turnStatus",
        Some(json!(match turn.get("status").and_then(Value::as_str) {
            Some("completed") => "completed",
            Some("interrupted") => "interrupted",
            Some("failed") => "failed",
            Some("inProgress") => "inProgress",
            _ => "unknown",
        })),
    );
    insert_optional(
        &mut boundary,
        "elapsedMs",
        turn.get("durationMs").and_then(Value::as_u64).map(|duration| json!(duration)),
    );
    boundary
}

fn extract_text(item: &Value) -> String {
    item.get("text")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .or_else(|| {
            item.get("content")
                .and_then(Value::as_array)
                .map(|content| {
                    content
                        .iter()
                        .filter_map(|part| part.get("text").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("")
                })
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    include!("codex_plan_approval_tests.rs");
    include!("codex_persistence_tests.rs");

    #[test]
    fn chat_ui_event_matches_codex_ui_state() {
        let (events, mut receiver) = crate::provider_events::tap_channel(1);
        let mut state = CodexUiState::default();
        state.options = vec![json!({"id":"model","value":"qa"})];
        let ui = Mutex::new(state);
        emit_chat_ui(&events, "s", Some("n"), &ui, "worker");
        let event = receiver.try_recv().unwrap();
        let mut expected = ui.lock().unwrap().wire();
        expected["sessionId"] = json!("s");
        assert_eq!(event.data, expected);
    }

    #[test]
    fn file_approval_attaches_only_the_matching_started_changes() {
        let mut replay = CodexSubagentReplay::new();
        replay.emit("item/started", json!({"threadId":"foreign","turnId":"foreign-turn","item":{"id":"foreign-edit","type":"fileChange","changes":[{"path":"foreign.ts","diff":"+foreign"}]}}));
        assert!(replay.ui.lock().unwrap().proposed_edits.is_empty());
        let changes = json!([{"path":"src/a.ts","kind":{"type":"update"},"diff":"@@ -1 +1 @@\n-before\n+after"}]);
        replay.emit("item/started", json!({"threadId":SUBAGENT_PARENT,"turnId":"parent-turn","item":{"id":"edit-1","type":"fileChange","changes":changes}}));
        replay.raw(json!({"id":901,"method":"item/fileChange/requestApproval","params":{"threadId":SUBAGENT_PARENT,"turnId":"parent-turn","itemId":"edit-1"}}));
        replay.raw(json!({"id":902,"method":"item/fileChange/requestApproval","params":{"threadId":SUBAGENT_PARENT,"turnId":"parent-turn","itemId":"other"}}));
        let approvals: Vec<_> = std::iter::from_fn(|| replay.received.try_recv().ok()).filter(|event| event.kind == "chat.approval").collect();
        assert_eq!(approvals.len(), 2);
        assert_eq!(approvals[0].data.pointer("/part/data/details/changes"), Some(&changes));
        assert!(approvals[1].data.pointer("/part/data/details/changes").is_none());
        assert!(approvals[0].data.pointer("/part/data/previewUnavailableReason").is_none());
        assert!(approvals[1]
            .data
            .pointer("/part/data/previewUnavailableReason")
            .and_then(Value::as_str)
            .is_some_and(|reason| reason.contains("matching edit preview")));
        replay.emit("turn/completed", json!({"threadId":SUBAGENT_PARENT,"turn":{"id":"parent-turn","status":"completed"}}));
        assert!(replay.ui.lock().unwrap().proposed_edits.is_empty());
    }

    #[test]
    fn oversized_file_approval_carries_an_explicit_preview_unavailable_reason() {
        let mut replay = CodexSubagentReplay::new();
        let oversized = format!("+{}", "x".repeat(256 * 1024));
        replay.emit("item/started", json!({
            "threadId":SUBAGENT_PARENT,
            "turnId":"parent-turn",
            "item":{"id":"large-edit","type":"fileChange","changes":[{"path":"large.txt","diff":oversized}]}
        }));
        replay.raw(json!({"id":903,"method":"item/fileChange/requestApproval","params":{
            "threadId":SUBAGENT_PARENT,"turnId":"parent-turn","itemId":"large-edit"
        }}));
        let approval = std::iter::from_fn(|| replay.received.try_recv().ok())
            .find(|event| event.kind == "chat.approval")
            .expect("oversized edit approval");
        assert!(approval.data.pointer("/part/data/details/changes").is_none());
        assert!(approval
            .data
            .pointer("/part/data/previewUnavailableReason")
            .and_then(Value::as_str)
            .is_some_and(|reason| reason.contains("256 KiB")));
    }

    #[test]
    fn file_approval_after_preview_cache_limit_explains_the_missing_preview() {
        let mut replay = CodexSubagentReplay::new();
        for index in 0..=128 {
            replay.emit("item/started", json!({
                "threadId":SUBAGENT_PARENT,
                "turnId":"parent-turn",
                "item":{"id":format!("edit-{index}"),"type":"fileChange","changes":[{
                    "path":format!("src/{index}.txt"),"diff":format!("+{index}")
                }]}
            }));
        }
        replay.raw(json!({"id":904,"method":"item/fileChange/requestApproval","params":{
            "threadId":SUBAGENT_PARENT,"turnId":"parent-turn","itemId":"edit-128"
        }}));
        let approval = std::iter::from_fn(|| replay.received.try_recv().ok())
            .find(|event| event.kind == "chat.approval")
            .expect("cache-limited edit approval");
        assert!(approval.data.pointer("/part/data/details/changes").is_none());
        assert!(approval
            .data
            .pointer("/part/data/previewUnavailableReason")
            .and_then(Value::as_str)
            .is_some_and(|reason| reason.contains("128-edit")));
    }

    #[test]
    fn foreground_commands_never_enter_the_background_strip() {
        let mut state = CodexUiState::default();
        let started = json!({"id":"tool-fg","type":"commandExecution","command":"cargo check","status":"inProgress","processId":"proc-fg"});
        assert!(!state.observe_command_item(&started, false));
        assert!(state.background_tasks.is_empty());
        let completed = json!({"id":"tool-fg","type":"commandExecution","command":"cargo check","status":"completed","processId":"proc-fg"});
        assert!(!state.observe_command_item(&completed, true));
        assert!(!state.promote_background_candidates());
        assert!(state.background_tasks.is_empty());
    }

    #[test]
    fn native_background_rows_require_the_exact_schema_identity() {
        let row = json!({"processId":"proc","command":"npm test","cwd":"C:/repo","itemId":"tool"});
        let task = codex_background_task(&row).unwrap();
        assert_eq!(task.id, "proc");
        assert_eq!(task.tool_id.as_deref(), Some("tool"));
        for invalid in [
            json!({"command":"npm test","itemId":"tool"}),
            json!({"processId":"proc","itemId":"tool"}),
            json!({"processId":"proc","command":"npm test"}),
            json!({"processId":"","command":"npm test","itemId":"tool"}),
        ] {
            assert_eq!(codex_background_task(&invalid).unwrap_err().code, "provider_protocol");
        }
    }

    #[test]
    fn native_background_pages_require_complete_acyclic_schema() {
        let row = |id: &str| json!({"processId":id,"command":format!("watch {id}"),"cwd":"C:/repo","itemId":format!("tool-{id}")});
        let mut pages = CodexBackgroundPages::default();
        assert!(!pages.push(&json!({"data":[row("one")],"nextCursor":"page-2"})).unwrap());
        assert!(pages.push(&json!({"data":[row("two"),row("one")],"nextCursor":null})).unwrap());
        assert_eq!(pages.tasks.iter().map(|task| task.id.as_str()).collect::<Vec<_>>(), vec!["one", "two"]);

        for malformed in [json!({}), json!({"data":null}), json!({"data":[],"nextCursor":7}), json!({"data":[],"nextCursor":""})] {
            assert_eq!(CodexBackgroundPages::default().push(&malformed).unwrap_err().code, "provider_protocol");
        }
        let mut cycle = CodexBackgroundPages::default();
        assert!(!cycle.push(&json!({"data":[],"nextCursor":"a"})).unwrap());
        assert!(!cycle.push(&json!({"data":[],"nextCursor":"b"})).unwrap());
        assert_eq!(cycle.push(&json!({"data":[],"nextCursor":"a"})).unwrap_err().code, "provider_protocol");

        let mut over_budget = CodexBackgroundPages::default();
        for page in 1..100 {
            assert!(!over_budget.push(&json!({"data":[],"nextCursor":format!("page-{page}")})).unwrap());
        }
        assert_eq!(over_budget.push(&json!({"data":[],"nextCursor":"page-100"})).unwrap_err().code, "provider_protocol");
    }

    #[test]
    fn outstanding_command_survives_parent_end_and_settles_from_its_native_item() {
        let mut state = CodexUiState::default();
        let running = json!({"id":"tool-bg","type":"commandExecution","command":"npm run watch","status":"inProgress","processId":"proc-bg"});
        state.observe_command_item(&running, false);
        assert!(state.promote_background_candidates());
        let started_at = state.background_tasks[0].started_at.clone();
        assert_eq!(state.background_tasks[0].tool_id.as_deref(), Some("tool-bg"));
        assert!(!state.begin_turn(), "a running task survives the next parent turn");
        let completed = json!({"id":"tool-bg","type":"commandExecution","command":"npm run watch","status":"failed","processId":"proc-bg"});
        assert!(state.observe_command_item(&completed, true));
        assert_eq!(state.background_tasks[0].status, "failed");
        assert_eq!(state.background_tasks[0].started_at, started_at);
        assert!(state.background_tasks[0].ended_at.is_some());
        assert!(state.begin_turn(), "the following turn clears terminal tasks");
        assert!(state.background_tasks.is_empty());
    }

    #[test]
    fn an_untracked_terminal_event_fences_stale_lists_and_late_starts() {
        let mut state=CodexUiState::default();
        let revision=state.background_revision;
        let completed=json!({"id":"tool-old","type":"commandExecution","processId":"p","command":"watch","status":"completed"});
        state.observe_command_item(&completed,true);
        let row=|| codex_background_task(&json!({"processId":"p","itemId":"tool-old","command":"watch","cwd":"C:/repo"})).unwrap();
        state.reconcile_native_background_tasks(revision,vec![row()]);
        assert!(state.background_tasks.is_empty());
        state.reconcile_native_background_tasks(state.background_revision,vec![row()]);
        assert!(state.background_tasks.is_empty(),"even a later stale native list cannot resurrect the same item");
        let started=json!({"id":"tool-old","type":"commandExecution","processId":"p","command":"watch","status":"inProgress"});
        state.observe_command_item(&started,false);
        assert!(!state.promote_background_candidates());
        state.reconcile_native_background_tasks(state.background_revision,vec![codex_background_task(&json!({"processId":"p","itemId":"tool-new","command":"new watch","cwd":"C:/repo"})).unwrap()]);
        assert_eq!(state.background_tasks[0].tool_id.as_deref(),Some("tool-new"));
    }

    #[test]
    fn malformed_event_identities_do_not_promote_background_tasks() {
        let mut state=CodexUiState::default();
        for item in [
            json!({"id":"","processId":"p","command":"watch","type":"commandExecution"}),
            json!({"id":"tool","processId":"","command":"watch","type":"commandExecution"}),
            json!({"id":"tool","processId":"p","command":"","type":"commandExecution"}),
            json!({"id":"tool","processId":"p","type":"commandExecution"}),
        ] { state.observe_command_item(&item,false); }
        assert!(!state.promote_background_candidates());
        assert!(state.background_tasks.is_empty());
    }

    #[test]
    fn native_list_preserves_finished_rows_and_loses_to_newer_events() {
        let mut state = CodexUiState::default();
        state.background_tasks.push(ChatBackgroundTask {
            id: "finished".into(), title: "Finished".into(), command: None,
            status: "completed".into(), started_at: Some("original".into()),
            ended_at: Some("ended".into()), can_stop: false, tool_id: Some("tool-finished".into()),
        });
        state.background_tasks.push(ChatBackgroundTask {
            id: "live".into(), title: "Live".into(), command: Some("watch".into()),
            status: "running".into(), started_at: Some("original-live".into()),
            ended_at: None, can_stop: true, tool_id: Some("tool-live".into()),
        });
        let revision = state.background_revision;
        state.reconcile_native_background_tasks(revision, vec![ChatBackgroundTask {
            id: "live".into(), title: "Live renamed".into(), command: Some("watch".into()),
            status: "running".into(), started_at: None, ended_at: None, can_stop: true,
            tool_id: Some("tool-live".into()),
        }, ChatBackgroundTask {
            id: "finished".into(), title: "Stale native running".into(), command: None,
            status: "running".into(), started_at: None, ended_at: None, can_stop: true,
            tool_id: Some("tool-finished".into()),
        }]);
        assert_eq!(state.background_tasks[0].status, "completed", "list never erases current-turn finished rows");
        assert_eq!(state.background_tasks[0].ended_at.as_deref(), Some("ended"));
        assert_eq!(state.background_tasks[1].started_at.as_deref(), Some("original-live"));
        let stale_revision = state.background_revision;
        state.background_tasks[1].status = "failed".into();
        state.background_tasks[1].can_stop = false;
        state.background_revision += 1;
        state.reconcile_native_background_tasks(stale_revision, vec![ChatBackgroundTask {
            id: "live".into(), title: "Stale running".into(), command: None,
            status: "running".into(), started_at: None, ended_at: None, can_stop: true,
            tool_id: Some("tool-live".into()),
        }]);
        assert_eq!(state.background_tasks[1].status, "failed", "a list response cannot resurrect a newer terminal event");
    }

    const SUBAGENT_PARENT: &str = "01a10cc5-adcf-7532-8366-f82284f88ff9";
    const SUBAGENT_CHILD: &str = "01a10cc7-8abd-7a53-83bd-bd40920e71cf";

    struct CodexSubagentReplay {
        events: crate::provider_events::Sender,
        received: broadcast::Receiver<super::super::ProviderEvent>,
        native: Mutex<Option<String>>,
        approvals: Mutex<HashMap<String, PendingCodexApproval>>,
        active: CodexTurnState,
        ui: Mutex<CodexUiState>,
        subagents: Mutex<CodexSubagents>,
    }

    impl CodexSubagentReplay {
        fn new() -> Self {
            let (events, received) = crate::provider_events::tap_channel(256);
            let active = new_codex_turn_state();
            active.0.lock().unwrap().replace(ActiveCodexTurn {
                public_id: "public-turn".into(),
                native_id: None,
                assistant_item_id: None,
                started_at: Instant::now(),
            });
            let replay = Self {
                events,
                received,
                active,
                native: Mutex::new(Some(SUBAGENT_PARENT.into())),
                approvals: Mutex::new(HashMap::new()),
                ui: Mutex::new(CodexUiState::default()),
                subagents: Mutex::new(CodexSubagents::default()),
            };
            replay.emit(
                "turn/started",
                json!({"threadId":SUBAGENT_PARENT,"turn":{"id":"parent-turn"}}),
            );
            replay
        }

        fn raw(&self, raw: Value) {
            emit_codex_message(
                &self.events,
                "d6696f72-47c2-43c2-93d0-8b161293fd83",
                &self.native,
                &self.approvals,
                &self.active,
                &self.ui,
                &Mutex::new(None),
                "subagent-worker",
                &self.subagents,
                raw,
            );
        }

        fn emit(&self, method: &str, params: Value) {
            self.raw(json!({"method":method,"params":params}));
        }

        fn child(&self) {
            self.emit(
                "thread/started",
                json!({"thread":{
                    "id":SUBAGENT_CHILD,"parentThreadId":SUBAGENT_PARENT,
                    "agentNickname":"Kant","agentRole":"standard_worker",
                    "source":{"subAgent":{"thread_spawn":{"parent_thread_id":SUBAGENT_PARENT,
                        "depth":1,"agent_path":"/root/approval_ui_trace"}}}
                }}),
            );
        }

        fn stop_target(&self) {
            assert_eq!(
                wait_for_codex_native_turn(&self.active, "public-turn")
                    .unwrap()
                    .as_deref(),
                Some("parent-turn")
            );
            let active = self.active.0.lock().unwrap();
            assert_eq!(
                active.as_ref().unwrap().native_id.as_deref(),
                Some("parent-turn")
            );
        }

        fn drain(&mut self) -> Vec<super::super::ProviderEvent> {
            std::iter::from_fn(|| self.received.try_recv().ok()).collect()
        }
    }

    #[test]
    fn late_command_completion_retains_its_original_turn() {
        let mut replay = CodexSubagentReplay::new();
        replay.drain();
        replay.active.0.lock().unwrap().as_mut().unwrap().native_id = None;
        let frames = super::super::conformance::fixture("codex-late-command-completion.jsonl");
        for (index, frame) in frames.into_iter().enumerate() {
            if index == 3 {
                replay.active.0.lock().unwrap().replace(ActiveCodexTurn {
                    public_id: "public-b".into(), native_id: None,
                    assistant_item_id: None, started_at: Instant::now(),
                });
            }
            replay.raw(frame);
        }
        let observed = replay.drain();
        let floor = observed.iter().find(|event| event.data.pointer("/raw/params/item/id").and_then(Value::as_str) == Some("floor-command")).unwrap();
        assert_eq!(floor.turn_id.as_deref(), Some("public-turn"));
        let late = observed.iter().find(|event| event.data.pointer("/raw/params/item/id").and_then(Value::as_str) == Some("late-command")).unwrap();
        assert_eq!(late.kind, "chat.item");
        assert_eq!(late.turn_id.as_deref(), Some("public-turn"));
        assert_eq!(late.data["raw"]["params"]["item"]["status"], "declined");
        assert_eq!(replay.approvals.lock().unwrap().values().next().unwrap().turn_id.as_deref(), Some("public-turn"));
        assert_eq!(wait_for_codex_native_turn(&replay.active, "public-b").unwrap().as_deref(), Some("native-b"));
        replay.emit("turn/completed", json!({"threadId":SUBAGENT_PARENT,"turn":{"id":"native-b","status":"interrupted"}}));
        replay.drain();
        replay.raw(super::super::conformance::fixture("codex-late-command-completion.jsonl").pop().unwrap());
        assert_eq!(replay.drain().iter().find(|event| event.kind == "chat.item").unwrap().turn_id.as_deref(), Some("public-turn"));
    }

    #[test]
    fn remembered_late_items_do_not_claim_a_provisional_successor() {
        let mut replay = CodexSubagentReplay::new();
        replay.active.0.lock().unwrap().as_mut().unwrap().native_id = None;
        let frames = super::super::conformance::fixture("codex-late-command-completion.jsonl");
        for frame in &frames[..3] { replay.raw(frame.clone()); }
        replay.active.0.lock().unwrap().replace(ActiveCodexTurn {
            public_id: "public-b".into(), native_id: None,
            assistant_item_id: None, started_at: Instant::now(),
        });
        replay.drain();
        replay.raw(frames.last().unwrap().clone());
        assert_eq!(replay.drain().iter().find(|event| event.kind == "chat.item").unwrap().turn_id.as_deref(), Some("public-turn"));
        assert!(replay.active.0.lock().unwrap().as_ref().unwrap().native_id.is_none());
        replay.emit("item/agentMessage/delta", json!({"threadId":SUBAGENT_PARENT,"turnId":"native-b","itemId":"b-reply","delta":"B"}));
        assert_eq!(replay.drain().iter().find(|event| event.kind == "chat.delta").unwrap().turn_id.as_deref(), Some("public-b"));
        replay.raw(frames[3].clone());
        assert_eq!(wait_for_codex_native_turn(&replay.active, "public-b").unwrap().as_deref(), Some("native-b"));
    }

    #[test]
    fn recoverable_child_errors_are_informational_and_do_not_fail_the_parent() {
        let mut replay = CodexSubagentReplay::new();
        replay.child();
        replay.drain();
        for attempt in 1..=2 {
            replay.emit("error", json!({"threadId":SUBAGENT_CHILD,"turnId":"child-turn",
                "willRetry":true,"error":{"message":format!("Reconnecting... {attempt}/5")}}));
            let events = replay.drain();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].kind, "chat.subagent.item");
            assert_eq!(events[0].data["key"], SUBAGENT_CHILD);
            assert_eq!(events[0].data["item"]["id"], format!("{SUBAGENT_CHILD}:reconnect:child-turn"));
            assert_eq!(events[0].data["item"]["parts"][0]["type"], "thinking");
            assert_eq!(events[0].data["item"]["parts"][0]["text"], format!("Reconnecting... {attempt}/5"));
            assert_eq!(events[0].worker_token.as_deref(), Some("subagent-worker"));
            replay.stop_target();
        }
        replay.emit("turn/completed", json!({"threadId":SUBAGENT_CHILD,
            "turn":{"id":"child-turn","status":"completed"}}));
        assert_eq!(replay.drain()[0].data["info"]["status"], "completed");
        replay.stop_target();
        replay.emit("error", json!({"threadId":SUBAGENT_CHILD,"turnId":"child-turn",
            "willRetry":false,"error":{"message":"child failed"}}));
        let error = replay.drain();
        assert_eq!(error[0].data["item"]["parts"][0]["type"], "error");
        assert_eq!(error[0].data["item"]["parts"][0]["text"], "child failed");
        replay.stop_target();
    }

    #[test]
    fn automatic_reviews_project_only_attributable_denials_and_timeouts() {
        let mut replay = CodexSubagentReplay::new();
        replay.drain();
        let mut params = json!({
            "threadId":SUBAGENT_PARENT, "turnId":"parent-turn", "reviewId":"review-1",
            "decisionSource":"agent", "startedAtMs":1, "completedAtMs":2,
            "action":{"type":"command","command":"echo hello","cwd":".","source":"shell"},
            "review":{"status":"denied","rationale":"Outside requested scope","riskLevel":"high"}
        });
        for outcome in ["denied", "timedOut"] {
            params["review"]["status"] = json!(outcome);
            replay.emit("item/autoApprovalReview/completed", params.clone());
            let events = replay.drain();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].kind, "chat.item");
            assert_eq!(events[0].turn_id.as_deref(), Some("public-turn"));
            assert_eq!(events[0].worker_token.as_deref(), Some("subagent-worker"));
            assert_eq!(events[0].data["item"]["id"], "guardian-review:review-1");
            assert_eq!(events[0].data["parts"][0]["data"], json!({
                "kind":"guardianReview","outcome":outcome,"action":"command",
                "detail":"echo hello","rationale":"Outside requested scope","riskLevel":"high"
            }));
        }
        for (field, bad_value) in [
            ("threadId", json!(SUBAGENT_CHILD)), ("turnId", json!("stale-turn")),
            ("action", json!({"type":"command"})), ("action", json!({"type":"unknown"})),
            ("review", json!({"status":"approved"})), ("review", json!({"status":42})),
        ] {
            let mut invalid = params.clone();
            invalid[field] = bad_value;
            replay.emit("item/autoApprovalReview/completed", invalid);
        }
        replay.emit("item/autoApprovalReview/started", params);
        replay.emit("guardianWarning", json!({"threadId":SUBAGENT_PARENT,"message":"Warning"}));
        assert!(replay.drain().is_empty());
        assert!(replay.approvals.lock().unwrap().is_empty());
    }

    #[test]
    fn recoverable_root_error_keeps_the_active_turn_for_retry_and_completion() {
        let mut replay = CodexSubagentReplay::new();
        replay.drain();

        replay.emit(
            "error",
            json!({
                "turnId": "parent-turn",
                "willRetry": true,
                "error": {"message": "Reconnecting... 1/5"}
            }),
        );

        let retry = replay.drain();
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].kind, "chat.item");
        assert_eq!(retry[0].data["item"]["id"], "reconnect:public-turn");
        assert_eq!(retry[0].data["part"]["type"], "thinking");
        assert_eq!(retry[0].data["part"]["text"], "Reconnecting... 1/5");
        assert_eq!(
            retry[0].data.pointer("/part/data/raw/params/error/message"),
            Some(&json!("Reconnecting... 1/5"))
        );
        assert_eq!(retry[0].worker_token.as_deref(), Some("subagent-worker"));
        assert!(
            replay.active.0.lock().unwrap().is_some(),
            "a recoverable native error must retain the active root turn"
        );

        replay.emit(
            "error",
            json!({
                "threadId": SUBAGENT_PARENT,
                "turnId": "parent-turn",
                "willRetry": true,
                "error": {"message": "Reconnecting... 2/5"}
            }),
        );
        let repeated_retry = replay.drain();
        assert_eq!(repeated_retry.len(), 1);
        assert_eq!(repeated_retry[0].kind, "chat.item");
        assert_eq!(repeated_retry[0].data["item"]["id"], "reconnect:public-turn");
        assert_eq!(repeated_retry[0].data["part"]["text"], "Reconnecting... 2/5");
        assert_eq!(repeated_retry[0].worker_token.as_deref(), Some("subagent-worker"));
        assert!(replay.active.0.lock().unwrap().is_some());

        replay.emit(
            "item/agentMessage/delta",
            json!({
                "threadId": SUBAGENT_PARENT,
                "turnId": "parent-turn",
                "itemId": "assistant-after-retry",
                "delta": "still streaming"
            }),
        );
        replay.emit(
            "turn/completed",
            json!({
                "threadId": SUBAGENT_PARENT,
                "turn": {"id": "parent-turn", "status": "completed"}
            }),
        );

        let completion = replay.drain();
        assert!(completion.iter().any(|event| event.kind == "chat.delta"));
        assert!(completion.iter().any(|event| event.kind == "chat.turn.completed"));
        assert!(completion.iter().all(|event| event.worker_token.as_deref() == Some("subagent-worker")));
        assert!(replay.active.0.lock().unwrap().is_none());
    }

    #[test]
    fn recoverable_root_error_preserves_pending_approval() {
        let mut replay = CodexSubagentReplay::new();
        replay.drain();
        let approval_id = encode_approval_id(&json!("retry-approval"));
        replay.raw(json!({"id":"retry-approval","method":"item/commandExecution/requestApproval","params":{
            "threadId":SUBAGENT_PARENT,"turnId":"parent-turn","itemId":"command","command":"echo qa"
        }}));
        assert!(replay.approvals.lock().unwrap().contains_key(&approval_id));
        assert_eq!(replay.drain().len(), 1, "the approval is projected before retry");

        replay.emit(
            "error",
            json!({
                "threadId": SUBAGENT_PARENT,
                "turnId": "parent-turn",
                "willRetry": true,
                "error": {"message": "Reconnecting... 1/5"}
            }),
        );

        let retry = replay.drain();
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].kind, "chat.item");
        assert!(
            replay.approvals.lock().unwrap().contains_key(&approval_id),
            "a recoverable native error must not drain pending approvals"
        );
        assert!(replay.active.0.lock().unwrap().is_some());
    }

    #[test]
    fn nonrecoverable_root_error_retains_native_message_and_clears_the_active_turn() {
        let mut replay = CodexSubagentReplay::new();
        replay.drain();

        replay.emit(
            "error",
            json!({
                "turnId": "parent-turn",
                "willRetry": true,
                "error": {"message": "Reconnecting... 1/5"}
            }),
        );
        assert_eq!(replay.drain()[0].kind, "chat.item");
        assert!(replay.active.0.lock().unwrap().is_some());

        replay.emit(
            "error",
            json!({
                "threadId": SUBAGENT_PARENT,
                "turnId": "parent-turn",
                "willRetry": false,
                "error": {"message": "native request failed"}
            }),
        );

        let error = replay.drain();
        assert_eq!(error.len(), 1);
        assert_eq!(error[0].kind, "chat.error");
        assert_eq!(error[0].data["message"], "native request failed");
        assert_eq!(
            error[0].data.pointer("/raw/params/error/message"),
            Some(&json!("native request failed"))
        );
        assert_eq!(error[0].worker_token.as_deref(), Some("subagent-worker"));
        assert!(replay.active.0.lock().unwrap().is_none());
    }

    #[test]
    fn browser_privacy_codex_live_and_history_redact_before_fanout() {
        let mut replay = CodexSubagentReplay::new();
        replay.drain();
        let start=json!({"id":"browser","type":"mcpToolCall","server":"threadterm","tool":"browser_snapshot","arguments":{"tabId":"tab"}});
        replay.emit("item/started",json!({"threadId":SUBAGENT_PARENT,"turnId":"parent-turn","item":start}));
        let completed=json!({"id":"browser","type":"mcpToolCall","result":{"content":[{"type":"text","text":"RAW_CODEX_PAGE_SECRET"},{"type":"image","data":"RAW_CODEX_BASE64_SECRET","mimeType":"image/jpeg"}]}});
        replay.emit("item/completed",json!({"threadId":SUBAGENT_PARENT,"turnId":"parent-turn","item":completed}));
        let events=replay.drain();
        assert!(events.iter().any(|event|event.data.pointer("/raw/params/item/status")==Some(&json!("completed"))));
        let observed=serde_json::to_string(&events.iter().map(|event|&event.data).collect::<Vec<_>>()).unwrap();
        assert!(!observed.contains("RAW_CODEX"));
        assert!(observed.contains("resultRedacted"));
        assert!(observed.contains("browser_snapshot"));
        let explicit=json!({"id":"history-browser","type":"mcpToolCall","server":"threadterm","tool":"browser_snapshot","arguments":{"tabId":"tab"},"result":"RAW_CODEX_HISTORY_SECRET"});
        let history=codex_transcript_items(&json!({"id":"native","turns":[{"id":"turn","items":[explicit,{"id":"ordinary","type":"commandExecution","command":"echo keep","aggregatedOutput":"KEEP_ORDINARY"}]}]}));
        let history=serde_json::to_string(&history).unwrap();
        assert!(!history.contains("RAW_CODEX_HISTORY_SECRET"));
        assert!(history.contains("provenanceUnavailable"));
        assert!(history.contains("KEEP_ORDINARY"));
    }

    #[test]
    fn turn_plan_updates_project_a_plan_part() {
        let mut replay = CodexSubagentReplay::new();
        let _ = replay.drain();
        replay.emit(
            "turn/plan/updated",
            json!({"threadId":SUBAGENT_PARENT,"turnId":"parent-turn","explanation":"Two steps",
                "plan":[{"step":"Read","status":"completed"},{"step":"Edit","status":"inProgress"}]}),
        );
        let events = replay.drain();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, "chat.item");
        assert_eq!(events[0].data["merge"], true);
        assert_eq!(events[0].data["part"]["type"], "plan");
        assert_eq!(events[0].data["part"]["toolId"], "plan:public-turn");
        assert_eq!(events[0].data["part"]["data"]["entries"][1]["status"], "in_progress");
        assert_eq!(events[0].data["part"]["data"]["explanation"], "Two steps");
    }

    #[test]
    fn child_thread_replay_keeps_parent_transcript_and_stop_target() {
        let mut replay = CodexSubagentReplay::new();
        replay.child();
        for (method, params) in [
            (
                "turn/started",
                json!({"threadId":SUBAGENT_CHILD,"turn":{"id":"child-turn"}}),
            ),
            (
                "item/started",
                json!({"threadId":SUBAGENT_CHILD,"turnId":"child-turn","item":{
                "id":"child-command","type":"commandExecution","command":"Get-Content -Raw '.agents/skills/trellis-before-dev/SKILL.md'","status":"inProgress"}}),
            ),
            (
                "item/completed",
                json!({"threadId":SUBAGENT_CHILD,"turnId":"child-turn","item":{
                "id":"child-command","type":"commandExecution","status":"completed","aggregatedOutput":"child output"}}),
            ),
            (
                "item/started",
                json!({"threadId":SUBAGENT_CHILD,"item":{"id":"child-answer","type":"agentMessage"}}),
            ),
            (
                "item/agentMessage/delta",
                json!({"threadId":SUBAGENT_CHILD,"itemId":"child-answer","delta":"child delta"}),
            ),
            (
                "item/reasoning/textDelta",
                json!({"threadId":SUBAGENT_CHILD,"itemId":"child-reasoning","delta":"private delta"}),
            ),
            (
                "item/completed",
                json!({"threadId":SUBAGENT_CHILD,"item":{"id":"child-answer","type":"agentMessage","text":"child report"}}),
            ),
            (
                "turn/completed",
                json!({"threadId":SUBAGENT_CHILD,"turn":{"id":"child-turn","status":"completed"}}),
            ),
        ] {
            replay.emit(method, params);
            replay.stop_target();
            assert!(replay
                .active
                .0
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .assistant_item_id
                .is_none());
        }
        for kind in ["started", "completed"] {
            replay.emit(
                "item/completed",
                json!({"threadId":SUBAGENT_PARENT,"item":{
                "id":format!("activity-{kind}"),"type":"subAgentActivity","kind":kind,
                "agentThreadId":SUBAGENT_CHILD,"agentPath":"/root/approval_ui_trace"}}),
            );
        }
        replay.emit(
            "item/agentMessage/delta",
            json!({"threadId":SUBAGENT_PARENT,"itemId":"parent-answer","delta":"parent delta"}),
        );
        replay.emit(
            "item/completed",
            json!({"threadId":SUBAGENT_PARENT,"item":{
            "id":"parent-answer","type":"agentMessage","text":"parent report"}}),
        );
        replay.stop_target();
        replay.emit(
            "turn/completed",
            json!({"threadId":SUBAGENT_PARENT,"turn":{"id":"parent-turn","status":"completed"}}),
        );
        assert!(replay.active.0.lock().unwrap().is_none());
        let observed = replay.drain();
        assert_eq!(
            observed
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            [
                "chat.turn.started",
                "chat.subagent",
                "chat.subagent",
                "chat.subagent.item",
                "chat.subagent.item",
                "chat.subagent.item",
                "chat.subagent",
                "chat.subagent",
                "chat.subagent",
                "chat.delta",
                "chat.item",
                "chat.turn.completed",
            ]
        );
        assert!(observed
            .iter()
            .all(|event| event.native_id.as_deref() == Some(SUBAGENT_PARENT)
                && event.turn_id.as_deref() == Some("public-turn")
                && event.worker_token.as_deref() == Some("subagent-worker")));
        assert_eq!(observed[1].data["info"]["name"], "Kant");
        assert_eq!(observed[1].data["info"]["agentType"], "standard_worker");
        assert_eq!(observed[1].data["info"]["depth"], 1);
        assert_eq!(observed[1].data["info"]["native"]["id"], SUBAGENT_CHILD);
        assert_eq!(observed[2].data["reopen"], true);
        assert_eq!(observed[3].data["item"]["parts"][0]["status"], "running");
        assert_eq!(
            observed[4].data["item"]["parts"][0]["toolId"],
            "child-command"
        );
        assert_eq!(
            observed[4].data["item"]["parts"][0]["data"]["aggregatedOutput"],
            "child output"
        );
        assert_eq!(observed[4].data["merge"], true);
        assert_eq!(observed[5].data["item"]["parts"][0]["text"], "child report");
        assert!(observed[5].data.get("merge").is_none());
        assert_eq!(observed[6].data["info"]["status"], "completed");
        assert_eq!(observed[9].data["part"]["text"], "parent delta");
        assert_eq!(
            observed[10].data["raw"]["params"]["item"]["text"],
            "parent report"
        );
        assert_eq!(observed[11].data["item"]["id"], "parent-answer");
    }

    #[test]
    fn child_approval_retains_parent_binding_and_native_reply() {
        let mut replay = CodexSubagentReplay::new();
        replay.child();
        let params = json!({"threadId":SUBAGENT_CHILD,"turnId":"child-turn","itemId":"command","command":"echo qa"});
        replay
            .raw(json!({"id":99,"method":"item/commandExecution/requestApproval","params":params}));
        let pending = replay.approvals.lock().unwrap();
        let request = pending.get(&encode_approval_id(&json!(99))).unwrap();
        assert_eq!(request.params, params);
        assert_eq!(request.turn_id.as_deref(), Some("public-turn"));
        assert!(request.submittable);
        validate_codex_turn(
            request.turn_id.as_deref(),
            Some("public-turn"),
            Some("parent-turn"),
            "public-turn",
        )
        .unwrap();
        assert!(codex_response(
            &request.method,
            &request.choices[0].choice_id,
            &request.params
        )
        .is_ok());
        drop(pending);
        replay.stop_target();
        replay.emit(
            "serverRequest/resolved",
            json!({"threadId":SUBAGENT_CHILD,"requestId":99}),
        );
        replay.raw(json!({"id":100,"method":"item/commandExecution/requestApproval","params":{"threadId":SUBAGENT_PARENT,"command":"echo parent"}}));
        let observed = replay.drain();
        assert_eq!(observed[2].kind, "chat.approval");
        assert_eq!(
            observed[2].data["part"]["data"]["subagent"],
            json!({"key":SUBAGENT_CHILD,"label":"Kant"})
        );
        assert_eq!(observed[3].kind, "chat.approval.resolved");
        assert_eq!(observed[3].data["approvalId"], encode_approval_id(&json!(99)));
        assert_eq!(observed[3].data["status"], "expired");
        assert!(observed[4].data["part"]["data"].get("subagent").is_none());
    }

    #[test]
    fn child_question_retains_the_subagent_label() {
        let mut replay = CodexSubagentReplay::new();
        replay.child();
        replay.raw(json!({"id":"question","method":"item/tool/requestUserInput","params":{
            "threadId":SUBAGENT_CHILD,"turnId":"child-turn","itemId":"question-item","isBlocking":true,
            "questions":[{"id":"q0","header":"Pick","question":"Which?","options":null}]
        }}));
        replay.emit("serverRequest/resolved", json!({"threadId":SUBAGENT_CHILD,"requestId":"question"}));
        let events = replay.drain();
        let event = events.iter().find(|event| event.kind == "chat.approval").unwrap();
        assert_eq!(event.data["part"]["data"]["interaction"], "question");
        assert_eq!(event.data["part"]["data"]["subagent"], json!({"key":SUBAGENT_CHILD,"label":"Kant"}));
        assert_eq!(event.data["part"]["data"]["form"]["questions"][0]["options"], json!([]));
        let resolved = events.iter().find(|event| event.kind == "chat.approval.resolved").unwrap();
        assert_eq!(resolved.data["approvalId"], encode_approval_id(&json!("question")));
        assert_eq!(resolved.data["status"], "expired");
        assert!(replay.approvals.lock().unwrap().is_empty());
    }

    #[test]
    fn native_resolution_does_not_expire_a_submitting_question() {
        let mut replay = CodexSubagentReplay::new();
        replay.raw(json!({"id":"submitting","method":"item/tool/requestUserInput","params":{
            "threadId":SUBAGENT_PARENT,"turnId":"parent-turn","itemId":"question-item","isBlocking":true,
            "questions":[{"id":"q0","header":"Pick","question":"Which?","options":[]}]
        }}));
        let approval_id = encode_approval_id(&json!("submitting"));
        replay
            .approvals
            .lock()
            .unwrap()
            .get_mut(&approval_id)
            .unwrap()
            .state
            .begin_submit("operation")
            .unwrap();
        replay.emit("serverRequest/resolved", json!({"threadId":SUBAGENT_PARENT,"requestId":"submitting"}));
        assert!(replay.approvals.lock().unwrap().contains_key(&approval_id));
        assert!(replay.drain().into_iter().all(|event| event.kind != "chat.approval.resolved"));
    }

    #[test]
    fn nested_child_uses_root_key_and_keeps_root_metadata() {
        let mut replay = CodexSubagentReplay::new();
        replay.child();
        replay.emit("thread/started", json!({"thread":{"id":"nested","parentThreadId":SUBAGENT_CHILD,
            "agentNickname":"Nested","agentRole":"explorer","source":{"subAgent":{"thread_spawn":{"depth":2}}}}}));
        replay.emit("item/completed", json!({"threadId":"nested","item":{"id":"nested-answer","type":"agentMessage","text":"nested report"}}));
        replay.raw(json!({"id":101,"method":"item/fileChange/requestApproval","params":{"threadId":"nested","turnId":"nested-turn"}}));
        replay.stop_target();
        let observed = replay.drain();
        assert_eq!(observed[2].data["key"], SUBAGENT_CHILD);
        assert_eq!(observed[2].data["info"]["native"]["id"], SUBAGENT_CHILD);
        assert!(observed[2].data["info"].get("name").is_none());
        assert_eq!(observed[3].kind, "chat.subagent.item");
        assert_eq!(observed[3].data["key"], SUBAGENT_CHILD);
        assert_eq!(
            observed[4].data["part"]["data"]["subagent"],
            json!({"key":SUBAGENT_CHILD,"label":"Nested"})
        );
    }

    #[test]
    fn nested_turn_lifecycle_does_not_complete_or_reopen_root() {
        let mut replay = CodexSubagentReplay::new();
        replay.child();
        replay.emit(
            "thread/started",
            json!({"thread":{"id":"nested","parentThreadId":SUBAGENT_CHILD,
            "source":{"subAgent":{"thread_spawn":{"parent_thread_id":SUBAGENT_CHILD}}}}}),
        );
        replay.drain();
        replay.emit(
            "turn/started",
            json!({"threadId":"nested","turn":{"id":"nested-turn"}}),
        );
        assert!(replay.drain().is_empty());
        replay.emit(
            "turn/completed",
            json!({"threadId":"nested","turn":{"status":"completed"}}),
        );
        let observed = replay.drain();
        assert_eq!(observed.len(), 1);
        assert_eq!(observed[0].kind, "chat.subagent");
        assert_eq!(observed[0].data["key"], SUBAGENT_CHILD);
        assert_eq!(
            observed[0].data["info"],
            json!({"lastActivity":"Nested agent finished"})
        );
        assert!(observed[0].data.get("reopen").is_none());
        replay.stop_target();
    }

    #[test]
    fn child_agent_messages_update_activity_without_transcript_tools() {
        let mut replay = CodexSubagentReplay::new();
        replay.child();
        replay.drain();
        for kind in ["subAgentActivity", "collabAgentToolCall"] {
            for path in ["/root", "/root/peer"] {
                let item = json!({"id":"message","type":kind,"agentPath":path});
                assert!(codex_child_item(&item, true).is_none());
                assert!(codex_child_item(&item, false).is_none());
                replay.emit(
                    "item/started",
                    json!({"threadId":SUBAGENT_CHILD,"item":item}),
                );
                assert!(replay.drain().is_empty());
                replay.emit(
                    "item/completed",
                    json!({"threadId":SUBAGENT_CHILD,"item":item}),
                );
                let observed = replay.drain();
                assert_eq!(observed.len(), 1);
                assert_eq!(observed[0].kind, "chat.subagent");
                assert_eq!(
                    observed[0].data["info"]["lastActivity"],
                    if path == "/root" {
                        "Sent a message to the main agent"
                    } else {
                        "Messaged another agent"
                    }
                );
                assert!(observed[0].data["info"].get("status").is_none());
            }
        }
    }

    #[test]
    fn child_turn_reopens_and_retains_original_parent_turn() {
        let mut replay = CodexSubagentReplay::new();
        replay.child();
        replay.emit(
            "turn/completed",
            json!({"threadId":SUBAGENT_CHILD,"turn":{"id":"child-one","status":"completed"}}),
        );
        replay.emit(
            "turn/completed",
            json!({"threadId":SUBAGENT_PARENT,"turn":{"id":"parent-turn","status":"completed"}}),
        );
        replay.active.0.lock().unwrap().replace(ActiveCodexTurn {
            public_id: "public-two".into(),
            native_id: None,
            assistant_item_id: None,
            started_at: Instant::now(),
        });
        replay.emit(
            "turn/started",
            json!({"threadId":SUBAGENT_PARENT,"turn":{"id":"parent-two"}}),
        );
        replay.emit(
            "turn/started",
            json!({"threadId":SUBAGENT_CHILD,"turn":{"id":"child-two"}}),
        );
        replay.emit(
            "turn/completed",
            json!({"threadId":SUBAGENT_CHILD,"turn":{"id":"child-two","status":"interrupted"}}),
        );
        assert_eq!(
            wait_for_codex_native_turn(&replay.active, "public-two")
                .unwrap()
                .as_deref(),
            Some("parent-two")
        );
        let observed = replay.drain();
        assert_eq!(observed[5].kind, "chat.subagent");
        assert_eq!(observed[5].data["reopen"], true);
        assert_eq!(observed[5].data["info"]["status"], "running");
        assert_eq!(observed[5].turn_id.as_deref(), Some("public-turn"));
        assert_eq!(observed[6].data["info"]["status"], "cancelled");
    }

    #[test]
    fn foreign_threads_require_subagent_evidence_and_ignore_child_ui_and_deltas() {
        let mut replay = CodexSubagentReplay::new();
        for raw in [
            json!({"method":"thread/started","params":{"thread":{"id":"foreign","source":"cli"}}}),
            json!({"method":"turn/started","params":{"threadId":"foreign","turn":{"id":"foreign-turn"}}}),
            json!({"method":"item/completed","params":{"threadId":"foreign","item":{"id":"foreign-item","type":"agentMessage","text":"foreign"}}}),
            json!({"method":"turn/completed","params":{"threadId":"foreign","turn":{"id":"foreign-turn","status":"completed"}}}),
        ] {
            replay.raw(raw);
            replay.stop_target();
        }
        replay.emit("thread/started", json!({"thread":{"id":"orphan","source":{"subagent":{"thread_spawn":{
            "parent_thread_id":"unknown-parent","depth":3,"agent_path":"/root/orphan","agent_role":"worker"}}}}}));
        for method in [
            "item/agentMessage/delta",
            "item/reasoning/summaryPartAdded",
            "item/commandExecution/outputDelta",
            "thread/tokenUsage/updated",
            "thread/settings/updated",
            "thread/name/updated",
            "thread/status/changed",
            "thread/compacted",
        ] {
            replay.emit(method, json!({"threadId":"orphan","delta":"ignored","tokenUsage":{"last":{"inputTokens":7}},
                "threadSettings":{"model":"wrong-model"},"threadName":"wrong-name","status":"idle"}));
            replay.stop_target();
        }
        let observed = replay.drain();
        assert_eq!(observed.len(), 2);
        assert_eq!(observed[1].data["key"], "orphan");
        assert_eq!(observed[1].data["info"]["name"], "/root/orphan");
        assert_eq!(observed[1].data["info"]["agentType"], "worker");
        assert_eq!(observed[1].data["info"]["depth"], 3);
        assert!(replay.ui.lock().unwrap().status.token_usage.is_null());
        assert!(replay.ui.lock().unwrap().options.is_empty());
    }

    #[test]
    fn conformance_child_thread_fixture_keeps_parent_items_and_terminal_signal_scoped() {
        let mut replay = CodexSubagentReplay::new();
        // The harness starts a parent turn so its initial event is not part of
        // the recorded fixture's assertion set.
        replay.drain();
        let mut observed = Vec::new();
        for raw in super::super::conformance::fixture("codex-child-thread-frames.jsonl") {
            let is_non_parent_thread = raw
                .pointer("/params/threadId")
                .or_else(|| raw.pointer("/params/thread/id"))
                .and_then(Value::as_str)
                .is_some_and(|id| id != SUBAGENT_PARENT);
            replay.raw(raw);
            let batch = replay.drain();
            if is_non_parent_thread {
                assert!(batch.iter().all(|event| {
                    event.session_id == "d6696f72-47c2-43c2-93d0-8b161293fd83"
                }));
                super::super::conformance::assert_no_parent_effect(
                    &batch,
                    "d6696f72-47c2-43c2-93d0-8b161293fd83",
                );
                replay.stop_target();
            }
            observed.extend(batch);
        }
        let parent_transcript: Vec<_> = observed
            .iter()
            .filter(|event| {
                matches!(
                    event.kind.as_str(),
                    "chat.delta" | "chat.item" | "chat.turn.started" | "chat.turn.completed"
                )
            })
            .collect();
        assert_eq!(
            parent_transcript
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            ["chat.turn.started", "chat.delta", "chat.item", "chat.turn.completed"]
        );
        assert_eq!(parent_transcript[1].data["raw"]["params"]["itemId"], "shared-message");
        assert_eq!(parent_transcript[2].data["raw"]["params"]["item"]["id"], "shared-message");
        assert!(parent_transcript.iter().all(|event| {
            let raw = event.data["raw"].to_string();
            !raw.contains("child-only") && !raw.contains("foreign-only")
        }));

        let child_items: Vec<_> = observed
            .iter()
            .filter(|event| event.kind == "chat.subagent.item")
            .collect();
        assert_eq!(child_items.len(), 1);
        assert!(child_items.iter().all(|event| {
            event.data["key"] == SUBAGENT_CHILD && event.data["item"]["id"] == "shared-message"
        }));

        let approval_id = encode_approval_id(&json!("child-approval"));
        assert_eq!(
            observed
                .iter()
                .filter(|event| event.kind == "chat.approval" && event.data["approvalId"] == approval_id)
                .count(),
            1
        );
        assert_eq!(
            observed
                .iter()
                .filter(|event| {
                    event.kind == "chat.approval.resolved"
                        && event.data["approvalId"] == approval_id
                        && event.data["status"] == "expired"
                })
                .count(),
            1
        );
        assert!(replay.approvals.lock().unwrap().is_empty());
        assert_eq!(
            parent_transcript
                .iter()
                .filter(|event| event.kind == "chat.turn.completed")
                .count(),
            1
        );
        assert!(replay.active.0.lock().unwrap().is_none());
    }

    #[cfg(windows)]
    #[test]
    fn conformance_child_request_writes_one_native_response() {
        let Some(node) = crate::providers::common::find_executable("node") else {
            eprintln!("node is unavailable; skipping Codex response-capture fixture");
            return;
        };
        let output_dir = tempfile::tempdir().unwrap();
        let output = output_dir.path().join("responses.jsonl");
        let script = output_dir.path().join("fake-codex-response.mjs");
        std::fs::write(
            &script,
            format!(
                r#"import {{ appendFileSync }} from 'node:fs';
import {{ createInterface }} from 'node:readline';
for (const name of Object.keys(process.env)) {{ if (name.toLowerCase() === 'path') delete process.env[name]; }}
if (Object.keys(process.env).some(name => name.toLowerCase() === 'path')) process.exit(3);
const output = {};
let timer;
createInterface({{ input: process.stdin, crlfDelay: Infinity }}).on('line', line => {{
  appendFileSync(output, line + '\n');
  clearTimeout(timer);
  timer = setTimeout(() => process.exit(0), 100);
}});
"#,
                serde_json::to_string(&output.to_string_lossy()).unwrap(),
            ),
        )
        .unwrap();
        let spec = CommandSpec::from_path(node, vec![script.to_string_lossy().into_owned()]).unwrap();
        let (events, mut received) = crate::provider_events::tap_channel(16);
        let native = Arc::new(Mutex::new(Some(SUBAGENT_PARENT.into())));
        let approvals = Arc::new(Mutex::new(HashMap::new()));
        let active = new_codex_turn_state();
        active.0.lock().unwrap().replace(ActiveCodexTurn {
            public_id: "public-turn".into(), native_id: Some("parent-turn".into()),
            assistant_item_id: None, started_at: Instant::now(),
        });
        let ui = Arc::new(Mutex::new(CodexUiState::default()));
        let responder = Arc::new(Mutex::new(None));
        let subagents = Arc::new(Mutex::new(CodexSubagents::default()));
        subagents.lock().unwrap().children.insert(SUBAGENT_CHILD.into(), CodexChildThread {
            key: SUBAGENT_CHILD.into(), label: "Kant".into(), turn_id: Some("public-turn".into()),
        });
        let callback_events = events.clone();
        let callback_native = Arc::clone(&native);
        let callback_approvals = Arc::clone(&approvals);
        let callback_active = Arc::clone(&active);
        let callback_ui = Arc::clone(&ui);
        let callback_responder = Arc::clone(&responder);
        let callback_subagents = Arc::clone(&subagents);
        let process = JsonLineProcess::spawn(
            "fake-codex-response",
            &spec,
            None,
            &[],
            EnvelopeStyle::Codex,
            Arc::new(move |raw| emit_codex_message(
                &callback_events, "codex-chat", &callback_native, &callback_approvals,
                &callback_active, &callback_ui, &callback_responder, "conformance-worker",
                &callback_subagents, raw,
            )),
        )
        .unwrap();
        *responder.lock().unwrap() = Some(process.responder());
        let mut chat = CodexChat {
            process,
            native_id: SUBAGENT_PARENT.into(),
            approvals,
            active_turn: active,
            session_id: "codex-chat".into(),
            cwd: String::new(),
            events,
            ui,
            worker_token: "conformance-worker".into(),
        };
        let approval_id = encode_approval_id(&json!("child-approval"));
        emit_codex_message(
            &chat.events,
            "codex-chat",
            &native,
            &chat.approvals,
            &chat.active_turn,
            &chat.ui,
            &responder,
            "conformance-worker",
            &subagents,
            json!({"id":"child-approval","method":"item/commandExecution/requestApproval","params":{
                "threadId":SUBAGENT_CHILD,"turnId":"child-turn","itemId":"child-command","command":"echo CHILD"
            }}),
        );
        assert!(chat.approvals.lock().unwrap().contains_key(&approval_id));
        chat.approve("public-turn", &approval_id, "accept", "response-once").unwrap();
        assert_eq!(
            chat.approve("public-turn", &approval_id, "accept", "response-twice")
                .unwrap_err()
                .code,
            "approval_not_pending"
        );
        for _ in 0..150 {
            if !chat.process.is_alive() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!chat.process.is_alive(), "response capture process did not close");
        let responses: Vec<Value> = std::fs::read_to_string(&output)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        super::super::conformance::assert_exactly_once(&responses, &[json!("child-approval")]);
        assert_eq!(responses, vec![json!({"id":"child-approval","result":{"decision":"accept"}})]);
        assert!(received.try_recv().is_ok());
    }

    #[test]
    fn child_completed_messages_replace_parts_and_errors_stay_in_transcript() {
        let mut replay = CodexSubagentReplay::new();
        replay.child();
        for item in [
            json!({"id":"reasoning","type":"reasoning","summary":["one","two"],"content":["hidden"]}),
            json!({"id":"reasoning","type":"reasoning","summary":["replacement"]}),
            json!({"id":"user","type":"userMessage","content":[{"type":"text","text":"child prompt"}]}),
        ] {
            replay.emit(
                "item/completed",
                json!({"threadId":SUBAGENT_CHILD,"item":item}),
            );
        }
        replay.emit("error", json!({"threadId":SUBAGENT_CHILD,"turnId":"child-turn","error":{"message":"child failed"},"willRetry":false}));
        replay.stop_target();
        let observed = replay.drain();
        assert_eq!(observed[2].data["item"]["parts"][0]["type"], "thinking");
        assert_eq!(observed[2].data["item"]["parts"][0]["text"], "one\ntwo");
        assert_eq!(observed[3].data["item"]["parts"][0]["text"], "replacement");
        assert_eq!(observed[4].data["item"]["role"], "user");
        assert_eq!(observed[4].data["item"]["parts"][0]["text"], "child prompt");
        assert_eq!(observed[5].data["item"]["parts"][0]["type"], "error");
        assert_eq!(observed[5].data["item"]["parts"][0]["text"], "child failed");
        assert!(observed[2..]
            .iter()
            .all(|event| event.kind == "chat.subagent.item" && event.data.get("merge").is_none()));
    }

    #[test]
    fn parent_subagent_activity_maps_lifecycle_and_interactions() {
        let mut replay = CodexSubagentReplay::new();
        for (kind, path) in [
            ("started", "/root/child"),
            ("interacted", "/root"),
            ("interacted", "/root/child"),
            ("interrupted", "/root/child"),
            ("completed", "/root/child"),
        ] {
            for method in ["item/started", "item/completed"] {
                replay.emit(method, json!({"threadId":SUBAGENT_PARENT,"item":{"id":"activity","type":"subAgentActivity",
                    "kind":kind,"agentThreadId":SUBAGENT_CHILD,"agentPath":path}}));
            }
        }
        let observed = replay.drain();
        assert!(observed[1..]
            .iter()
            .all(|event| event.kind == "chat.subagent"));
        assert_eq!(observed[1].data["reopen"], true);
        assert_eq!(
            observed[3].data["info"]["lastActivity"],
            "Exchanged messages with the main agent"
        );
        assert!(observed[3].data["info"].get("status").is_none());
        assert_eq!(
            observed[5].data["info"]["lastActivity"],
            "Main agent sent a message"
        );
        assert_eq!(observed[7].data["info"]["status"], "cancelled");
        assert_eq!(observed[9].data["info"]["status"], "completed");
        replay.stop_target();
    }

    #[test]
    fn collab_agent_tool_call_maps_receivers_states_and_spawn_details() {
        let mut replay = CodexSubagentReplay::new();
        let statuses = [
            ("pendingInit", "running"),
            ("running", "running"),
            ("completed", "completed"),
            ("errored", "failed"),
            ("interrupted", "cancelled"),
            ("shutdown", "cancelled"),
            ("notFound", "unknown"),
            ("future", "unknown"),
        ];
        let states: serde_json::Map<String, Value> = statuses
            .iter()
            .map(|(native, _)| (native.to_string(), json!({"status":native,"message":null})))
            .collect();
        for method in ["item/started", "item/completed"] {
            replay.emit(
                method,
                json!({"threadId":SUBAGENT_PARENT,"item":{"id":"spawn","type":"collabAgentToolCall",
                "tool":"spawnAgent","status":"completed","senderThreadId":SUBAGENT_PARENT,
                "receiverThreadIds":statuses.iter().map(|(native, _)| *native).collect::<Vec<_>>(),
                "agentsStates":states,"prompt":"inspect approval","model":"test-model"}}),
            );
        }
        replay.emit("item/completed", json!({"threadId":"running","item":{"id":"child-tool","type":"commandExecution","status":"completed"}}));
        replay.stop_target();
        let observed = replay.drain();
        for (index, (key, status)) in statuses.iter().cycle().take(16).enumerate() {
            let event = &observed[index + 1];
            assert_eq!(event.kind, "chat.subagent");
            assert_eq!(event.data["key"], *key);
            assert_eq!(event.data["info"]["status"], *status);
            assert_eq!(event.data["info"]["prompt"], "inspect approval");
            assert_eq!(event.data["info"]["model"], "test-model");
        }
        assert_eq!(observed[17].kind, "chat.subagent.item");
        assert_eq!(observed[17].data["key"], "running");
    }

    #[test]
    fn history_subagent_items_use_static_parts_instead_of_tools() {
        let items = codex_transcript_items(&json!({"turns":[{"id":"history-turn","items":[
            {"id":"activity","type":"subAgentActivity","kind":"completed","agentThreadId":"child","agentPath":"/root/child"},
            {"id":"collab","type":"collabAgentToolCall","tool":"spawnAgent","receiverThreadIds":["one","two"],
                "prompt":"task","model":"test-model","agentsStates":{"one":{"status":"errored"},"two":{"status":"shutdown"}}},
            {"id":"answer","type":"agentMessage","text":"parent answer"}
        ]}]}));
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["parts"][0]["status"], "completed");
        assert_eq!(items[1]["parts"][0]["status"], "failed");
        assert_eq!(items[1]["parts"][1]["status"], "cancelled");
        for part in items[..2]
            .iter()
            .flat_map(|item| item["parts"].as_array().unwrap())
        {
            assert_eq!(part["type"], "subagent");
            assert_eq!(part["data"]["provider"], "codex");
            assert_eq!(part["data"]["transcript"], "none");
            assert_eq!(part["data"]["native"]["kind"], "codex-thread");
            assert_eq!(part["data"]["native"]["id"], part["toolId"]);
        }
        assert_eq!(items[2]["parts"][0]["text"], "parent answer");
        assert_eq!(items[2]["turnId"], "history-turn");
        assert_eq!(items[2]["turnStatus"], "unknown");
        assert!(items.iter().all(|item| {
            !item["id"]
                .as_str()
                .unwrap_or_default()
                .contains("boundary")
        }));
    }

    #[test]
    fn repair_fixture_normalizes_codex_history_in_native_order() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/repair-native-history.json"
        ))
        .unwrap();
        let items = codex_transcript_items(&fixture["codex"]);
        assert_eq!(
            items
                .iter()
                .map(|item| item["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec![
                "repair-codex-user",
                "repair-codex-assistant",
                "repair-codex-tool",
            ]
        );
        assert_eq!(items[1]["turnStatus"], "unknown");
    }

    #[test]
    fn child_completion_statuses_do_not_settle_parent_turn() {
        let mut replay = CodexSubagentReplay::new();
        replay.child();
        for status in ["completed", "interrupted", "failed", "inProgress", "future"] {
            replay.emit(
                "turn/completed",
                json!({"threadId":SUBAGENT_CHILD,"turn":{"id":"child-turn","status":status}}),
            );
            replay.stop_target();
        }
        let observed = replay.drain();
        assert_eq!(
            observed[2..]
                .iter()
                .map(|event| event.data["info"]["status"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["completed", "cancelled", "failed", "unknown", "unknown"]
        );
        assert!(observed[2..]
            .iter()
            .all(|event| event.kind == "chat.subagent"));
    }

    #[test]
    fn large_command_output_notifications_do_not_displace_transcript_or_completion() {
        let (events, mut received) = crate::provider_events::tap_channel(16);
        let native = Mutex::new(Some("native-thread".to_owned()));
        let approvals = Mutex::new(HashMap::new());
        let active_turn = new_codex_turn_state();
        active_turn.0.lock().unwrap().replace(ActiveCodexTurn {
            public_id: "public-turn".into(), native_id: None,
            assistant_item_id: None, started_at: Instant::now(),
        });
        let ui = Mutex::new(CodexUiState::default());
        let responder = Mutex::new(None);
        let subagents = Mutex::new(CodexSubagents::default());
        let emit = |raw| emit_codex_message(&events, "session", &native, &approvals,
            &active_turn, &ui, &responder, "worker", &subagents, raw);
        emit(json!({"method":"turn/started","params":{"turn":{"id":"native-turn"}}}));
        for index in 0..8192 {
            emit(json!({"method":"item/commandExecution/outputDelta","params":{"itemId":"command","delta":"x".repeat(128)}}));
            emit(json!({"method":"codex/event/exec_command_output_delta","params":{"delta":"x".repeat(128),"sequence":index}}));
        }
        emit(json!({"method":"item/completed","params":{"item":{"id":"command","type":"commandExecution","status":"completed","aggregatedOutput":"x".repeat(1024*1024)}}}));
        emit(json!({"method":"item/agentMessage/delta","params":{"itemId":"answer","delta":"done"}}));
        emit(json!({"method":"turn/completed","params":{"turn":{"id":"native-turn","status":"completed"}}}));
        let observed: Vec<_> = std::iter::from_fn(|| received.try_recv().ok()).collect();
        assert_eq!(observed.iter().map(|event| event.kind.as_str()).collect::<Vec<_>>(),
            ["chat.turn.started", "chat.item", "chat.delta", "chat.turn.completed"]);
        assert_eq!(observed[1].data["raw"]["params"]["item"]["aggregatedOutput"].as_str().unwrap().len(), 1024*1024);
        assert_eq!(observed[2].data["part"]["text"], "done");
        assert!(active_turn.0.lock().unwrap().is_none());
    }

    #[test]
    fn failed_version_probe_keeps_its_specific_error() {
        assert_eq!(
            codex_capability_reason(false, None, Some("version probe timed out".into()), "C:\\h\\.codex"),
            Some("version probe timed out".into())
        );
        assert_eq!(
            codex_capability_reason(false, None, None, "C:\\h\\.codex"),
            Some("Codex CLI is not installed".into())
        );
    }

    #[test]
    fn only_codex_saying_not_logged_in_is_signed_out() {
        // #95: `codex login status` prints its answer on stderr; exit 1 with "Not logged in" is the only sign-out.
        let failed = |code: &str, message: &str| Err(ProviderError::new(code, message));
        assert_eq!(codex_auth_probe(Ok("Logged in using ChatGPT".into())), CodexAuthProbe::SignedIn);
        assert_eq!(codex_auth_probe(failed("provider_probe_failed", "Not logged in")), CodexAuthProbe::SignedOut);
        assert_eq!(
            codex_auth_probe(failed("provider_timeout", "codex login status did not finish within 5 seconds")),
            CodexAuthProbe::TimedOut
        );
        let config = failed("provider_probe_failed", "\nError loading configuration: unknown field `x`\nmore");
        assert_eq!(codex_auth_probe(config), CodexAuthProbe::Failed("Error loading configuration: unknown field `x`".into()));
        assert_eq!(CodexAuthProbe::SignedOut.auth(), "unauthenticated");
        assert_eq!(CodexAuthProbe::TimedOut.auth(), "unknown");
        assert_eq!(CodexAuthProbe::Failed("x".into()).auth(), "unknown");
        // The note names the check and the directory it read.
        let home = "C:\\Users\\u\\.codex";
        let out = codex_capability_reason(true, Some(&CodexAuthProbe::SignedOut), None, home).unwrap();
        assert!(out.contains("not signed in") && out.contains(home) && out.contains(" / "));
        let failed = codex_capability_reason(true, Some(&CodexAuthProbe::Failed("boom".into())), None, home).unwrap();
        assert!(failed.contains("boom") && failed.contains("unknown"));
        assert_eq!(codex_capability_reason(true, Some(&CodexAuthProbe::SignedIn), None, home), None);
    }

    #[test]
    fn native_reader_producers_keep_the_reserved_worker_token() {
        let (events, mut received) = crate::provider_events::tap_channel(16);
        let native = Mutex::new(Some("native-1".to_owned()));
        let approvals = Mutex::new(HashMap::new());
        let active_turn = new_codex_turn_state();
        let ui = Mutex::new(CodexUiState::default());
        let responder = Mutex::new(None);
        let subagents = Mutex::new(CodexSubagents::default());
        for raw in [
            json!({"method":"turn/started","params":{"turn":{"id":"native-turn"}}}),
            json!({"id":99,"method":"item/commandExecution/requestApproval","params":{"command":"echo qa"}}),
            json!({"method":"thread/settings/updated","params":{"threadSettings":{"model":"qa-model"}}}),
            json!({"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":{"inputTokens":1,"outputTokens":2}}}}),
        ] {
            emit_codex_message(
                &events,
                "session-1",
                &native,
                &approvals,
                &active_turn,
                &ui,
                &responder,
                "reserved-token",
                &subagents,
                raw,
            );
        }
        let observed: Vec<_> = std::iter::from_fn(|| received.try_recv().ok()).collect();
        assert_eq!(
            observed
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            [
                "chat.turn.started",
                "chat.approval",
                "chat.ui",
                "chat.speed.usage",
                "chat.context",
                "provider.event"
            ]
        );
        assert_eq!(observed.iter().find(|event|event.kind=="chat.speed.usage").unwrap().worker_token.as_deref(),Some("reserved-token"));
        assert!(observed
            .iter()
            .all(|event| event.worker_token.as_deref() == Some("reserved-token")));
        assert_eq!(
            approvals.lock().unwrap().len(),
            1,
            "approval is not auto-submitted"
        );
    }

    #[test]
    fn cumulative_usage_prefix_keys_distinguish_tool_only_calls_and_stay_stable() {
        let first = json!({"total":{"inputTokens":10,"outputTokens":4},"last":{"inputTokens":10,"outputTokens":4}});
        let first_revision = json!({"total":{"inputTokens":10,"outputTokens":6},"last":{"inputTokens":10,"outputTokens":6}});
        let second = json!({"total":{"inputTokens":25,"outputTokens":9},"last":{"inputTokens":15,"outputTokens":3}});
        assert_eq!(codex_usage_call_id(&first).as_deref(), Some("usage:0:0"));
        assert_eq!(codex_usage_call_id(&first_revision).as_deref(), Some("usage:0:0"));
        assert_eq!(codex_usage_call_id(&second).as_deref(), Some("usage:10:6"));
    }

    #[test]
    fn emitted_codex_usage_accumulates_two_no_total_assistant_calls() {
        let mut replay = CodexSubagentReplay::new();
        let _ = replay.drain();
        for (id, output) in [("assistant-a", 5), ("assistant-b", 7), ("assistant-b", 8)] {
            replay.emit("item/agentMessage/delta", json!({"threadId":SUBAGENT_PARENT,"itemId":id,"delta":"reply"}));
            replay.emit("thread/tokenUsage/updated", json!({"threadId":SUBAGENT_PARENT,"tokenUsage":{"last":{"outputTokens":output}}}));
        }
        let events = replay.drain();
        let speed_events = events.iter().filter(|event| event.kind == "chat.speed.usage").collect::<Vec<_>>();
        assert_eq!(speed_events.iter().map(|event| event.data["callId"].as_str()).collect::<Vec<_>>(), vec![Some("assistant-a"), Some("assistant-b"), Some("assistant-b")]);
        let mut speed = crate::turn_speed::TurnSpeed::new(0);
        for (index, event) in events.iter().enumerate() { speed.observe(&event.kind, &event.data, 100 + index as u64 * 10); }
        let usage = speed.usage(1000).unwrap();
        assert_eq!(usage["outputTokens"], 13);
        assert_eq!(usage["outputTokensEstimated"], false);
    }

    #[test]
    fn local_settings_emit_one_turn_and_do_not_complete_an_active_turn() {
        let scratch = tempfile::tempdir().unwrap();
        let log = scratch.path().join("requests.jsonl");
        std::fs::write(&log, "").unwrap();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../qa/fixtures/fake-codex-slash.cjs");
        let spec = CommandSpec::provider("node", &[fixture.to_str().unwrap()]).unwrap();
        let process = JsonLineProcess::spawn(
            "codex-slash-test",
            &spec,
            None,
            &[
                ("THREADTERM_QA_CODEX_SLASH_LOG", log.to_str().unwrap()),
                (
                    "THREADTERM_QA_CODEX_SLASH_CWD",
                    scratch.path().to_str().unwrap(),
                ),
            ],
            EnvelopeStyle::Codex,
            Arc::new(|_| {}),
        )
        .unwrap();
        let (events, mut received) = crate::provider_events::tap_channel(32);
        let active_turn = new_codex_turn_state();
        let mut chat = CodexChat {
            process,
            native_id: "qa-codex-slash-thread".to_owned(),
            approvals: Arc::new(Mutex::new(HashMap::new())),
            active_turn: Arc::clone(&active_turn),
            session_id: "session-qa".to_owned(),
            cwd: scratch.path().to_string_lossy().into_owned(),
            events,
            ui: Arc::new(Mutex::new(CodexUiState {
                options: vec![
                    json!({"id":"model","value":"qa-model-a"}),
                    json!({"id":"collaboration","value":"default"}),
                ],
                ..CodexUiState::default()
            })),
            worker_token: "qa-worker-token".to_owned(),
        };
        for (command, turn, expected_kind) in [
            ("/model", "query", "chat.item"),
            ("/plan invalid", "invalid", "chat.error"),
            ("/plan", "plan", "chat.item"),
        ] {
            assert_eq!(chat.send(command, turn).unwrap()["turnId"], turn);
            let kinds = std::iter::from_fn(|| received.try_recv().ok())
                .filter(|event| event.kind.starts_with("chat.") && event.kind != "chat.ui")
                .map(|event| {
                    assert_eq!(event.turn_id.as_deref(), Some(turn));
                    assert_eq!(event.worker_token.as_deref(), Some("qa-worker-token"));
                    event.kind
                })
                .collect::<Vec<_>>();
            assert_eq!(
                kinds,
                vec![
                    "chat.turn.started".to_owned(),
                    expected_kind.to_owned(),
                    "chat.turn.completed".to_owned()
                ]
            );
        }
        for (command, turn) in [("/status", "status-turn"), ("/usage", "usage-turn")] {
            assert_eq!(chat.send(command, turn).unwrap()["turnId"], turn);
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut status_items = 0;
            let mut status_lifecycle = Vec::new();
            while status_items < 3 && Instant::now() < deadline {
                match received.try_recv() {
                    Ok(event) => {
                        assert_eq!(event.worker_token.as_deref(), Some("qa-worker-token"));
                        if event.turn_id.as_deref() == Some(turn)
                            && event.kind.starts_with("chat.turn.")
                        {
                            status_lifecycle.push(event.kind.clone());
                        }
                        if event.kind == "chat.item" && event.turn_id.as_deref() == Some(turn)
                        {
                            status_items += 1;
                        }
                    }
                    Err(broadcast::error::TryRecvError::Empty) => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    other => panic!("scoped /status callback failed: {other:?}"),
                }
            }
            assert_eq!(
                status_items, 3,
                "cached status and both async account callbacks"
            );
            assert_eq!(
                status_lifecycle,
                vec!["chat.turn.started", "chat.turn.completed"],
                "status must settle exactly once before async refreshes"
            );
        }
        let before = std::fs::read_to_string(&log).unwrap();
        let image = vec!["data:image/png;base64,cG5n".to_owned()];
        for (command, _) in CODEX_SLASH_COMMANDS {
            let error = chat
                .validate_send_with_images(&format!("/{command}"), &image)
                .unwrap_err();
            assert_eq!(error.code, "images_not_supported_for_command", "/{command}");
        }
        assert_eq!(std::fs::read_to_string(&log).unwrap(), before);
        chat.ui.lock().unwrap().skills.push(CodexSkill {
            name: "probe".to_owned(),
            path: "/tmp/probe".to_owned(),
        });
        chat.send_with_images("/probe inspect", &image, "skill-image-turn")
            .unwrap();
        std::thread::sleep(Duration::from_millis(25));
        let requests = std::fs::read_to_string(&log).unwrap();
        assert!(requests.contains("\"type\":\"skill\""));
        assert!(requests.contains("\"type\":\"image\",\"url\":\"data:image/png;base64,cG5n\""));
        let (active, _) = &*active_turn;
        *active.lock().unwrap() = None;
        chat.send_with_images("", &image, "image-only-turn")
            .unwrap();
        std::thread::sleep(Duration::from_millis(25));
        let requests = std::fs::read_to_string(&log).unwrap();
        assert!(requests.contains("\"clientUserMessageId\":\"image-only-turn\",\"input\":[{\"type\":\"image\",\"url\":\"data:image/png;base64,cG5n\"}]"));
        *active.lock().unwrap() = None;
        let before_conflict = std::fs::read_to_string(&log).unwrap();
        {
            let (active, _) = &*active_turn;
            *active.lock().unwrap() = Some(ActiveCodexTurn {
                public_id: "normal-turn".to_owned(),
                native_id: Some("native-normal".to_owned()),
                assistant_item_id: None,
                started_at: Instant::now(),
            });
        }
        assert_eq!(
            chat.validate_send("/plan").unwrap_err().code,
            "turn_in_progress"
        );
        assert_eq!(
            chat.send("/plan", "conflict").unwrap_err().code,
            "turn_in_progress"
        );
        assert!(received.try_recv().is_err());
        assert_eq!(std::fs::read_to_string(&log).unwrap(), before_conflict);
        let (active, _) = &*active_turn;
        assert_eq!(
            active.lock().unwrap().as_ref().unwrap().public_id,
            "normal-turn"
        );
        *active.lock().unwrap() = None;
        assert_eq!(
            chat.send("qa fail ordinary turn", "failed-turn").unwrap()["turnId"],
            "failed-turn"
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match received.try_recv() {
                Ok(event) if event.kind == "chat.error" => {
                    assert_eq!(event.turn_id.as_deref(), Some("failed-turn"));
                    assert_eq!(event.worker_token.as_deref(), Some("qa-worker-token"));
                    break;
                }
                Ok(_) | Err(broadcast::error::TryRecvError::Empty) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                other => panic!("missing scoped async turn/start error: {other:?}"),
            }
        }
    }
    #[test]
    fn child_and_ephemeral_threads_are_not_interactive_resume_targets() {
        for thread in [
            json!({"source":{"subAgent":{"review":{}}}}),
            json!({"source":"subAgent"}),
            json!({"ephemeral":true}),
        ] {
            assert!(validate_resume_thread(&thread).is_err());
        }
        assert!(validate_resume_thread(&json!({"source":"cli","ephemeral":false})).is_ok());
    }

    #[test]
    fn account_gated_terminal_resume_keeps_allowed_threads_resumable() {
        let frames = super::super::conformance::fixture("codex-resume-account-check.jsonl");
        let frame = |case: &str| {
            frames
                .iter()
                .find(|frame| frame["case"] == case)
                .unwrap_or_else(|| panic!("missing Codex account-resume fixture case {case}"))
        };
        let rejection = frame("mismatched_cli_account");
        assert_eq!(rejection["request"]["method"], "thread/resume");
        assert_eq!(rejection["scenario"]["featureEnabled"], true);
        assert_eq!(rejection["scenario"]["attributed"], true);
        assert_eq!(rejection["scenario"]["clientName"], "codex-tui");
        assert_eq!(rejection["response"]["error"]["code"], -32600);
        assert!(rejection["response"]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("different ChatGPT account or workspace")));

        for (case, feature_enabled, attributed, client_name) in [
            ("feature_disabled", false, true, "codex-tui"),
            ("untagged_thread", true, false, "codex-tui"),
            ("threadterm_chat", true, true, "threadterm"),
            ("floor_feature_disabled", false, true, "codex-tui"),
        ] {
            let frame = frame(case);
            assert_eq!(frame["scenario"]["featureEnabled"], feature_enabled);
            assert_eq!(frame["scenario"]["attributed"], attributed);
            assert_eq!(frame["scenario"]["clientName"], client_name);
            let requested = frame["request"]["params"]["threadId"].as_str().unwrap();
            let thread = &frame["response"]["thread"];
            assert_eq!(thread["id"], requested, "{case} keeps its native identity");
            assert!(validate_resume_thread(thread).is_ok(), "{case} remains resumable");
        }
    }

    #[test]
    fn terminal_output_never_becomes_codex_identity_evidence() {
        // Codex identity is obtained only from app-server thread/start. There
        // is intentionally no output parser that could bind spoofed text.
        let adapter = CodexAdapter::new(crate::provider_events::tap_channel(1).0);
        assert_eq!(
            adapter.terminal_capture(),
            super::super::TerminalCapture::PreAssigned
        );
    }

    #[test]
    fn precreated_thread_id_launches_codex_resume_without_output_parsing() {
        let adapter = CodexAdapter::new(crate::provider_events::tap_channel(1).0);
        let id = "01a0be7e-b463-7bd0-8d12-c184185b3a0f";
        let command = adapter.terminal_command(None, Some(id)).unwrap();
        assert!(command
            .args
            .windows(2)
            .any(|pair| { pair[0] == "resume" && pair[1] == id }));
        assert!(command.args.contains(&"--no-alt-screen".to_owned()));
    }

    #[test]
    fn history_item_keeps_native_identity() {
        let item = codex_history_item(&json!({
            "id":"thr_1","preview":"Fix tests","cwd":"D:/repo","updatedAt":1,"ephemeral":false
        }))
        .unwrap();
        assert_eq!(item["nativeId"], "thr_1");
        assert_eq!(item["resumable"], true);
        assert!(item.get("reason").is_none());
    }

    #[test]
    fn history_listing_does_not_filter_out_runtime_started_threads() {
        assert!(history_list_params(None, 20, None)
            .get("sourceKinds")
            .is_none());
    }

    #[test]
    fn transcript_preserves_tool_parts() {
        let items = codex_transcript_items(&json!({"turns":[{"id":"turn_1","items":[
            {"id":"i1","type":"agentMessage","text":"done"},
            {"id":"i2","type":"commandExecution","status":"completed"},
            {"id":"i3","type":"fileChange","status":"failed","changes":[{"path":"src/a.rs"},{"path":"src/b.rs"}]}
        ]}]}));
        assert_eq!(items[0]["parts"][0]["text"], "done");
        assert_eq!(items[1]["parts"][0]["toolName"], "commandExecution");
        assert_eq!(
            items[2]["parts"][0]["fileReferences"],
            json!([{"path":"src/a.rs"},{"path":"src/b.rs"}])
        );
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["turnId"], "turn_1");
        assert_eq!(items[0]["turnStatus"], "unknown");
    }

    #[test]
    fn transcript_assistant_reply_carries_exact_native_fork_anchor() {
        let items = codex_transcript_items(&json!({"id":"thread-source","turns":[{
            "id":"turn-source","items":[{"id":"reply-source","type":"agentMessage","text":"done"}]
        }]}));
        assert_eq!(
            items[0]["forkAnchor"],
            json!({"nativeId":"thread-source","turnId":"turn-source","messageId":"reply-source"})
        );
    }

    #[test]
    fn finished_history_keeps_native_coordinates_and_every_finished_turn_but_not_a_running_one() {
        use crate::domain::NativeTurnStatus;
        let history = codex_finished_chat_history(&json!({
            "id":"thread-1",
            "turns":[
                {"id":"turn-local","status":"completed","items":[
                    {"id":"user-local","type":"userMessage","clientId":"operation-1","content":[
                        {"type":"text","text":"first "},{"type":"text","text":"prompt"}
                    ]},
                    {"id":"tool-local","type":"commandExecution","status":"completed"},
                    {"id":"assistant-local","type":"agentMessage","phase":"final_answer","text":"first reply"}
                ]},
                {"id":"turn-running","status":"inProgress","items":[
                    {"id":"user-running","type":"userMessage","text":"do not import"},
                    {"id":"assistant-running","type":"agentMessage","text":"do not import"}
                ]},
                {"id":"turn-external","status":"completed","items":[
                    {"id":"user-external","type":"userMessage","text":"same text"},
                    {"id":"reasoning-external","type":"reasoning","summary":["skip"]},
                    {"id":"assistant-external","type":"agentMessage","phase":"commentary","content":[
                        {"type":"text","text":"same "},{"type":"text","text":"text"}
                    ]}
                ]},
                {"id":"turn-stopped","status":"interrupted","items":[
                    {"id":"user-stopped","type":"userMessage","text":"fix the bug"},
                    {"id":"note-stopped","type":"agentMessage","phase":"commentary","text":"looking at the parser"},
                    {"id":"command-stopped","type":"commandExecution","status":"completed","command":"cargo test"}
                ]},
                {"id":"turn-failed","status":"failed","error":{"message":"stream disconnected"},"items":[
                    {"id":"user-failed","type":"userMessage","text":"try again"}
                ]}
            ]
        })).unwrap();
        let messages = &history.messages;
        assert_eq!(
            messages
                .iter()
                .map(|message| (message.turn_id.as_str(), message.item_id.as_str(), message.text.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("turn-local", "user-local", "first prompt"),
                ("turn-local", "assistant-local", "first reply"),
                ("turn-external", "user-external", "same text"),
                ("turn-external", "assistant-external", "same text"),
                ("turn-stopped", "user-stopped", "fix the bug"),
                ("turn-stopped", "note-stopped", "looking at the parser"),
                ("turn-failed", "user-failed", "try again"),
            ]
        );
        assert_eq!(messages[0].thread_id, "thread-1");
        assert_eq!(messages[0].client_id.as_deref(), Some("operation-1"));
        assert_eq!(messages[0].role, NativeChatMessageRole::User);
        assert_eq!(messages[1].role, NativeChatMessageRole::Assistant);
        assert_eq!(messages[1].phase.as_deref(), Some("final_answer"));
        assert_eq!(messages[3].phase.as_deref(), Some("commentary"));
        assert_eq!(messages[0].turn_status, NativeTurnStatus::Completed);
        assert_eq!(messages[4].turn_status, NativeTurnStatus::Interrupted);
        assert_eq!(messages[6].turn_status, NativeTurnStatus::Failed);

        // The transcript is the history projection of the finished turns only:
        // tools, reasoning and progress notes included, the running turn left out.
        let transcript = &history.transcript;
        assert!(transcript.iter().all(|item| item.turn_id.as_deref() != Some("turn-running")));
        let ids = transcript.iter().map(|item| item.id.as_str()).collect::<Vec<_>>();
        for id in ["tool-local", "reasoning-external", "assistant-external", "note-stopped", "command-stopped", "user-failed"] {
            assert!(ids.contains(&id), "{id} missing from {ids:?}");
        }
        let stopped = transcript.iter().filter(|item| item.turn_id.as_deref() == Some("turn-stopped")).collect::<Vec<_>>();
        // Without an error the boundary folds into the turn's last reply.
        let stopped_reply = stopped.iter().rev().find(|item| item.role == "assistant").unwrap();
        assert_eq!(stopped_reply.turn_status, Some(NativeTurnStatus::Interrupted));
        let failed = transcript.iter().filter(|item| item.turn_id.as_deref() == Some("turn-failed")).collect::<Vec<_>>();
        assert_eq!(failed.last().unwrap().turn_status, Some(NativeTurnStatus::Failed));
        assert!(failed.last().unwrap().parts.iter().any(|part| part["type"] == "error"));
    }

    #[test]
    fn native_fork_request_uses_the_inclusive_native_turn_boundary() {
        assert_eq!(
            codex_fork_params("thread-source", Some("turn-source")),
            json!({"threadId":"thread-source","lastTurnId":"turn-source"})
        );
        assert_eq!(
            codex_fork_params("thread-source", None),
            json!({"threadId":"thread-source","lastTurnId":null})
        );
    }

    #[test]
    fn native_fork_uses_an_isolated_app_server_and_never_mutates_the_source_thread() {
        let Some(node) = crate::providers::common::find_executable("node") else {
            eprintln!("node is unavailable; skipping Codex fork app-server fixture");
            return;
        };
        let scratch = tempfile::tempdir().unwrap();
        let requests = scratch.path().join("fork-requests.jsonl");
        let script = scratch.path().join("fake-codex-fork.mjs");
        std::fs::write(
            &script,
            format!(
                r#"import {{ appendFileSync }} from 'node:fs';
import {{ createInterface }} from 'node:readline';
const output = {};
const timeout = setTimeout(() => process.exit(124), 3000);
createInterface({{ input: process.stdin, crlfDelay: Infinity }}).on('line', line => {{
  appendFileSync(output, line + '\n');
  const request = JSON.parse(line);
  if (request.id === undefined) return;
  const result = request.method === 'thread/fork'
    ? {{ thread: {{ id: 'thread-forked' }} }}
    : {{}};
  process.stdout.write(JSON.stringify({{ id: request.id, result }}) + '\n');
}});
process.on('exit', () => clearTimeout(timeout));
"#,
                serde_json::to_string(&requests.to_string_lossy()).unwrap(),
            ),
        )
        .unwrap();
        let spec =
            CommandSpec::from_path(node, vec![script.to_string_lossy().into_owned()]).unwrap();
        let (events, _) = crate::provider_events::tap_channel(8);
        let adapter = CodexAdapter::with_test_app_server_spec(events, spec);
        let anchor = NativeForkAnchor {
            native_id: "thread-source".into(),
            turn_id: Some("turn-source".into()),
            message_id: Some("reply-source".into()),
            entry_id: None,
        };
        let (done, result) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let _ =
                done.send(adapter.fork_session("D:/repo", "thread-source", Some(&anchor), false));
        });
        assert_eq!(
            result
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .unwrap(),
            Some("thread-forked".into())
        );
        let calls = std::fs::read_to_string(&requests)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert!(calls.iter().any(|call| call["method"] == "initialize"));
        assert!(calls.iter().any(|call| {
            call["method"] == "thread/fork"
                && call["params"] == json!({"threadId":"thread-source","lastTurnId":"turn-source"})
        }));
        assert!(calls.iter().all(|call| {
            !matches!(
                call["method"].as_str(),
                Some("thread/resume" | "thread/start" | "thread/inject_items" | "thread/rollback")
            )
        }));
    }

    #[test]
    fn transcript_preserves_native_turn_boundary_status_duration_error_and_reasoning() {
        let items = codex_transcript_items(&json!({"turns":[
            {"id":"finished","status":"completed","durationMs":0,"items":[
                {"id":"thought","type":"reasoning","summary":["inspect","then report"],"content":["private"]},
                {"id":"answer","type":"agentMessage","text":"done","phase":"final_answer"}
            ]},
            {"id":"failed","status":"failed","durationMs":17,"error":{"message":"native failure"},"items":[]},
            {"id":"unknown","durationMs":23,"items":[]}
        ]}));
        assert_eq!(items.iter().map(|item| item["id"].as_str().unwrap()).collect::<Vec<_>>(), vec![
            "thought", "answer", "turn:failed:boundary", "turn:unknown:boundary"
        ]);
        assert_eq!(items[0]["parts"][0]["type"], "thinking");
        assert_eq!(items[0]["parts"][0]["text"], "inspect\nthen report");
        assert_eq!(items[0]["parts"][0]["data"]["content"][0], "private");
        assert_eq!(items[1]["parts"][0]["phase"], "final_answer");
        assert_eq!(items[1]["turnStatus"], "completed");
        assert_eq!(items[1]["elapsedMs"], 0);
        assert_eq!(items[2]["turnStatus"], "failed");
        assert_eq!(items[2]["elapsedMs"], 17);
        assert_eq!(items[2]["parts"][0]["type"], "error");
        assert_eq!(items[2]["parts"][0]["data"]["native"]["message"], "native failure");
        assert_eq!(items[3]["turnStatus"], "unknown");
        assert_eq!(items[3]["elapsedMs"], 23);
    }

    #[test]
    fn fork_from_the_first_reply_keeps_only_that_turn_without_a_duplicate_assistant() {
        let first = json!({
            "id":"turn-1","status":"completed","items":[
                {"id":"user-1","type":"userMessage","content":[{"type":"text","text":"first point"}]},
                {"id":"reply-1","type":"agentMessage","text":"QA reply 1: first point","phase":"final_answer"}
            ]
        });
        let second = json!({
            "id":"turn-2","status":"completed","items":[
                {"id":"user-2","type":"userMessage","content":[{"type":"text","text":"second point"}]},
                {"id":"reply-2","type":"agentMessage","text":"QA reply 2: second point","phase":"final_answer"}
            ]
        });
        let child = codex_transcript_items(&json!({"id":"forked-thread","turns":[first.clone()]}));
        assert_eq!(
            child.iter().map(|item| item["role"].as_str().unwrap()).collect::<Vec<_>>(),
            vec!["user", "assistant"]
        );
        assert!(child.iter().any(|item| item["parts"].as_array().unwrap().iter().any(|part| {
            part["text"].as_str().unwrap_or_default().contains("first point")
        })));
        assert!(child.iter().all(|item| item["parts"].as_array().unwrap().iter().all(|part| {
            !part["text"].as_str().unwrap_or_default().contains("second point")
        })));
        assert_eq!(child[1]["turnStatus"], "completed");
        assert_eq!(child[1]["forkAnchor"]["turnId"], "turn-1");
        let whole = codex_transcript_items(&json!({"id":"source-thread","turns":[first, second]}));
        assert_eq!(
            whole.iter().map(|item| item["role"].as_str().unwrap()).collect::<Vec<_>>(),
            vec!["user", "assistant", "user", "assistant"]
        );
    }

    #[test]
    fn history_response_requires_the_requested_thread_and_explicit_turns_array() {
        let valid = json!({"thread":{"id":"native","turns":[]}});
        assert!(codex_history_thread(&valid, "native").is_ok());
        let valid_empty_turn = json!({"thread":{"id":"native","turns":[{"id":"turn-1","items":[]}]}});
        assert!(codex_history_thread(&valid_empty_turn, "native").is_ok());
        for response in [
            json!({}),
            json!({"thread":{"id":"other","turns":[]}}),
            json!({"thread":{"id":"native"}}),
            json!({"thread":{"id":"native","turns":null}}),
            json!({"thread":{"id":"native","turns":{}}}),
            json!({"thread":{"id":"native","turns":[{"items":[]}]}}),
            json!({"thread":{"id":"native","turns":[{"id":"","items":[]}]}}),
            json!({"thread":{"id":"native","turns":[{"id":"turn-1"}]}}),
            json!({"thread":{"id":"native","turns":[{"id":"turn-1","items":null}]}}),
            json!({"thread":{"id":"native","turns":[{"id":"turn-1","items":{}}]} }),
            json!({"thread":{"id":"native","turns":[{"id":"turn-1","items":[],"itemsView":"notLoaded"}]}}),
        ] {
            assert_eq!(
                codex_history_thread(&response, "native")
                    .unwrap_err()
                    .code,
                "invalid_history_transcript"
            );
        }
    }

    #[test]
    fn settings_params_use_codex_field_names() {
        assert_eq!(
            codex_settings_params("model", "thr", "gpt-5.5-luna", None).unwrap(),
            json!({"threadId":"thr","model":"gpt-5.5-luna"})
        );
        assert_eq!(
            codex_settings_params("thinking", "thr", "high", None).unwrap(),
            json!({"threadId":"thr","effort":"high"})
        );
        assert_eq!(
            codex_settings_params(
                "collaboration",
                "thr",
                "plan",
                Some(&CodexUiState {
                    options: vec![json!({"id":"model","value":"catalog-model"})],
                    ..CodexUiState::default()
                })
            )
            .unwrap()["collaborationMode"]["mode"],
            "plan"
        );
        assert!(codex_settings_params("unknown", "thr", "auto", None).is_none());
    }

    #[test]
    fn native_effort_updates_replace_the_start_response_alias() {
        let mut ui = CodexUiState {
            catalog: json!({"data":[{
                "id":"test-model",
                "supportedReasoningEfforts":[
                    {"reasoningEffort":"medium"},
                    {"reasoningEffort":"high"}
                ]
            }]}),
            ..CodexUiState::default()
        };
        adopt_codex_settings(&mut ui, &json!({"model":"test-model","reasoningEffort":"medium"}));
        assert_eq!(option_value(Some(&ui), "thinking").as_deref(), Some("medium"));

        adopt_codex_settings(&mut ui, &json!({"effort":"high"}));
        assert_eq!(option_value(Some(&ui), "thinking").as_deref(), Some("high"));
        assert!(codex_settings_confirmed(&ui.status.thread_settings, &json!({"effort":"high"})));

        adopt_codex_settings(&mut ui, &json!({"serviceTier":"default"}));
        assert_eq!(option_value(Some(&ui), "thinking").as_deref(), Some("high"));

        adopt_codex_settings(&mut ui, &json!({"reasoningEffort":"medium"}));
        assert_eq!(option_value(Some(&ui), "thinking").as_deref(), Some("medium"));
        assert!(!codex_settings_confirmed(&ui.status.thread_settings, &json!({"effort":"high"})));

        adopt_codex_settings(&mut ui, &json!({"effort":null}));
        assert_eq!(option_value(Some(&ui), "thinking"), None);
        assert_eq!(ui.options[0]["choices"][0]["modelOptions"][0]["value"], "medium");
    }

    #[test]
    fn options_come_from_catalog_and_thread() {
        let process_input = json!({
            "data":[
                {"id":"gpt-6-astra","displayName":"GPT-6-Astra","hidden":false,"supportedReasoningEfforts":[
                    {"reasoningEffort":"low"},{"reasoningEffort":"xhigh"}
                ]},
                {"id":"internal","displayName":"Hidden","hidden":true},
                {"id":"gpt-5.5-luna","displayName":"GPT-5.5-Luna","hidden":false,"supportedReasoningEfforts":[
                    {"reasoningEffort":"low","description":"low"},{"reasoningEffort":"xhigh","description":"extra high"}
                ]}
            ]
        });
        let options = codex_options_from_catalog(
            &process_input,
            &json!({"model":"gpt-5.5-luna","reasoningEffort":"xhigh"}),
        );
        assert_eq!(options.len(), 5);
        assert_eq!(options[0]["id"], "model");
        assert_eq!(options[0]["value"], "gpt-5.5-luna");
        assert_eq!(options[0]["choices"].as_array().unwrap().len(), 2);
        assert_eq!(options[1]["id"], "thinking");
        assert_eq!(options[1]["value"], "xhigh");
        assert_eq!(options[1]["choices"][1]["name"], "Xhigh");
        assert_eq!(options[2]["id"], "collaboration");
        assert_eq!(options[2]["value"], "default");
        assert!(!options.iter().any(|option| option["id"] == "reviewer"));
    }

    #[test]
    fn fast_mode_and_reviewer_come_from_the_catalog_and_thread() {
        let catalog = json!({"data":[{
            "id":"gpt-5.5-luna","displayName":"GPT-5.5-Luna","hidden":false,"isDefault":true,
            "supportedReasoningEfforts":[{"reasoningEffort":"low"}],
            "defaultServiceTier":"standard",
            "serviceTiers":[
                {"id":"standard","name":"Standard","description":"Standard"},
                {"id":"priority","name":"Fast","description":"Priority processing"}
            ]
        }]});
        let options = codex_options_from_catalog(
            &catalog,
            &json!({"model":"gpt-5.5-luna","reasoningEffort":"low","serviceTier":"priority","approvalsReviewer":"auto_review"}),
        );
        let fast = options.iter().find(|option| option["id"] == "fast").unwrap();
        assert_eq!(fast["kind"], "boolean");
        assert_eq!(fast["value"], "true");
        assert_eq!(fast["choices"][0]["value"], "true");
        assert_eq!(fast["choices"][1]["value"], "false");
        let reviewer = options.iter().find(|option| option["id"] == "reviewer").unwrap();
        assert_eq!(reviewer["value"], "auto_review");
        assert!(reviewer["choices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|choice| choice["value"] == "auto_review"));
        assert_eq!(options[0]["choices"][0]["recommended"], true);

        let ui = CodexUiState {
            catalog: catalog.clone(),
            options: options.clone(),
            ..CodexUiState::default()
        };
        assert_eq!(
            codex_settings_params("fast", "thr", "true", Some(&ui)).unwrap(),
            json!({"threadId":"thr","serviceTier":"priority"})
        );
        assert_eq!(
            codex_settings_params("fast", "thr", "false", Some(&ui)).unwrap(),
            json!({"threadId":"thr","serviceTier":null})
        );
        assert_eq!(
            codex_settings_params("reviewer", "thr", "auto_review", Some(&ui)).unwrap(),
            json!({"threadId":"thr","approvalsReviewer":"auto_review"})
        );
        assert!(codex_settings_params("reviewer", "thr", "nonsense", Some(&ui)).is_none());
    }

    #[test]
    fn multiple_service_tiers_use_speed_and_refuse_unknown_tiers() {
        let catalog = json!({"data":[{
            "id":"gpt-6.2-sol","displayName":"GPT-6.2-Sol","hidden":false,
            "defaultServiceTier":"standard",
            "serviceTiers":[
                {"id":"standard","name":"Standard","description":"Balanced service"},
                {"id":"priority","name":"Fast","description":"2x speed"},
                {"id":"ultrafast","name":"Ultrafast","description":"Fastest"}
            ]
        }, {
            "id":"one-tier",
            "serviceTiers":[{"id":"priority"}]
        }]});
        let thread = json!({"model":"gpt-6.2-sol","serviceTier":"ultrafast"});
        let options = codex_options_from_catalog(
            &catalog,
            &thread,
        );
        assert!(!options.iter().any(|option| option["id"] == "fast"));
        let speed = options.iter().find(|option| option["id"] == "speed").unwrap();
        assert_eq!(speed["kind"], "select");
        assert_eq!(speed["value"], "ultrafast");
        assert_eq!(speed["choices"].as_array().unwrap().len(), 3);
        assert_eq!(speed["choices"][0], json!({"value":"default","name":"Standard"}));
        assert_eq!(speed["choices"][1]["description"], "2x speed");

        let ui = CodexUiState {
            catalog,
            options,
            status: CodexStatusState { thread_settings: thread, ..Default::default() },
            ..CodexUiState::default()
        };
        assert_eq!(ui.options[0]["choices"][1]["modelOptions"][0]["id"], "fast");
        assert_eq!(
            codex_settings_params("model", "thr", "one-tier", Some(&ui)).unwrap(),
            json!({"threadId":"thr","model":"one-tier","serviceTier":null})
        );
        assert_eq!(
            codex_settings_params("speed", "thr", "default", Some(&ui)).unwrap(),
            json!({"threadId":"thr","serviceTier":null})
        );
        assert_eq!(
            codex_settings_params("speed", "thr", "priority", Some(&ui)).unwrap(),
            json!({"threadId":"thr","serviceTier":"priority"})
        );
        assert_eq!(
            codex_settings_params("speed", "thr", "ultrafast", Some(&ui)).unwrap(),
            json!({"threadId":"thr","serviceTier":"ultrafast"})
        );
        assert!(codex_settings_params("speed", "thr", "unknown", Some(&ui)).is_none());
    }

    #[test]
    fn unknown_model_omits_thinking_choices() {
        let process_input = json!({
            "data":[{"id":"gpt-6-astra","displayName":"GPT-6-Astra","hidden":false,"supportedReasoningEfforts":[
                {"reasoningEffort":"low"}
            ]}]
        });
        let options = codex_options_from_catalog(
            &process_input,
            &json!({"model":"custom-model","reasoningEffort":"low","approvalsReviewer":"user"}),
        );
        assert_eq!(options.len(), 5);
        assert_eq!(options[0]["value"], "custom-model");
        assert!(options[0]["choices"].as_array().unwrap().iter().all(|choice| choice["value"] != "custom-model"));
        assert_eq!(options[1]["id"], "collaboration");
    }

    #[test]
    fn hidden_test_model_stays_selectable() {
        let options = codex_options_from_catalog(
            &json!({"data":[
                {"id":"gpt-5.6-luna","displayName":"GPT-5.6-Luna","hidden":false,"supportedReasoningEfforts":[{"reasoningEffort":"low"}]},
                {"id":"gpt-5.5-luna","displayName":"GPT-5.5-Luna","hidden":true,"supportedReasoningEfforts":[{"reasoningEffort":"medium"}]}
            ]}),
            &json!({"model":"gpt-5.5-luna","reasoningEffort":"medium"}),
        );
        let models = options[0]["choices"].as_array().unwrap();
        assert!(models
            .iter()
            .any(|choice| choice["value"] == "gpt-5.5-luna"));
        assert_eq!(options[1]["id"], "thinking");
        assert_eq!(options[1]["value"], "medium");
    }

    #[test]
    fn slash_commands_include_builtins_and_skills() {
        let commands = merge_codex_commands(&[CodexSkill {
            name: "demo-skill".to_owned(),
            path: "/tmp/demo".to_owned(),
        }]);
        assert!(commands.iter().any(|command| command["name"] == "compact"));
        assert!(commands.iter().any(|command| command["name"] == "review"));
        assert!(commands.iter().any(|command| command["name"] == "status"));
        assert!(commands
            .iter()
            .any(|command| command["name"] == "demo-skill"));
        assert_eq!(parse_slash("/compact"), Some(("compact", "")));
        assert_eq!(parse_slash("/status"), Some(("status", "")));
        // History refresh (#52): only commands answered without a native turn skip its fence.
        for text in ["/help", "  /status now", "/usage", "/model gpt-5.5-luna", "/plan off", "/approvals", "/sandbox", "/diff", "/undo"] {
            assert!(codex_slash_starts_no_native_turn(text), "{text}");
        }
        for text in ["/compact", "/review now", "/demo-skill", "plain prompt", "//help", "/"] {
            assert!(!codex_slash_starts_no_native_turn(text), "{text}");
        }
        assert_eq!(
            parse_slash("/model gpt-5.5-luna"),
            Some(("model", "gpt-5.5-luna"))
        );
        let ui = CodexUiState {
            skills: vec![CodexSkill {
                name: "demo-skill".to_owned(),
                path: "/tmp/demo".to_owned(),
            }],
            ..CodexUiState::default()
        };
        assert_eq!(
            turn_input_for("/demo-skill now", Some(&ui)).unwrap(),
            vec![
                json!({"type":"skill","name":"demo-skill","path":"/tmp/demo"}),
                json!({"type":"text","text":"now"})
            ]
        );
    }

    /// #82: the read-only commands are answered from local state; anything else stays a message or a turn.
    #[test]
    fn read_only_commands_are_answered_without_a_turn() {
        let status = codex_read_only_reply("/status", "native", "D:\\work", None, None).unwrap();
        assert_eq!(status["command"], "status");
        assert_eq!(status["status"]["kind"], "status");
        assert!(status["text"].as_str().is_some_and(|text| !text.is_empty()));
        let help = codex_read_only_reply("  /help ", "native", "D:\\work", None, None).unwrap();
        assert!(help["localizedText"]["zh-CN"].as_str().is_some_and(|text| text.starts_with("聊天命令")));
        for text in ["/compact", "/review", "/model gpt", "/status now", "/init", "/undo", "hello", "/plan"] {
            assert!(codex_read_only_reply(text, "native", "D:\\work", None, None).is_none(), "{text}");
        }
        let wire = CodexUiState::default().wire();
        assert_eq!(wire["inputCapabilities"]["readOnlyCommands"], json!(CODEX_READ_ONLY_COMMANDS));
    }

    #[test]
    fn status_text_reports_local_session_state() {
        let ui = CodexUiState {
            options: vec![
                json!({"id":"model","value":"gpt-5.5-luna"}),
                json!({"id":"thinking","value":"high"}),
                json!({"id":"collaboration","value":"plan"}),
            ],
            ..CodexUiState::default()
        };
        let active_turn = ActiveCodexTurn {
            public_id: "operation-1".to_owned(),
            native_id: Some("turn-1".to_owned()),
            assistant_item_id: None,
            started_at: Instant::now(),
        };
        let status = codex_status_text("thread-1", "D:/workspace", Some(&ui), Some(&active_turn));
        assert!(status.contains("Thread: thread-1"));
        assert!(status.contains("Directory: D:/workspace"));
        assert!(status.contains("Model: gpt-5.5-luna"));
        assert!(status.contains("Thinking: high"));
        assert!(status.contains("Mode: plan"));
        assert!(status.contains("Turn: active (turn-1)"));
        assert!(codex_status_text("thread-1", "D:/workspace", None, None).contains("Turn: idle"));
    }

    #[test]
    fn elapsed_turn_time_is_scoped_to_the_active_codex_turn() {
        let state = new_codex_turn_state();
        {
            let (active, _) = &*state;
            *active.lock().unwrap() = Some(ActiveCodexTurn {
                public_id: "operation-1".to_owned(),
                native_id: Some("turn-1".to_owned()),
                assistant_item_id: Some("item-1".to_owned()),
                started_at: Instant::now() - Duration::from_millis(25),
            });
        }
        let elapsed = codex_turn_elapsed_ms(&state, "operation-1").unwrap();
        assert!(elapsed >= 25);
        assert_eq!(
            codex_turn_assistant_item_id(&state, "operation-1").as_deref(),
            Some("item-1")
        );
        assert!(codex_turn_elapsed_ms(&state, "operation-2").is_none());
    }

    #[test]
    fn status_report_keeps_native_metadata_context_and_dynamic_limits() {
        let ui = CodexUiState {
            options: vec![
                json!({"id":"model","value":"gpt-5.5-luna"}),
                json!({"id":"thinking","value":"high"}),
                json!({"id":"collaboration","value":"plan"}),
            ],
            status: CodexStatusState {
                thread: json!({
                    "id":"thread-1","name":"Investigate","sessionId":"session-1",
                    "cwd":"D:/workspace","cliVersion":"codex-0.153.4"
                }),
                thread_response: json!({
                    "approvalPolicy":"on-request",
                    "approvalsReviewer":"user",
                    "sandbox":{"type":"workspaceWrite","writableRoots":["D:/workspace"]},
                    "instructionSources":["D:/workspace/AGENTS.md"]
                }),
                thread_settings: json!({"summary":"auto","collaborationMode":{"mode":"plan"}}),
                account: json!({"account":{"type":"chatgpt","planType":"prolite","email":"qa@example.com"},"requiresOpenaiAuth":true}),
                rate_limits: json!({"rateLimitsByLimitId":{
                    "codex":{"limitId":"codex","limitName":"Codex","primary":{"usedPercent":24,"windowDurationMins":300}},
                    "models":{"limitId":"models","limitName":"Models","primary":{"usedPercent":8,"windowDurationMins":1440}}
                }}),
                token_usage: json!({"last":{"totalTokens":94700},"modelContextWindow":258000}),
                account_loaded: true,
                rate_limits_loaded: true,
                ..CodexStatusState::default()
            },
            ..CodexUiState::default()
        };
        let report = codex_status_report("thread-1", "D:/workspace", Some(&ui), None);
        assert_eq!(report["cliVersion"], "codex-0.153.4");
        assert_eq!(report["approvalPolicy"], "on-request");
        assert_eq!(report["instructionSources"][0], "D:/workspace/AGENTS.md");
        assert_eq!(report["account"]["planType"], "prolite");
        assert_eq!(report["requiresOpenaiAuth"], true);
        assert!(report.get("warning").is_none());
        assert_eq!(report["context"]["modelContextWindow"], 258000);
        assert_eq!(report["context"]["remainingTokens"], 163300);
        assert!(report["context"]["percentUsed"].as_f64().unwrap() > 66.0);
        assert_eq!(report["rateLimits"].as_array().unwrap().len(), 2);
        assert_eq!(report["rateLimitsLoaded"], true);
        assert_eq!(report["collaborationMode"], "plan");
    }

    #[test]
    fn context_usage_maps_codex_token_breakdown_and_window() {
        let usage = codex_context_usage(&json!({
            "last":{
                "inputTokens":90000,"outputTokens":4700,"totalTokens":94700,
                "cachedInputTokens":60000,"cacheWriteInputTokens":1000
            },
            "total":{"totalTokens":200000},
            "modelContextWindow":258000
        }))
        .expect("a token breakdown maps");
        assert_eq!(usage["usedTokens"], 94700);
        assert_eq!(usage["totalTokens"], 94700);
        assert_eq!(usage["windowTokens"], 258000);
        assert_eq!(usage["inputTokens"], 30000, "shared input excludes cached tokens");
        assert_eq!(usage["outputTokens"], 4700);
        assert_eq!(usage["cacheReadTokens"], 60000);
        assert_eq!(usage["cacheWriteTokens"], 1000);
        let cache_rate = usage["cacheReadTokens"].as_f64().unwrap()
            / (usage["inputTokens"].as_f64().unwrap() + usage["cacheReadTokens"].as_f64().unwrap());
        assert!((cache_rate - 2.0 / 3.0).abs() < 0.0001);
        assert!((usage["percent"].as_f64().unwrap() - 36.705).abs() < 0.01);

        // Tokens without a window still produce a tokens-only snapshot.
        let tokens_only = codex_context_usage(&json!({"last":{"totalTokens":42}})).unwrap();
        assert_eq!(tokens_only["usedTokens"], 42);
        assert!(tokens_only.get("windowTokens").is_none());
        assert!(tokens_only.get("percent").is_none());

        // Nothing measurable means no event at all.
        assert!(codex_context_usage(&json!({"last":{},"total":{}})).is_none());
        assert!(codex_context_usage(&json!({"modelContextWindow":0})).is_none());
    }

    #[test]
    fn status_item_marks_requested_command_without_dropping_report_data() {
        let (events, mut receiver) = crate::provider_events::tap_channel(4);
        let ui = Arc::new(Mutex::new(CodexUiState {
            status: CodexStatusState {
                account: json!({"account":{"type":"chatgpt","planType":"prolite"}}),
                token_usage: json!({"last":{"totalTokens":42},"modelContextWindow":128000}),
                ..CodexStatusState::default()
            },
            ..CodexUiState::default()
        }));
        let active_turn = new_codex_turn_state();

        emit_codex_status_item(
            &events,
            "session-1",
            "thread-1",
            CodexStatusCommand {
                operation_id: "status-turn",
                command: "status",
                worker_token: "status-worker-token",
            },
            "D:/workspace",
            &ui,
            &active_turn,
        );
        emit_codex_status_item(
            &events,
            "session-1",
            "thread-1",
            CodexStatusCommand {
                operation_id: "usage-turn",
                command: "usage",
                worker_token: "status-worker-token",
            },
            "D:/workspace",
            &ui,
            &active_turn,
        );

        let status = receiver.try_recv().unwrap();
        let usage = receiver.try_recv().unwrap();
        assert_eq!(status.worker_token.as_deref(), Some("status-worker-token"));
        assert_eq!(usage.worker_token.as_deref(), Some("status-worker-token"));
        assert_eq!(status.data["command"], "status");
        assert_eq!(status.data["parts"][0]["data"]["kind"], "status");
        assert_eq!(usage.data["command"], "usage");
        assert_eq!(usage.data["parts"][0]["data"]["kind"], "usage");
        assert_eq!(
            usage.data["parts"][0]["data"]["account"]["planType"],
            "prolite"
        );
        assert_eq!(usage.data["parts"][0]["data"]["context"]["usedTokens"], 42);
    }

    #[test]
    fn rate_limit_load_state_distinguishes_pending_empty_and_error() {
        let pending = codex_status_report(
            "thread-1",
            "D:/workspace",
            Some(&CodexUiState::default()),
            None,
        );
        assert_eq!(pending["rateLimitsLoaded"], false);
        assert_eq!(pending["rateLimits"], json!([]));
        assert!(pending.get("warning").is_none());

        let resolved = codex_status_report(
            "thread-1",
            "D:/workspace",
            Some(&CodexUiState {
                status: CodexStatusState {
                    rate_limits_loaded: true,
                    ..CodexStatusState::default()
                },
                ..CodexUiState::default()
            }),
            None,
        );
        assert_eq!(resolved["rateLimitsLoaded"], true);
        assert_eq!(resolved["rateLimits"], json!([]));
        assert!(resolved.get("warning").is_none());

        let failed = codex_status_report(
            "thread-1",
            "D:/workspace",
            Some(&CodexUiState {
                status: CodexStatusState {
                    rate_limits_loaded: true,
                    rate_limits_error: Some("offline".to_owned()),
                    ..CodexStatusState::default()
                },
                ..CodexUiState::default()
            }),
            None,
        );
        assert_eq!(failed["rateLimitsLoaded"], true);
        assert_eq!(failed["rateLimits"], json!([]));
        assert_eq!(failed["warning"], "rate-limit data unavailable");
    }

    #[test]
    fn status_report_warns_when_auth_is_required_without_account() {
        let ui = CodexUiState {
            status: CodexStatusState {
                account: json!({"requiresOpenaiAuth":true}),
                account_loaded: true,
                ..CodexStatusState::default()
            },
            ..CodexUiState::default()
        };
        let report = codex_status_report("thread-1", "D:/workspace", Some(&ui), None);
        assert_eq!(report["requiresOpenaiAuth"], true);
        assert_eq!(report["warning"], "OpenAI authentication required");
    }

    #[test]
    fn status_report_does_not_treat_loading_account_as_auth_failure() {
        let ui = CodexUiState {
            status: CodexStatusState {
                account: json!({"requiresOpenaiAuth":true}),
                ..CodexStatusState::default()
            },
            ..CodexUiState::default()
        };
        let report = codex_status_report("thread-1", "D:/workspace", Some(&ui), None);
        assert!(report["requiresOpenaiAuth"].is_null());
        assert!(report.get("warning").is_none());
    }

    #[test]
    fn sparse_rate_limit_updates_merge_without_erasing_buckets() {
        let mut value = json!({
            "rateLimitsByLimitId":{"codex":{"limitId":"codex","primary":{"usedPercent":20},"secondary":{"usedPercent":40}}},
            "rateLimits":{"limitId":"codex","primary":{"usedPercent":20}}
        });
        merge_json_values(
            &mut value,
            &json!({"rateLimits":{"limitId":"codex","primary":{"usedPercent":35}}}),
        );
        assert_eq!(value["rateLimits"]["primary"]["usedPercent"], 35);
        assert_eq!(
            value["rateLimitsByLimitId"]["codex"]["secondary"]["usedPercent"],
            40
        );
    }

    #[test]
    fn context_percent_uses_codex_reserved_baseline() {
        let percent = context_percent(258_000, 94_700);
        assert!(percent > 66.0 && percent < 67.0);
        assert_eq!(context_percent(12_000, 12_000), 0.0);
        assert_eq!(context_percent(258_000, 300_000), 0.0);
    }

    #[test]
    fn switching_model_keeps_supported_effort() {
        let ui = CodexUiState {
            catalog: json!({"data":[{"id":"gpt-5.5-luna","defaultReasoningEffort":"medium","supportedReasoningEfforts":[
                {"reasoningEffort":"low"},{"reasoningEffort":"medium"},{"reasoningEffort":"xhigh"}
            ]}]}),
            options: vec![json!({"id":"thinking","value":"xhigh"})],
            ..CodexUiState::default()
        };
        let params = codex_settings_params("model", "thr", "gpt-5.5-luna", Some(&ui)).unwrap();
        assert_eq!(params["effort"], "xhigh");
    }

    #[test]
    fn every_advertised_command_is_blocked_from_plain_model_input() {
        for (command, _) in CODEX_SLASH_COMMANDS {
            assert!(
                turn_input_for(&format!("/{command}"), None).is_err(),
                "{command}"
            );
            assert!(
                turn_input_for(&format!("/{command} args"), None).is_err(),
                "{command} with arguments"
            );
            assert!(
                is_codex_local_command(command)
                    || matches!(
                        *command,
                        "model"
                            | "plan"
                            | "approvals"
                            | "sandbox"
                            | "status"
                            | "usage"
                            | "compact"
                            | "review"
                    ),
                "{command} has no dispatcher route"
            );
        }
        assert_eq!(
            turn_input_for("/tmp/example.rs", None).unwrap(),
            vec![json!({"type":"text","text":"/tmp/example.rs"})]
        );
    }

    #[test]
    fn permissions_use_native_fields_and_collaboration_stays_separate() {
        let mut ui = CodexUiState {
            catalog: json!({"data":[]}),
            ..CodexUiState::default()
        };
        let settings = json!({"model":"current-hidden-model","approvalPolicy":"on-request","sandboxPolicy":{"type":"readOnly","networkAccess":false},"collaborationMode":{"mode":"plan"}});
        adopt_codex_settings(&mut ui, &settings);
        assert_eq!(
            option_value(Some(&ui), "mode").as_deref(),
            Some("on-request")
        );
        assert_eq!(
            option_value(Some(&ui), "collaboration").as_deref(),
            Some("plan")
        );
        assert_eq!(
            option_value(Some(&ui), "sandbox").as_deref(),
            Some("read-only")
        );
        let params = codex_settings_params("mode", "thr", "never", Some(&ui)).unwrap();
        assert_eq!(params, json!({"threadId":"thr","approvalPolicy":"never"}));
        assert!(!codex_settings_confirmed(&settings, &params));
        assert!(codex_settings_params("mode", "thr", "plan", Some(&ui)).is_none());
        let sandbox =
            codex_settings_params("sandbox", "thr", "workspace-write", Some(&ui)).unwrap();
        assert_eq!(sandbox["sandboxPolicy"]["type"], "workspaceWrite");
        assert_eq!(sandbox["sandboxPolicy"]["networkAccess"], false);
        assert!(codex_settings_confirmed(
            &json!({"sandboxPolicy":{"type":"workspaceWrite","networkAccess":false,"writableRoots":[],"excludeSlashTmp":false}}),
            &sandbox
        ));
    }

    #[test]
    fn ignored_settings_are_not_confirmation_and_errors_do_not_trigger_fallback() {
        let params = json!({"threadId":"thr","approvalPolicy":"never"});
        assert!(!codex_settings_confirmed(&json!({}), &params));
        assert!(!codex_settings_confirmed(
            &json!({"approvalPolicy":"on-request"}),
            &params
        ));
        assert!(codex_settings_confirmed(
            &json!({"approvalPolicy":"never"}),
            &params
        ));
        let fast_off = json!({"threadId":"thr","serviceTier":null});
        assert!(codex_settings_confirmed(&json!({"serviceTier":"default"}), &fast_off));
        assert!(codex_settings_confirmed(&json!({"serviceTier":null}), &fast_off));
        assert!(!codex_settings_confirmed(&json!({"serviceTier":"priority"}), &fast_off));
        for (code, message) in [
            (-32601, "Method not found"),
            (
                -32600,
                "Invalid request: unknown variant `thread/settings/update`, expected one of ...",
            ),
        ] {
            let error = codex_protocol_error(
                "thread/settings/update",
                ProviderError::new("provider_error", message).with_details(json!({"code":code})),
            );
            assert_eq!(error.code, "provider_method_unsupported");
            assert!(error.message.contains("Update Codex"));
        }
        let error = codex_protocol_error(
            "thread/settings/update",
            ProviderError::new("provider_error", "unknown variant `invalid-policy`")
                .with_details(json!({"code":-32600})),
        );
        assert_eq!(error.code, "provider_error");
    }

    #[test]
    fn arbitrary_current_hidden_model_remains_selectable_without_pinned_ids() {
        let options = codex_options_from_catalog(
            &json!({"data":[{"id":"hidden-current","hidden":true,"supportedReasoningEfforts":[{"reasoningEffort":"high"}]},{"id":"hidden-other","hidden":true}]}),
            &json!({"model":"hidden-current","effort":"high"}),
        );
        let choices = options[0]["choices"].as_array().unwrap();
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0]["value"], "hidden-current");
        assert_eq!(choices[0]["name"], "hidden-current");
        assert_eq!(choices[0]["modelOptions"][0]["id"], "thinking");
        assert_eq!(options[1]["id"], "thinking");
    }

    #[test]
    fn native_images_keep_data_urls_as_native_image_items() {
        let image = "data:image/png;base64,cG5n".to_owned();
        assert_eq!(
            native_image_inputs(std::slice::from_ref(&image)),
            vec![json!({"type":"image","url":image})]
        );
        let mut text_and_image = native_image_inputs(std::slice::from_ref(&image));
        text_and_image.push(json!({"type":"text","text":"describe this"}));
        assert_eq!(
            text_and_image,
            vec![
                json!({"type":"image","url":image}),
                json!({"type":"text","text":"describe this"})
            ]
        );
    }

    #[test]
    fn delegation_tool_server_becomes_per_process_config_overrides() {
        assert!(codex_tool_server_overrides(None).is_empty());
        let tools = ChatToolServer {
            name: "threadterm".into(),
            command: r"C:\Program Files\ThreadTerm\runtime\threadterm-v3-mcp.exe".into(),
            args: Vec::new(),
            env: vec![
                ("THREADTERM_SESSION_ID".into(), "s-1".into()),
                ("THREADTERM_V3_PIPE".into(), r"\\.\pipe\threadterm-v3-x".into()),
                ("ODD".into(), "it's".into()),
            ],
        };
        assert_eq!(
            codex_tool_server_overrides(Some(&tools)),
            vec![
                "-c",
                r"mcp_servers.threadterm.command='C:\Program Files\ThreadTerm\runtime\threadterm-v3-mcp.exe'",
                "-c",
                "mcp_servers.threadterm.args=[]",
                "-c",
                r#"mcp_servers.threadterm.env={THREADTERM_SESSION_ID='s-1',THREADTERM_V3_PIPE='\\.\pipe\threadterm-v3-x',ODD="it's"}"#,
            ]
        );
    }

    #[test]
    fn codex_app_server_args_turn_the_native_plan_tool_on() {
        // R7: the flag rides on every Chat app-server, with and without a tool server.
        let plain = codex_app_server_overrides(None);
        assert_eq!(plain, ["-c", "tools.update_plan.enabled=true"]);
        assert!(codex_tool_server_overrides(None).is_empty(), "the tool-server list stays empty");
        let tools = ChatToolServer {
            name: "threadterm".into(), command: "mcp".into(), args: vec![],
            env: vec![("THREADTERM_CHAT_TOKEN".into(), "opaque".into())],
        };
        let with_tools = codex_app_server_overrides(Some(&tools));
        assert_eq!(&with_tools[..2], ["-c", "tools.update_plan.enabled=true"], "the plan flag comes first");
        assert!(with_tools.contains(&"mcp_servers.threadterm.command='mcp'".to_owned()));
        assert!(!with_tools.iter().any(|arg| arg == "app-server"), "process() adds the subcommand last");
    }

    #[test]
    fn codex_auto_approval_uses_only_exact_enabled_threadterm_tools() {
        let tools = ChatToolServer { name: "threadterm".into(), command: "mcp".into(), args: vec![], env: vec![
            ("THREADTERM_CHAT_TOKEN".into(), "opaque".into()),
            ("THREADTERM_CHAT_TOOL_ASK".into(), "1".into()),
            ("THREADTERM_CHAT_TOOL_SESSION_INFO".into(), "0".into()),
            ("THREADTERM_CHAT_TOOL_FEEDBACK".into(), "1".into()),
        ] };
        assert_eq!(codex_auto_approved_threadterm_tools(&tools), ["ask_user", "feedback_check"]);
        let overrides = codex_tool_server_overrides(Some(&tools)).join("\n");
        assert!(overrides.contains("tools.ask_user.approval_mode='approve'"));
        assert!(overrides.contains("tools.feedback_check.approval_mode='approve'"));
        assert!(!overrides.contains("tools.session_info.approval_mode='approve'"));
        assert!(!overrides.contains("ask_user_extra"));
        let foreign = ChatToolServer { name: "other".into(), ..tools.clone() };
        assert!(codex_auto_approved_threadterm_tools(&foreign).is_empty());
    }

    #[test]
    fn codex_preapproves_delegation_tools_only_for_a_token_bearing_parent() {
        let parent = |profile: &str, token: &str| ChatToolServer {
            name: "threadterm".into(), command: "mcp".into(), args: vec![],
            env: vec![
                ("THREADTERM_MCP_PROFILE".into(), profile.into()),
                ("THREADTERM_SESSION_ID".into(), "parent".into()),
                ("THREADTERM_SESSION_TOKEN".into(), token.into()),
            ],
        };
        for profile in ["delegation", "chat-tools"] {
            assert_eq!(codex_auto_approved_threadterm_tools(&parent(profile, "secret")), crate::delegation::TOOL_NAMES);
            let overrides = codex_tool_server_overrides(Some(&parent(profile, "secret"))).join("\n");
            for tool in crate::delegation::TOOL_NAMES {
                assert!(overrides.contains(&format!("mcp_servers.threadterm.tools.{tool}.approval_mode='approve'")));
            }
            assert!(!overrides.contains("approval_mode='auto'"));
            assert!(codex_auto_approved_threadterm_tools(&parent(profile, "")).is_empty());
        }
        // A delegate (no session token) and foreign or terminal hosts get nothing.
        assert!(codex_auto_approved_threadterm_tools(&parent("preview", "secret")).is_empty());
        let mut terminal = parent("delegation", "secret");
        terminal.env.retain(|(key, _)| key != "THREADTERM_MCP_PROFILE");
        assert!(codex_auto_approved_threadterm_tools(&terminal).is_empty());
        let foreign = ChatToolServer { name: "other".into(), ..parent("delegation", "secret") };
        assert!(codex_auto_approved_threadterm_tools(&foreign).is_empty());
    }

    #[test]
    fn codex_preapproves_run_tools_only_when_the_run_switch_is_on() {
        let server = |env: Vec<(&str, &str)>| ChatToolServer {
            name: "threadterm".into(), command: "mcp".into(), args: vec![],
            env: env.into_iter().map(|(key, value)| (key.to_owned(), value.to_owned())).collect(),
        };
        let chat = |run: Option<&str>| {
            let mut env = vec![
                ("THREADTERM_MCP_PROFILE", "chat-tools"),
                ("THREADTERM_CHAT_TOKEN", "opaque"),
                ("THREADTERM_CHAT_TOOL_ASK", "0"),
                ("THREADTERM_CHAT_TOOL_SESSION_INFO", "0"),
                ("THREADTERM_CHAT_TOOL_FEEDBACK", "0"),
            ];
            if let Some(value) = run { env.push(("THREADTERM_CHAT_TOOL_RUN", value)); }
            server(env)
        };
        assert_eq!(codex_auto_approved_threadterm_tools(&chat(None)), Vec::<&str>::new());
        assert_eq!(codex_auto_approved_threadterm_tools(&chat(Some("0"))), Vec::<&str>::new());
        assert_eq!(codex_auto_approved_threadterm_tools(&chat(Some("1"))), crate::mcp_delegation::RUN_TOOL_NAMES);
        let overrides = codex_tool_server_overrides(Some(&chat(Some("1")))).join("\n");
        for tool in crate::mcp_delegation::RUN_TOOL_NAMES {
            assert!(overrides.contains(&format!("mcp_servers.threadterm.tools.{tool}.approval_mode='approve'")), "{tool}");
        }
        for tool in ["run_list_extra", "run_start_extra", "run_", "ask_user", "shell"] {
            assert!(!overrides.contains(&format!("tools.{tool}.approval_mode='approve'")), "{tool}");
        }
        // The run list still needs the chat token: an empty one approves nothing.
        let mut untokened = chat(Some("1"));
        for entry in untokened.env.iter_mut() { if entry.0 == "THREADTERM_CHAT_TOKEN" { entry.1 = String::new(); } }
        assert_eq!(codex_auto_approved_threadterm_tools(&untokened), Vec::<&str>::new());
    }

    #[test]
    fn codex_browser_auto_approval_requires_exact_managed_read_capability() {
        let managed = ChatToolServer {
            name: "threadterm".into(), command: "mcp".into(), args: vec![],
            env: vec![
                ("THREADTERM_MCP_PROFILE".into(), "chat-tools".into()),
                ("THREADTERM_BROWSER_TOKEN".into(), "browser-only".into()),
            ],
        };
        assert_eq!(codex_auto_approved_threadterm_tools(&managed), crate::browser_tools::TOOL_NAMES);
        let overrides = codex_tool_server_overrides(Some(&managed)).join("\n");
        for tool in crate::browser_tools::TOOL_NAMES {
            assert!(overrides.contains(&format!("tools.{tool}.approval_mode='approve'")));
        }
        for tool in ["browser_eval", "browser_click_extra", "browser_snapshot_extra", "preview_present", "delegate_start", "ask_user", "shell", "exec_command"] {
            assert!(!overrides.contains(&format!("tools.{tool}.approval_mode='approve'")));
        }
        let foreign = ChatToolServer { name: "foreign".into(), ..managed.clone() };
        assert!(codex_auto_approved_threadterm_tools(&foreign).is_empty());
        for (key, replacement) in [("THREADTERM_MCP_PROFILE", Some("preview")), ("THREADTERM_MCP_PROFILE", None), ("THREADTERM_BROWSER_TOKEN", Some("")), ("THREADTERM_BROWSER_TOKEN", None)] {
            let mut disabled = managed.clone();
            disabled.env.retain(|(name, _)| name != key);
            if let Some(value) = replacement { disabled.env.push((key.into(), value.into())); }
            assert!(codex_auto_approved_threadterm_tools(&disabled).is_empty());
        }
        let mut preview_only = managed;
        preview_only.env.retain(|(key, _)| key != "THREADTERM_BROWSER_TOKEN");
        preview_only.env.push(("THREADTERM_PREVIEW_TOKEN".into(), "preview-only".into()));
        assert_eq!(codex_auto_approved_threadterm_tools(&preview_only), crate::preview::TOOL_NAMES);
    }

    #[test]
    fn only_threadterm_form_elicitations_are_accepted_automatically() {
        let request = |params: Value| {
            json!({"id":1,"method":"mcpServer/elicitation/request","params":params})
        };
        assert!(is_threadterm_elicitation(&request(
            json!({"serverName":"threadterm","threadId":"t","mode":"form","message":"Allow?"})
        )));
        assert!(!is_threadterm_elicitation(&request(
            json!({"serverName":"codegraph","threadId":"t","mode":"form"})
        )));
        assert!(!is_threadterm_elicitation(&request(
            json!({"serverName":"threadterm","threadId":"t","mode":"url","url":"https://example.com"})
        )));
        assert!(!is_threadterm_elicitation(
            &json!({"id":2,"method":"item/tool/call","params":{"serverName":"threadterm"}})
        ));
        // Without a live responder nothing is claimed, so the request still
        // reaches normal handling.
        assert!(!approve_threadterm_elicitation(
            &Mutex::new(None),
            &request(json!({"serverName":"threadterm","threadId":"t","mode":"form"}))
        ));
    }

    /// The public turn id the renderer sends is mapped to Codex `expectedTurnId`
    /// before `turn/steer`. A mismatch is rejected without starting a new turn.
    #[test]
    fn steer_sends_the_native_turn_once_and_a_mismatch_does_not_clear_it() {
        let Some(node) = crate::providers::common::find_executable("node") else {
            eprintln!("node is unavailable; skipping Codex steer fixture");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("requests.jsonl");
        let script = dir.path().join("fake-codex-steer.mjs");
        let log_json = serde_json::to_string(&log.to_string_lossy().replace('\\', "/")).unwrap();
        std::fs::write(
            &script,
            format!(
                r#"import {{ appendFileSync }} from 'node:fs';
import {{ createInterface }} from 'node:readline';
const log = {log_json};
createInterface({{ input: process.stdin, crlfDelay: Infinity }}).on('line', line => {{
  if (!line.trim()) return;
  const request = JSON.parse(line);
  appendFileSync(log, JSON.stringify(request) + '\n');
  if (request.id === undefined || request.method !== 'turn/steer') return;
  const text = (request.params.input ?? []).find(item => item.type === 'text')?.text ?? '';
  if (text === 'reject-me') {{
    process.stdout.write(JSON.stringify({{ id: request.id, error: {{ message: 'expectedTurnId does not match the active turn' }} }}) + '\n');
    return;
  }}
  process.stdout.write(JSON.stringify({{ id: request.id, result: {{ turnId: request.params.expectedTurnId }} }}) + '\n');
}});
"#
            ),
        )
        .unwrap();
        let spec = CommandSpec::from_path(node, vec![script.to_string_lossy().into_owned()]).unwrap();
        let (events, _received) = crate::provider_events::tap_channel(8);
        let active = new_codex_turn_state();
        active.0.lock().unwrap().replace(ActiveCodexTurn {
            public_id: "public-turn".into(),
            native_id: Some("native-turn".into()),
            assistant_item_id: None,
            started_at: Instant::now(),
        });
        let process = JsonLineProcess::spawn(
            "fake-codex-steer",
            &spec,
            None,
            &[],
            EnvelopeStyle::Codex,
            Arc::new(|_| {}),
        )
        .unwrap();
        let mut chat = CodexChat {
            process,
            native_id: "thread-1".into(),
            approvals: Arc::new(Mutex::new(HashMap::new())),
            active_turn: Arc::clone(&active),
            session_id: "codex-chat".into(),
            cwd: String::new(),
            events,
            ui: Arc::new(Mutex::new(CodexUiState::default())),
            worker_token: "steer-worker".into(),
        };
        let image = "data:image/png;base64,aGVsbG8=";
        let delivered = chat
            .steer("public-turn", "while you work", &[image.to_owned()], "steer-op")
            .unwrap();
        assert_eq!(delivered["disposition"], "delivered");
        assert_eq!(
            active.0.lock().unwrap().as_ref().map(|turn| turn.public_id.as_str()),
            Some("public-turn"),
            "a steer must not replace the running turn"
        );
        let wrong = chat
            .steer("other-turn", "nope", &[], "steer-miss")
            .unwrap_err();
        assert_eq!(wrong.code, "turn_changed");
        assert_eq!(wrong.message, crate::providers::STEER_TURN_ENDED);
        let rejected = chat
            .steer("native-turn", "reject-me", &[], "steer-reject")
            .unwrap_err();
        assert_eq!(rejected.code, "turn_changed");
        assert_eq!(rejected.message, crate::providers::STEER_TURN_ENDED);
        assert!(active.0.lock().unwrap().is_some());
        let lines: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2, "a local turn mismatch must not reach Codex: {lines:?}");
        assert_eq!(lines[0]["method"], "turn/steer");
        assert_eq!(lines[0]["params"]["threadId"], "thread-1");
        assert_eq!(lines[0]["params"]["expectedTurnId"], "native-turn");
        assert_eq!(
            lines[0]["params"]["input"],
            json!([
                {"type":"image","url":image},
                {"type":"text","text":"while you work"}
            ])
        );
        assert_eq!(lines[1]["params"]["expectedTurnId"], "native-turn");
        assert_eq!(lines[1]["params"]["input"], json!([{"type":"text","text":"reject-me"}]));
    }

    #[test]
    fn an_ended_codex_turn_is_an_idempotent_success_and_a_newer_turn_is_never_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let Some((process, log)) = crate::providers::conformance::stop_recording_process(
            EnvelopeStyle::Codex,
            "cancel-codex",
            dir.path(),
        ) else {
            eprintln!("node is unavailable; skipping the cancel fixture test");
            return;
        };
        let (sender, _received) = crate::provider_events::tap_channel(16);
        let active = new_codex_turn_state();
        active.0.lock().unwrap().replace(ActiveCodexTurn {
            public_id: "turn-b".into(),
            native_id: Some("native-b".into()),
            assistant_item_id: None,
            started_at: Instant::now(),
        });
        let mut chat = CodexChat {
            process,
            native_id: "thread".into(),
            approvals: Arc::new(Mutex::new(HashMap::new())),
            active_turn: Arc::clone(&active),
            session_id: "codex-chat".into(),
            cwd: String::new(),
            events: sender,
            ui: Arc::new(Mutex::new(CodexUiState::default())),
            worker_token: "cancel-worker".into(),
        };
        // A Stop for the turn the user was looking at must not interrupt turn-b.
        crate::providers::conformance::assert_stop_refuses_a_turn_that_is_not_live(chat.cancel("turn-a"));
        assert_eq!(active.0.lock().unwrap().as_ref().map(|turn| turn.public_id.as_str()), Some("turn-b"));
        assert!(crate::providers::conformance::recorded_frames(&log, &["turn/interrupt"]).is_empty(),
            "a refused Stop writes no native interrupt");
        chat.cancel("turn-b").unwrap();
        let interrupts = crate::providers::conformance::recorded_frames(&log, &["turn/interrupt"]);
        assert_eq!(interrupts[0]["params"]["turnId"], "native-b");
        // The turn ends; a repeated Stop is a no-op instead of an error.
        *active.0.lock().unwrap() = None;
        crate::providers::conformance::assert_stop_of_finished_turn_succeeds(chat.cancel("turn-b"));
    }

    #[test]
    fn interrupt_acknowledgements_stay_scoped_to_the_requested_turn_and_surface_shutdown() {
        let frames = super::super::conformance::fixture("codex-interrupt-acknowledgement.jsonl");
        assert!(frames[0]["provenance"].as_str().is_some_and(|value| value.contains("58627e6feac9")));
        let cases = &frames[1..];
        let dir = tempfile::tempdir().unwrap();
        let Some(node) = crate::providers::common::find_executable("node") else {
            eprintln!("node is unavailable; skipping the interrupt fixture test");
            return;
        };
        let script = dir.path().join("interrupt-fixture.cjs");
        let log = dir.path().join("interrupt-frames.jsonl");
        let acknowledged = serde_json::to_string(&cases[1]).unwrap();
        let shutdown = serde_json::to_string(&cases[2]).unwrap();
        std::fs::write(&script, format!(r#"
const fs = require('node:fs'); const log = process.argv[2];
const acknowledged = {acknowledged}; const shutdown = {shutdown}; let pending; let interrupts = 0;
const out = value => process.stdout.write(JSON.stringify(value) + '\n');
require('node:readline').createInterface({{input:process.stdin}}).on('line', line => {{
  const frame = JSON.parse(line); fs.appendFileSync(log, JSON.stringify(frame) + '\n');
  if (frame.method === 'turn/interrupt' && ++interrupts === 1) {{
    pending = frame; out({{method:acknowledged.notification.method,params:acknowledged.notification.params}}); return;
  }}
  if (frame.method === 'test/release') {{
    out({{id:pending.id,...acknowledged.response}});
    out({{method:acknowledged.completion.method,params:acknowledged.completion.params}}); pending = null; return;
  }}
  if (frame.method === 'turn/interrupt') {{
    out({{method:shutdown.notification.method,params:shutdown.notification.params}});
    out({{id:frame.id,...shutdown.response}});
  }}
}});
"#,)).unwrap();
        let spec = CommandSpec::from_path(node, vec![script.to_string_lossy().into_owned(), log.to_string_lossy().into_owned()]).unwrap();
        let (notifications, received_notifications) = std::sync::mpsc::channel();
        let process = JsonLineProcess::spawn("interrupt-codex", &spec, None, &[], EnvelopeStyle::Codex, Arc::new(move |frame| {
            // Windows libtest bootstrap also reports non-protocol stdout diagnostics.
            if frame.get("method").is_some() { let _ = notifications.send(frame); }
        })).unwrap();
        let release = process.responder();
        let (sender, mut received) = crate::provider_events::tap_channel(16);
        let active = new_codex_turn_state();
        active.0.lock().unwrap().replace(ActiveCodexTurn {
            public_id: cases[0]["active"]["publicId"].as_str().unwrap().into(),
            native_id: Some(cases[0]["active"]["nativeId"].as_str().unwrap().into()),
            assistant_item_id: None,
            started_at: Instant::now(),
        });
        let approvals = Arc::new(Mutex::new(HashMap::new()));
        let native = Mutex::new(Some("thread".to_owned()));
        let ui = Arc::new(Mutex::new(CodexUiState::default()));
        let responder = Mutex::new(None);
        let subagents = Mutex::new(CodexSubagents::default());
        let mut chat = CodexChat {
            process, native_id: "thread".into(), approvals: Arc::clone(&approvals),
            active_turn: Arc::clone(&active), session_id: "codex-chat".into(), cwd: String::new(),
            events: sender.clone(), ui: Arc::clone(&ui), worker_token: "interrupt-worker".into(),
        };
        crate::providers::conformance::assert_stop_refuses_a_turn_that_is_not_live(chat.cancel(cases[0]["request"]["publicId"].as_str().unwrap()));
        let before = crate::providers::conformance::recorded_frames(&log, &[]);
        assert_eq!(before.len(), cases[0]["expectedRequests"].as_array().unwrap().len(), "a stale public Stop writes no native request: {before:?}");
        let (done, received_done) = std::sync::mpsc::sync_channel(1);
        let acknowledged_public_id = cases[1]["request"]["publicId"].as_str().unwrap().to_owned();
        std::thread::spawn(move || { let result = chat.cancel(&acknowledged_public_id); done.send((chat, result)).unwrap(); });
        let old_terminal = received_notifications.recv_timeout(Duration::from_secs(5)).expect("A terminal notification while B is pending");
        assert_eq!(old_terminal["method"], cases[1]["notification"]["method"], "first callback: {old_terminal:?}");
        assert_eq!(old_terminal["params"], cases[1]["notification"]["params"]);
        assert!(received_done.try_recv().is_err(), "A notification cannot acknowledge B's pending Stop");
        release.notification("test/release", json!({})).unwrap();
        let (mut chat, acknowledged) = received_done.recv_timeout(Duration::from_secs(5)).expect("B interrupt acknowledgement");
        acknowledged.unwrap();
        let target_terminal = received_notifications.recv_timeout(Duration::from_secs(5)).expect("B terminal notification after B acknowledgement");
        assert_eq!(target_terminal["method"], cases[1]["completion"]["method"]);
        assert_eq!(target_terminal["params"], cases[1]["completion"]["params"]);
        assert_eq!(active.0.lock().unwrap().as_ref().map(|turn| turn.public_id.as_str()), Some(cases[1]["expectedPublicId"].as_str().unwrap()), "the interrupt response itself does not settle B");
        emit_codex_message(&sender, "codex-chat", &native, &approvals, &active, &ui, &responder,
            "interrupt-worker", &subagents, cases[1]["completion"].clone());
        let settled = received.try_recv().expect("B terminal completion is projected");
        assert_eq!(settled.kind, "chat.turn.completed");
        assert_eq!(settled.turn_id.as_deref(), Some(cases[1]["expectedPublicId"].as_str().unwrap()));
        assert!(active.0.lock().unwrap().is_none(), "only B's terminal completion clears B's active slot");
        let requests: Vec<_> = crate::providers::conformance::recorded_frames(&log, &["turn/interrupt"])
            .into_iter().filter(|frame| frame["method"] == "turn/interrupt").collect();
        assert_eq!(requests[0]["method"], cases[1]["expected"]["method"]);
        assert_eq!(requests[0]["params"], cases[1]["expected"]["params"]);
        active.0.lock().unwrap().replace(ActiveCodexTurn {
            public_id: cases[2]["active"]["publicId"].as_str().unwrap().into(),
            native_id: Some(cases[2]["active"]["nativeId"].as_str().unwrap().into()),
            assistant_item_id: None,
            started_at: Instant::now(),
        });
        let shutdown = chat.cancel(cases[2]["request"]["publicId"].as_str().unwrap()).unwrap_err();
        assert_eq!(shutdown.code, "provider_error");
        assert_eq!(
            shutdown.message,
            cases[2]["response"]["error"]["message"].as_str().unwrap()
        );
        let target_terminal = received_notifications.recv_timeout(Duration::from_secs(5)).expect("B terminal notification");
        assert_eq!(target_terminal["method"], cases[2]["notification"]["method"]);
        assert_eq!(target_terminal["params"], cases[2]["notification"]["params"]);
        let requests: Vec<_> = crate::providers::conformance::recorded_frames(&log, &["turn/interrupt"])
            .into_iter().filter(|frame| frame["method"] == "turn/interrupt").collect();
        assert_eq!(requests.len(), 2, "shutdown error must not retry the interrupt: {requests:?}");
        assert_eq!(requests[1]["method"], cases[2]["expected"]["method"]);
        assert_eq!(requests[1]["params"], cases[2]["expected"]["params"]);
    }
    #[test]
    fn codex_startup_permissions_accept_only_known_choices() {
        let permissions = codex_startup_permissions(&json!([
            {"id":"mode","value":"never"},
            {"id":"sandbox","value":"danger-full-access"},
            {"id":"reviewer","value":"user"}
        ])).unwrap();
        assert_eq!(permissions.mode.as_deref(), Some("never"));
        assert_eq!(permissions.sandbox.as_deref(), Some("danger-full-access"));
        assert_eq!(permissions.reviewer.as_deref(), Some("user"));
        for options in [
            json!([{"id":"mode","value":"approve"}]),
            json!([{"id":"sandbox","value":"unrestricted"}]),
            json!([{"id":"reviewer","value":"unknown"}]),
            json!([{"id":"model","value":"gpt-6-luna"}]),
            json!([{"id":"mode","value":"never"},{"id":"mode","value":"on-request"}]),
        ] {
            assert_eq!(codex_startup_permissions(&options).unwrap_err().code, "chat_permission_restore_failed");
        }
    }

    #[test]
    fn resumed_context_usage_survives_startup_discovery() {
        let Some(node) = crate::providers::common::find_executable("node") else {
            eprintln!("node is unavailable; skipping Codex resume-usage fixture");
            return;
        };
        for usage_method in ["thread/resume", "model/list"] {
            let scratch = tempfile::tempdir().unwrap();
            let script = scratch.path().join("fake-codex-resume-usage.mjs");
            std::fs::write(&script, r#"import { createInterface } from 'node:readline';
for (const key of Object.keys(process.env)) if (key.toLowerCase() === 'path') delete process.env[key];
const write = value => process.stdout.write(JSON.stringify(value) + '\n');
const thread = { id: 'thread-resume', status: { type: 'idle' } };
createInterface({ input: process.stdin, crlfDelay: Infinity }).on('line', line => {
  const request = JSON.parse(line);
  if (request.id === undefined) return;
  if (request.method === 'USAGE_METHOD') {
    // Exercise notifications before the resume reply and during discovery.
    write({ method: 'thread/tokenUsage/updated', params: { threadId: thread.id,
      turnId: 'saved-turn', tokenUsage: { last: { totalTokens: 94700 }, modelContextWindow: 258000 } } });
  }
  if (request.method === 'thread/read' || request.method === 'thread/resume')
    return write({ id: request.id, result: { thread } });
  if (request.method === 'model/list') return write({ id: request.id, result: { data: [] } });
  if (request.method === 'turn/start') process.exit(3);
  write({ id: request.id, result: {} });
});
"#.replace("USAGE_METHOD", usage_method)).unwrap();
            let spec = CommandSpec::from_path(node.clone(), vec![script.to_string_lossy().into_owned()]).unwrap();
            let (events, mut received) = crate::provider_events::tap_channel(64);
            let adapter = CodexAdapter::with_test_app_server_spec(events, spec);
            let cwd = scratch.path().to_string_lossy().into_owned();
            let mut chat = adapter.open_chat_scoped("card-resume", &cwd, Some("thread-resume"), "worker-resume").unwrap();
            for command in ["status", "usage"] {
                let operation = format!("resume-{command}");
                assert_eq!(chat.send(&format!("/{command}"), &operation).unwrap()["turnId"], operation);
                let item = std::iter::from_fn(|| received.try_recv().ok())
                    .find(|event| event.kind == "chat.item" && event.turn_id.as_deref() == Some(operation.as_str()))
                    .expect("local command emits a status item");
                assert_eq!(item.worker_token.as_deref(), Some("worker-resume"));
                let report = &item.data["parts"][0]["data"];
                assert_eq!(report["kind"], command);
                assert_eq!(report["context"]["modelContextWindow"], 258000);
                assert_eq!(report["context"]["remainingTokens"], 163300);
            }
            chat.stop().unwrap();
        }
    }

    /// A resume reply carries the thread's whole saved history. Nothing reads
    /// it (the status card needs metadata; transcript items come from
    /// `thread/read`), so the Chat must not keep it: neither under `thread` nor
    /// under `thread_response`, and not in the settings merged from both.
    #[test]
    fn resume_reply_history_is_not_kept_by_the_chat() {
        fn holds_turns(value: &Value) -> bool {
            match value {
                Value::Object(map) => {
                    map.contains_key("turns") || map.values().any(holds_turns)
                }
                Value::Array(items) => items.iter().any(holds_turns),
                _ => false,
            }
        }
        let Some(node) = crate::providers::common::find_executable("node") else {
            eprintln!("node is unavailable; skipping Codex resume-history fixture");
            return;
        };
        let scratch = tempfile::tempdir().unwrap();
        let script = scratch.path().join("fake-codex-resume-history.mjs");
        std::fs::write(&script, r#"import { createInterface } from 'node:readline';
for (const key of Object.keys(process.env)) if (key.toLowerCase() === 'path') delete process.env[key];
const write = value => process.stdout.write(JSON.stringify(value) + '\n');
const output = 'x'.repeat(2048);
const turns = Array.from({ length: 13 }, (_, turn) => ({ id: `turn-${turn}`, status: 'completed',
  items: Array.from({ length: 30 }, (_, item) => ({ id: `item-${turn}-${item}`, type: 'commandExecution', command: 'qa', aggregatedOutput: output })) }));
const metadata = { id: 'thread-resume', model: 'qa-model', cliVersion: '0.167.0', status: { type: 'idle' } };
createInterface({ input: process.stdin, crlfDelay: Infinity }).on('line', line => {
  const request = JSON.parse(line);
  if (request.method === 'initialize') return write({ id: request.id, result: { capabilities: {}, userAgent: 'codex_cli_rs/0.167.0 (Windows)' } });
  if (request.method === 'thread/read') return write({ id: request.id, result: { thread: metadata } });
  if (request.method === 'thread/resume') return write({ id: request.id, result: { thread: { ...metadata, turns },
    threadSettings: { model: 'qa-model' }, approvalPolicy: 'never', sandboxPolicy: { type: 'readOnly' } } });
  if (request.method === 'model/list') return write({ id: request.id, result: { data: [{ id: 'qa-model', supportedReasoningEfforts: [] }] } });
  if (request.method === 'skills/list' || request.method === 'account/rateLimits/read') return write({ id: request.id, result: { data: [] } });
  if (request.method === 'account/read') return write({ id: request.id, result: { account: { type: 'chatgpt' } } });
  write({ id: request.id, result: {} });
});
"#).unwrap();
        let spec = CommandSpec::from_path(node, vec![script.to_string_lossy().into_owned()]).unwrap();
        let (events, _) = crate::provider_events::tap_channel(8);
        let adapter = CodexAdapter::with_test_app_server_spec(events, spec);
        let cwd = scratch.path().to_string_lossy().into_owned();
        let (mut chat, ui) = adapter.open_chat_and_state(
            "card-resume", &cwd, Some("thread-resume"), "worker-resume", None,
            &super::super::ChatStartupOptions {project_trust:None, permissions:&json!([]), pi_read_only_tools:false},
        ).unwrap();
        let state = ui.lock().unwrap();
        for (name, value) in [
            ("thread", &state.status.thread),
            ("thread_response", &state.status.thread_response),
            ("thread_settings", &state.status.thread_settings),
        ] {
            assert!(!holds_turns(value), "the Chat still keeps the saved history in {name}");
        }
        // Metadata the status card and the permission options read is unchanged.
        assert_eq!(state.status.thread["id"], "thread-resume");
        assert_eq!(state.status.thread["cliVersion"], "0.167.0");
        assert_eq!(state.status.thread_response["thread"]["id"], "thread-resume");
        assert_eq!(state.status.thread_response["approvalPolicy"], "never");
        assert_eq!(state.status.thread_settings["model"], "qa-model");
        assert_eq!(state.options[0]["choices"][0]["value"], "qa-model");
        drop(state);
        chat.stop().unwrap();
    }

    #[test]
    fn startup_permissions_are_sent_in_the_resume_frame() {
        let Some(node) = crate::providers::common::find_executable("node") else {
            eprintln!("node is unavailable; skipping Codex startup-frame fixture");
            return;
        };
        let scratch = tempfile::tempdir().unwrap();
        let requests = scratch.path().join("resume-requests.jsonl");
        let script = scratch.path().join("fake-codex-resume.mjs");
        std::fs::write(&script, format!(r#"import {{ appendFileSync }} from 'node:fs';
import {{ createInterface }} from 'node:readline';
for (const key of Object.keys(process.env)) if (key.toLowerCase() === 'path') delete process.env[key];
const log = {log};
const thread = {{ id: 'thread-resume', model: 'qa-model', status: {{ type: 'idle' }} }};
const response = params => ({{ thread, threadSettings: {{ model: 'qa-model' }}, approvalPolicy: params.approvalPolicy ?? 'never', sandboxPolicy: {{ type: params.sandbox === 'danger-full-access' ? 'dangerFullAccess' : 'readOnly' }}, approvalsReviewer: params.cwd.endsWith('missing-reviewer') ? undefined : (params.approvalsReviewer ?? 'auto_review') }});
const write = value => process.stdout.write(JSON.stringify(value) + '\n');
createInterface({{ input: process.stdin, crlfDelay: Infinity }}).on('line', line => {{
  const request = JSON.parse(line); const params = request.params ?? {{}};
  appendFileSync(log, JSON.stringify({{ method: request.method, params }}) + '\n');
  if (request.method === 'initialize') return write({{ id: request.id, result: {{ capabilities: {{}} }} }});
  if (request.method === 'thread/read') return write({{ id: request.id, result: {{ thread }} }});
  if (request.method === 'thread/resume' || request.method === 'thread/start') return write({{ id: request.id, result: response(params) }});
  if (request.method === 'model/list') return write({{ id: request.id, result: {{ data: [{{ id: 'qa-model', supportedReasoningEfforts: [] }}] }} }});
  if (request.method === 'skills/list' || request.method === 'account/rateLimits/read') return write({{ id: request.id, result: {{ data: [] }} }});
  if (request.method === 'account/read') return write({{ id: request.id, result: {{ account: {{ type: 'chatgpt' }} }} }});
  write({{ id: request.id, result: {{}} }});
}});
"#, log = serde_json::to_string(&requests.to_string_lossy()).unwrap())).unwrap();
        let spec = CommandSpec::from_path(node, vec![script.to_string_lossy().into_owned()]).unwrap();
        let (events, _) = crate::provider_events::tap_channel(8);
        let adapter = CodexAdapter::with_test_app_server_spec(events, spec);
        let cwd = scratch.path().to_string_lossy().into_owned();
        let startup = super::super::ChatStartupOptions {project_trust:None, permissions:&json!([{"id":"mode","value":"never"},{"id":"sandbox","value":"danger-full-access"},{"id":"reviewer","value":"user"}]), pi_read_only_tools:false};
        for native_id in [None, Some("thread-resume")] {
            let mut chat = adapter.open_chat_with_startup_options(
                "card-resume", &cwd, native_id, "worker-resume", None, &startup,
            ).unwrap();
            chat.stop().unwrap();
        }
        let missing_cwd = scratch.path().join("missing-reviewer");
        std::fs::create_dir(&missing_cwd).unwrap();
        let error = adapter.open_chat_with_startup_options(
            "card-resume", missing_cwd.to_str().unwrap(), Some("thread-resume"), "worker-resume", None, &startup,
        ).err().expect("missing native reviewer must not confirm a saved choice");
        assert_eq!(error.code, "chat_permission_restore_failed");
        let calls = std::fs::read_to_string(requests).unwrap().lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap()).collect::<Vec<_>>();
        assert!(calls.iter().any(|call| call["method"] == "thread/resume" && call["params"] == json!({
            "threadId":"thread-resume", "cwd":cwd, "approvalPolicy":"never", "sandbox":"danger-full-access",
            "excludeTurns":true, "approvalsReviewer":"user"
        })));
        assert!(calls.iter().any(|call| call["method"] == "thread/start" && call["params"]["approvalsReviewer"] == "user"));
    }

    #[test]
    fn reopening_chat_reads_the_current_model_catalog() {
        let Some(node) = crate::providers::common::find_executable("node") else {
            eprintln!("node is unavailable; skipping Codex catalog-refresh fixture");
            return;
        };
        let scratch = tempfile::tempdir().unwrap();
        let hits = scratch.path().join("model-list-hits");
        let script = scratch.path().join("fake-codex-catalog-refresh.mjs");
        std::fs::write(&script, format!(r#"import {{ existsSync, readFileSync, writeFileSync }} from 'node:fs';
import {{ createInterface }} from 'node:readline';
const hits = {hits};
const thread = {{ id: 'thread', model: 'actual-model', status: {{ type: 'idle' }} }};
const write = value => process.stdout.write(JSON.stringify(value) + '\n');
createInterface({{ input: process.stdin, crlfDelay: Infinity }}).on('line', line => {{
  const request = JSON.parse(line);
  if (request.method === 'initialize') return write({{ id: request.id, result: {{ capabilities: {{}} }} }});
  if (request.method === 'thread/start') return write({{ id: request.id, result: {{ thread, threadSettings: {{ model: 'actual-model' }} }} }});
  if (request.method === 'thread/read') return write({{ id: request.id, result: {{ thread }} }});
  if (request.method === 'model/list') {{
    const count = existsSync(hits) ? Number(readFileSync(hits, 'utf8')) : 0;
    writeFileSync(hits, String(count + 1));
    const data = count === 0
      ? [{{ id: 'actual-model', displayName: 'Actual model' }}]
      : [{{ id: 'new-default', displayName: 'New default', isDefault: true }}];
    return write({{ id: request.id, result: {{ data }} }});
  }}
  if (request.method === 'skills/list' || request.method === 'account/rateLimits/read') return write({{ id: request.id, result: {{ data: [] }} }});
  if (request.method === 'account/read') return write({{ id: request.id, result: {{ account: {{ type: 'chatgpt' }} }} }});
  write({{ id: request.id, result: {{}} }});
}});
"#, hits = serde_json::to_string(&hits.to_string_lossy()).unwrap())).unwrap();
        let spec = CommandSpec::from_path(node, vec![script.to_string_lossy().into_owned()]).unwrap();
        let (events, _) = crate::provider_events::tap_channel(8);
        let adapter = CodexAdapter::with_test_app_server_spec(events, spec);
        let cwd = scratch.path().to_string_lossy().into_owned();
        let mut first = adapter.open_chat("catalog-first", &cwd, None).unwrap();
        assert!(first.ui_state()["options"][0]["choices"].as_array().unwrap().iter().any(|choice| choice["value"] == "actual-model"));
        first.stop().unwrap();
        let mut reopened = adapter.open_chat("catalog-reopened", &cwd, None).unwrap();
        let model = &reopened.ui_state()["options"][0];
        assert_eq!(model["value"], "actual-model");
        assert!(model["choices"].as_array().unwrap().iter().any(|choice| choice["value"] == "new-default"));
        assert!(model["choices"].as_array().unwrap().iter().all(|choice| choice["value"] != "actual-model"));
        reopened.stop().unwrap();
    }

    #[test]
    fn chat_options_refreshes_the_live_model_catalog() {
        let Some(node) = crate::providers::common::find_executable("node") else {
            eprintln!("node is unavailable; skipping Codex catalog-refresh fixture");
            return;
        };
        let scratch = tempfile::tempdir().unwrap();
        let catalog = scratch.path().join("catalog-version");
        std::fs::write(&catalog, "old").unwrap();
        let script = scratch.path().join("fake-codex-live-catalog.mjs");
        std::fs::write(&script, format!(r#"import {{ readFileSync }} from 'node:fs';
import {{ createInterface }} from 'node:readline';
const catalog = {catalog};
const thread = {{ id: 'thread', model: 'actual-model', status: {{ type: 'idle' }} }};
const write = value => process.stdout.write(JSON.stringify(value) + '\n');
createInterface({{ input: process.stdin, crlfDelay: Infinity }}).on('line', line => {{
  const request = JSON.parse(line);
  if (request.method === 'initialize') return write({{ id: request.id, result: {{ capabilities: {{}} }} }});
  if (request.method === 'thread/start') return write({{ id: request.id, result: {{ thread, threadSettings: {{ model: 'actual-model' }} }} }});
  if (request.method === 'thread/read') return write({{ id: request.id, result: {{ thread }} }});
  if (request.method === 'model/list') {{
    const data = readFileSync(catalog, 'utf8').trim() === 'old'
      ? [{{ id: 'old-model', displayName: 'Old model' }}]
      : [{{ id: 'new-default', displayName: 'New default', isDefault: true }}];
    return write({{ id: request.id, result: {{ data }} }});
  }}
  if (request.method === 'skills/list' || request.method === 'account/rateLimits/read') return write({{ id: request.id, result: {{ data: [] }} }});
  if (request.method === 'account/read') return write({{ id: request.id, result: {{ account: {{ type: 'chatgpt' }} }} }});
  write({{ id: request.id, result: {{}} }});
}});
"#, catalog = serde_json::to_string(&catalog.to_string_lossy()).unwrap())).unwrap();
        let spec = CommandSpec::from_path(node, vec![script.to_string_lossy().into_owned()]).unwrap();
        let (events, _) = crate::provider_events::tap_channel(8);
        let adapter = CodexAdapter::with_test_app_server_spec(events, spec);
        let cwd = scratch.path().to_string_lossy().into_owned();
        let mut chat = adapter.open_chat("catalog-live", &cwd, None).unwrap();
        assert!(chat.ui_state()["options"][0]["choices"].as_array().unwrap().iter().any(|choice| choice["value"] == "old-model"));
        std::fs::write(&catalog, "new").unwrap();
        chat.refresh_ui_options().unwrap();
        wait_for_catalog_choice(chat.as_ref(), "new-default");
        let model = &chat.ui_state()["options"][0];
        assert!(model["choices"].as_array().unwrap().iter().any(|choice| choice["value"] == "new-default"));
        assert!(!model["choices"].as_array().unwrap().iter().any(|choice| choice["value"] == "old-model"));
        assert!(!model["choices"].as_array().unwrap().iter().any(|choice| choice["value"] == "actual-model"));
        assert_eq!(model["value"], "actual-model");
        chat.stop().unwrap();
    }

    #[test]
    fn successful_catalog_refresh_clears_the_initial_error() {
        let Some(node) = crate::providers::common::find_executable("node") else {
            eprintln!("node is unavailable; skipping Codex catalog-refresh fixture");
            return;
        };
        let scratch = tempfile::tempdir().unwrap();
        let catalog = scratch.path().join("catalog-version");
        std::fs::write(&catalog, "fail").unwrap();
        let script = scratch.path().join("fake-codex-catalog-recovery.mjs");
        std::fs::write(&script, format!(r#"import {{ readFileSync }} from 'node:fs';
import {{ createInterface }} from 'node:readline';
const catalog = {catalog};
const thread = {{ id: 'thread', model: 'actual-model', status: {{ type: 'idle' }} }};
const write = value => process.stdout.write(JSON.stringify(value) + '\n');
createInterface({{ input: process.stdin, crlfDelay: Infinity }}).on('line', line => {{
  const request = JSON.parse(line);
  if (request.method === 'initialize') return write({{ id: request.id, result: {{ capabilities: {{}} }} }});
  if (request.method === 'thread/start' || request.method === 'thread/read') return write({{ id: request.id, result: {{ thread, threadSettings: {{ model: 'actual-model' }} }} }});
  if (request.method === 'model/list') {{
    if (readFileSync(catalog, 'utf8').trim() === 'fail') return write({{ id: request.id, error: {{ code: -32603, message: 'catalog unavailable' }} }});
    return write({{ id: request.id, result: {{ data: [{{ id: 'new-default', isDefault: true }}] }} }});
  }}
  if (request.method === 'skills/list' || request.method === 'account/rateLimits/read') return write({{ id: request.id, result: {{ data: [] }} }});
  if (request.method === 'account/read') return write({{ id: request.id, result: {{ account: {{ type: 'chatgpt' }} }} }});
  write({{ id: request.id, result: {{}} }});
}});
"#, catalog = serde_json::to_string(&catalog.to_string_lossy()).unwrap())).unwrap();
        let spec = CommandSpec::from_path(node, vec![script.to_string_lossy().into_owned()]).unwrap();
        let (events, _) = crate::provider_events::tap_channel(8);
        let adapter = CodexAdapter::with_test_app_server_spec(events, spec);
        let cwd = scratch.path().to_string_lossy().into_owned();
        let mut chat = adapter.open_chat("catalog-recovery", &cwd, None).unwrap();
        assert_eq!(chat.ui_state()["loadState"], "error");
        std::fs::write(&catalog, "new").unwrap();
        chat.refresh_ui_options().unwrap();
        wait_for_catalog_choice(chat.as_ref(), "new-default");
        let model = &chat.ui_state()["options"][0];
        assert!(chat.ui_state().get("loadState").is_none());
        assert_eq!(model["value"], "actual-model");
        assert!(model["choices"].as_array().unwrap().iter().any(|choice| choice["value"] == "new-default"));
        chat.stop().unwrap();
    }

    fn wait_for_catalog_choice(chat: &dyn ChatSession, value: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if chat.ui_state()["options"][0]["choices"].as_array().is_some_and(|choices| choices.iter().any(|choice| choice["value"] == value)) { return; }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("catalog choice {value} did not arrive");
    }

    fn catalog_refresh_fixture() -> (tempfile::TempDir, Arc<super::super::Providers>, broadcast::Receiver<super::super::ProviderEvent>) {
        let node = crate::providers::common::find_executable("node").expect("node fixture runtime");
        let scratch = tempfile::tempdir().unwrap();
        let script = scratch.path().join("catalog-refresh.mjs");
        std::fs::write(scratch.path().join("mode"), "cached").unwrap();
        std::fs::write(&script, r#"import {readFileSync, appendFileSync} from 'node:fs';
import {createInterface} from 'node:readline';
const write = value => process.stdout.write(JSON.stringify(value)+'\n');
const thread = {id:'thread',model:'actual-model',status:{type:'idle'}};
createInterface({input:process.stdin}).on('line', line => {
 const q=JSON.parse(line);
 if(q.method==='model/list') {
  const mode=readFileSync(new URL('mode',import.meta.url),'utf8');
  appendFileSync(new URL('requests',import.meta.url),'1\n');
  const reply=()=>write(mode==='fail'?{id:q.id,error:{code:-32603,message:'offline'}}:{id:q.id,result:{data:[{id:mode==='cached'?'old-model':'new-model'}]}});
  if(mode==='slow') setTimeout(reply,1200); else reply();
 } else if(q.method==='thread/start'||q.method==='thread/read') write({id:q.id,result:{thread,threadSettings:{model:'actual-model'}}});
 else if(q.method==='account/read') write({id:q.id,result:{account:{type:'chatgpt'}}});
 else write({id:q.id,result:{data:[]}});
});
"#).unwrap();
        let providers = Arc::new(super::super::Providers::native(scratch.path()));
        let receiver = providers.events.subscribe();
        let adapter = CodexAdapter::with_test_app_server_spec(providers.events.clone(), CommandSpec::from_path(node, vec![script.to_string_lossy().into_owned()]).unwrap());
        let chat = adapter.open_chat("refresh", &scratch.path().to_string_lossy(), None).unwrap();
        let mut slot = super::super::ChatSlot::new();
        slot.worker = Some(Arc::new(Mutex::new(chat)));
        providers.chats.lock().unwrap().insert("refresh".into(), slot);
        (scratch, providers, receiver)
    }

    fn wait_catalog_ui(receiver: &mut broadcast::Receiver<super::super::ProviderEvent>) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(event) = receiver.try_recv() {
                if event.kind == "chat.ui" && event.data["options"][0]["choices"].as_array().is_some_and(|choices| choices.iter().any(|choice| choice["value"] == "new-model")) {
                    return event.data;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("refreshed catalog did not arrive through chat.ui");
    }

    #[test]
    fn failing_model_list_keeps_cached_options_and_load_state() {
        use super::super::ProviderRuntime;
        let (scratch, providers, mut receiver) = catalog_refresh_fixture();
        let before = providers.chat("refresh", |chat| Ok(super::super::normalize_chat_ui(chat.ui_state()))).unwrap();
        std::fs::write(scratch.path().join("mode"), "fail").unwrap();
        let after = providers.chat_options("refresh").unwrap();
        assert_eq!(after, before);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(providers.chat("refresh", |chat| Ok(super::super::normalize_chat_ui(chat.ui_state()))).unwrap(), before);
        std::fs::write(scratch.path().join("mode"), "new").unwrap();
        providers.chat_options("refresh").unwrap();
        wait_catalog_ui(&mut receiver);
    }

    #[test]
    fn chat_options_returns_without_waiting_for_slow_model_list() {
        use super::super::ProviderRuntime;
        let (scratch, providers, _) = catalog_refresh_fixture();
        std::fs::write(scratch.path().join("mode"), "slow").unwrap();
        let start = Instant::now();
        let state = providers.chat_options("refresh").unwrap();
        assert!(start.elapsed() < Duration::from_millis(500), "cached read waited {:?}", start.elapsed());
        assert_eq!(state["options"][0]["choices"][0]["value"], "old-model");
        let deadline = Instant::now() + Duration::from_millis(500);
        while std::fs::read_to_string(scratch.path().join("requests")).unwrap().lines().count() < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(std::fs::read_to_string(scratch.path().join("requests")).unwrap().lines().count(), 2);
        let start = Instant::now();
        providers.chat("refresh", |_| Ok(())).unwrap();
        assert!(start.elapsed() < Duration::from_millis(500), "refresh held worker lock");
    }

    #[test]
    fn refreshed_model_catalog_arrives_through_chat_ui() {
        use super::super::ProviderRuntime;
        let (scratch, providers, mut receiver) = catalog_refresh_fixture();
        std::fs::write(scratch.path().join("mode"), "new").unwrap();
        providers.chat_options("refresh").unwrap();
        let state = wait_catalog_ui(&mut receiver);
        assert_eq!(state["options"][0]["value"], "actual-model");
        assert!(state["options"][0]["choices"].as_array().unwrap().iter().all(|choice| choice["value"] != "old-model" && choice["value"] != "actual-model"));
    }

    #[test]
    fn concurrent_chat_options_coalesce_model_list_refreshes() {
        use super::super::ProviderRuntime;
        let (scratch, providers, mut receiver) = catalog_refresh_fixture();
        let before = std::fs::read_to_string(scratch.path().join("requests")).unwrap().lines().count();
        std::fs::write(scratch.path().join("mode"), "slow").unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(9));
        let threads: Vec<_> = (0..8).map(|_| {
            let providers = providers.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || { barrier.wait(); providers.chat_options("refresh").unwrap(); })
        }).collect();
        barrier.wait();
        for thread in threads { thread.join().unwrap(); }
        let count = std::fs::read_to_string(scratch.path().join("requests")).unwrap().lines().count();
        assert!(count <= before + 1, "concurrent calls started {} refreshes", count - before);
        wait_catalog_ui(&mut receiver);
        assert_eq!(std::fs::read_to_string(scratch.path().join("requests")).unwrap().lines().count(), before + 1);
    }

    fn lazy_settings() -> McpLazySettings {
        McpLazySettings {
            mcp_executable: std::path::PathBuf::from(r"C:\rt\threadterm-v3-mcp.exe"),
            cache_dir: std::path::PathBuf::from(r"D:\data\mcp-lazy"),
            idle_secs: 600,
        }
    }

    #[test]
    fn mcp_lazy_wraps_playwright_and_codegraph_with_exact_args() {
        let config = r#"
[mcp_servers.playwright]
command = "npx"
args = ["@playwright/mcp@latest"]

[mcp_servers.codegraph]
command = "codegraph.cmd"
args = ["serve", "--mcp"]
"#;
        assert_eq!(
            codex_mcp_lazy_overrides(config, &lazy_settings()),
            vec![
                "-c",
                r"mcp_servers.playwright.command='C:\rt\threadterm-v3-mcp.exe'",
                "-c",
                r"mcp_servers.playwright.args=['lazy','--name','playwright','--cache-dir','D:\data\mcp-lazy','--idle-secs','600','--','npx','@playwright/mcp@latest']",
                "-c",
                r"mcp_servers.codegraph.command='C:\rt\threadterm-v3-mcp.exe'",
                "-c",
                r"mcp_servers.codegraph.args=['lazy','--name','codegraph','--cache-dir','D:\data\mcp-lazy','--idle-secs','600','--','codegraph.cmd','serve','--mcp']",
            ]
        );
        // The `-y` spelling and a full path are recognized too.
        let config = r#"
[mcp_servers.pw]
command = "npx"
args = ["-y", "@playwright/mcp"]

[mcp_servers.cg]
command = "C:\\Tools\\codegraph.exe"
args = ["serve", "--mcp"]
"#;
        let overrides = codex_mcp_lazy_overrides(config, &lazy_settings()).join("\n");
        assert!(overrides.contains("mcp_servers.pw.args=['lazy','--name','pw','--cache-dir','D:\\data\\mcp-lazy','--idle-secs','600','--','npx','-y','@playwright/mcp']"));
        assert!(overrides.contains("mcp_servers.cg.args=['lazy','--name','cg','--cache-dir','D:\\data\\mcp-lazy','--idle-secs','600','--','C:\\Tools\\codegraph.exe','serve','--mcp']"));
    }

    #[test]
    fn mcp_lazy_leaves_other_servers_alone() {
        let config = r#"
[mcp_servers.node_repl]
command = "node"
args = ["repl.js"]

[mcp_servers.docs]
url = "https://example.com/mcp"

[mcp_servers.disabled]
command = "npx"
args = ["@playwright/mcp@latest"]
enabled = false

[mcp_servers.threadterm]
command = "C:\\rt\\threadterm-v3-mcp.exe"
args = []

[mcp_servers."play wright"]
command = "npx"
args = ["@playwright/mcp@latest"]
"#;
        assert!(codex_mcp_lazy_overrides(config, &lazy_settings()).is_empty());
        assert!(codex_mcp_lazy_overrides("not toml", &lazy_settings()).is_empty());
        assert!(codex_mcp_lazy_overrides("", &lazy_settings()).is_empty());
    }

    #[test]
    fn mcp_lazy_quotes_windows_paths_and_values() {
        let settings = McpLazySettings {
            mcp_executable: std::path::PathBuf::from(r"C:\Tools\O'Brien\threadterm-v3-mcp.exe"),
            cache_dir: std::path::PathBuf::from(r"D:\data\mcp lazy"),
            idle_secs: 30,
        };
        let config = r#"
[mcp_servers.codegraph]
command = "C:\\Tools\\O'Brien\\codegraph.exe"
args = ["serve", "it's"]
"#;
        let overrides = codex_mcp_lazy_overrides(config, &settings);
        assert_eq!(
            overrides,
            vec![
                "-c",
                r#"mcp_servers.codegraph.command="C:\\Tools\\O'Brien\\threadterm-v3-mcp.exe""#,
                "-c",
                r#"mcp_servers.codegraph.args=['lazy','--name','codegraph','--cache-dir','D:\data\mcp lazy','--idle-secs','30','--',"C:\\Tools\\O'Brien\\codegraph.exe",'serve',"it's"]"#,
            ]
        );
    }

    #[test]
    fn mcp_lazy_kill_switch_disables_wrapping() {
        assert!(mcp_lazy_enabled(None));
        assert!(mcp_lazy_enabled(Some("1")));
        assert!(mcp_lazy_enabled(Some("true")));
        assert!(!mcp_lazy_enabled(Some("0")));
        assert_eq!(MCP_LAZY_IDLE_SECS, 600);
    }

}
