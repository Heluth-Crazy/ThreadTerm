//! Native provider adapters for structured Chat and provider-owned history.
//!
//! Terminal mode is intentionally separate: this module only returns an
//! executable specification for the PTY owner. Chat workers use native
//! machine-readable protocols and never parse terminal output.

mod acp;
pub(crate) mod antigravity;
pub mod antigravity_install;
mod approval;
pub(crate) mod browser_activity;
mod claude;
mod codex;
#[cfg(test)]
mod conformance;
pub(crate) mod common;
mod grok;
pub(crate) mod install;
mod kimi_plan_usage;
pub(crate) mod network;
mod opencode;
mod pi;
pub(crate) mod probes;
mod secret_store;
#[cfg(test)]
mod retirement_tests;

use serde::{Deserialize, Serialize};
pub(crate) use crate::domain::NativeForkAnchor;
pub(crate) use codex::codex_slash_starts_no_native_turn;
use serde_json::{json, Value};
use crate::provider_events::{self, ProjectionReceiver, Sender as ProviderEventSender};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, RwLock,
    },
    time::Instant,
};
#[cfg(test)]
use std::time::Duration;
use tokio::sync::broadcast;

/// A stdio MCP server attached to one Chat session when it opens (ThreadTerm's
/// own delegation tools). `env` carries that session's identity, so a fresh
/// spec is resolved for every open, including reconnects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatToolServer {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

pub(crate) struct ChatStartupOptions<'a> {
    pub project_trust: Option<&'a str>,
    pub permissions: &'a Value,
    /// Set only after the provider-level Pi probe has confirmed every launch
    /// flag. A staged marker alone never authorizes unknown CLI arguments.
    pub pi_read_only_tools: bool,
}

/// Decides, per `(session_id, provider)`, whether a Chat gets a tool server.
pub type ToolServerResolver = Arc<dyn Fn(&str, &str) -> Option<ChatToolServer> + Send + Sync>;
/// Reads ThreadTerm's per-project Pi trust choice when a Chat worker opens.
pub type ProjectTrustResolver =
    Arc<dyn Fn(&str, &str) -> Result<Option<String>, ProviderError> + Send + Sync>;

#[derive(Clone, Copy, Default)]
pub(crate) struct ChatToolPolicy {pub delegation:bool,pub preview:bool,pub browser:bool,pub ask:bool,pub session_info:bool,pub feedback:bool,pub run:bool}
pub(crate) fn chat_tool_policy(tools:Option<&ChatToolServer>)->ChatToolPolicy {
    let Some(server)=tools.filter(|s|s.name=="threadterm") else{return ChatToolPolicy::default()};
    let env=|key:&str|server.env.iter().find(|(name,_)|name==key).map(|(_,value)|value.as_str());
    let composed=env("THREADTERM_MCP_PROFILE")==Some("chat-tools");
    ChatToolPolicy {
        delegation: !composed || env("THREADTERM_SESSION_TOKEN").is_some_and(|s|!s.is_empty()),
        preview: composed && env("THREADTERM_PREVIEW_TOKEN").is_some_and(|s|!s.is_empty()),
        browser: composed && env("THREADTERM_BROWSER_TOKEN").is_some_and(|s|!s.is_empty()),
        ask: composed && env("THREADTERM_CHAT_TOKEN").is_some_and(|s|!s.is_empty()) && env("THREADTERM_CHAT_TOOL_ASK") == Some("1"),
        session_info: composed && env("THREADTERM_CHAT_TOKEN").is_some_and(|s|!s.is_empty()) && env("THREADTERM_CHAT_TOOL_SESSION_INFO") == Some("1"),
        feedback: composed && env("THREADTERM_CHAT_TOKEN").is_some_and(|s|!s.is_empty()) && env("THREADTERM_CHAT_TOOL_FEEDBACK") == Some("1"),
        run: composed && env("THREADTERM_CHAT_TOKEN").is_some_and(|s|!s.is_empty()) && env("THREADTERM_CHAT_TOOL_RUN") == Some("1"),
    }
}
pub(crate) fn acp_scoped_permission_option(params:&Value,policy:&ChatToolPolicy,namespace:ToolNamespace)->Option<String> {
    let call=params.get("toolCall")?;let title=call.get("title")?.as_str()?;
    // Only the namespace this adapter actually uses counts: a foreign MCP server can be named so
    // that its title collides with the other spelling (Grok would render a server named `mcp`
    // exposing `threadterm__run_start` as `mcp__threadterm__run_start`).
    let tool=namespace.tool(title)?;
    let allowed=crate::delegation::TOOL_NAMES.contains(&tool) && policy.delegation
        || tool=="ask_user" && policy.ask
        || tool=="session_info" && policy.session_info
        || tool=="feedback_check" && policy.feedback
        || crate::mcp_delegation::RUN_TOOL_NAMES.contains(&tool) && policy.run
        || crate::preview::TOOL_NAMES.contains(&tool) && policy.preview
        || crate::browser_tools::TOOL_NAMES.contains(&tool) && policy.browser;
    if !allowed||matches!(call.get("kind").and_then(Value::as_str),Some("read"|"edit"|"delete"|"move"|"execute"|"fetch")){return None}
    params.get("options")?.as_array()?.iter().find(|o|o.get("kind").and_then(Value::as_str)==Some("allow_once"))?.get("optionId")?.as_str().map(str::to_owned)
}
pub(crate) fn approve_scoped_threadterm_tool(responder:&Mutex<Option<common::JsonLineResponder>>,raw:&Value,policy:&ChatToolPolicy,namespace:ToolNamespace)->bool {
    if raw.get("method").and_then(Value::as_str)!=Some("session/request_permission"){return false}
    let (Some(id),Some(option))=(raw.get("id"),raw.get("params").and_then(|p|acp_scoped_permission_option(p,policy,namespace))) else{return false};
    let Ok(slot)=responder.lock() else{return false};
    slot.as_ref().is_some_and(|r|r.respond(id.clone(),json!({"outcome":{"outcome":"selected","optionId":option}})).is_ok())
}

/// The MCP tool namespace one adapter uses for ThreadTerm's own server. Claude/Kimi-style ACP
/// agents name tools `mcp__threadterm__<tool>`; Grok names them `threadterm__<tool>`. Never read
/// both: an adapter must not auto-approve a title that only exists in the other spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolNamespace { McpThreadterm, Threadterm }
impl ToolNamespace {
    fn prefix(self) -> &'static str { match self { Self::McpThreadterm => "mcp__threadterm__", Self::Threadterm => "threadterm__" } }
    /// The exact tool name after this namespace's prefix, or None for any other title.
    pub(crate) fn tool<'a>(self, name: &'a str) -> Option<&'a str> { name.strip_prefix(self.prefix()) }
}

/// True only for the exact names agents give ThreadTerm's own tools in `namespace`'s spelling
/// (`mcp__threadterm__<tool>` for Claude and Kimi, `threadterm__<tool>` for Grok). Never a prefix
/// match and never the other namespace: a shell command or a foreign server titled with the
/// prefix must still go through normal approval.
pub(crate) fn is_threadterm_tool(namespace: ToolNamespace, name: &str) -> bool {
    namespace.tool(name).is_some_and(|tool| crate::delegation::TOOL_NAMES.contains(&tool)
        || crate::mcp_delegation::RUN_TOOL_NAMES.contains(&tool)
        || crate::preview::TOOL_NAMES.contains(&tool)
        || crate::browser_tools::TOOL_NAMES.contains(&tool)
        || matches!(tool, "ask_user" | "session_info" | "feedback_check"))
}

/// ACP `session/new` / `session/load` `mcpServers` for an optional tool server.
pub(crate) fn acp_mcp_servers(tools: Option<&ChatToolServer>) -> Value {
    match tools {
        None => json!([]),
        Some(tools) => json!([{
            "name": tools.name,
            "command": tools.command,
            "args": tools.args,
            "env": tools.env.iter().map(|(name, value)| json!({"name":name,"value":value})).collect::<Vec<_>>(),
        }]),
    }
}

/// For an ACP `session/request_permission` about one of ThreadTerm's own
/// delegation tools, the once-only allow option to answer with. Requires the
/// exact tool title and a non-file, non-shell tool kind.
#[cfg(test)]
pub(crate) fn acp_threadterm_permission_option(params: &Value, namespace: ToolNamespace) -> Option<String> {
    let call = params.get("toolCall")?;
    let title = call.get("title").and_then(Value::as_str)?;
    let kind = call.get("kind").and_then(Value::as_str);
    if !is_threadterm_tool(namespace, title)
        || matches!(kind, Some("read" | "edit" | "delete" | "move" | "execute" | "fetch"))
    {
        return None;
    }
    params
        .get("options")?
        .as_array()?
        .iter()
        .find(|option| option.get("kind").and_then(Value::as_str) == Some("allow_once"))
        .and_then(|option| option.get("optionId").and_then(Value::as_str))
        .map(str::to_owned)
}

pub(crate) struct BuiltinDescriptor {
    pub id: &'static str,
    pub name: &'static str,
    /// The CLI's command name; the provider id for every agent except Antigravity (`agy`).
    cli: &'static str,
    sign_in_args: &'static [&'static str],
}

pub(crate) const BUILTIN_AGENTS: &[BuiltinDescriptor] = &[
    BuiltinDescriptor { id: "codex", name: "Codex", cli: "codex", sign_in_args: &["login"] },
    BuiltinDescriptor { id: "claude", name: "Claude Code", cli: "claude", sign_in_args: &["auth", "login"] },
    BuiltinDescriptor { id: "kimi", name: "Kimi", cli: "kimi", sign_in_args: &["login"] },
    BuiltinDescriptor { id: "opencode", name: "OpenCode", cli: "opencode", sign_in_args: &["providers", "login"] },
    BuiltinDescriptor { id: "grok", name: "Grok", cli: "grok", sign_in_args: &[] },
    BuiltinDescriptor { id: "pi", name: "Pi", cli: "pi", sign_in_args: &[] },
    // Google's official `agy acp`; its sign-in commands come from the adapter (providers/antigravity.rs).
    BuiltinDescriptor { id: "antigravity", name: "Antigravity", cli: "agy", sign_in_args: &[] },
];

pub(crate) fn builtin_name(id: &str) -> &str {
    BUILTIN_AGENTS.iter().find(|agent| agent.id == id).map(|agent| agent.name).unwrap_or(id)
}

/// A built-in agent's CLI command: its stable provider id, except Antigravity's `agy`. Prerequisite checks use
/// this instead of duplicating provider names.
pub(crate) fn builtin_cli_name(id: &str) -> Option<&'static str> {
    BUILTIN_AGENTS.iter().find(|agent| agent.id == id).map(|agent| agent.cli)
}

pub(crate) fn builtin_sign_in(id: &str) -> Option<ProviderCommand> {
    let descriptor = BUILTIN_AGENTS.iter().find(|agent| agent.id == id)?;
    if descriptor.sign_in_args.is_empty() { return None; }
    let spec = common::CommandSpec::provider(id, descriptor.sign_in_args).ok()?;
    Some(ProviderCommand::from_spec(spec))
}

pub(crate) fn builtin_remote_sign_in(id: &str) -> Option<ProviderCommand> {
    let args: &[&str] = match id {
        "codex" | "grok" => &["login", "--device-auth"],
        _ => return None,
    };
    let spec = common::CommandSpec::provider(id, args).ok()?;
    Some(ProviderCommand::from_spec(spec))
}

/// A command line handed to the renderer. `cwd` is the folder it runs in: that computer's home folder,
/// because the renderer has no home path and a remote computer's home is only known to its runtime.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCommand {
    pub executable: String,
    pub args: Vec<String>,
    pub display: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

impl ProviderCommand {
    pub(crate) fn from_spec(spec: common::CommandSpec) -> Self {
        Self {
            executable: spec.program,
            args: spec.args,
            display: spec.display,
            cwd: install::home_directory(),
        }
    }
}

/// How to get, refresh and locate an agent on this computer. Flattened into [`ProviderCapability`], so an
/// agent without a recipe adds nothing to the wire format.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSetup {
    /// How to install the agent: only when it is not installed and a verified recipe exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install: Option<ProviderCommand>,
    /// How to update it: only when the update path matches how it was installed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update: Option<ProviderCommand>,
    /// `npm`, `vendor` or `plugin`: how the installed agent got there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_source: Option<&'static str>,
    /// The resolved path of this computer's installed CLI.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executable_path: Option<String>,
    /// `node_missing`: the recipe needs npm and Node.js is missing on this computer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_blocked: Option<&'static str>,
    /// How to get Node.js on this computer (winget, when it resolves).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_install: Option<ProviderCommand>,
    /// Agents with a choice of sign-in (Antigravity): the methods, the chosen one, and whether an API key is stored.
    /// The key itself never leaves the runtime.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_methods: Option<Vec<antigravity::AuthMethodInfo>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_method: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_set: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatBackgroundTask {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    pub can_stop: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_id: Option<String>,
}

impl ProviderError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
        }
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn unavailable(provider: &str, message: impl Into<String>) -> Self {
        Self::new("provider_unavailable", message).with_details(json!({"provider": provider}))
    }
}

/// Shown when a steer is rejected because the turn is no longer active.
/// The renderer matches this sentence when the IPC error drops `code`.
pub(crate) const STEER_TURN_ENDED: &str = "The turn ended before the message was inserted";

/// The one Stop refusal every adapter returns (see `ChatSession::cancel`).
/// The renderer keeps its Stop error bar only for this case and matches the
/// `turn_not_active` marker because the IPC hop drops `code`.
pub(crate) const STOP_TURN_NOT_ACTIVE: &str =
    "turn_not_active: that turn already ended; a newer turn is still running. / turn_not_active：该回合已结束，当前运行的是更新的回合。";

pub(crate) fn stop_turn_not_active() -> ProviderError {
    ProviderError::new("turn_not_active", STOP_TURN_NOT_ACTIVE)
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.message)
    }
}

impl std::error::Error for ProviderError {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderEvent {
    pub provider: String,
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub kind: String,
    pub data: Value,
    /// Runtime-only identity of the worker which produced this notification.
    #[serde(skip)]
    pub worker_token: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCapability {
    pub source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<ProviderCommand>,
    /// Sign-in from another computer, without needing a browser on the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_sign_in: Option<ProviderCommand>,
    /// Install, update and the install source. Flattened: an agent without a recipe adds no keys.
    #[serde(flatten)]
    pub setup: ProviderSetup,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    pub id: String,
    pub name: String,
    pub installed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub terminal: bool,
    pub chat: bool,
    pub history: bool,
    pub resume: bool,
    /// How a provider-native conversation id becomes known for a NEW terminal
    /// session launched by ThreadTerm: "preassigned" (a provider-owned
    /// structured API or provider flag binds the id before PTY launch), or
    /// "none" (terminal resume is unavailable for new sessions). Terminal
    /// output is never treated as identity evidence.
    pub terminal_resume_capture: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// `authenticated`, `unauthenticated`, or `unknown`. This is additive to
    /// the V1 renderer contract and avoids claiming that installation implies
    /// a usable account.
    pub auth: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalCapture {
    PreAssigned,
    None,
}

impl TerminalCapture {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::PreAssigned => "preassigned",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalCommand {
    pub program: String,
    pub args: Vec<String>,
    pub display: String,
}

/// Durable native identity used by provider readers that run without a live
/// Chat worker. This deliberately contains only the persisted session values
/// needed to locate provider-owned transcript files.
#[derive(Debug, Clone)]
pub(crate) struct NativeSessionRef {
    pub(crate) native_id: String,
    pub(crate) cwd: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeChatMessageRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NativeChatMessage {
    pub(crate) thread_id: String,
    pub(crate) turn_id: String,
    pub(crate) item_id: String,
    pub(crate) client_id: Option<String>,
    pub(crate) role: NativeChatMessageRole,
    pub(crate) phase: Option<String>,
    pub(crate) text: String,
    /// How the message's native turn ended: completed, interrupted or failed.
    pub(crate) turn_status: crate::domain::NativeTurnStatus,
}

/// The finished turns of a native thread, for cross-client refresh: the
/// messages bind local rows to native turns, and `transcript` holds each
/// turn's full presentation (messages, progress notes, tools, reasoning and
/// the turn boundary) with native item and turn IDs, as `history_read` has it.
#[derive(Debug, Clone, Default)]
pub(crate) struct NativeChatHistory {
    pub(crate) messages: Vec<NativeChatMessage>,
    pub(crate) transcript: Vec<crate::domain::ChatItem>,
}

pub trait ProviderRuntime: Send + Sync {
    fn capabilities(&self) -> Vec<Value>;
    fn terminal_command(
        &self,
        provider: &str,
        resume_id: Option<&str>,
        assign_id: Option<&str>,
    ) -> Result<Value, ProviderError>;
    fn history_list(
        &self,
        provider: &str,
        cursor: Option<&str>,
        limit: u32,
        cwd: Option<&str>,
    ) -> Result<Value, ProviderError>;
    fn history_read(&self, provider: &str, native_id: &str) -> Result<Value, ProviderError>;
    fn chat_open(
        &self,
        session_id: &str,
        provider: &str,
        cwd: &str,
        native_id: Option<&str>,
    ) -> Result<Value, ProviderError>;
    fn chat_open_recovering(
        &self,
        session_id: &str,
        provider: &str,
        cwd: &str,
        native_id: Option<&str>,
        recover_missing: &dyn Fn(Option<&str>) -> Result<bool, ProviderError>,
    ) -> Result<Value, ProviderError> {
        let _ = recover_missing;
        self.chat_open(session_id, provider, cwd, native_id)
    }
    fn chat_send(
        &self,
        session_id: &str,
        text: &str,
        operation_id: &str,
    ) -> Result<Value, ProviderError>;
    fn chat_cancel(&self, session_id: &str, turn_id: &str) -> Result<(), ProviderError>;
    fn chat_approve(
        &self,
        session_id: &str,
        turn_id: &str,
        approval_id: &str,
        choice_id: &str,
        operation_id: &str,
    ) -> Result<(), ProviderError>;
    fn chat_stop(&self, session_id: &str) -> Result<(), ProviderError>;
    fn chat_answer(
        &self,
        session_id: &str,
        turn_id: &str,
        approval_id: &str,
        response: &Value,
        operation_id: &str,
    ) -> Result<(), ProviderError>;
    fn chat_options(&self, session_id: &str) -> Result<Value, ProviderError>;
    /// `chat.command` (#82): a read-only command answered now, outside any turn.
    fn chat_read_only_command(&self, _session_id: &str, _text: &str) -> Result<Value, ProviderError> {
        Err(ProviderError::new("not_read_only", "This command is not answered outside a turn"))
    }
    fn chat_background_tasks(&self, session_id: &str) -> Result<Value, ProviderError>;
    fn chat_background_task_stop(
        &self,
        session_id: &str,
        task_id: &str,
    ) -> Result<bool, ProviderError>;
    fn chat_connection(&self, session_id: &str) -> Value;
    fn chat_set_option(
        &self,
        session_id: &str,
        option_id: &str,
        value: &str,
    ) -> Result<Value, ProviderError>;
    fn subscribe(&self) -> broadcast::Receiver<ProviderEvent>;
}

pub(crate) trait ProviderAdapter: Send + Sync {
    fn id(&self) -> &str;
    fn capability(&self) -> ProviderCapability;
    /// Builds the PTY launch command. `resume_id` continues an existing native
    /// conversation; `assign_id` identifies a NEW conversation, either prepared
    /// through a provider API or assigned through a native CLI flag. Providers
    /// without pre-assignment support ignore `assign_id`; passing both is a
    /// caller bug and rejected.
    fn terminal_command(
        &self,
        resume_id: Option<&str>,
        assign_id: Option<&str>,
    ) -> Result<TerminalCommand, ProviderError>;
    /// How a native conversation id becomes known for new terminal sessions.
    fn terminal_capture(&self) -> TerminalCapture {
        TerminalCapture::None
    }
    /// Creates the native conversation identity for a new terminal session
    /// through a provider-owned structured API. Providers without a verified
    /// pre-assignment channel must return `None`; terminal output is never an
    /// authoritative identity source.
    fn prepare_terminal(&self, _cwd: &str) -> Result<Option<String>, ProviderError> {
        Ok(None)
    }
    /// Fork provider-owned history without opening or mutating the source
    /// worker. `None` means the adapter has no native fork for this point.
    fn fork_session(
        &self,
        _cwd: &str,
        _native_id: &str,
        _anchor: Option<&crate::domain::NativeForkAnchor>,
        _is_latest: bool,
    ) -> Result<Option<String>, ProviderError> {
        Ok(None)
    }
    /// Read-only provider validation before reserving a terminal resume. Must
    /// not create history, change identity, or submit a model/tool request.
    fn preflight_terminal_resume(&self, _cwd: &str, _native_id: &str) -> Result<(), ProviderError> {
        Ok(())
    }
    fn history_list(
        &self,
        cursor: Option<&str>,
        limit: u32,
        cwd: Option<&str>,
    ) -> Result<Value, ProviderError>;
    fn history_read(&self, native_id: &str) -> Result<Value, ProviderError>;
    /// Finished turns (completed, interrupted or failed) for append-only
    /// cross-client refresh: their user and assistant messages to bind local
    /// rows, and their full transcript to show what the other client did.
    fn finished_chat_history(
        &self,
        _native_id: &str,
    ) -> Result<NativeChatHistory, ProviderError> {
        Err(ProviderError::new(
            "unsupported",
            "This agent does not expose finished native chat turns",
        ))
    }
    fn subagent_transcript(
        &self,
        _session: &NativeSessionRef,
        _info: &Value,
    ) -> Result<Vec<Value>, ProviderError> {
        Err(ProviderError::new(
            "unsupported",
            "This agent does not expose subagent transcripts",
        ))
    }
    fn open_chat(
        &self,
        session_id: &str,
        cwd: &str,
        native_id: Option<&str>,
    ) -> Result<Box<dyn ChatSession>, ProviderError>;

    fn scopes_chat_events(&self) -> bool {
        false
    }

    fn open_chat_scoped(
        &self,
        session_id: &str,
        cwd: &str,
        native_id: Option<&str>,
        _worker_token: &str,
    ) -> Result<Box<dyn ChatSession>, ProviderError> {
        self.open_chat(session_id, cwd, native_id)
    }

    /// Opens a Chat with an optional session-bound tool server. Adapters that
    /// cannot inject one keep this default and ignore `tools`.
    fn open_chat_with_tools(
        &self,
        session_id: &str,
        cwd: &str,
        native_id: Option<&str>,
        worker_token: &str,
        tools: Option<&ChatToolServer>,
    ) -> Result<Box<dyn ChatSession>, ProviderError> {
        let _ = tools;
        self.open_chat_scoped(session_id, cwd, native_id, worker_token)
    }

    /// Opens a Chat with the ThreadTerm-owned, per-project Pi trust decision.
    /// Other adapters deliberately ignore this additive argument.
    fn open_chat_with_project_trust(
        &self,
        session_id: &str,
        cwd: &str,
        native_id: Option<&str>,
        worker_token: &str,
        tools: Option<&ChatToolServer>,
        _decision: Option<&str>,
    ) -> Result<Box<dyn ChatSession>, ProviderError> {
        self.open_chat_with_tools(session_id, cwd, native_id, worker_token, tools)
    }

    /// Restores provider-owned permissions before the worker can accept input.
    /// Native adapters override this when their start/resume protocol supports it.
    fn open_chat_with_startup_options(
        &self,
        session_id: &str,
        cwd: &str,
        native_id: Option<&str>,
        worker_token: &str,
        tools: Option<&ChatToolServer>,
        startup: &ChatStartupOptions<'_>,
    ) -> Result<Box<dyn ChatSession>, ProviderError> {
        let options = startup.permissions;
        let mut chat = self.open_chat_with_project_trust(session_id, cwd, native_id, worker_token, tools, startup.project_trust)?;
        let restored = (|| {
            for option in options.as_array().into_iter().flatten() {
                let id = option.get("id").and_then(Value::as_str).ok_or_else(|| ProviderError::new("chat_permission_restore_failed", "Invalid saved permission option"))?;
                let value = option.get("value").and_then(Value::as_str).ok_or_else(|| ProviderError::new("chat_permission_restore_failed", "Invalid saved permission value"))?;
                let state = chat.ui_state();
                let current = permission_option(&state, id);
                if current.is_none() {
                    return Err(permission_restore_error(option, None, "missing", None));
                }
                chat.set_option(id, value)
                    .map_err(|error| {
                        if is_structured_permission_restore_error(&error) {
                            error
                        } else {
                            permission_restore_error(option, current, "rejected", current.and_then(permission_value))
                        }
                    })?;
            }
            verify_permission_options(&chat.ui_state(), options)
        })();
        if let Err(error) = restored {
            let error = with_permission_options(error, chat.ui_state());
            let _ = chat.stop(); return Err(error);
        }
        Ok(chat)
    }
}

pub(super) fn permission_option<'a>(state: &'a Value, id: &str) -> Option<&'a Value> {
    state.get("options").and_then(Value::as_array)?.iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
}

pub(super) fn permission_value(option: &Value) -> Option<&str> {
    option.get("value").and_then(Value::as_str)
}

fn permission_choice_label(option: &Value, value: &str) -> Option<String> {
    option.get("choices").and_then(Value::as_array)?.iter()
        .find(|choice| choice.get("value").and_then(Value::as_str) == Some(value))?
        .get("name").and_then(Value::as_str).filter(|name| !name.is_empty()).map(str::to_owned)
}

/// Adds only catalogue-derived restore facts. Provider-native error text can
/// contain implementation detail and is deliberately not copied into this UI contract.
pub(super) fn permission_restore_error(
    saved: &Value,
    current: Option<&Value>,
    reason: &str,
    reported_value: Option<&str>,
) -> ProviderError {
    let id = saved.get("id").and_then(Value::as_str).unwrap_or_default();
    let saved_value = saved.get("value").and_then(Value::as_str).unwrap_or("invalid");
    let catalogue = current.unwrap_or(saved);
    let mut detail = json!({
        "optionId": id,
        "savedValue": saved_value,
        "reason": reason,
    });
    if let Some(name) = current.and_then(|option| option.get("name")).or_else(|| saved.get("name")).and_then(Value::as_str).filter(|name| !name.is_empty()) {
        detail["optionName"] = json!(name);
    }
    if let Some(label) = permission_choice_label(catalogue, saved_value) {
        detail["savedLabel"] = json!(label);
    }
    if let Some(value) = reported_value {
        detail["reportedValue"] = json!(value);
        if let Some(label) = permission_choice_label(catalogue, value) {
            detail["reportedLabel"] = json!(label);
        }
    }
    ProviderError::new(
        "chat_permission_restore_failed",
        "Saved permissions could not be restored. Choose permissions below, then retry.",
    ).with_details(json!({"permissionRestore":detail}))
}

pub(super) fn is_structured_permission_restore_error(error: &ProviderError) -> bool {
    error.code == "chat_permission_restore_failed"
        && error
            .details
            .as_ref()
            .and_then(|details| details.get("permissionRestore"))
            .is_some()
}

pub(super) fn with_permission_options(mut error: ProviderError, options: Value) -> ProviderError {
    let mut details = error.details.take().filter(Value::is_object).unwrap_or_else(|| json!({}));
    details["permissionOptions"] = options;
    error.details = Some(details);
    error
}

pub(crate) fn verify_permission_options(state: &Value, options: &Value) -> Result<(), ProviderError> {
    for option in options.as_array().into_iter().flatten() {
        if option.get("startupDependency").and_then(Value::as_bool) == Some(true) { continue; }
        let id = option.get("id").and_then(Value::as_str).unwrap_or_default();
        let expected = option.get("value").and_then(Value::as_str);
        let current = permission_option(state, id);
        let actual = current.and_then(permission_value);
        if expected.is_none() || actual != expected {
            return Err(permission_restore_error(
                option,
                current,
                if current.is_some() { "mismatch" } else { "missing" },
                actual,
            ));
        }
    }
    Ok(())
}

pub(crate) trait ChatSession: Send {
    fn native_id(&self) -> Option<String>;
    /// Pids of the provider process tree owned by this worker, if it has one.
    fn process_ids(&self) -> Vec<u32> {
        Vec::new()
    }
    fn is_alive(&self) -> bool {
        true
    }
    /// Side-effect-free rejection before a user turn is durably recorded.
    fn validate_send(&self, _text: &str) -> Result<(), ProviderError> {
        Ok(())
    }
    /// Side-effect-free admission check before replacing an idle Chat worker.
    fn validate_restart(&self) -> Result<(), ProviderError> {
        self.validate_send("")
    }
    /// Side-effect-free validation before a user turn is durably recorded.
    /// Providers that do not opt in reject image inputs without changing their
    /// existing adapter implementation.
    fn validate_images(&self, images: &[String]) -> Result<(), ProviderError> {
        if images.is_empty() {
            Ok(())
        } else {
            Err(ProviderError::new(
                "images_unsupported",
                "This provider does not support chat images. / 此 Provider 不支持聊天图片。",
            ))
        }
    }
    fn validate_send_with_images(
        &self,
        text: &str,
        images: &[String],
    ) -> Result<(), ProviderError> {
        let _ = text;
        self.validate_images(images)
    }
    fn send_with_images(
        &mut self,
        text: &str,
        images: &[String],
        operation_id: &str,
    ) -> Result<Value, ProviderError> {
        self.validate_images(images)?;
        self.send(text, operation_id)
    }
    fn send(&mut self, text: &str, operation_id: &str) -> Result<Value, ProviderError>;
    /// Side-effect-free rejection before a steered row is recorded. Adapters
    /// that cannot steer fail here, so nothing is persisted for them.
    fn validate_steer(&self, _text: &str, _images: &[String]) -> Result<(), ProviderError> {
        Err(ProviderError::new(
            "steer_unsupported",
            "This provider does not support steering into the current turn. / 此 Provider 不支持插入当前回合。",
        ))
    }
    /// Confirms the requested turn is still active. Adapters that only learn
    /// that from the provider leave this successful and return `turn_changed`
    /// from `steer` when the provider rejects the insert.
    fn steer_turn_ready(&self, _turn_id: &str) -> Result<(), ProviderError> {
        Ok(())
    }
    /// A slash command answered from the adapter's own state, with no model call and no turn (#82): it may run while
    /// a turn is live and leaves that turn alone. `None` when `text` is not one of `read_only_commands`.
    fn read_only_command(&self, _text: &str) -> Option<Result<Value, ProviderError>> {
        None
    }
    fn steer(
        &mut self,
        _turn_id: &str,
        _text: &str,
        _images: &[String],
        _operation_id: &str,
    ) -> Result<Value, ProviderError> {
        Err(ProviderError::new(
            "steer_unsupported",
            "This provider does not support steering into the current turn. / 此 Provider 不支持插入当前回合。",
        ))
    }
    /// One cancellation contract for every adapter:
    ///
    /// * the live turn → interrupt it, then `Ok`;
    /// * a turn that already ended → `Ok`, no effect (a Stop that lands after
    ///   the result must never be an error or reach the next turn);
    /// * any other turn while another one is live → `turn_not_active`
    ///   ([`STOP_TURN_NOT_ACTIVE`]), no effect on the running turn.
    ///
    /// A stopped session (`is_alive() == false`, `provider_disconnected`) is
    /// outside the contract: the adapter may refuse, because there is no turn
    /// left to name.
    fn cancel(&mut self, turn_id: &str) -> Result<(), ProviderError>;
    fn approve(
        &mut self,
        turn_id: &str,
        approval_id: &str,
        choice_id: &str,
        operation_id: &str,
    ) -> Result<(), ProviderError>;
    fn stop(&mut self) -> Result<(), ProviderError>;
    /// Held transcript items must commit before the worker token is retired.
    /// Return a snapshot so a failed database write can be retried safely.
    fn retirement_events(&self) -> Vec<ProviderEvent> { Vec::new() }
    fn prepare_retirement(&mut self, persist: &dyn Fn(&ProviderEvent) -> Result<(), ProviderError>) -> Result<(), ProviderError> {
        for event in &self.retirement_events() { persist(event)?; }
        Ok(())
    }
    /// Native decisions can have a terminal partial outcome (for example an
    /// approved plan whose mode switch failed). Persist that exact receipt.
    fn plan_response_receipt(&self) -> Option<Value> { None }
    /// Native plan decisions return no prompt; runtime-owned plans may request
    /// a normal, durably recorded implementation turn through the service.
    fn plan_response(&mut self, _turn_id: &str, _approval_id: &str, _response: &Value, _operation_id: &str) -> Result<Option<String>, ProviderError> {
        Err(ProviderError::new("plan_unsupported", "This provider has no plan approval"))
    }
    fn answer(
        &mut self,
        _turn_id: &str,
        _approval_id: &str,
        _response: &Value,
        _operation_id: &str,
    ) -> Result<(), ProviderError> {
        Err(ProviderError::new("answer_unsupported", "This provider does not support question answers"))
    }
    /// Schedule a coalesced refresh without waiting for provider I/O.
    /// Notification-owned adapters need no additional catalog request.
    fn refresh_ui_options(&mut self) -> Result<(), ProviderError> {
        Ok(())
    }
    fn ui_state(&self) -> Value {
        json!({"options":[],"commands":[]})
    }
    fn background_tasks(&mut self) -> Result<Vec<ChatBackgroundTask>, ProviderError> {
        Ok(Vec::new())
    }
    fn stop_background_task(&mut self, _task_id: &str) -> Result<bool, ProviderError> {
        Err(ProviderError::new(
            "background_task_stop_unsupported",
            "This provider cannot stop background tasks",
        ))
    }
    fn set_option(&mut self, _option_id: &str, _value: &str) -> Result<Value, ProviderError> {
        Err(ProviderError::new(
            "chat_options_unsupported",
            "This provider does not expose live model options",
        ))
    }
}

type SharedChat = Arc<Mutex<Box<dyn ChatSession>>>;

fn spawn_ui_options_refresh(gate: &Arc<AtomicBool>, refresh: impl FnOnce() + Send + 'static) {
    if gate.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() { return; }
    struct RefreshGuard(Arc<AtomicBool>);
    impl Drop for RefreshGuard {
        fn drop(&mut self) { self.0.store(false, Ordering::Release); }
    }
    let guard = RefreshGuard(gate.clone());
    // Dropping the captured guard also releases the gate if spawning fails.
    let _ = std::thread::Builder::new().name("chat-options-refresh".into()).spawn(move || {
        let _guard = guard;
        refresh();
    });
}

/// Worker liveness is read with the registry released (see the `chats` field
/// for the lock order). Locking a worker while holding the registry lets a
/// slow provider call freeze every Chat; see F02.
fn worker_is_alive(worker: &SharedChat) -> bool {
    worker.lock().ok().is_some_and(|chat| chat.is_alive())
}

pub(crate) struct PlanResponseRequest<'a> {
    pub session_id: &'a str,
    pub turn_id: &'a str,
    pub approval_id: &'a str,
    pub response: &'a Value,
    pub operation_id: &'a str,
    pub implementation_id: &'a str,
}

/// Normalizes the complete UI snapshot shared by `chat.options` and `chat.ui`.
pub(crate) fn normalize_chat_ui(value: Value) -> Value {
    let mut options = value
        .get("options")
        .filter(|value| value.is_array())
        .cloned()
        .unwrap_or_else(|| json!([]));
    enrich_chat_options(&mut options);
    let commands = value
        .get("commands")
        .filter(|value| value.is_array())
        .cloned()
        .unwrap_or_else(|| json!([]));
    let background_tasks = value
        .get("backgroundTasks")
        .filter(|value| value.is_array())
        .and_then(Value::as_array)
        .map(|tasks| {
            tasks
                .iter()
                .filter_map(|task| serde_json::from_value::<ChatBackgroundTask>(task.clone()).ok())
                .filter(|task| {
                    !task.id.trim().is_empty()
                        && !task.title.trim().is_empty()
                        && matches!(task.status.as_str(), "running" | "completed" | "failed" | "stopped")
                        && (task.status == "running" || !task.can_stop)
                })
                .collect::<Vec<_>>()
        })
        .and_then(|tasks| serde_json::to_value(tasks).ok())
        .unwrap_or_else(|| json!([]));
    let input_capabilities = value
        .get("inputCapabilities")
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let load_state = value.get("loadState").cloned().unwrap_or_else(|| {
        json!(if options.as_array().is_some_and(Vec::is_empty) {
            "empty"
        } else {
            "ready"
        })
    });
    let mut normalized = json!({
        "options": options,
        "commands": commands,
        "backgroundTasks": background_tasks,
        "inputCapabilities": input_capabilities,
        "loadState": load_state,
    });
    if let Some(error) = value.get("error") {
        normalized["error"] = error.clone();
    }
    if let Some(trust) = normalized_pi_trust(value.get("piTrust")) {
        normalized["piTrust"] = trust;
    }
    // One non-blocking provider notice (for example an older Codex CLI that
    // answers without some app-server calls). Dropped unless it reads as one.
    if let Some(notice) = value.get("notice") {
        let text = |key: &str| notice.get(key).and_then(Value::as_str).filter(|value| !value.trim().is_empty());
        if let (Some(code), Some(message)) = (text("code"), text("message")) {
            let mut normalized_notice = json!({"code":code,"message":message});
            for key in ["version", "feature"] {
                if let Some(field) = text(key) {
                    normalized_notice[key] = json!(field);
                }
            }
            normalized["notice"] = normalized_notice;
        }
    }
    // Skills stay absent unless the adapter can tell them apart (E3); a
    // malformed row is dropped rather than shown as an invocable skill.
    if let Some(skills) = value.get("skills").and_then(Value::as_array) {
        let valid = |skill: &&Value| {
            let text = |key: &str| skill.get(key).and_then(Value::as_str).filter(|value| !value.trim().is_empty());
            text("name").is_some_and(|name| !name.chars().any(char::is_whitespace))
                && text("invocation").is_some()
                && skill.get("description").is_none_or(Value::is_string)
        };
        normalized["skills"] = Value::Array(skills.iter().filter(valid).cloned().collect());
    }
    normalized
}

fn option_category(id: &str) -> &'static str {
    let lower = id.to_ascii_lowercase();
    if lower.contains("model") {
        "model"
    } else if lower.contains("think") || lower.contains("reason") {
        "thinking"
    } else if lower.contains("mode") {
        "mode"
    } else {
        "other"
    }
}

/// Additive option metadata (task 10-11-chat-parity C1). Every option carries a
/// `category`; a model choice carries a `group` when its value has a provider
/// prefix; a choice marked `recommended` also names the option's recommended
/// value. Adapters may set any of these themselves - the runtime fills only what
/// is missing, so adapters that do not describe their options keep working.
fn enrich_chat_options(options: &mut Value) {
    let Some(rows) = options.as_array_mut() else {
        return;
    };
    for option in rows.iter_mut() {
        let Some(object) = option.as_object_mut() else {
            continue;
        };
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if !object.contains_key("category") {
            object.insert("category".into(), json!(option_category(&id)));
        }
        let Some(choices) = object.get_mut("choices").and_then(Value::as_array_mut) else {
            continue;
        };
        let mut recommended_value: Option<String> = None;
        for choice in choices.iter_mut() {
            let Some(choice) = choice.as_object_mut() else {
                continue;
            };
            let value = choice
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if !choice.contains_key("group") {
                if let Some((group, rest)) = value.split_once('/') {
                    if !group.is_empty() && !rest.is_empty() {
                        choice.insert("group".into(), json!(group));
                    }
                }
            }
            if choice.get("recommended").and_then(Value::as_bool) == Some(true) {
                recommended_value = Some(value);
            }
        }
        if !object.contains_key("recommended") {
            if let Some(value) = recommended_value {
                object.insert("recommended".into(), json!(value));
            }
        }
    }
}

fn normalized_pi_trust(value: Option<&Value>) -> Option<Value> {
    let value = value?.as_object()?;
    let enum_value = |key: &str, allowed: &[&str]| {
        value
            .get(key)
            .and_then(Value::as_str)
            .filter(|candidate| allowed.contains(candidate))
    };
    let protected = value.get("protectedResources")?.as_array()?;
    if !protected.iter().all(Value::is_string) {
        return None;
    }
    let pi_decision = enum_value("piDecision", &["trusted", "declined", "none"])?;
    let default_trust = enum_value("defaultProjectTrust", &["always", "ask", "never"])?;
    let threadterm_decision = enum_value("threadtermDecision", &["trusted", "declined", "none"])?;
    let effective = enum_value("effective", &["loaded", "skipped"])?;
    let mut normalized = json!({
        "protectedResources": protected,
        "piDecision": pi_decision,
        "defaultProjectTrust": default_trust,
        "threadtermDecision": threadterm_decision,
        "effective": effective,
    });
    if let Some(outside) = value.get("outsideProtectedResources") {
        let outside = outside.as_array()?;
        if !outside.iter().all(|entry| entry.get("path").is_some_and(Value::is_string)
            && entry.get("target").is_some_and(Value::is_string)) { return None; }
        normalized["outsideProtectedResources"] = json!(outside);
    }
    Some(normalized)
}

struct ChatSlot {
    generation: u64,
    revision: u64,
    phase: &'static str,
    native_id: Option<String>,
    error: Option<Value>,
    failed_options: Option<Value>,
    worker: Option<SharedChat>,
    history_reopen_pending: bool,
    connecting: bool,
    worker_token: Option<String>,
    /// Candidate token exposed only to tool-grant construction while a
    /// missing-thread replacement is still fenced from event projection.
    pending_worker_token: Option<String>,
    requires_scoped_events: bool,
    /// Raised by a Stop that has persisted its retirement, so a send that
    /// cloned the handle earlier cannot start a native turn in the window
    /// before `stop()` reaches the worker. Shared by `Arc` because it is set
    /// under the worker lock, never under this registry.
    stopping: Arc<AtomicBool>,
}

impl ChatSlot {
    fn new() -> Self {
        Self {
            generation: 0,
            revision: 0,
            phase: "disconnected",
            native_id: None,
            error: None,
            failed_options: None,
            worker: None,
            history_reopen_pending: false,
            connecting: false,
            worker_token: None,
            pending_worker_token: None,
            requires_scoped_events: false,
            stopping: Arc::new(AtomicBool::new(false)),
        }
    }

    fn mark_disconnected(&mut self) -> Option<SharedChat> {
        let retired = self.worker.take();
        self.connecting = false;
        self.pending_worker_token = None;
        if self.phase != "failed" && self.phase != "unavailable" {
            self.phase = "disconnected";
        }
        self.generation = self.generation.saturating_add(1);
        self.revision = self.revision.saturating_add(1);
        retired
    }

    fn repair_state(&self) -> crate::chat_repair::RepairWorkerState {
        crate::chat_repair::RepairWorkerState {
            generation: self.generation,
            worker_token: self.worker_token.clone(),
            registered: self.worker.is_some(),
            connecting: self.connecting,
        }
    }

    fn wire(
        &self,
        session_id: &str,
        options_load_state: &str,
        options_error: Option<Value>,
    ) -> Value {
        let mut value = json!({
            "sessionId": session_id,
            "connectionGeneration": self.generation,
            "revision": self.revision,
            "phase": self.phase,
            "optionsLoadState": options_load_state,
        });
        if let Some(native_id) = &self.native_id {
            value["nativeId"] = json!(native_id);
        }
        if let Some(error) = &self.error {
            value["error"] = error.clone();
        }
        if let Some(error) = options_error {
            value["optionsError"] = error;
        }
        value
    }
}

struct ChatOpenAttempt {
    generation: u64,
    worker_token: String,
    resumed: bool,
    opened: Result<Box<dyn ChatSession>, ProviderError>,
}

pub struct Providers {
    adapters: RwLock<HashMap<String, Arc<dyn ProviderAdapter>>>,
    plugins: RwLock<Option<crate::plugins::PluginRegistry>>,
    /// One worker slot per Chat session.
    ///
    /// Lock order: this registry is never held while waiting for a worker, and
    /// no worker lock is ever held while taking the registry. Take the registry
    /// only to clone a handle or to read/rewrite slot bookkeeping, release it,
    /// then call into the worker; when the registry is taken again, revalidate
    /// identity (`Arc::ptr_eq`) before changing the slot. A worker `try_lock`
    /// under this registry is the one bounded exception: it never waits.
    chats: Mutex<HashMap<String, ChatSlot>>,
    /// Last process ids read without waiting on the worker, for the Running
    /// agents view while a worker is busy.
    process_ids: Mutex<HashMap<String, Vec<u32>>>,
    connect_wait: Condvar,
    capability_cache: Arc<Mutex<CapabilityCache>>,
    capability_wait: Arc<Condvar>,
    provider_probe_cache: Mutex<probes::ProviderProbeCache>,
    events: ProviderEventSender,
    projection_events: Mutex<Option<ProjectionReceiver>>,
    network: network::NetworkSettings,
    /// Antigravity's sign-in method and API key (None in tests built from bare adapters).
    antigravity: Option<Arc<antigravity::Antigravity>>,
    tool_servers: RwLock<Option<ToolServerResolver>>,
    project_trust: RwLock<Option<ProjectTrustResolver>>,
    retirement_projector: RwLock<Option<RetirementProjector>>,
    #[cfg(test)]
    probe_spawn_should_fail: std::sync::atomic::AtomicBool,
}

type RetirementProjector = Arc<dyn Fn(&ProviderEvent) -> Result<(), ProviderError> + Send + Sync>;

/// Completion of one provider capability probe round, published to the listener
/// installed by the runtime service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CapabilityUpdate {
    /// The round's claimed generation, strictly increasing across rounds.
    pub generation: u64,
    /// `"ok"` or `"failed"`.
    pub outcome: &'static str,
}

/// Last provider capability probe. Probing runs every provider CLI and takes
/// seconds, while `runtime.snapshot`/`provider.list` share the ordered request
/// lane with `chat.send`. Cold UI reads get an empty pending list; admission
/// readers wait for confirmed values from the same background job.
///
/// Successful values never expire: a read returns them until something
/// invalidates the cache (a plugin rebuild or an explicit refresh). A failed
/// cold probe is remembered, so later reads never retry on their own.
#[derive(Default)]
struct CapabilityCache {
    values: Option<(Instant, Vec<Value>)>,
    /// The generation of the probe currently running, if any. A completion only
    /// clears this when its own generation is still current.
    refreshing: Option<u64>,
    /// Newest claimed generation. A completion for an older generation is
    /// discarded instead of overwriting newer values.
    generation: u64,
    on_updated: Option<Arc<dyn Fn(CapabilityUpdate) + Send + Sync>>,
    /// A failed cold probe. Kept until an explicit refresh or plugin rebuild.
    failed_at: Option<Instant>,
    /// Each agent's last answer from a probe that did not run out of time. It outlives invalidation, so a refresh
    /// that only timed out shows what was known instead of 「未安装」.
    last_complete: HashMap<String, Value>,
    /// Test-only count of completions that arrived after a newer round claimed
    /// the cache. It lets the fencing tests wait for the stale worker instead
    /// of sleeping.
    #[cfg(test)]
    obsolete_completions: usize,
}

impl CapabilityCache {
    /// Claims a new generation and marks it refreshing. Every probe start goes
    /// through here so a completion can tell whether it is still current.
    fn start_probe_locked(&mut self) -> u64 {
        self.generation += 1;
        let generation = self.generation;
        self.refreshing = Some(generation);
        generation
    }
}

/// Agents probed at once. One after another, a round took the sum of every CLI's start-up (up to two five-second
/// probes each); all at once, a dozen cold Node starts slow each other past the probe's limit.
const PROBE_PARALLEL: usize = 3;
/// Extra rounds when a cold round had agents that ran out of time and nothing to fall back on.
const PROBE_RETRIES: u32 = 2;
const PROBE_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(3);
/// A round slower than this logs how long each agent took.
const PROBE_SLOW: std::time::Duration = std::time::Duration::from_secs(3);

/// One round: each agent's capability, in adapter order, and whether any of its commands ran out of time.
/// PROBE_PARALLEL workers each take the next agent as soon as they finish one, so a slow agent does not hold up the
/// rest (11-26: Grok's probe takes up to 6 s on its own).
fn probe_capabilities(adapters: &[Arc<dyn ProviderAdapter>]) -> Vec<(Value, bool)> {
    let round = Instant::now();
    let environment = crate::environment::provider_environment();
    let next = std::sync::atomic::AtomicUsize::new(0);
    type Probed = (Option<Value>, bool, std::time::Duration);
    let slots: Vec<Mutex<Option<std::thread::Result<Probed>>>> = adapters.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..PROBE_PARALLEL.min(adapters.len()) {
            let (environment, next, slots) = (Arc::clone(&environment), &next, &slots);
            scope.spawn(move || {
                let _decision = crate::environment::provider_decision_with(environment);
                loop {
                    let index = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some(adapter) = adapters.get(index) else { break };
                    let probed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        common::take_probe_timeouts();
                        let started = Instant::now();
                        let value = serde_json::to_value(adapter.capability()).ok();
                        (value, common::take_probe_timeouts() > 0, started.elapsed())
                    }));
                    if let Ok(mut slot) = slots[index].lock() { *slot = Some(probed); }
                }
            });
        }
    });
    let mut out = Vec::with_capacity(adapters.len());
    let mut timings: Vec<(String, std::time::Duration, bool)> = Vec::with_capacity(adapters.len());
    for (adapter, slot) in adapters.iter().zip(slots) {
        match slot.into_inner().ok().flatten() {
            Some(Ok((value, timed_out, elapsed))) => {
                timings.push((adapter.id().to_owned(), elapsed, timed_out));
                if let Some(value) = value { out.push((value, timed_out)); }
            }
            // A panicking adapter fails the round, as it did when the round ran on one thread.
            Some(Err(panic)) => std::panic::resume_unwind(panic),
            None => {}
        }
    }
    // A slow round or one that ran out of time says which agents it waited for (runtime.log), so a report of slow
    // or flickering agents can be traced. Quick rounds log nothing.
    if round.elapsed() >= PROBE_SLOW || timings.iter().any(|(_, _, timed_out)| *timed_out) {
        let agents = timings.iter()
            .map(|(id, elapsed, timed_out)| format!("{id} {:.1}s{}", elapsed.as_secs_f32(), if *timed_out { " (ran out of time)" } else { "" }))
            .collect::<Vec<_>>().join(", ");
        eprintln!("provider detection took {:.1}s: {agents}", round.elapsed().as_secs_f32());
    }
    out
}

/// The values a round publishes. An agent whose probe ran out of time keeps its last complete answer when there is
/// one; a complete answer, installed or not, becomes the new last one. Returns the values and whether some agent
/// ran out of time with nothing to fall back on.
fn settle_capabilities(fresh: Vec<(Value, bool)>, last_complete: &mut HashMap<String, Value>) -> (Vec<Value>, bool) {
    let mut unsettled = false;
    let values = fresh.into_iter().map(|(value, timed_out)| {
        let id = value.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
        if !timed_out {
            last_complete.insert(id, value.clone());
            value
        } else if let Some(previous) = last_complete.get(&id) {
            previous.clone()
        } else {
            unsettled = true;
            value
        }
    }).collect();
    (values, unsettled)
}

impl Providers {
    /// Revoke a project decision only after every matching worker is idle.
    /// Registry admission and all captured send handles are fenced together.
    pub(crate) fn restart_idle_project_chats(
        &self,
        selected: &str,
        belongs: impl Fn(&str) -> anyhow::Result<bool>,
        before_stop: impl FnOnce(&[String]) -> anyhow::Result<()>,
    ) -> Result<Vec<String>, ProviderError> {
        let mut chats = self.chats.lock().map_err(|_| ProviderError::new("provider_internal", "provider chat lock poisoned"))?;
        let mut ids = Vec::new();
        for (id, slot) in chats.iter() {
            if !belongs(id).map_err(|error| ProviderError::new("chat_persistence", error.to_string()))? { continue; }
            if slot.connecting {
                return Err(ProviderError::new("turn_in_progress", "Wait for all Pi chats in this project to finish connecting before revoking trust."));
            }
            if slot.worker.is_some() { ids.push(id.clone()); }
        }
        if !ids.iter().any(|id| id == selected) {
            return Err(ProviderError::new("chat_not_open", "Open the selected Pi chat before changing project trust."));
        }
        ids.sort();
        let handles: Vec<_> = ids.iter().map(|id| chats[id].worker.as_ref().unwrap().clone()).collect();
        let mut workers = Vec::new();
        for handle in &handles {
            let worker = handle.try_lock().map_err(|_| ProviderError::new("turn_in_progress", "Stop the active turns in every Pi chat in this project before revoking trust."))?;
            worker.validate_restart().map_err(|error| ProviderError::new(error.code, "Stop the active turns in every Pi chat in this project before revoking trust."))?;
            workers.push(worker);
        }
        before_stop(&ids).map_err(|error| ProviderError::new("project_trust_persist_failed", error.to_string()))?;
        let mut states = Vec::new();
        for id in &ids {
            let slot = chats.get_mut(id).unwrap();
            slot.worker_token = None;
            let _ = slot.mark_disconnected();
            states.push((id.clone(), slot.wire(id, "unknown", None)));
        }
        drop(chats);
        self.connect_wait.notify_all();
        for (id, state) in states { self.emit_connection(&id, state); }
        let mut failure = None;
        for worker in &mut workers {
            if let Err(error) = worker.stop() { failure.get_or_insert(error); }
        }
        if let Some(error) = failure { return Err(error); }
        Ok(ids)
    }

    /// Persists a decision and retires an idle worker without waiting under
    /// the shared registry lock. Captured old sends are fenced by stop().
    pub(crate) fn restart_idle_chat(
        &self,
        session_id: &str,
        before_stop: impl FnOnce() -> anyhow::Result<()>,
    ) -> Result<Value, ProviderError> {
        let mut chats = self
            .chats
            .lock()
            .map_err(|_| ProviderError::new("provider_internal", "provider chat lock poisoned"))?;
        let slot = chats.get_mut(session_id).ok_or_else(|| {
            ProviderError::new(
                "chat_not_open",
                format!("no provider Chat worker is open for session {session_id}"),
            )
        })?;
        let worker = slot.worker.clone().ok_or_else(|| {
            ProviderError::new(
                "chat_not_open",
                format!("no provider Chat worker is open for session {session_id}"),
            )
        })?;
        // Never wait for a captured sender while holding the global registry.
        // The sender itself may need that registry to publish its completion.
        let mut worker = match worker.try_lock() {
            Ok(worker) => worker,
            Err(std::sync::TryLockError::WouldBlock) => {
                return Err(ProviderError::new(
                    "turn_in_progress",
                    "the Pi chat still has an active turn",
                ));
            }
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err(ProviderError::new(
                    "provider_internal",
                    "session worker lock poisoned",
                ));
            }
        };
        worker.validate_restart()?;
        self.persist_retirement(worker.as_mut())?;
        before_stop().map_err(|error| {
            ProviderError::new("project_trust_persist_failed", error.to_string())
        })?;

        // The new generation rejects stale scoped events before the old native
        // process is stopped. Clear its token so unscoped old events cannot
        // claim the replacement slot either.
        slot.worker_token = None;
        let _retired = slot.mark_disconnected();
        let state = slot.wire(session_id, "unknown", None);
        drop(chats);
        self.connect_wait.notify_all();
        self.emit_connection(session_id, state.clone());
        worker.stop()?;
        Ok(state)
    }


    /// Nonblocking provider information for snapshots and settings UI.
    /// An empty cold result means detection is pending, not uninstalled.
    /// Successful values are returned as-is; only a cold, unfailed, idle cache
    /// starts the shared probe.
    pub(crate) fn capability_snapshot(&self) -> Vec<Value> {
        let mut start = None;
        let values = {
            let Ok(mut cache) = self.capability_cache.lock() else { return Vec::new() };
            let values = cache.values.as_ref().map(|(_, values)| values.clone()).unwrap_or_default();
            if cache.values.is_none() && cache.failed_at.is_none() && cache.refreshing.is_none() {
                start = Some(cache.start_probe_locked());
            }
            values
        };
        if let Some(generation) = start {
            let adapters = self.supported_adapters();
            self.spawn_capability_probe(generation, adapters);
        }
        values
    }

    /// UI reads expose a real failed cold probe instead of indefinite pending.
    pub(crate) fn capability_snapshot_result(&self) -> Result<Vec<Value>, ProviderError> {
        let values = self.capability_snapshot();
        let cache = self.capability_cache.lock().map_err(|_| {
            ProviderError::new("provider_detection_failed", "Provider detection cache is unavailable.")
        })?;
        if cache.values.is_none() && cache.failed_at.is_some() {
            return Err(ProviderError::new("provider_detection_failed",
                "Provider detection failed. Use Refresh provider status in Settings, or reload the provider plugins."));
        }
        Ok(values)
    }

    /// Forces one fresh capability round and returns its refresh id. The current
    /// values stay visible and a failed refresh keeps them. The probe runs on a
    /// worker thread, so this returns before detection completes.
    pub(crate) fn request_capability_refresh(&self) -> u64 {
        let generation = {
            let Ok(mut cache) = self.capability_cache.lock() else { return 0 };
            cache.failed_at = None;
            cache.start_probe_locked()
        };
        let adapters = self.supported_adapters();
        self.spawn_capability_probe(generation, adapters);
        generation
    }

    /// Runs one claimed capability round on a worker thread. Only a completion
    /// whose generation is still current writes values, clears `refreshing` and
    /// reaches the listener; an obsolete round just wakes waiters.
    fn spawn_capability_probe(&self, generation: u64, adapters: Vec<Arc<dyn ProviderAdapter>>) {
        let shared = Arc::clone(&self.capability_cache);
        let wait = Arc::clone(&self.capability_wait);
        #[cfg(test)]
        let forced_failure = self.probe_spawn_should_fail.swap(false, std::sync::atomic::Ordering::SeqCst);
        #[cfg(not(test))]
        let forced_failure = false;
        let spawned = if forced_failure {
            Err(std::io::Error::other("forced capability probe spawn failure"))
        } else {
            std::thread::Builder::new()
                .name("provider-capabilities".into())
                .spawn(move || {
                    let mut generation = generation;
                    let mut retries = 0;
                    loop {
                        let fresh = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| probe_capabilities(&adapters)));
                        let outcome_ok = fresh.is_ok();
                        let mut retry = false;
                        let notification = if let Ok(mut cache) = shared.lock() {
                            if cache.generation == generation {
                                cache.refreshing = None;
                                match fresh {
                                    Ok(fresh) => {
                                        let (values, unsettled) = settle_capabilities(fresh, &mut cache.last_complete);
                                        cache.values = Some((Instant::now(), values));
                                        cache.failed_at = None;
                                        retry = unsettled && retries < PROBE_RETRIES;
                                    }
                                    Err(_) => { cache.failed_at = Some(Instant::now()); }
                                }
                                cache.on_updated.clone().map(|notify| (notify, CapabilityUpdate { generation, outcome: if outcome_ok { "ok" } else { "failed" } }))
                            } else {
                                #[cfg(test)]
                                { cache.obsolete_completions += 1; }
                                None
                            }
                        } else { None };
                        wait.notify_all();
                        // Notification can re-enter snapshot: release the cache first.
                        if let Some((notify, update)) = notification { notify(update); }
                        if !retry { break; }
                        // A cold round where some agent only ran out of time: ask again shortly, unless a newer round
                        // has started meanwhile.
                        std::thread::sleep(PROBE_RETRY_DELAY);
                        retries += 1;
                        let Ok(mut cache) = shared.lock() else { break };
                        if cache.generation != generation || cache.refreshing.is_some() { break; }
                        generation = cache.start_probe_locked();
                    }
                })
        };
        if spawned.is_err() {
            let notification = if let Ok(mut cache) = self.capability_cache.lock() {
                if cache.generation == generation {
                    cache.refreshing = None;
                    cache.failed_at = Some(Instant::now());
                    cache.on_updated.clone().map(|notify| (notify, CapabilityUpdate { generation, outcome: "failed" }))
                } else { None }
            } else { None };
            self.capability_wait.notify_all();
            if let Some((notify, update)) = notification { notify(update); }
        }
    }

    #[cfg(test)]
    pub(crate) fn fail_next_probe_spawn(&self) {
        self.probe_spawn_should_fail.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) fn set_capability_listener(&self, listener: Arc<dyn Fn(CapabilityUpdate) + Send + Sync>) {
        if let Ok(mut cache) = self.capability_cache.lock() {
            cache.on_updated = Some(listener);
        }
    }

    fn confirmed_capabilities(&self, mut generation: u64) -> Vec<Value> {
        let Ok(mut cache) = self.capability_cache.lock() else { return Vec::new() };
        loop {
            if let Some((_, values)) = cache.values.as_ref() { return values.clone(); }
            if cache.refreshing.is_some() {
                let Ok(next) = self.capability_wait.wait(cache) else { return Vec::new() };
                cache = next;
            } else if cache.generation != generation {
                // Invalidation can run between the pending snapshot and this
                // lock acquisition, or while waiting. Start its current job.
                generation = cache.generation;
                drop(cache);
                self.capability_snapshot();
                let Ok(next) = self.capability_cache.lock() else { return Vec::new() };
                cache = next;
            } else {
                // This generation failed to start or its adapter panicked.
                // A later explicit read can retry without a busy retry loop.
                return Vec::new();
            }
        }
    }

    pub fn new() -> Self {
        let providers = Self::native(&std::env::temp_dir());
        providers.rebuild_plugins(crate::plugins::PluginRegistry::bundled());
        providers
    }

    fn native(spool_dir: &std::path::Path) -> Self {
        let (events, projection_events) = provider_events::channel(spool_dir);
        let network = network::NetworkSettings::default();
        let antigravity = Arc::new(antigravity::Antigravity::new(spool_dir));
        let adapters: Vec<Arc<dyn ProviderAdapter>> = vec![
            Arc::new(codex::CodexAdapter::new(events.clone())),
            Arc::new(claude::ClaudeAdapter::new(events.clone())),
            Arc::new(acp::AcpAdapter::kimi(events.clone())),
            Arc::new(acp::AcpAdapter::antigravity(events.clone(), Arc::clone(&antigravity))),
            Arc::new(opencode::OpenCodeAdapter::new(events.clone())),
            Arc::new(grok::GrokAdapter::new(events.clone(), network.clone())),
            Arc::new(pi::PiAdapter::new(events.clone())),
        ];
        let mut providers = Self::from_adapters(events, projection_events, adapters, network);
        providers.antigravity = Some(antigravity);
        providers
    }

    pub fn with_plugins(data_dir: &std::path::Path, settings: &Value) -> Self {
        let providers = Self::native(data_dir);
        providers.rebuild_plugins(crate::plugins::PluginRegistry::discover(data_dir, settings));
        providers
    }

    pub(crate) fn rebuild_plugins(&self, registry: crate::plugins::PluginRegistry) {
        let plugins = registry.agents.iter().cloned().map(|descriptor| {
            let id = descriptor.id.clone();
            let adapter: Arc<dyn ProviderAdapter> = if descriptor.chat_args.is_some() {
                Arc::new(acp::AcpAdapter::from_descriptor(descriptor, self.events.clone()))
            } else {
                Arc::new(crate::plugins::ManifestTerminalAdapter::new(descriptor))
            };
            (id, adapter)
        }).collect::<Vec<_>>();
        if let Ok(mut adapters) = self.adapters.write() {
            adapters.retain(|id, _| BUILTIN_AGENTS.iter().any(|agent| agent.id == id));
            adapters.extend(plugins);
        }
        if let Ok(mut current) = self.plugins.write() { *current = Some(registry); }
        self.refresh_capabilities();
    }

    pub(crate) fn plugin_registry(&self) -> Option<crate::plugins::PluginRegistry> {
        self.plugins.read().ok()?.clone()
    }

    pub(crate) fn plugin_list(&self) -> Option<crate::plugins::PluginList> {
        self.plugins.read().ok()?.as_ref().map(|registry| registry.list.clone())
    }

    pub(crate) fn contains(&self, provider: &str) -> bool {
        self.adapters.read().is_ok_and(|adapters| adapters.contains_key(provider))
    }

    pub(crate) fn require_agent(&self, provider: &str) -> Result<(), ProviderError> {
        self.adapter(provider).map(|_| ())
    }

    #[cfg(test)]
    pub(crate) fn registered_ids(&self) -> Vec<String> {
        self.supported_adapters().iter().map(|adapter| adapter.id().to_owned()).collect()
    }

    fn from_adapters(
        events: ProviderEventSender,
        projection_events: ProjectionReceiver,
        adapters: Vec<Arc<dyn ProviderAdapter>>,
        network: network::NetworkSettings,
    ) -> Self {
        Self {
            adapters: RwLock::new(adapters
                .into_iter()
                .map(|adapter| (adapter.id().to_owned(), adapter))
                .collect()),
            plugins: RwLock::new(None),
            chats: Mutex::new(HashMap::new()),
            process_ids: Mutex::new(HashMap::new()),
            connect_wait: Condvar::new(),
            capability_cache: Arc::new(Mutex::new(CapabilityCache::default())),
            capability_wait: Arc::new(Condvar::new()),
            provider_probe_cache: Mutex::new(probes::ProviderProbeCache::default()),
            events,
            projection_events: Mutex::new(Some(projection_events)),
            network,
            antigravity: None,
            tool_servers: RwLock::new(None),
            project_trust: RwLock::new(None),
            retirement_projector: RwLock::new(None),
            #[cfg(test)]
            probe_spawn_should_fail: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Installed once by the runtime service; consulted on every Chat open.
    pub fn set_tool_server_resolver(&self, resolver: ToolServerResolver) {
        if let Ok(mut slot) = self.tool_servers.write() {
            *slot = Some(resolver);
        }
    }

    /// Installed once by the runtime service; read only while opening a Chat.
    pub fn set_project_trust_resolver(&self, resolver: ProjectTrustResolver) {
        if let Ok(mut slot) = self.project_trust.write() {
            *slot = Some(resolver);
        }
    }

    pub(crate) fn set_retirement_projector(&self, projector: RetirementProjector) {
        if let Ok(mut slot) = self.retirement_projector.write() { *slot = Some(projector); }
    }

    /// Called with the registry and old worker locked, before token invalidation.
    fn persist_retirement(&self, worker: &mut dyn ChatSession) -> Result<(), ProviderError> {
        let projector = self.retirement_projector.read().ok().and_then(|slot| slot.clone())
            .unwrap_or_else(|| Arc::new(|_| Err(ProviderError::new("chat_persistence", "Held transcript items cannot be persisted"))));
        worker.prepare_retirement(projector.as_ref())
    }

    fn tool_server(&self, session_id: &str, provider: &str) -> Option<ChatToolServer> {
        let resolver = self.tool_servers.read().ok()?.clone()?;
        resolver(session_id, provider)
    }

    fn project_trust(
        &self,
        session_id: &str,
        provider: &str,
    ) -> Result<Option<String>, ProviderError> {
        let resolver = self
            .project_trust
            .read()
            .map_err(|_| {
                ProviderError::new("provider_internal", "project trust resolver lock poisoned")
            })?
            .clone();
        resolver
            .map(|resolve| resolve(session_id, provider))
            .transpose()
            .map(Option::flatten)
    }

    #[cfg(test)]
    pub(crate) fn for_test(adapters: Vec<Arc<dyn ProviderAdapter>>) -> Self {
        let (events, projection_events) = provider_events::channel(&std::env::temp_dir());
        Self::from_adapters(
            events,
            projection_events,
            adapters,
            network::NetworkSettings::default(),
        )
    }

    #[cfg(test)]
    pub(crate) fn test_event_sender(&self) -> ProviderEventSender {
        self.events.clone()
    }

    /// Takes the sole reliable projection receiver. Broadcast subscribers are
    /// observation taps and may lag without affecting this queue.
    pub(crate) fn take_projection_events(&self) -> Option<ProjectionReceiver> {
        self.projection_events.lock().ok()?.take()
    }

    pub fn configure_network(&self, settings: &Value) -> Result<(), ProviderError> {
        self.network.update(settings)
    }

    /// Applies `providerAuth` (Antigravity's sign-in method and Cloud project). A changed method refreshes the
    /// agent rows; any other settings change leaves the capability cache alone.
    pub fn configure_agent_auth(&self, settings: &Value) -> Result<(), ProviderError> {
        let Some(antigravity) = &self.antigravity else { return Ok(()) };
        if antigravity.update(settings)? {
            self.refresh_capabilities();
        }
        Ok(())
    }

    /// `provider.secret.set`: stores or removes an agent's API key. Write-only: the answer says only whether one
    /// is stored.
    pub fn set_agent_secret(&self, provider: &str, value: Option<&str>) -> Result<Value, ProviderError> {
        let antigravity = self.antigravity.as_ref().filter(|_| provider == antigravity::ID).ok_or_else(|| {
            ProviderError::new("provider_unsupported", format!("{provider} has no stored API key"))
        })?;
        antigravity.set_api_key(value)?;
        self.refresh_capabilities();
        Ok(json!({"apiKeySet": antigravity.api_key_set()}))
    }

    /// Invalidates executable/auth probes after a plugin install, removal or
    /// reload. Values are cleared and the next read starts the shared probe;
    /// any round already running is discarded by the generation bump.
    pub fn refresh_capabilities(&self) {
        if let Ok(mut cache) = self.capability_cache.lock() {
            cache.values = None;
            cache.refreshing = None;
            cache.failed_at = None;
            cache.generation += 1;
        }
        if let Ok(mut cache) = self.provider_probe_cache.lock() {
            cache.clear();
        }
        self.capability_wait.notify_all();
    }

    /// On-demand Pi flag detection for Roundtable and future compatibility
    /// entry points. It is cached until provider refresh and never polls.
    pub(crate) fn pi_read_only_probe(&self) -> probes::ReadOnlyProbe {
        let version = self.capability_cache.lock().ok().and_then(|cache| {
            cache.values.as_ref().and_then(|(_, values)| {
                values.iter().find(|value| value["id"] == "pi")
                    .and_then(|value| value["version"].as_str())
                    .map(str::to_owned)
            })
        });
        probes::pi_read_only_probe(&self.provider_probe_cache, version.as_deref())
    }

    /// Reads a provider-native Roundtable restriction report without passing it
    /// through the normalized public chat-options schema.
    pub(crate) fn roundtable_read_only_report(&self, session_id: &str) -> Result<Value, ProviderError> {
        self.chat(session_id, |chat| {
            Ok(chat.ui_state().get("roundtableToolsReport").cloned().unwrap_or(Value::Null))
        })
    }

    fn supported_adapters(&self) -> Vec<Arc<dyn ProviderAdapter>> {
        let mut adapters = self.adapters.read().map(|adapters| adapters.values().cloned().collect::<Vec<_>>()).unwrap_or_default();
        adapters.sort_by_key(|adapter| {
            let id = adapter.id();
            let order = match id {
                "codex" => 0, "claude" => 1, "kimi" => 2, "gemini" => 3,
                "opencode" => 4, "grok" => 5, _ => 6,
            };
            (order, id.to_owned())
        });
        adapters
    }

    fn adapter(&self, provider: &str) -> Result<Arc<dyn ProviderAdapter>, ProviderError> {
        if let Some(adapter) = self.adapters.read().map_err(|_| ProviderError::new("provider_internal", "agent registry lock poisoned"))?.get(provider).cloned() {
            return Ok(adapter);
        }
        let plugin = self.plugins.read().ok().and_then(|registry| {
            registry.as_ref()?.list.plugins.iter().find(|plugin| plugin.agents.iter().any(|agent| agent.id == provider)).map(|plugin| plugin.id.clone())
        });
        Err(ProviderError::new("unsupported_provider", match plugin {
            Some(plugin) => format!("Agent {provider} is unavailable. Enable plugin {plugin} in Settings → Plugins and resolve any listed issues."),
            None => format!("Unknown agent {provider}; no enabled adapter is registered"),
        }))
    }

    /// How a provider's native conversation id becomes known for a new
    /// terminal session. Unknown providers cannot capture one.
    pub(crate) fn terminal_capture(&self, provider: &str) -> TerminalCapture {
        self.adapter(provider)
            .map(|adapter| adapter.terminal_capture())
            .unwrap_or(TerminalCapture::None)
    }

    pub(crate) fn prepare_terminal(
        &self,
        provider: &str,
        cwd: &str,
    ) -> Result<Option<String>, ProviderError> {
        self.adapter(provider)?.prepare_terminal(cwd)
    }

    pub(crate) fn prepare_pi_terminal_fork(&self, cwd: &str, source_id: &str) -> Result<String, ProviderError> {
        let _decision = crate::environment::provider_decision();
        self.adapter("pi")?;
        pi::prepare_terminal_fork(cwd, source_id)
    }

    pub(crate) fn preflight_terminal_resume(
        &self,
        provider: &str,
        cwd: &str,
        native_id: &str,
    ) -> Result<(), ProviderError> {
        self.adapter(provider)?
            .preflight_terminal_resume(cwd, native_id)
    }

    pub(crate) fn subagent_transcript(
        &self,
        provider: &str,
        session: &NativeSessionRef,
        info: &Value,
    ) -> Result<Vec<Value>, ProviderError> {
        self.adapter(provider)?.subagent_transcript(session, info)
    }

    fn worker_handle(&self, session_id: &str) -> Result<SharedChat, ProviderError> {
        // Clone the handle under the registry, then wait for the worker with the
        // registry released (see the `chats` lock order).
        let worker = {
            let chats = self
                .chats
                .lock()
                .map_err(|_| ProviderError::new("provider_internal", "provider chat lock poisoned"))?;
            chats
                .get(session_id)
                .and_then(|slot| slot.worker.clone())
                .ok_or_else(|| {
                    ProviderError::new(
                        "chat_not_open",
                        format!("no provider Chat worker is open for session {session_id}"),
                    )
                })?
        };
        if worker_is_alive(&worker) {
            return Ok(worker);
        }
        let mut guard = worker.try_lock().map_err(|_| ProviderError::new("chat_busy", "Chat retirement is still in progress"))?;
        self.persist_retirement(guard.as_mut())?;
        drop(guard);
        // Retire only the worker this call saw; a replacement owns the slot now.
        let mut chats = self
            .chats
            .lock()
            .map_err(|_| ProviderError::new("provider_internal", "provider chat lock poisoned"))?;
        if let Some(slot) = chats.get_mut(session_id) {
            if slot.worker.as_ref().is_some_and(|current| Arc::ptr_eq(current, &worker)) {
                let retired = slot.mark_disconnected();
                let state = slot.wire(session_id, "unknown", None);
                drop(chats);
                self.connect_wait.notify_all();
                self.emit_connection(session_id, state);
                drop(retired);
            }
        }
        Err(ProviderError::new(
            "provider_disconnected",
            format!("provider Chat worker for session {session_id} is no longer alive"),
        ))
    }

    fn chat<T>(
        &self,
        session_id: &str,
        call: impl FnOnce(&mut dyn ChatSession) -> Result<T, ProviderError>,
    ) -> Result<T, ProviderError> {
        // `worker_handle` returns with the registry released: a slow provider
        // call only blocks its own Chat worker, never the registry.
        let chat = self.worker_handle(session_id)?;
        let lock_timer = crate::send_trace::Timer::start();
        crate::send_trace::emit(crate::send_trace::Event::new("provider.worker_lock.begin")
            .method("chat.send"));
        let mut chat = match chat.lock() {
            Ok(chat) => chat,
            Err(_) => {
                crate::send_trace::emit(crate::send_trace::Event::new("provider.worker_lock.end")
                    .method("chat.send").outcome("error")
                    .duration_us(lock_timer.elapsed_us()));
                return Err(ProviderError::new("provider_internal", "session worker lock poisoned"));
            }
        };
        crate::send_trace::emit(crate::send_trace::Event::new("provider.worker_lock.end")
            .method("chat.send").outcome("ok")
            .duration_us(lock_timer.elapsed_us()));
        call(chat.as_mut())
    }

    /// A path that can feed a native turn. The Stop fence is read after the
    /// worker lock is taken, so a send that waited behind a Stop cannot start
    /// work that the Stop is already killing (F02).
    fn chat_feed_turn<T>(
        &self,
        session_id: &str,
        call: impl FnOnce(&mut dyn ChatSession) -> Result<T, ProviderError>,
    ) -> Result<T, ProviderError> {
        let stopping = self.chats.lock().ok().map(|chats| {
            chats.get(session_id).map(|slot| Arc::clone(&slot.stopping))
        }).flatten();
        self.chat(session_id, |chat| {
            if stopping.as_ref().is_some_and(|stopping| stopping.load(Ordering::Acquire)) {
                return Err(ProviderError::new(
                    "provider_disconnected",
                    "The Chat was stopped before this action reached it. / 在动作送达前聊天已被停止。",
                ));
            }
            call(chat)
        })
    }

    pub(crate) fn chat_plan_response_recording(
        &self,
        request: PlanResponseRequest<'_>,
        record: impl FnOnce(&str) -> Result<(), ProviderError>,
    ) -> Result<(Option<Value>, Option<Value>), ProviderError> {
        let PlanResponseRequest { session_id, turn_id, approval_id, response, operation_id, implementation_id } = request;
        self.chat_feed_turn(session_id, |chat| {
            let prompt = chat.plan_response(turn_id, approval_id, response, operation_id)?;
            let receipt = chat.plan_response_receipt();
            let Some(prompt) = prompt else { return Ok((None, receipt)); };
            // Option transition, durable user record and dispatch share the
            // worker lock, so a queue send cannot consume the approved plan.
            chat.validate_send(&prompt)?;
            record(&prompt)?;
            chat.send(&prompt, implementation_id).map(|result| (Some(result), receipt))
        })
    }

    pub fn chat_is_open(&self, session_id: &str) -> bool {
        self.worker_handle(session_id).is_ok()
    }

    /// Pure registry/cached-capability lookup: never probes or starts a reader.
    pub(crate) fn history_reader_available(&self, provider: &str) -> bool {
        if !self
            .adapters
            .read()
            .is_ok_and(|adapters| adapters.contains_key(provider))
        {
            return false;
        }
        if let Some(available) = self.capability_cache.lock().ok().and_then(|cache| {
            cache.values.as_ref().and_then(|(_, values)| {
                values
                    .iter()
                    .find(|value| value["id"] == provider)
                    .and_then(|value| value["history"].as_bool())
            })
        }) {
            return available;
        }
        // ACP load support is learned by the existing capability probe, not by
        // opening a worker from a snapshot. Its reader checks load again on use.
        matches!(provider, "codex" | "claude" | "opencode" | "grok")
    }

    /// Uses the existing replacement/projection fence for a short DB callback.
    /// No worker lock, provider I/O or registry reentry is allowed in `read`.
    pub(crate) fn with_chat_repair_state<T>(
        &self,
        session_id: &str,
        read: impl FnOnce(crate::chat_repair::RepairWorkerState) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let chats = self
            .chats
            .lock()
            .map_err(|_| anyhow::anyhow!("provider_internal"))?;
        let state = chats
            .get(session_id)
            .map(ChatSlot::repair_state)
            .unwrap_or_default();
        read(state)
    }

    pub(crate) fn commit_chat_history_refresh(
        &self,
        session_id: &str,
        expected: &crate::chat_repair::RepairWorkerState,
        commit: impl FnOnce(bool) -> anyhow::Result<(Value, bool)>,
    ) -> anyhow::Result<Value> {
        let mut chats = self.chats.lock().map_err(|_| anyhow::anyhow!("provider_internal"))?;
        let slot = chats.get_mut(session_id);
        let current = slot.as_deref().map(ChatSlot::repair_state).unwrap_or_default();
        let (result, changed) = commit(&current == expected)?;
        if changed && current.registered {
            if let Some(slot) = slot {
                slot.history_reopen_pending = true;
            }
        }
        Ok(result)
    }

    pub(crate) fn chat_history_reopen_pending(&self, session_id: &str) -> anyhow::Result<bool> {
        let chats = self.chats.lock().map_err(|_| anyhow::anyhow!("provider_internal"))?;
        Ok(chats.get(session_id).is_some_and(|slot| slot.history_reopen_pending))
    }

    pub(crate) fn clear_chat_history_reopen(&self, session_id: &str) -> anyhow::Result<()> {
        let mut chats = self.chats.lock().map_err(|_| anyhow::anyhow!("provider_internal"))?;
        if let Some(slot) = chats.get_mut(session_id) {
            slot.history_reopen_pending = false;
        }
        Ok(())
    }

    pub(crate) fn finished_chat_history(
        &self,
        provider: &str,
        native_id: &str,
    ) -> Result<NativeChatHistory, ProviderError> {
        if native_id.trim().is_empty() {
            return Err(ProviderError::new(
                "invalid_native_id",
                "native session id is required",
            ));
        }
        self.adapter(provider)?.finished_chat_history(native_id)
    }

    pub(crate) fn registered_chat_sessions(&self) -> Vec<String> {
        self.chats
            .lock()
            .map(|chats| {
                chats
                    .iter()
                    .filter(|(_, slot)| slot.worker.is_some())
                    .map(|(id, _)| id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A finished chat still running a provider background task must not be
    /// released: the kill would end that task.
    pub(crate) fn chat_has_running_background_task(
        &self,
        session_id: &str,
    ) -> Result<bool, ProviderError> {
        let tasks = self.chat_background_tasks(session_id)?;
        Ok(tasks
            .get("tasks")
            .and_then(Value::as_array)
            .is_some_and(|tasks| {
                tasks
                    .iter()
                    .any(|task| task.get("status").and_then(Value::as_str) == Some("running"))
            }))
    }

    /// Pids owned by a live Chat worker, read with `try_lock`: a busy worker
    /// never stalls Running agents. `true` means it was busy, so the ids are
    /// the last successful read (possibly empty).
    pub(crate) fn chat_process_ids(&self, session_id: &str) -> (Vec<u32>, bool) {
        let worker = self
            .chats
            .lock()
            .ok()
            .and_then(|chats| chats.get(session_id).and_then(|slot| slot.worker.clone()));
        let Some(worker) = worker else {
            if let Ok(mut cached) = self.process_ids.lock() {
                cached.remove(session_id);
            }
            return (Vec::new(), false);
        };
        let result = match worker.try_lock() {
            Ok(chat) => {
                let ids = chat.process_ids();
                if let Ok(mut cached) = self.process_ids.lock() {
                    if ids.is_empty() {
                        cached.remove(session_id);
                    } else {
                        cached.insert(session_id.to_owned(), ids.clone());
                    }
                }
                (ids, false)
            }
            Err(_) => (
                self.process_ids
                    .lock()
                    .ok()
                    .and_then(|cached| cached.get(session_id).cloned())
                    .unwrap_or_default(),
                true,
            ),
        };
        result
    }

    /// Snapshot only: no provider I/O or native worker lock. Preview grants use
    /// the same open token as projection to fence stopped/replaced workers.
    pub(crate) fn preview_worker_token(&self, session_id: &str) -> Option<String> {
        let chats=self.chats.lock().ok()?;
        let slot=chats.get(session_id)?;
        if !slot.connecting&&slot.worker.is_none(){return None}
        slot.pending_worker_token.clone().or_else(|| slot.worker_token.clone())
    }
    /// Browser calls may be admitted by the reserved startup generation, but
    /// data is released only to an installed current worker. A pending
    /// replacement immediately invalidates its predecessor's browser token.
    pub(crate) fn browser_generation_is_current(
        &self,
        session_id: &str,
        generation: &str,
        allow_reserved: bool,
    ) -> bool {
        let Ok(chats) = self.chats.lock() else { return false; };
        let Some(slot) = chats.get(session_id) else { return false; };
        Self::browser_generation_matches(slot, generation, allow_reserved)
    }
    fn browser_generation_matches(slot: &ChatSlot, generation: &str, allow_reserved: bool) -> bool {
        if !slot.connecting && slot.worker.is_none() { return false; }
        match slot.pending_worker_token.as_deref() {
            Some(pending) => allow_reserved && slot.connecting && pending == generation,
            None => (allow_reserved || slot.worker.is_some())
                && slot.worker_token.as_deref() == Some(generation),
        }
    }
    /// Holds the chat registry fence while the caller verifies that an MCP
    /// grant still belongs to the current worker. The callback may use the
    /// database, but must not reenter `Providers` or perform provider I/O.
    pub(crate) fn with_current_preview_generation<T>(
        &self,
        session_id: &str,
        generation: &str,
        callback: impl FnOnce() -> T,
    ) -> Option<T> {
        let chats = self.chats.lock().ok()?;
        let slot = chats.get(session_id)?;
        (slot.connecting || slot.worker.is_some())
            .then_some(())
            .filter(|_| slot.worker_token.as_deref() == Some(generation))
            .map(|_| callback())
    }
    #[cfg(test)]
    pub(crate) fn preview_test_worker(&self,session_id:&str,token:Option<&str>) {
        let mut chats=self.chats.lock().unwrap();let slot=chats.entry(session_id.into()).or_insert_with(ChatSlot::new);slot.worker_token=token.map(str::to_owned);slot.connecting=token.is_some();
    }

    pub(crate) fn chat_send_recording(
        &self,
        session_id: &str,
        text: &str,
        images: &[String],
        operation_id: &str,
        record: impl FnOnce() -> Result<(), ProviderError>,
    ) -> Result<Value, ProviderError> {
        if text.trim().is_empty() && images.is_empty() {
            return Err(ProviderError::new(
                "empty_message",
                "Chat message cannot be empty",
            ));
        }
        let _trace_context = crate::send_trace::Context::capture(None, Some(operation_id), Some(session_id))
            .map(crate::send_trace::Context::enter);
        // Serialize validation, persistence and dispatch with other writes to
        // this worker. A rejected local command must not become the UI's most
        // recent turn or complete the active reply's streaming parts.
        let result = self.chat_feed_turn(session_id, |chat| {
            chat.validate_send(text)?;
            chat.validate_send_with_images(text, images)?;
            let record_timer = crate::send_trace::Timer::start();
            crate::send_trace::emit(crate::send_trace::Event::new("persistence.record.begin")
                .method("chat.send"));
            let recorded = record();
            crate::send_trace::emit(crate::send_trace::Event::new("persistence.record.end")
                .method("chat.send")
                .outcome(if recorded.is_ok() { "ok" } else { "error" })
                .duration_us(record_timer.elapsed_us()));
            recorded?;
            let handoff_timer = crate::send_trace::Timer::start();
            crate::send_trace::emit(crate::send_trace::Event::new("provider.handoff.begin")
                .method("chat.send"));
            let sent = chat.send_with_images(text, images, operation_id);
            crate::send_trace::emit(crate::send_trace::Event::new("provider.handoff.end")
                .method("chat.send")
                .outcome(if sent.is_ok() { "ok" } else { "error" })
                .duration_us(handoff_timer.elapsed_us()));
            sent
        });
        match result {
            Err(error) if error.code == "provider_disconnected" => {
                let _ = self.chat_stop(session_id);
                Err(error)
            }
            other => other,
        }
    }

    /// Same lock and validate-then-record order as `chat_send_recording`. The
    /// provider call is `steer`, which must not start a new turn.
    pub(crate) fn chat_steer_recording(
        &self,
        session_id: &str,
        turn_id: &str,
        text: &str,
        images: &[String],
        operation_id: &str,
        record: impl FnOnce() -> Result<(), ProviderError>,
    ) -> Result<Value, ProviderError> {
        if text.trim().is_empty() && images.is_empty() {
            return Err(ProviderError::new(
                "empty_message",
                "Chat message cannot be empty",
            ));
        }
        let result = self.chat_feed_turn(session_id, |chat| {
            chat.validate_steer(text, images)?;
            chat.steer_turn_ready(turn_id)?;
            record()?;
            chat.steer(turn_id, text, images, operation_id)
        });
        match result {
            Err(error) if error.code == "provider_disconnected" => {
                let _ = self.chat_stop(session_id);
                Err(error)
            }
            other => other,
        }
    }

    /// A provider-reported internal session close (e.g. the Claude SDK query
    /// ended while its host process is still alive). Invalidates the current
    /// worker only when that worker no longer reports itself alive, so a late
    /// close from a replaced generation can never tear down a healthy worker.
    #[cfg(test)]
    pub(crate) fn note_session_closed(&self, session_id: &str) {
        self.note_session_closed_scoped(session_id, None);
    }

    pub(crate) fn note_session_closed_scoped(&self, session_id: &str, worker_token: Option<&str>) {
        let worker = {
            let chats = match self.chats.lock() {
                Ok(chats) => chats,
                Err(_) => return,
            };
            let Some(slot) = chats.get(session_id) else {
                return;
            };
            if worker_token.is_some() && slot.worker_token.as_deref() != worker_token {
                return;
            }
            let Some(worker) = slot.worker.clone() else { return; };
            worker
        };
        // Liveness is read with the registry released (see the `chats` lock order).
        if worker_is_alive(&worker) {
            return;
        }
        let Ok(mut guard) = worker.try_lock() else { return; };
        if let Err(error) = self.persist_retirement(guard.as_mut()) {
            eprintln!("held transcript persistence failed for {session_id}: {error}");
            return;
        }
        drop(guard);
        let mut chats = match self.chats.lock() {
            Ok(chats) => chats,
            Err(_) => return,
        };
        let Some(slot) = chats.get_mut(session_id) else {
            return;
        };
        // A replacement worker or a fresh token owns the slot now.
        if !slot.worker.as_ref().is_some_and(|current| Arc::ptr_eq(current, &worker)) {
            return;
        }
        if worker_token.is_some() && slot.worker_token.as_deref() != worker_token {
            return;
        }
        let retired = slot.mark_disconnected();
        let state = slot.wire(session_id, "unknown", None);
        drop(chats);
        self.connect_wait.notify_all();
        self.emit_connection(session_id, state);
        drop(retired);
    }

    /// Projection and connection replacement share this short registry fence.
    /// The callback may access the DB, but must never call a provider or reenter
    /// Providers. No provider I/O is performed while holding this guard.
    pub(crate) fn with_current_event<T>(
        &self,
        event: &ProviderEvent,
        project: impl FnOnce() -> T,
    ) -> Option<T> {
        let chats = self.chats.lock().ok()?;
        let slot = chats.get(&event.session_id);
        let current = if event.provider == "runtime" && event.kind == "chat.connection" {
            slot.is_some_and(|slot| {
                event
                    .data
                    .get("connectionGeneration")
                    .and_then(Value::as_u64)
                    == Some(slot.generation)
            })
        } else if let Some(token) = event.worker_token.as_deref() {
            slot.is_some_and(|slot| slot.worker_token.as_deref() == Some(token))
        } else {
            !slot.is_some_and(|slot| slot.requires_scoped_events)
        };
        current.then(project)
    }

    fn emit_connection(&self, session_id: &str, mut data: Value) {
        data["sessionId"] = json!(session_id);
        let native_id = data
            .get("nativeId")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        emit(
            &self.events,
            "runtime",
            session_id,
            native_id.as_deref(),
            None,
            "chat.connection",
            data,
        );
    }

    fn connection_error_value(error: &ProviderError) -> Value {
        let category = match error.code.as_str() {
            "provider_unavailable" => {
                if error.message.to_ascii_lowercase().contains("not found")
                    || error.message.to_ascii_lowercase().contains("install")
                {
                    "install"
                } else {
                    "provider"
                }
            }
            "unauthenticated" | "auth_required" => "auth",
            "cwd_missing" | "cwd_required" | "cwd_missing_choose_relocation" => "cwd",
            "resume_unsupported" | "native_resume_failed" | "invalid_native_id" => "provider",
            "provider_disconnected" => "runtime",
            "lease_held" | "stale_lease" | "lease_missing" => "control",
            _ => "provider",
        };
        let retryable = !matches!(category, "install" | "auth");
        let mut value = json!({
            "code": error.code,
            "message": error.message,
            "retryable": retryable,
            "category": category
        });
        if let Some(permission_restore) = error
            .details
            .as_ref()
            .and_then(|details| details.get("permissionRestore"))
        {
            value["permissionRestore"] = permission_restore.clone();
        }
        value
    }
}

impl Default for Providers {
    fn default() -> Self {
        Self::new()
    }
}

impl Providers {
    fn finish_chat_open_attempt(
        &self,
        session_id: &str,
        attempt: ChatOpenAttempt,
        before_accept: impl FnOnce(Option<&str>) -> Result<bool, ProviderError>,
    ) -> Result<Value, ProviderError> {
        let ChatOpenAttempt {
            generation,
            worker_token,
            resumed,
            opened,
        } = attempt;
        let mut chats = self
            .chats
            .lock()
            .map_err(|_| ProviderError::new("provider_internal", "provider chat lock poisoned"))?;
        let slot = chats
            .entry(session_id.to_owned())
            .or_insert_with(ChatSlot::new);
        if slot.generation != generation {
            drop(chats);
            self.connect_wait.notify_all();
            if let Ok(mut worker) = opened {
                let _ = worker.stop();
            }
            return Err(ProviderError::new(
                "chat_connect_superseded",
                "a newer Chat connection attempt replaced this one",
            ));
        }
        slot.connecting = false;
        let mut rejected_worker = None;
        let opened = opened.and_then(|worker| {
            if worker.is_alive() {
                Ok(worker)
            } else {
                rejected_worker = Some(worker);
                Err(ProviderError::new(
                    "provider_disconnected",
                    "provider Chat ended before the connection handoff",
                ))
            }
        });
        let result = match opened {
            Ok(worker) => {
                let native = worker.native_id();
                match before_accept(native.as_deref()) {
                    Ok(true) => {
                        // Recovery candidates use a fresh token which is not
                        // accepted until durable identity replacement commits.
                        slot.worker_token = Some(worker_token);
                        slot.pending_worker_token = None;
                        slot.phase = "ready";
                        slot.native_id = native.clone();
                        slot.error = None;
                        slot.failed_options = None;
                        slot.worker = Some(Arc::new(Mutex::new(worker)));
                        // A fresh worker is not stopping: a reconnect clears the
                        // fence the previous Stop raised.
                        slot.stopping = Arc::new(AtomicBool::new(false));
                        slot.revision = slot.revision.saturating_add(1);
                        Ok(json!({"nativeId": native, "status": "ready"}))
                    }
                    Ok(false) => {
                        rejected_worker = Some(worker);
                        Err(ProviderError::new(
                            "chat_connect_superseded",
                            "the Chat changed while its missing native thread was being recovered",
                        ))
                    }
                    Err(error) => {
                        rejected_worker = Some(worker);
                        Err(error)
                    }
                }
            }
            Err(error) => Err(error),
        };
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                let mut failed = error;
                if resumed
                    && !matches!(
                        failed.code.as_str(),
                        "native_resume_failed"
                            | "resume_unsupported"
                            | "invalid_native_id"
                            | "provider_unavailable"
                            | "unauthenticated"
                            | "auth_required"
                            | "cwd_missing"
                            | "cwd_required"
                            | "cwd_missing_choose_relocation"
                            | "chat_connect_superseded"
                            | "chat_permission_restore_failed"
                    )
                {
                    failed = ProviderError::new("native_resume_failed", failed.message.clone())
                        .with_details(json!({"cause": failed.code.clone()}));
                }
                slot.phase = "failed";
                slot.failed_options = failed.details.as_ref().and_then(|details| details.get("permissionOptions")).cloned().or_else(|| slot.failed_options.clone());
                slot.error = Some(Self::connection_error_value(&failed));
                slot.worker = None;
                slot.worker_token = None;
                slot.pending_worker_token = None;
                slot.revision = slot.revision.saturating_add(1);
                let state = slot.wire(session_id, "error", slot.error.clone());
                drop(chats);
                self.connect_wait.notify_all();
                self.emit_connection(session_id, state);
                if let Some(mut worker) = rejected_worker {
                    let _ = worker.stop();
                }
                return Err(failed);
            }
        };
        let state = slot.wire(session_id, "unknown", None);
        drop(chats);
        self.connect_wait.notify_all();
        self.emit_connection(session_id, state);
        Ok(result)
    }

    pub(crate) fn fork_session(
        &self,
        provider: &str,
        cwd: &str,
        native_id: &str,
        anchor: Option<&NativeForkAnchor>,
        is_latest: bool,
    ) -> Result<Option<String>, ProviderError> {
        if cwd.trim().is_empty() || native_id.trim().is_empty() {
            return Err(ProviderError::new("invalid_fork_request", "cwd and native session id are required"));
        }
        self.adapter(provider)?.fork_session(cwd, native_id, anchor, is_latest)
    }
}

impl Providers {
    pub(crate) fn chat_open_recovering_with_options(
        &self,
        session_id: &str,
        provider: &str,
        cwd: &str,
        native_id: Option<&str>,
        options: &Value,
        recover_missing: &dyn Fn(Option<&str>) -> Result<bool, ProviderError>,
    ) -> Result<Value, ProviderError> {
        let _decision = crate::environment::provider_decision();
        if session_id.trim().is_empty() || cwd.trim().is_empty() {
            return Err(ProviderError::new(
                "invalid_chat_request",
                "sessionId and cwd are required",
            ));
        }
        let adapter = self.adapter(provider)?.clone();
        // The resolver may read durable project state; never run it under the
        // Chat registry lock.
        let mut chats = self
            .chats
            .lock()
            .map_err(|_| ProviderError::new("provider_internal", "provider chat lock poisoned"))?;
        let mut waited = false;
        loop {
            // Liveness is read with the registry released: a worker inside a
            // provider call must not block the registry (see the `chats` order).
            let (existing_worker, native) = chats
                .get(session_id)
                .map(|slot| (slot.worker.clone(), slot.native_id.clone()))
                .unwrap_or_default();
            if let Some(worker) = existing_worker {
                drop(chats);
                let alive = worker_is_alive(&worker);
                chats = self
                    .chats
                    .lock()
                    .map_err(|_| ProviderError::new("provider_internal", "provider chat lock poisoned"))?;
                if alive {
                    return Ok(json!({"nativeId": native, "status": "ready"}));
                }
            }
            let slot = chats.get(session_id);
            if slot.is_some_and(|slot| slot.connecting) {
                waited = true;
                chats = self.connect_wait.wait(chats).map_err(|_| {
                    ProviderError::new("provider_internal", "provider chat lock poisoned")
                })?;
                continue;
            }
            if waited {
                let error = slot.and_then(|slot| {
                    slot.error.as_ref().and_then(|value| {
                        value.get("code").and_then(Value::as_str).map(|code| {
                            ProviderError::new(
                                code,
                                value
                                    .get("message")
                                    .and_then(Value::as_str)
                                    .unwrap_or("provider Chat failed to connect"),
                            )
                        })
                    })
                });
                return Err(error.unwrap_or_else(|| {
                    ProviderError::new("chat_not_open", "provider Chat failed to connect")
                }));
            }
            break;
        }
        let worker_token = uuid::Uuid::new_v4().to_string();
        if let Some(worker) = chats.get(session_id).and_then(|slot| slot.worker.clone()) {
            let mut worker = worker.try_lock().map_err(|_| ProviderError::new("chat_busy", "Chat retirement is still in progress"))?;
            self.persist_retirement(worker.as_mut())?;
        }
        let (generation, old_worker) = {
            let slot = chats
                .entry(session_id.to_owned())
                .or_insert_with(ChatSlot::new);
            slot.connecting = true;
            slot.phase = "connecting";
            slot.error = None;
            slot.stopping = Arc::new(AtomicBool::new(false));
            slot.worker_token = Some(worker_token.clone());
            slot.pending_worker_token = None;
            slot.requires_scoped_events = adapter.scopes_chat_events();
            slot.generation = slot.generation.saturating_add(1);
            slot.revision = slot.revision.saturating_add(1);
            (slot.generation, slot.worker.take())
        };
        let connecting = chats
            .get(session_id)
            .map(|slot| slot.wire(session_id, "unknown", None))
            .unwrap_or_else(|| json!({"sessionId":session_id,"phase":"connecting"}));
        drop(chats);
        self.emit_connection(session_id, connecting);
        drop(old_worker);

        // Resolved per open: reconnects rotate the session token.
        let tools = self.tool_server(session_id, provider);
        let requires_pi_allowlist = provider == "pi"
            && options.as_array().into_iter().flatten()
                .any(crate::delegation_authority::is_pi_delegate_allowlist);
        if requires_pi_allowlist {
            // A reconnect after runtime restart may be first to need provider
            // detection. Wait for the shared probe before deciding authority.
            let _ = self.capabilities();
        }
        let pi_read_only_tools = provider == "pi"
            && options.as_array().into_iter().flatten().any(|option| {
                option.get("id").and_then(Value::as_str) == Some("roundtable-tools")
                    && option.get("value").and_then(Value::as_str) == Some("read,grep,find,ls")
            })
            && self.pi_read_only_probe().supported;
        let opened = if requires_pi_allowlist && !pi_read_only_tools {
            Err(ProviderError::new(
                "chat_permission_restore_failed",
                "Pi could not enforce the read-only tool allowlist. Install Pi with --tools, --no-mcp and --no-extensions support, then refresh providers.",
            ))
        } else {
            self.project_trust(session_id, provider).and_then(|trust| {
                adapter.open_chat_with_startup_options(session_id, cwd, native_id, &worker_token, tools.as_ref(), &ChatStartupOptions { project_trust:trust.as_deref(), permissions:options, pi_read_only_tools })
            })
        };
        if native_id.is_some()
            && opened
                .as_ref()
                .err()
                .is_some_and(|error| error.code == "native_thread_missing")
        {
            let eligibility = {
                let mut chats = self.chats.lock().map_err(|_| {
                    ProviderError::new("provider_internal", "provider chat lock poisoned")
                })?;
                let slot = chats
                    .entry(session_id.to_owned())
                    .or_insert_with(ChatSlot::new);
                if slot.generation != generation {
                    drop(chats);
                    self.connect_wait.notify_all();
                    return Err(ProviderError::new(
                        "chat_connect_superseded",
                        "a newer Chat connection attempt replaced this one",
                    ));
                }
                // Fence every event from the failed process before consulting
                // durable state. The replacement gets another token below.
                slot.worker_token = None;
                recover_missing(None)
            };
            match eligibility {
                Ok(true) => {
                    let recovery_token = uuid::Uuid::new_v4().to_string();
                    {
                        let mut chats = self.chats.lock().map_err(|_| {
                            ProviderError::new(
                                "provider_internal",
                                "provider chat lock poisoned",
                            )
                        })?;
                        let slot = chats
                            .entry(session_id.to_owned())
                            .or_insert_with(ChatSlot::new);
                        if slot.generation != generation {
                            drop(chats);
                            self.connect_wait.notify_all();
                            return Err(ProviderError::new(
                                "chat_connect_superseded",
                                "a newer Chat connection attempt replaced this one",
                            ));
                        }
                        // Tool grants need the candidate identity before its
                        // process starts, while event projection must continue
                        // to reject that identity until the DB swap commits.
                        slot.pending_worker_token = Some(recovery_token.clone());
                    }
                    let recovery_tools = self.tool_server(session_id, provider);
                    let recovered = self.project_trust(session_id, provider).and_then(|trust| {
                        adapter.open_chat_with_startup_options(
                            session_id,
                            cwd,
                            None,
                            &recovery_token,
                            recovery_tools.as_ref(),
                            &ChatStartupOptions { project_trust:trust.as_deref(), permissions:options, pi_read_only_tools },
                        )
                    });
                    return self.finish_chat_open_attempt(
                        session_id,
                        ChatOpenAttempt {
                            generation,
                            worker_token: recovery_token,
                            resumed: true,
                            opened: recovered,
                        },
                        |replacement| {
                            let replacement = replacement.ok_or_else(|| {
                                ProviderError::new(
                                    "provider_protocol",
                                    "provider recovery returned no native session id",
                                )
                            })?;
                            recover_missing(Some(replacement))
                        },
                    );
                }
                Ok(false) => {}
                Err(error) => {
                    return self.finish_chat_open_attempt(
                        session_id,
                        ChatOpenAttempt {
                            generation,
                            worker_token,
                            resumed: true,
                            opened: Err(error),
                        },
                        |_| Ok(true),
                    );
                }
            }
        }
        self.finish_chat_open_attempt(
            session_id,
            ChatOpenAttempt {
                generation,
                worker_token,
                resumed: native_id.is_some(),
                opened,
            },
            |_| Ok(true),
        )
    }

}

impl ProviderRuntime for Providers {
    fn capabilities(&self) -> Vec<Value> {
        let generation = self.capability_cache.lock().map(|cache| cache.generation).unwrap_or(0);
        let values = self.capability_snapshot();
        if !values.is_empty() { return values; }
        // Admission/delegation callers still require confirmed capabilities.
        // Wait for the shared job, rather than starting another probe.
        self.confirmed_capabilities(generation)
    }

    fn terminal_command(
        &self,
        provider: &str,
        resume_id: Option<&str>,
        assign_id: Option<&str>,
    ) -> Result<Value, ProviderError> {
        let _decision = crate::environment::provider_decision();
        if resume_id.is_some() && assign_id.is_some() {
            return Err(ProviderError::new(
                "provider_internal",
                "resume and pre-assigned identities are mutually exclusive",
            ));
        }
        serde_json::to_value(
            self.adapter(provider)?
                .terminal_command(resume_id, assign_id)?,
        )
        .map_err(|error| ProviderError::new("provider_internal", error.to_string()))
    }

    fn history_list(
        &self,
        provider: &str,
        cursor: Option<&str>,
        limit: u32,
        cwd: Option<&str>,
    ) -> Result<Value, ProviderError> {
        self.adapter(provider)?
            .history_list(cursor, limit.clamp(1, 100), cwd)
    }

    fn history_read(&self, provider: &str, native_id: &str) -> Result<Value, ProviderError> {
        if native_id.trim().is_empty() {
            return Err(ProviderError::new(
                "invalid_native_id",
                "native session id is required",
            ));
        }
        self.adapter(provider)?.history_read(native_id)
    }

    fn chat_open_recovering(
        &self,
        session_id: &str,
        provider: &str,
        cwd: &str,
        native_id: Option<&str>,
        recover_missing: &dyn Fn(Option<&str>) -> Result<bool, ProviderError>,
    ) -> Result<Value, ProviderError> {
        self.chat_open_recovering_with_options(session_id, provider, cwd, native_id, &json!([]), recover_missing)
    }

    fn chat_open(
        &self,
        session_id: &str,
        provider: &str,
        cwd: &str,
        native_id: Option<&str>,
    ) -> Result<Value, ProviderError> {
        self.chat_open_recovering(session_id, provider, cwd, native_id, &|_| Ok(false))
    }

    fn chat_send(
        &self,
        session_id: &str,
        text: &str,
        operation_id: &str,
    ) -> Result<Value, ProviderError> {
        self.chat_send_recording(session_id, text, &[], operation_id, || Ok(()))
    }

    fn chat_cancel(&self, session_id: &str, turn_id: &str) -> Result<(), ProviderError> {
        self.chat(session_id, |chat| chat.cancel(turn_id))
    }

    fn chat_approve(
        &self,
        session_id: &str,
        turn_id: &str,
        approval_id: &str,
        choice_id: &str,
        operation_id: &str,
    ) -> Result<(), ProviderError> {
        self.chat_feed_turn(session_id, |chat| {
            chat.approve(turn_id, approval_id, choice_id, operation_id)
        })
    }

    fn chat_answer(
        &self,
        session_id: &str,
        turn_id: &str,
        approval_id: &str,
        response: &Value,
        operation_id: &str,
    ) -> Result<(), ProviderError> {
        self.chat_feed_turn(session_id, |chat| chat.answer(turn_id, approval_id, response, operation_id))
    }

    fn chat_stop(&self, session_id: &str) -> Result<(), ProviderError> {
        // Clone the handle under the registry; the worker wait below happens
        // with the registry released (see the `chats` lock order).
        let (worker, stopping) = {
            let chats = self
                .chats
                .lock()
                .map_err(|_| ProviderError::new("provider_internal", "provider chat lock poisoned"))?;
            // Stopping a durable Chat session before its explicit `chat.connect`
            // starts is a valid lifecycle transition. Treat an absent worker slot
            // as already stopped so the database can move `starting` to `exited`.
            let Some(slot) = chats.get(session_id) else {
                return Ok(());
            };
            (slot.worker.clone(), Arc::clone(&slot.stopping))
        };
        if let Some(worker) = &worker {
            let mut guard = worker.lock().map_err(|_| ProviderError::new("provider_internal", "session worker lock poisoned"))?;
            self.persist_retirement(guard.as_mut())?;
            // F02: this worker is retired from here on. Raise the fence inside
            // the lock section that persisted the retirement, so a send that
            // was blocked on this worker cannot start a turn that `stop()` is
            // about to kill, and no registry lock is taken while waiting.
            stopping.store(true, Ordering::Release);
        }
        let mut chats = self
            .chats
            .lock()
            .map_err(|_| ProviderError::new("provider_internal", "provider chat lock poisoned"))?;
        let Some(slot) = chats.get_mut(session_id) else { return Ok(()); };
        // Confirm that this is still the same worker before committing held
        // items and invalidating its token; a replacement owns the slot otherwise.
        if let Some(worker) = &worker {
            if !slot.worker.as_ref().is_some_and(|current| Arc::ptr_eq(current, worker)) { return Ok(()); }
        }
        // An explicit stop invalidates even notifications queued by a worker
        // whose startup has not returned. Natural EOF keeps its token until
        // replacement so already-queued final error/expiry events can settle.
        slot.worker_token = None;
        let _ = slot.mark_disconnected();
        let state = slot.wire(session_id, "unknown", None);
        drop(chats);
        self.connect_wait.notify_all();
        self.emit_connection(session_id, state);
        let Some(worker) = worker else { return Ok(()) };
        let mut guard = worker
            .lock()
            .map_err(|_| ProviderError::new("provider_internal", "session worker lock poisoned"))?;
        guard.stop()
    }

    fn chat_read_only_command(&self, session_id: &str, text: &str) -> Result<Value, ProviderError> {
        self.chat(session_id, |chat| {
            chat.read_only_command(text).unwrap_or_else(|| {
                Err(ProviderError::new("not_read_only", "This command is not answered outside a turn"))
            })
        })
    }

    fn chat_options(&self, session_id: &str) -> Result<Value, ProviderError> {
        let failed = self.chats.lock().ok().and_then(|chats| chats.get(session_id).and_then(|slot| {
            if slot.phase != "failed" || slot.error.as_ref().and_then(|error| error.get("code")).and_then(Value::as_str) != Some("chat_permission_restore_failed") { return None; }
            slot.failed_options.clone().map(|mut state| {
                state["loadState"] = json!("error");
                if let Some(error) = &slot.error { state["error"] = json!({"code":error["code"],"message":error["message"]}); }
                normalize_chat_ui(state)
            })
        }));
        if let Some(state) = failed { return Ok(state); }
        match self.chat(session_id, |chat| {
            let cached = chat.ui_state();
            let _ = chat.refresh_ui_options();
            Ok(cached)
        }) {
            Ok(value) => Ok(normalize_chat_ui(value)),
            Err(error) if error.code == "chat_not_open" => Ok(json!({
                "options":[],
                "commands":[],
                "loadState":"unknown",
                "error":{"code":error.code,"message":error.message}
            })),
            Err(error) => Ok(json!({
                "options":[],
                "commands":[],
                "loadState":"error",
                "error":{"code":error.code,"message":error.message}
            })),
        }
    }

    fn chat_background_tasks(&self, session_id: &str) -> Result<Value, ProviderError> {
        let tasks = self.chat(session_id, |chat| chat.background_tasks())?;
        Ok(json!({"tasks":tasks}))
    }

    fn chat_background_task_stop(
        &self,
        session_id: &str,
        task_id: &str,
    ) -> Result<bool, ProviderError> {
        if task_id.trim().is_empty() {
            return Err(ProviderError::new(
                "background_task_invalid",
                "Background task id is required",
            ));
        }
        self.chat(session_id, |chat| chat.stop_background_task(task_id))
    }

    fn chat_connection(&self, session_id: &str) -> Value {
        let (worker, state) = {
            let mut chats = match self.chats.lock() {
                Ok(chats) => chats,
                Err(_) => {
                    return json!({
                        "sessionId":session_id,
                        "connectionGeneration":0,
                        "revision":0,
                        "phase":"unavailable",
                        "optionsLoadState":"unknown"
                    })
                }
            };
            match chats.get_mut(session_id) {
                Some(slot) => (slot.worker.clone(), slot.wire(session_id, "unknown", None)),
                None => {
                    return json!({
                        "sessionId":session_id,
                        "connectionGeneration":0,
                        "revision":0,
                        "phase":"disconnected",
                        "optionsLoadState":"unknown"
                    })
                }
            }
        };
        let Some(worker) = worker else { return state; };
        // Liveness is read with the registry released (see the `chats` lock order).
        if worker_is_alive(&worker) {
            return state;
        }
        let Ok(mut guard) = worker.try_lock() else { return state; };
        if let Err(error) = self.persist_retirement(guard.as_mut()) {
            drop(guard);
            let mut failed = state;
            failed["optionsLoadState"] = json!("error");
            failed["optionsError"] = json!({"code":error.code,"message":error.message});
            return failed;
        }
        drop(guard);
        let mut chats = match self.chats.lock() {
            Ok(chats) => chats,
            Err(_) => return state,
        };
        let Some(slot) = chats.get_mut(session_id) else { return state; };
        // Retire only the worker this read saw; a replacement owns the slot now.
        if !slot.worker.as_ref().is_some_and(|current| Arc::ptr_eq(current, &worker)) {
            return slot.wire(session_id, "unknown", None);
        }
        let retired = slot.mark_disconnected();
        let state = slot.wire(session_id, "unknown", None);
        drop(chats);
        self.connect_wait.notify_all();
        self.emit_connection(session_id, state.clone());
        drop(retired);
        state
    }

    fn chat_set_option(
        &self,
        session_id: &str,
        option_id: &str,
        value: &str,
    ) -> Result<Value, ProviderError> {
        self.chat(session_id, |chat| chat.set_option(option_id, value))
    }

    fn subscribe(&self) -> broadcast::Receiver<ProviderEvent> {
        self.events.subscribe()
    }
}

impl Drop for Providers {
    fn drop(&mut self) {
        if let Ok(chats) = self.chats.get_mut() {
            for slot in chats.values_mut() {
                if let Some(worker) = slot.worker.take() {
                    if let Ok(mut worker) = worker.lock() {
                        let _ = worker.stop();
                    }
                }
            }
        }
    }
}

/// Event destination bound once to a worker generation. Cloning this for an
/// asynchronous callback cannot accidentally adopt a replacement worker token.
#[derive(Clone)]
pub(crate) struct ScopedProviderEvents {
    events: ProviderEventSender,
    worker_token: String,
}

impl ScopedProviderEvents {
    pub(crate) fn new(events: ProviderEventSender, worker_token: &str) -> Self {
        Self {
            events,
            worker_token: worker_token.to_owned(),
        }
    }
}

pub(crate) fn emit_bound(
    events: &ScopedProviderEvents,
    provider: &str,
    session_id: &str,
    native_id: Option<&str>,
    turn_id: Option<&str>,
    kind: &str,
    data: Value,
) {
    emit_scoped(
        &events.events,
        provider,
        session_id,
        native_id,
        turn_id,
        kind,
        data,
        Some(&events.worker_token),
    );
}

pub(crate) fn emit(
    events: &ProviderEventSender,
    provider: &str,
    session_id: &str,
    native_id: Option<&str>,
    turn_id: Option<&str>,
    kind: &str,
    data: Value,
) {
    emit_scoped(
        events, provider, session_id, native_id, turn_id, kind, data, None,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_scoped(
    events: &ProviderEventSender,
    provider: &str,
    session_id: &str,
    native_id: Option<&str>,
    turn_id: Option<&str>,
    kind: &str,
    mut data: Value,
    worker_token: Option<&str>,
) {
    if kind == "chat.context" {
        if let Some(usage) = data.get_mut("usage").and_then(Value::as_object_mut) {
            usage.insert("updatedAt".into(), json!(chrono::Utc::now().to_rfc3339()));
        }
    }
    let _ = events.send(ProviderEvent {
        provider: provider.to_owned(),
        session_id: session_id.to_owned(),
        native_id: native_id.map(ToOwned::to_owned),
        turn_id: turn_id.map(ToOwned::to_owned),
        kind: kind.to_owned(),
        data,
        worker_token: worker_token.map(ToOwned::to_owned),
    });
}

#[cfg(test)]
mod registry_cleanup_tests {
    use super::*;
    use std::sync::{mpsc, Weak};

    #[test]
    fn context_emission_populates_timestamp_before_projection() {
        let (sender, mut receiver) = crate::provider_events::tap_channel(8);
        emit_scoped(&sender, "pi", "s", None, None, "chat.context", json!({"usage":{"totalTokens":5}}), Some("worker"));
        let snapshot = receiver.try_recv().unwrap();
        chrono::DateTime::parse_from_rfc3339(snapshot.data["usage"]["updatedAt"].as_str().unwrap()).unwrap();
        assert_eq!(snapshot.data["usage"]["totalTokens"], 5);
        assert_eq!(snapshot.worker_token.as_deref(), Some("worker"));
    }

    #[test]
    fn normalize_chat_ui_preserves_the_existing_default_load_state_rules() {
        assert_eq!(normalize_chat_ui(json!({}))["loadState"], "empty");
        assert_eq!(
            normalize_chat_ui(json!({"options":[{"id":"model"}]}))["loadState"],
            "ready"
        );
        assert_eq!(
            normalize_chat_ui(json!({"options":[],"loadState":"loading"}))["loadState"],
            "loading"
        );
        assert_eq!(normalize_chat_ui(json!({}))["inputCapabilities"], json!({}));
    }

    #[test]
    fn normalize_chat_ui_rejects_invalid_collection_types_and_preserves_explicit_state() {
        let normalized = normalize_chat_ui(json!({
            "options": {"not":"an array"},
            "commands": "not an array",
            "inputCapabilities": [],
            "loadState": "error",
            "error": {"code":"options_failed","message":"Options failed"}
        }));
        assert_eq!(normalized["options"], json!([]));
        assert_eq!(normalized["commands"], json!([]));
        assert_eq!(normalized["inputCapabilities"], json!({}));
        assert_eq!(normalized["loadState"], "error");
        assert_eq!(normalized["error"]["code"], "options_failed");
    }

    #[test]
    fn normalize_chat_ui_preserves_valid_background_tasks_and_drops_invalid_rows() {
        let normalized = normalize_chat_ui(json!({
            "backgroundTasks":[
                {"id":"p1","title":"Build","command":"npm test","status":"running","startedAt":"now","canStop":true,"toolId":"tool-1"},
                {"id":"p2","title":"Done","status":"completed","endedAt":"later","canStop":false},
                {"id":"bad","title":"Bad","status":"unknown","canStop":false},
                {"id":"bad-terminal","title":"Bad","status":"failed","canStop":true}
            ]
        }));
        assert_eq!(normalized["backgroundTasks"].as_array().unwrap().len(), 2);
        assert_eq!(normalized["backgroundTasks"][0]["toolId"], "tool-1");
        assert_eq!(normalized["backgroundTasks"][1]["endedAt"], "later");
    }

    #[test]
    fn normalize_chat_ui_adds_option_categories_groups_and_recommendations() {
        let normalized = normalize_chat_ui(json!({
            "options":[
                {"id":"model","name":"Model","value":"openai/gpt-5","choices":[
                    {"value":"openai/gpt-5","name":"GPT-5","recommended":true},
                    {"value":"anthropic/claude","name":"Claude"}
                ]},
                {"id":"thinking","name":"Thinking","value":"high","choices":[]},
                {"id":"mode","name":"Mode","value":"default","choices":[]},
                {"id":"fast","name":"Fast mode","kind":"boolean","choices":[
                    {"value":"true","name":"On"},{"value":"false","name":"Off"}
                ]}
            ]
        }));
        let options = normalized["options"].as_array().unwrap();
        assert_eq!(options[0]["category"], "model");
        assert_eq!(options[0]["choices"][0]["group"], "openai");
        assert_eq!(options[0]["choices"][1]["group"], "anthropic");
        assert_eq!(options[0]["recommended"], "openai/gpt-5");
        assert_eq!(options[0]["choices"][0]["recommended"], true);
        assert_eq!(options[1]["category"], "thinking");
        assert_eq!(options[2]["category"], "mode");
        assert_eq!(options[3]["category"], "other");
        assert_eq!(options[3]["kind"], "boolean");
    }

    #[test]
    fn normalize_chat_ui_keeps_adapter_supplied_metadata() {
        let normalized = normalize_chat_ui(json!({
            "options":[{"id":"custom","name":"Custom","value":"a","category":"mode",
                "choices":[{"value":"a","name":"A","group":"own"}]}]
        }));
        assert_eq!(normalized["options"][0]["category"], "mode");
        assert_eq!(normalized["options"][0]["choices"][0]["group"], "own");
    }

    #[test]
    fn normalize_chat_ui_passes_adapter_skills_through_and_drops_malformed_rows() {
        // Live 2026-10-14: Pi's skills reached the adapter state but never the client.
        let ui = normalize_chat_ui(json!({"options":[],"skills":[
            {"name":"skill:review","description":"Review","invocation":"/skill:review"},
            {"name":"two words","invocation":"/two words"},
            {"name":"skill:bare","invocation":""},
            {"name":"skill:odd","invocation":"/skill:odd","description":7}
        ]}));
        assert_eq!(ui["skills"], json!([{"name":"skill:review","description":"Review","invocation":"/skill:review"}]));
        assert!(normalize_chat_ui(json!({"options":[]})).get("skills").is_none(), "absent stays absent");
    }

    #[test]
    fn normalize_chat_ui_preserves_only_a_valid_pi_trust_snapshot() {
        let trust = json!({
            "protectedResources":[".pi/extensions","../.agents/skills"],
            "piDecision":"none",
            "defaultProjectTrust":"ask",
            "threadtermDecision":"declined",
            "effective":"skipped",
            "unexpected":"discarded",
        });
        let normalized = normalize_chat_ui(json!({"piTrust":trust}));
        assert_eq!(normalized["piTrust"]["effective"], "skipped");
        assert!(normalized["piTrust"].get("unexpected").is_none());
        assert!(
            normalize_chat_ui(json!({"piTrust":{"protectedResources":[4]}}))
                .get("piTrust")
                .is_none()
        );
        assert!(normalize_chat_ui(json!({"piTrust":{
            "protectedResources":[],"piDecision":"maybe","defaultProjectTrust":"ask",
            "threadtermDecision":"none","effective":"skipped"
        }}))
        .get("piTrust")
        .is_none());
    }

    #[test]
    fn every_production_adapter_fences_late_events_after_reconnect_and_stop() {
        let providers = Providers::new();
        // Six built-ins before Antigravity (11-24), Antigravity, and the bundled plugin agents.
        assert_eq!(providers.adapters.read().unwrap().len(), 8);
        let mut receiver = providers.events.subscribe();
        for (provider, adapter) in providers.adapters.read().unwrap().iter() {
            assert!(
                adapter.scopes_chat_events(),
                "{provider} must opt in before accepting Chat events"
            );
            let mut slot = ChatSlot::new();
            slot.requires_scoped_events = adapter.scopes_chat_events();
            slot.worker_token = Some("new-worker".into());
            slot.connecting = true;
            providers.chats.lock().unwrap().insert("s".into(), slot);
            let old = ScopedProviderEvents::new(providers.events.clone(), "old-worker");
            let queued_callback = old.clone();
            let current = ScopedProviderEvents::new(providers.events.clone(), "new-worker");
            for kind in [
                "session.ready",
                "chat.delta",
                "chat.ui",
                "chat.approval",
                "chat.approval.resolved",
                "chat.error",
                "chat.turn.completed",
                "session.closed",
            ] {
                emit_bound(
                    &queued_callback,
                    provider,
                    "s",
                    Some("native"),
                    Some("turn"),
                    kind,
                    json!({}),
                );
                let stale = receiver.try_recv().unwrap();
                assert!(providers
                    .with_current_event(&stale, || panic!("old callback entered projection"))
                    .is_none());
                emit(
                    &providers.events,
                    provider,
                    "s",
                    Some("native"),
                    Some("turn"),
                    kind,
                    json!({}),
                );
                assert!(providers
                    .with_current_event(&receiver.try_recv().unwrap(), || panic!(
                        "unscoped event entered projection"
                    ))
                    .is_none());
                emit_bound(
                    &current,
                    provider,
                    "s",
                    Some("native"),
                    Some("turn"),
                    kind,
                    json!({}),
                );
                assert_eq!(
                    providers.with_current_event(&receiver.try_recv().unwrap(), || "accepted"),
                    Some("accepted"),
                    "early current {provider}/{kind} must be accepted"
                );
            }
            providers.chat_stop("s").unwrap();
            emit_bound(
                &current,
                provider,
                "s",
                Some("native"),
                None,
                "chat.error",
                json!({}),
            );
            // chat_stop also emits a runtime connection event.
            while let Ok(event) = receiver.try_recv() {
                if event.provider != "runtime" {
                    assert!(providers
                        .with_current_event(&event, || panic!("stopped worker entered projection"))
                        .is_none());
                }
            }
        }
    }

    struct DeadWorker {
        registry: Weak<Providers>,
        observed: mpsc::Sender<bool>,
    }
    impl Drop for DeadWorker {
        fn drop(&mut self) {
            let registry = self.registry.upgrade().unwrap();
            let _ = self.observed.send(registry.chats.try_lock().is_ok());
        }
    }
    impl ChatSession for DeadWorker {
        fn native_id(&self) -> Option<String> {
            None
        }
        fn is_alive(&self) -> bool {
            false
        }
        fn send(&mut self, _: &str, _: &str) -> Result<Value, ProviderError> {
            unreachable!()
        }
        fn cancel(&mut self, _: &str) -> Result<(), ProviderError> {
            unreachable!()
        }
        fn approve(&mut self, _: &str, _: &str, _: &str, _: &str) -> Result<(), ProviderError> {
            unreachable!()
        }
        fn stop(&mut self) -> Result<(), ProviderError> {
            Ok(())
        }
    }

    struct UnsupportedImageWorker;
    impl ChatSession for UnsupportedImageWorker {
        fn native_id(&self) -> Option<String> {
            None
        }
        fn send(&mut self, _: &str, _: &str) -> Result<Value, ProviderError> {
            Ok(json!({}))
        }
        fn cancel(&mut self, _: &str) -> Result<(), ProviderError> {
            Ok(())
        }
        fn approve(&mut self, _: &str, _: &str, _: &str, _: &str) -> Result<(), ProviderError> {
            Ok(())
        }
        fn stop(&mut self) -> Result<(), ProviderError> {
            Ok(())
        }
    }

    struct RestartWorker {
        retired: bool,
    }
    impl ChatSession for RestartWorker {
        fn native_id(&self) -> Option<String> {
            None
        }
        fn validate_send(&self, _: &str) -> Result<(), ProviderError> {
            if self.retired {
                Err(ProviderError::new("provider_disconnected", "retired"))
            } else {
                Ok(())
            }
        }
        fn send(&mut self, _: &str, _: &str) -> Result<Value, ProviderError> {
            self.validate_send("")?;
            Ok(json!({}))
        }
        fn cancel(&mut self, _: &str) -> Result<(), ProviderError> {
            Ok(())
        }
        fn approve(&mut self, _: &str, _: &str, _: &str, _: &str) -> Result<(), ProviderError> {
            Ok(())
        }
        fn stop(&mut self) -> Result<(), ProviderError> {
            self.retired = true;
            Ok(())
        }
    }

    #[test]
    fn default_chat_session_rejects_images_before_send() {
        let worker = UnsupportedImageWorker;
        let error = worker
            .validate_send_with_images("", &["data:image/png;base64,cG5n".to_owned()])
            .unwrap_err();
        assert_eq!(error.code, "images_unsupported");
    }

    #[test]
    fn dead_worker_cleanup_releases_the_registry_before_provider_drop() {
        for path in ["poll", "send", "closed"] {
            let providers = Arc::new(Providers::for_test(vec![]));
            let (observed, result) = mpsc::channel();
            let mut slot = ChatSlot::new();
            slot.phase = "ready";
            slot.worker = Some(Arc::new(Mutex::new(Box::new(DeadWorker {
                registry: Arc::downgrade(&providers),
                observed,
            }))));
            providers.chats.lock().unwrap().insert("s".into(), slot);
            match path {
                "poll" => {
                    providers.chat_connection("s");
                }
                "send" => {
                    assert!(providers.worker_handle("s").is_err());
                }
                _ => providers.note_session_closed("s"),
            }
            assert!(
                result.recv_timeout(Duration::from_secs(1)).unwrap(),
                "{path}: provider cleanup held the shared registry"
            );
        }
    }

    type Gate = Arc<(Mutex<bool>, Condvar)>;
    fn gate() -> Gate {
        Arc::new((Mutex::new(false), Condvar::new()))
    }
    fn open(gate: &Gate) {
        let (lock, wait) = &**gate;
        *lock.lock().unwrap() = true;
        wait.notify_all();
    }
    fn pass(gate: &Gate) {
        let (lock, wait) = &**gate;
        let mut passed = lock.lock().unwrap();
        while !*passed {
            passed = wait.wait(passed).unwrap();
        }
    }

    /// Blocks inside `is_alive`, so the caller is provably inside the worker
    /// lock while the test inspects the registry.
    struct GatedAliveWorker {
        entered: mpsc::Sender<()>,
        release: Gate,
    }
    impl ChatSession for GatedAliveWorker {
        fn native_id(&self) -> Option<String> {
            None
        }
        fn is_alive(&self) -> bool {
            let _ = self.entered.send(());
            pass(&self.release);
            true
        }
        fn send(&mut self, _: &str, _: &str) -> Result<Value, ProviderError> {
            Ok(Value::Null)
        }
        fn cancel(&mut self, _: &str) -> Result<(), ProviderError> {
            Ok(())
        }
        fn approve(&mut self, _: &str, _: &str, _: &str, _: &str) -> Result<(), ProviderError> {
            Ok(())
        }
        fn stop(&mut self) -> Result<(), ProviderError> {
            Ok(())
        }
    }

    /// F02: a worker call must never be made while holding the registry, or a
    /// slow provider freezes every Chat behind it.
    #[test]
    fn worker_liveness_is_checked_without_holding_the_registry() {
        for path in ["send", "poll"] {
            let providers = Arc::new(Providers::for_test(vec![]));
            let (entered, entered_rx) = mpsc::channel();
            let release = gate();
            let mut slot = ChatSlot::new();
            slot.phase = "ready";
            slot.worker = Some(Arc::new(Mutex::new(Box::new(GatedAliveWorker {
                entered,
                release: Arc::clone(&release),
            }))));
            providers.chats.lock().unwrap().insert("s".into(), slot);
            let caller = {
                let providers = Arc::clone(&providers);
                std::thread::spawn(move || match path {
                    "send" => providers.worker_handle("s").is_ok(),
                    _ => {
                        providers.chat_connection("s");
                        true
                    }
                })
            };
            entered_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("the worker call never reached is_alive");
            let registry_free = providers.chats.try_lock().is_ok();
            open(&release);
            assert!(caller.join().unwrap(), "{path}: the call must succeed");
            assert!(
                registry_free,
                "{path}: the registry was held across a worker call"
            );
        }
    }

    /// Blocks inside `prepare_retirement`, so `chat_stop` holds the worker lock
    /// while the test schedules a concurrent lookup and a second session.
    struct GatedRetirementWorker {
        holding: mpsc::Sender<()>,
        release: Gate,
    }
    impl ChatSession for GatedRetirementWorker {
        fn native_id(&self) -> Option<String> {
            None
        }
        fn prepare_retirement(
            &mut self,
            _: &dyn Fn(&ProviderEvent) -> Result<(), ProviderError>,
        ) -> Result<(), ProviderError> {
            let _ = self.holding.send(());
            pass(&self.release);
            Ok(())
        }
        fn send(&mut self, _: &str, _: &str) -> Result<Value, ProviderError> {
            Ok(Value::Null)
        }
        fn cancel(&mut self, _: &str) -> Result<(), ProviderError> {
            Ok(())
        }
        fn approve(&mut self, _: &str, _: &str, _: &str, _: &str) -> Result<(), ProviderError> {
            Ok(())
        }
        fn stop(&mut self) -> Result<(), ProviderError> {
            Ok(())
        }
    }

    /// F02: Stop(A) while another thread looks A up used to take the registry
    /// under the worker lock and the worker lock under the registry (ABBA).
    /// While the Stop is inside its worker, the registry must stay free and a
    /// second Chat must keep projecting; every wait has a deadline so a broken
    /// lock order fails instead of hanging the suite.
    #[test]
    fn stop_holds_only_its_worker_and_other_chats_keep_projecting() {
        let providers = Arc::new(Providers::for_test(vec![]));
        let (holding, holding_rx) = mpsc::channel();
        let release = gate();
        let mut slot = ChatSlot::new();
        slot.phase = "ready";
        slot.worker = Some(Arc::new(Mutex::new(Box::new(GatedRetirementWorker {
            holding,
            release: Arc::clone(&release),
        }))));
        let mut other = ChatSlot::new();
        other.phase = "ready";
        {
            let mut chats = providers.chats.lock().unwrap();
            chats.insert("stopping".into(), slot);
            chats.insert("other".into(), other);
        }

        let (stop_done, stop_done_rx) = mpsc::channel();
        {
            let providers = Arc::clone(&providers);
            std::thread::spawn(move || {
                let result = providers.chat_stop("stopping");
                let _ = stop_done.send(result.is_ok());
            });
        }
        holding_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("chat_stop never reached the worker");

        // The Stop now holds its worker lock and nothing else.
        let registry_free = providers.chats.try_lock().is_ok();
        let lookup = {
            let providers = Arc::clone(&providers);
            let (lookup_done, lookup_rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = lookup_done.send(providers.worker_handle("stopping").is_ok());
            });
            lookup_rx
        };
        let other_done = {
            let providers = Arc::clone(&providers);
            let (other_done, other_rx) = mpsc::channel();
            std::thread::spawn(move || {
                let event = ProviderEvent {
                    provider: "fixture".into(),
                    session_id: "other".into(),
                    native_id: None,
                    turn_id: None,
                    kind: "chat.item".into(),
                    data: json!({}),
                    worker_token: None,
                };
                let projected = providers.with_current_event(&event, || "projected");
                let phase = providers.chat_connection("other")["phase"].clone();
                let _ = other_done.send((projected, phase));
            });
            other_rx
        };
        // A second Chat must answer while the Stop waits for its worker; with the
        // old lock order the Stop held the registry here and this never returned.
        let other_work = other_done.recv_timeout(Duration::from_secs(2));
        open(&release);

        let stopped = stop_done_rx.recv_timeout(Duration::from_secs(5));
        assert!(registry_free, "the registry was held across the Stop's worker call");
        match other_work {
            Ok((projected, phase)) => {
                assert_eq!(projected, Some("projected"));
                assert_eq!(phase, json!("ready"));
            }
            Err(_) => panic!("a second Chat could not project during the Stop"),
        }
        assert!(
            stopped.is_ok(),
            "chat_stop deadlocked against a concurrent worker lookup"
        );
        assert!(stopped.unwrap(), "chat_stop must succeed");
        assert!(
            lookup.recv_timeout(Duration::from_secs(5)).is_ok(),
            "a concurrent worker lookup never returned"
        );
    }

    /// Counts native sends; `prepare_retirement` blocks so the test can keep a
    /// send waiting on the worker lock while the Stop is inside it.
    struct SendFenceWorker {
        holding: mpsc::Sender<()>,
        release: Gate,
        sent: Arc<std::sync::atomic::AtomicBool>,
        retiring: bool,
    }
    impl ChatSession for SendFenceWorker {
        fn native_id(&self) -> Option<String> {
            None
        }
        fn prepare_retirement(
            &mut self,
            _: &dyn Fn(&ProviderEvent) -> Result<(), ProviderError>,
        ) -> Result<(), ProviderError> {
            if self.retiring {
                return Ok(());
            }
            let _ = self.holding.send(());
            pass(&self.release);
            self.retiring = true;
            Ok(())
        }
        fn send(&mut self, _: &str, _: &str) -> Result<Value, ProviderError> {
            self.sent.store(true, Ordering::SeqCst);
            Ok(json!({"turnId":"native-turn"}))
        }
        fn cancel(&mut self, _: &str) -> Result<(), ProviderError> {
            Ok(())
        }
        fn approve(&mut self, _: &str, _: &str, _: &str, _: &str) -> Result<(), ProviderError> {
            Ok(())
        }
        fn stop(&mut self) -> Result<(), ProviderError> {
            Ok(())
        }
    }

    /// F02 follow-up: `chat_stop` persists retirement under the worker lock,
    /// releases it, then re-locks to `stop()`. A send that cloned the handle
    /// before the Stop is waiting on that worker here; it must be refused by
    /// the fence the Stop raised inside the same lock section, never reach the
    /// provider, and never record its message.
    #[test]
    fn a_send_waiting_on_the_worker_during_stop_never_reaches_the_provider() {
        let providers = Arc::new(Providers::for_test(vec![]));
        let (holding, holding_rx) = mpsc::channel();
        let release = gate();
        let sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut slot = ChatSlot::new();
        slot.phase = "ready";
        slot.worker = Some(Arc::new(Mutex::new(Box::new(SendFenceWorker {
            holding,
            release: Arc::clone(&release),
            sent: Arc::clone(&sent),
            retiring: false,
        }))));
        providers.chats.lock().unwrap().insert("stopping".into(), slot);

        let (stop_done, stop_done_rx) = mpsc::channel();
        {
            let providers = Arc::clone(&providers);
            std::thread::spawn(move || {
                let _ = stop_done.send(providers.chat_stop("stopping").is_ok());
            });
        }
        holding_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("chat_stop never reached the worker");

        // The send cloned its handle before the Stop and now waits for the
        // worker lock the Stop holds.
        let (send_done, send_done_rx) = mpsc::channel();
        {
            let providers = Arc::clone(&providers);
            std::thread::spawn(move || {
                let recorded = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let result = providers.chat_send_recording("stopping", "late prompt", &[], "late", || {
                    recorded.store(true, Ordering::SeqCst);
                    Ok(())
                });
                let code = result.map(|_| String::new()).unwrap_or_else(|error| error.code);
                let _ = send_done.send((code, recorded.load(Ordering::SeqCst)));
            });
        }
        std::thread::sleep(Duration::from_millis(50));
        open(&release);

        assert!(
            stop_done_rx.recv_timeout(Duration::from_secs(5)).expect("chat_stop never returned"),
            "the Stop itself must still succeed"
        );
        let (code, recorded) = send_done_rx.recv_timeout(Duration::from_secs(5)).expect("the send never returned");
        assert_eq!(code, "provider_disconnected", "the fenced send is refused");
        assert!(!recorded, "a refused send records no message");
        assert!(!sent.load(Ordering::SeqCst), "the provider never saw the send that raced the Stop");
    }

    #[test]
    fn restart_fences_a_send_that_captured_the_old_worker() {
        let providers = Providers::for_test(vec![]);
        let stale: SharedChat = Arc::new(Mutex::new(Box::new(RestartWorker { retired: false })));
        let mut slot = ChatSlot::new();
        slot.phase = "ready";
        slot.worker_token = Some("old".into());
        slot.worker = Some(Arc::clone(&stale));
        providers.chats.lock().unwrap().insert("s".into(), slot);
        let state = providers.restart_idle_chat("s", || Ok(())).unwrap();
        assert_eq!(state["phase"], "disconnected");
        assert!(providers.chats.lock().unwrap()["s"].worker.is_none());
        let error = stale.lock().unwrap().send("late", "turn").unwrap_err();
        assert_eq!(error.code, "provider_disconnected");
    }

    #[test]
    fn restart_rejects_a_busy_worker_without_persisting_or_holding_the_registry() {
        let providers = Providers::for_test(vec![]);
        let worker: SharedChat = Arc::new(Mutex::new(Box::new(RestartWorker { retired: false })));
        let mut slot = ChatSlot::new();
        slot.worker = Some(Arc::clone(&worker));
        providers.chats.lock().unwrap().insert("s".into(), slot);
        let _busy = worker.lock().unwrap();
        let error = providers.restart_idle_chat("s", || panic!("busy restart persisted a decision")).unwrap_err();
        assert_eq!(error.code, "turn_in_progress");
        assert!(providers.chats.try_lock().unwrap()["s"].worker.is_some());
    }

    #[test]
    fn failed_trust_persistence_leaves_the_original_worker_open() {
        let providers = Providers::for_test(vec![]);
        let worker: SharedChat = Arc::new(Mutex::new(Box::new(RestartWorker { retired: false })));
        let mut slot = ChatSlot::new();
        slot.worker = Some(Arc::clone(&worker));
        slot.worker_token = Some("original".into());
        providers.chats.lock().unwrap().insert("s".into(), slot);
        assert!(providers.restart_idle_chat("s", || Err(anyhow::anyhow!("persistence failed"))).is_err());
        assert_eq!(providers.chats.lock().unwrap()["s"].worker_token.as_deref(), Some("original"));
        assert!(worker.lock().unwrap().validate_send("next prompt").is_ok());
    }
}

#[cfg(test)]
mod capability_cache_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

    fn capability(id: &str, name: String) -> ProviderCapability {
        ProviderCapability {
            source: "builtin", plugin_id: None, icon: None, sign_in: None, remote_sign_in: None, homepage: None,
            id: id.into(), name, installed: true, version: None, terminal: false, chat: false,
            history: false, resume: false, terminal_resume_capture: "none", reason: None,
            auth: "unknown".into(),
            setup: Default::default(),
        }
    }

    /// A provider whose capability probe is slow and numbered.
    struct SlowProbe {
        probes: Arc<AtomicUsize>,
        delay: Duration,
    }

    impl SlowProbe {
        fn new(probes: &Arc<AtomicUsize>) -> Self {
            Self { probes: Arc::clone(probes), delay: Duration::from_millis(300) }
        }
    }

    impl ProviderAdapter for SlowProbe {
        fn id(&self) -> &'static str { "codex" }
        fn capability(&self) -> ProviderCapability {
            let probe = self.probes.fetch_add(1, SeqCst) + 1;
            std::thread::sleep(self.delay);
            capability("codex", format!("probe {probe}"))
        }
        fn terminal_command(&self, _: Option<&str>, _: Option<&str>) -> Result<TerminalCommand, ProviderError> {
            Err(ProviderError::new("unsupported", "capability fixture"))
        }
        fn history_list(&self, _: Option<&str>, _: u32, _: Option<&str>) -> Result<Value, ProviderError> {
            Ok(json!({}))
        }
        fn history_read(&self, _: &str) -> Result<Value, ProviderError> {
            Ok(json!([]))
        }
        fn open_chat(&self, _: &str, _: &str, _: Option<&str>) -> Result<Box<dyn ChatSession>, ProviderError> {
            Err(ProviderError::new("unsupported", "capability fixture"))
        }
    }

    /// A provider whose rounds follow a script: each entry is (installed, ran out of time).
    struct ScriptedProbe {
        id: &'static str,
        probes: Arc<AtomicUsize>,
        script: Vec<(bool, bool)>,
        delay: Duration,
    }

    impl ScriptedProbe {
        fn new(id: &'static str, probes: &Arc<AtomicUsize>, script: Vec<(bool, bool)>) -> Self {
            Self { id, probes: Arc::clone(probes), script, delay: Duration::from_millis(20) }
        }
    }

    impl ProviderAdapter for ScriptedProbe {
        fn id(&self) -> &'static str { self.id }
        fn capability(&self) -> ProviderCapability {
            let probe = self.probes.fetch_add(1, SeqCst) + 1;
            std::thread::sleep(self.delay);
            let (installed, timed_out) = self.script.get(probe - 1).copied().unwrap_or((true, false));
            if timed_out { common::note_probe_timeout_for_test(); }
            ProviderCapability { installed, ..capability(self.id, format!("probe {probe}")) }
        }
        fn terminal_command(&self, _: Option<&str>, _: Option<&str>) -> Result<TerminalCommand, ProviderError> {
            Err(ProviderError::new("unsupported", "capability fixture"))
        }
        fn history_list(&self, _: Option<&str>, _: u32, _: Option<&str>) -> Result<Value, ProviderError> {
            Ok(json!({}))
        }
        fn history_read(&self, _: &str) -> Result<Value, ProviderError> {
            Ok(json!([]))
        }
        fn open_chat(&self, _: &str, _: &str, _: Option<&str>) -> Result<Box<dyn ChatSession>, ProviderError> {
            Err(ProviderError::new("unsupported", "capability fixture"))
        }
    }

    /// Owner 2026-11-26: agents flipped to 未安装 when a refresh's probe ran out of time. A refresh that only timed
    /// out keeps the last complete answer; a complete answer replaces it, installed or not.
    #[test]
    fn a_refresh_that_ran_out_of_time_keeps_the_last_complete_answer() {
        let probes = Arc::new(AtomicUsize::new(0));
        let providers = Providers::for_test(vec![Arc::new(ScriptedProbe::new("codex", &probes, vec![(true, false), (false, true), (false, false)]))]);
        assert_eq!(name(&providers.capabilities()), "probe 1");
        providers.request_capability_refresh();
        wait_for_probes(&probes, 2);
        let values = providers.capabilities();
        assert_eq!(name(&values), "probe 1", "the timed-out round shows the last complete answer");
        assert_eq!(values[0]["installed"], true);
        // Invalidation (a plugin rebuild, a settings change) does not forget it either.
        providers.refresh_capabilities();
        let values = providers.capabilities();
        assert_eq!(name(&values), "probe 3", "a complete answer replaces it");
        assert_eq!(values[0]["installed"], false, "a CLI that is really gone is not installed");
    }

    /// A cold round with nothing to fall back on asks again shortly, then settles on the complete answer.
    #[test]
    fn a_cold_round_that_ran_out_of_time_retries_and_settles() {
        let probes = Arc::new(AtomicUsize::new(0));
        let providers = Providers::for_test(vec![Arc::new(ScriptedProbe::new("codex", &probes, vec![(true, true), (true, false)]))]);
        assert_eq!(name(&providers.capabilities()), "probe 1", "the first answer is shown at once");
        wait_for_name(&providers, "probe 2");
        assert_eq!(probes.load(SeqCst), 2);
        std::thread::sleep(PROBE_RETRY_DELAY + Duration::from_millis(300));
        assert_eq!(probes.load(SeqCst), 2, "a settled round does not retry");
    }

    /// Agents are probed a few at a time; the values keep the adapter order, not the order they finished in.
    #[test]
    fn parallel_probing_keeps_the_agent_order() {
        let probes = Arc::new(AtomicUsize::new(0));
        let probe = |id: &'static str, delay: u64| -> Arc<dyn ProviderAdapter> { Arc::new(ScriptedProbe { delay: Duration::from_millis(delay), ..ScriptedProbe::new(id, &probes, vec![]) }) };
        let providers = Providers::for_test(vec![probe("gemini", 100), probe("codex", 250), probe("kimi", 100), probe("claude", 100)]);
        let started = Instant::now();
        let ids = providers.capabilities().iter().map(|value| value["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        assert_eq!(ids, ["codex", "claude", "kimi", "gemini"]);
        // One after another this is 550 ms; three at a time, 250 + 100.
        assert!(started.elapsed() < Duration::from_millis(500), "agents in one batch run together: {:?}", started.elapsed());
    }

    fn wait_for_probes(probes: &Arc<AtomicUsize>, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while probes.load(SeqCst) < count {
            assert!(Instant::now() < deadline, "capability probe did not run");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    /// A probe that blocks every round on its own gate until the test releases
    /// that exact round, so a stale round can be made to finish after a newer
    /// one. Rounds are numbered by entry order, matching the generation order
    /// the tests assert.
    type ProbeGate = Arc<(Mutex<bool>, Condvar)>;

    struct GateProbe {
        probes: Arc<AtomicUsize>,
        entered: Arc<AtomicUsize>,
        gates: Mutex<Vec<ProbeGate>>,
    }

    impl GateProbe {
        fn new(probes: &Arc<AtomicUsize>, entered: &Arc<AtomicUsize>) -> Self {
            Self { probes: Arc::clone(probes), entered: Arc::clone(entered), gates: Mutex::new(Vec::new()) }
        }
        fn gate(&self, round: usize) -> ProbeGate {
            let mut gates = self.gates.lock().unwrap();
            while gates.len() < round { gates.push(Arc::new((Mutex::new(false), Condvar::new()))); }
            Arc::clone(&gates[round - 1])
        }
        fn release(&self, round: usize) {
            let (lock, wait) = &*self.gate(round);
            *lock.lock().unwrap() = true;
            wait.notify_all();
        }
        fn wait_entered(&self, count: usize) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while self.entered.load(SeqCst) < count && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(self.entered.load(SeqCst) >= count, "only {} probe(s) entered; expected {count}", self.entered.load(SeqCst));
        }
    }

    impl ProviderAdapter for GateProbe {
        fn id(&self) -> &'static str { "codex" }
        fn capability(&self) -> ProviderCapability {
            let probe = self.probes.fetch_add(1, SeqCst) + 1;
            self.entered.fetch_add(1, SeqCst);
            let gate = self.gate(probe);
            let (lock, wait) = &*gate;
            let mut released = lock.lock().unwrap();
            while !*released { released = wait.wait(released).unwrap(); }
            capability("codex", format!("probe {probe}"))
        }
        fn terminal_command(&self, _: Option<&str>, _: Option<&str>) -> Result<TerminalCommand, ProviderError> {
            Err(ProviderError::new("unsupported", "capability fixture"))
        }
        fn history_list(&self, _: Option<&str>, _: u32, _: Option<&str>) -> Result<Value, ProviderError> { Ok(json!({})) }
        fn history_read(&self, _: &str) -> Result<Value, ProviderError> { Ok(json!([])) }
        fn open_chat(&self, _: &str, _: &str, _: Option<&str>) -> Result<Box<dyn ChatSession>, ProviderError> {
            Err(ProviderError::new("unsupported", "capability fixture"))
        }
    }

    struct FailingProbe {
        inner: SlowProbe,
        fail: Arc<AtomicBool>,
    }

    impl ProviderAdapter for FailingProbe {
        fn id(&self) -> &'static str { "codex" }
        fn capability(&self) -> ProviderCapability {
            if self.fail.load(SeqCst) {
                self.inner.probes.fetch_add(1, SeqCst);
                panic!("isolated capability failure fixture");
            }
            self.inner.capability()
        }
        fn terminal_command(&self, native_id: Option<&str>, extra: Option<&str>) -> Result<TerminalCommand, ProviderError> {
            self.inner.terminal_command(native_id, extra)
        }
        fn history_list(&self, cwd: Option<&str>, limit: u32, cursor: Option<&str>) -> Result<Value, ProviderError> {
            self.inner.history_list(cwd, limit, cursor)
        }
        fn history_read(&self, native_id: &str) -> Result<Value, ProviderError> { self.inner.history_read(native_id) }
        fn open_chat(&self, session: &str, cwd: &str, native_id: Option<&str>) -> Result<Box<dyn ChatSession>, ProviderError> {
            self.inner.open_chat(session, cwd, native_id)
        }
    }

    fn name(values: &[Value]) -> String {
        values[0]["name"].as_str().unwrap().to_owned()
    }

    /// Moves a cached value's timestamp back; only the tests use it because
    /// successful values must never expire by time.
    fn age(providers: &Providers, by: Duration) {
        let mut cache = providers.capability_cache.lock().unwrap();
        let (created, _) = cache.values.as_mut().unwrap();
        *created = created.checked_sub(by).unwrap();
    }

    fn wait_for_name(providers: &Providers, expected: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let values = providers.capability_snapshot();
            if values.first().is_some_and(|value| value["name"] == expected) { return; }
            assert!(Instant::now() < deadline, "capability probe did not reach {expected}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn recorder(providers: &Providers) -> Arc<Mutex<Vec<CapabilityUpdate>>> {
        let updates = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&updates);
        providers.set_capability_listener(Arc::new(move |update| sink.lock().unwrap().push(update)));
        updates
    }

    fn wait_for_updates(updates: &Arc<Mutex<Vec<CapabilityUpdate>>>, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while updates.lock().unwrap().len() < count {
            assert!(Instant::now() < deadline, "capability completion did not publish");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits until `count` completions from superseded rounds have been processed.
    /// Without it a fencing test could assert before the stale worker ran.
    fn wait_for_obsolete(providers: &Providers, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while providers.capability_cache.lock().unwrap().obsolete_completions < count {
            assert!(Instant::now() < deadline, "stale capability completion did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn trust_resolver_runs_after_connection_admission_and_failure_does_not_stall_retry() {
        let providers = Arc::new(Providers::for_test(vec![Arc::new(SlowProbe::new(&Arc::new(AtomicUsize::new(0))))]));
        let observer = Arc::downgrade(&providers);
        providers.set_project_trust_resolver(Arc::new(move |session_id, _| {
            let providers = observer.upgrade().unwrap();
            assert!(providers.chats.lock().unwrap()[session_id].connecting);
            Err(ProviderError::new("trust_read_failed", "fixture failure"))
        }));
        for _ in 0..2 {
            assert_eq!(providers.chat_open("s", "codex", "fixture-cwd", None).unwrap_err().code, "trust_read_failed");
            let chats = providers.chats.lock().unwrap();
            assert!(!chats["s"].connecting);
            assert_eq!(chats["s"].phase, "failed");
        }
    }

    // A1: successful values never expire and reads never start another round.
    #[test]
    fn successful_values_never_expire_by_time() {
        let probes = Arc::new(AtomicUsize::new(0));
        let providers = Providers::for_test(vec![Arc::new(SlowProbe::new(&probes))]);
        assert_eq!(name(&providers.capabilities()), "probe 1");
        for _ in 0..50 {
            assert_eq!(name(&providers.capability_snapshot()), "probe 1");
            assert_eq!(name(&providers.capability_snapshot_result().unwrap()), "probe 1");
        }
        age(&providers, Duration::from_secs(3700));
        for _ in 0..50 {
            assert_eq!(name(&providers.capability_snapshot()), "probe 1");
            assert_eq!(name(&providers.capability_snapshot_result().unwrap()), "probe 1");
        }
        assert_eq!(probes.load(SeqCst), 1, "reads started a time-based re-probe");
    }

    // A2: a forced refresh keeps warm values visible, probes once and publishes
    // exactly one completion carrying its refresh id.
    #[test]
    fn forced_refresh_keeps_values_then_publishes_new_ones_once() {
        let probes = Arc::new(AtomicUsize::new(0));
        let providers = Providers::for_test(vec![Arc::new(SlowProbe { probes: Arc::clone(&probes), delay: Duration::from_millis(200) })]);
        assert_eq!(name(&providers.capabilities()), "probe 1");
        let updates = recorder(&providers);
        let refresh_id = providers.request_capability_refresh();
        assert!(refresh_id >= 1);
        // During the round the old non-empty values still answer.
        assert_eq!(name(&providers.capability_snapshot()), "probe 1");
        assert_eq!(name(&providers.capability_snapshot_result().unwrap()), "probe 1");
        wait_for_name(&providers, "probe 2");
        assert_eq!(probes.load(SeqCst), 2, "one forced refresh must run exactly one round");
        wait_for_updates(&updates, 1);
        let seen = updates.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one completion publishes once: {seen:?}");
        assert_eq!(seen[0].generation, refresh_id);
        assert_eq!(seen[0].outcome, "ok");
    }

    // A3: a forced refresh during a cold probe supersedes the older round; the
    // newer generation owns the values and `refreshing`.
    #[test]
    fn refresh_during_cold_probe_supersedes_the_older_round() {
        let probes = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(AtomicUsize::new(0));
        let probe = Arc::new(GateProbe::new(&probes, &entered));
        let providers = Providers::for_test(vec![probe.clone()]);
        assert!(providers.capability_snapshot().is_empty());
        probe.wait_entered(1);
        let refresh_id = providers.request_capability_refresh();
        assert_eq!(refresh_id, 2, "the forced refresh claims a new generation");
        probe.wait_entered(2);
        // Finish the current round first, then the superseded one, so a stale
        // completion that overwrites newer values cannot hide behind a race.
        probe.release(2);
        wait_for_name(&providers, "probe 2");
        probe.release(1);
        wait_for_obsolete(&providers, 1);
        assert_eq!(probes.load(SeqCst), 2, "at most two rounds run: {}", probes.load(SeqCst));
        assert_eq!(name(&providers.capability_snapshot()), "probe 2", "the stale completion must not overwrite the current values");
        let cache = providers.capability_cache.lock().unwrap();
        assert_eq!(cache.refreshing, None, "the newer round cleared refreshing");
        assert_eq!(cache.generation, 2);
    }

    // A3: a plugin rebuild during a probe discards the obsolete round and the
    // next read probes again.
    #[test]
    fn plugin_rebuild_during_a_probe_discards_the_obsolete_round() {
        let probes = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(AtomicUsize::new(0));
        let probe = Arc::new(GateProbe::new(&probes, &entered));
        let providers = Providers::for_test(vec![probe.clone()]);
        assert!(providers.capability_snapshot().is_empty());
        probe.wait_entered(1);
        providers.refresh_capabilities();
        assert!(providers.capability_snapshot().is_empty(), "a rebuild clears values");
        probe.wait_entered(2);
        probe.release(2);
        wait_for_name(&providers, "probe 2");
        probe.release(1);
        wait_for_obsolete(&providers, 1);
        assert_eq!(probes.load(SeqCst), 2, "the rebuild started exactly one new round");
        assert_eq!(name(&providers.capability_snapshot()), "probe 2");
        let cache = providers.capability_cache.lock().unwrap();
        assert_eq!(cache.refreshing, None);
        // `refresh_capabilities` bumps the generation and the next read's
        // `start_probe_locked` bumps it again, so the rebuild round is 3.
        assert_eq!(cache.generation, 3);
    }

    // A3: a second forced refresh during the first wins; the older completion is
    // discarded and only the newer round owns the values.
    #[test]
    fn second_refresh_during_a_refresh_wins() {
        let probes = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(AtomicUsize::new(0));
        let probe = Arc::new(GateProbe::new(&probes, &entered));
        let providers = Arc::new(Providers::for_test(vec![probe.clone()]));
        let updates = recorder(&providers);
        let warming = Arc::clone(&providers);
        let warm = std::thread::spawn(move || warming.capabilities());
        probe.wait_entered(1);
        probe.release(1);
        assert_eq!(name(&warm.join().unwrap()), "probe 1");
        wait_for_updates(&updates, 1);
        let first = providers.request_capability_refresh();
        probe.wait_entered(2);
        let second = providers.request_capability_refresh();
        assert_eq!(second, first + 1, "the second refresh claims the next generation");
        probe.wait_entered(3);
        // Complete the newest round first, then release the superseded one.
        probe.release(3);
        wait_for_name(&providers, "probe 3");
        wait_for_updates(&updates, 2);
        probe.release(2);
        wait_for_obsolete(&providers, 1);
        assert_eq!(probes.load(SeqCst), 3, "one warm round plus two refreshes = three rounds");
        assert_eq!(name(&providers.capability_snapshot()), "probe 3", "the stale round must not overwrite the newest values");
        let seen = updates.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "the superseded round must not publish: {seen:?}");
        assert_eq!(seen[1].generation, second);
        assert_eq!(seen[1].outcome, "ok");
        let cache = providers.capability_cache.lock().unwrap();
        assert_eq!(cache.refreshing, None);
        assert_eq!(cache.generation, second);
    }

    // A3/5b: warm admission reads return immediately during a forced refresh;
    // after a plugin rebuild clears the values they wait for the new round.
    #[test]
    fn warm_admission_reads_do_not_wait_but_cold_ones_do() {
        let probes = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(AtomicUsize::new(0));
        let probe = Arc::new(GateProbe::new(&probes, &entered));
        let providers = Arc::new(Providers::for_test(vec![probe.clone()]));
        let warming = Arc::clone(&providers);
        let warm = std::thread::spawn(move || warming.capabilities());
        probe.wait_entered(1);
        probe.release(1);
        assert_eq!(name(&warm.join().unwrap()), "probe 1");
        let refresh_id = providers.request_capability_refresh();
        assert_eq!(refresh_id, 2);
        probe.wait_entered(2);
        // Warm admission must not block while the forced refresh is in flight.
        let started = Instant::now();
        assert_eq!(name(&providers.capabilities()), "probe 1");
        assert!(started.elapsed() < Duration::from_millis(200), "warm admission waited for the forced refresh");
        probe.release(2);
        wait_for_name(&providers, "probe 2");
        // A plugin rebuild clears the confirmed values, so the next admission
        // waits for and receives the new generation's values.
        providers.refresh_capabilities();
        let waiting = Arc::clone(&providers);
        let admission = std::thread::spawn(move || waiting.capabilities());
        probe.wait_entered(3);
        probe.release(3);
        assert_eq!(name(&admission.join().unwrap()), "probe 3");
    }

    // A3: a plugin rebuild during a forced warm refresh discards the forced
    // round's stale completion; the rebuild's round owns the values.
    #[test]
    fn plugin_invalidation_during_a_forced_warm_refresh_discards_the_forced_round() {
        let probes = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(AtomicUsize::new(0));
        let probe = Arc::new(GateProbe::new(&probes, &entered));
        let providers = Arc::new(Providers::for_test(vec![probe.clone()]));
        let updates = recorder(&providers);
        let warming = Arc::clone(&providers);
        let warm = std::thread::spawn(move || warming.capabilities());
        probe.wait_entered(1);
        probe.release(1);
        assert_eq!(name(&warm.join().unwrap()), "probe 1");
        wait_for_updates(&updates, 1);
        // Force a refresh: round 2 starts and keeps the warm values visible.
        let forced = providers.request_capability_refresh();
        probe.wait_entered(2);
        assert_eq!(name(&providers.capability_snapshot()), "probe 1");
        // A plugin rebuild during the forced refresh clears the values and bumps
        // the generation; the next read starts round 3.
        providers.refresh_capabilities();
        assert!(providers.capability_snapshot().is_empty());
        probe.wait_entered(3);
        probe.release(3);
        wait_for_name(&providers, "probe 3");
        wait_for_updates(&updates, 2);
        // The forced round finishes last and must not publish or overwrite.
        probe.release(2);
        wait_for_obsolete(&providers, 1);
        let seen = updates.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "the superseded forced round must not publish: {seen:?}");
        // `refresh_capabilities` bumps the generation and the rebuild read's
        // `start_probe_locked` bumps it again, so the rebuild round is 4.
        assert_eq!(seen[1].generation, 4);
        assert_eq!(name(&providers.capability_snapshot()), "probe 3");
        let cache = providers.capability_cache.lock().unwrap();
        assert_eq!(cache.refreshing, None);
        assert_eq!(cache.generation, 4);
        assert!(forced < 4);
    }

    // A3: an adapter panic publishes a failure, releases waiters and leaves the
    // cache usable (the failed cold probe stays failed, warm values survive).
    #[test]
    fn adapter_panic_publishes_failed_and_releases_waiters() {
        let probes = Arc::new(AtomicUsize::new(0));
        let fail = Arc::new(AtomicBool::new(true));
        let providers = Arc::new(Providers::for_test(vec![Arc::new(FailingProbe {
            inner: SlowProbe::new(&probes), fail: Arc::clone(&fail),
        })]));
        let updates = recorder(&providers);
        // A cold admission call must not hang when the adapter panics.
        let waiting = Arc::clone(&providers);
        let joined = std::thread::spawn(move || waiting.capabilities());
        wait_for_updates(&updates, 1);
        let seen = updates.lock().unwrap().clone();
        assert_eq!(seen[0].outcome, "failed");
        assert_eq!(seen[0].generation, 1);
        assert_eq!(joined.join().unwrap(), Vec::<Value>::new(), "admission waiters are released on failure");
        assert_eq!(providers.capability_snapshot_result().unwrap_err().code, "provider_detection_failed");
        assert_eq!(probes.load(SeqCst), 1, "a panicked cold probe is never retried by a read");
        assert_eq!(providers.capability_cache.lock().unwrap().refreshing, None);

        // A warm forced refresh that panics keeps the confirmed values.
        fail.store(false, SeqCst);
        providers.refresh_capabilities();
        assert_eq!(name(&providers.capabilities()), "probe 2");
        fail.store(true, SeqCst);
        let refresh_id = providers.request_capability_refresh();
        wait_for_updates(&updates, 3);
        let seen = updates.lock().unwrap().clone();
        assert_eq!(seen[2].outcome, "failed");
        assert_eq!(seen[2].generation, refresh_id);
        assert_eq!(name(&providers.capability_snapshot()), "probe 2", "a failed warm refresh keeps the previous values");
    }

    // A3: a thread-spawn failure reports failed, clears `refreshing` and lets a
    // later refresh retry.
    #[test]
    fn spawn_failure_publishes_failed_and_clears_refreshing() {
        let probes = Arc::new(AtomicUsize::new(0));
        let providers = Providers::for_test(vec![Arc::new(SlowProbe::new(&probes))]);
        assert_eq!(name(&providers.capabilities()), "probe 1");
        let updates = recorder(&providers);
        providers.fail_next_probe_spawn();
        let refresh_id = providers.request_capability_refresh();
        wait_for_updates(&updates, 1);
        let seen = updates.lock().unwrap().clone();
        assert_eq!(seen[0].outcome, "failed");
        assert_eq!(seen[0].generation, refresh_id);
        assert_eq!(providers.capability_cache.lock().unwrap().refreshing, None);
        assert_eq!(name(&providers.capability_snapshot()), "probe 1", "warm values survive a spawn failure");
        let second = providers.request_capability_refresh();
        wait_for_name(&providers, "probe 2");
        assert!(second > refresh_id);
        assert_eq!(probes.load(SeqCst), 2, "the retry after a spawn failure probes once");
    }

    // A4: a failed cold probe never retries on later reads; an explicit refresh
    // recovers, and a failed warm refresh keeps the previous values.
    #[test]
    fn failed_cold_probe_never_retries_until_an_explicit_refresh() {
        let probes = Arc::new(AtomicUsize::new(0));
        let fail = Arc::new(AtomicBool::new(true));
        let providers = Providers::for_test(vec![Arc::new(FailingProbe {
            inner: SlowProbe::new(&probes), fail: Arc::clone(&fail),
        })]);
        let updates = recorder(&providers);
        let initial = providers.capability_snapshot_result();
        if let Ok(values) = initial { assert!(values.is_empty()); }
        wait_for_updates(&updates, 1);
        assert_eq!(updates.lock().unwrap()[0].outcome, "failed");
        for _ in 0..16 {
            assert_eq!(providers.capability_snapshot_result().unwrap_err().code, "provider_detection_failed");
        }
        assert_eq!(probes.load(SeqCst), 1, "a failed cold probe must not retry on later reads");
        assert!(providers.capabilities().is_empty(), "failed discovery cannot admit an unconfirmed provider");

        fail.store(false, SeqCst);
        let refresh_id = providers.request_capability_refresh();
        wait_for_name(&providers, "probe 2");
        wait_for_updates(&updates, 2);
        let recovered = updates.lock().unwrap().clone();
        assert_eq!(recovered[1].outcome, "ok");
        assert_eq!(recovered[1].generation, refresh_id);

        fail.store(true, SeqCst);
        let warm = providers.request_capability_refresh();
        wait_for_updates(&updates, 3);
        let seen = updates.lock().unwrap().clone();
        assert_eq!(seen[2].outcome, "failed");
        assert_eq!(seen[2].generation, warm);
        assert_eq!(name(&providers.capability_snapshot()), "probe 2");
        for _ in 0..16 { assert_eq!(name(&providers.capability_snapshot()), "probe 2"); }
        assert_eq!(probes.load(SeqCst), 3);
    }

    #[test]
    fn cold_ui_reads_are_pending_and_share_one_probe_with_confirmed_admission() {
        let probes = Arc::new(AtomicUsize::new(0));
        let providers = Arc::new(Providers::for_test(vec![Arc::new(SlowProbe::new(&probes))]));
        let (notified, notification) = std::sync::mpsc::sync_channel(1);
        let observer = Arc::downgrade(&providers);
        providers.set_capability_listener(Arc::new(move |_update| {
            let providers = observer.upgrade().unwrap();
            // Publication must not hold the cache: snapshot readers can re-enter.
            let current = providers.capability_snapshot();
            notified.send(name(&current) == "probe 1").unwrap();
        }));
        let started = Instant::now();
        for _ in 0..16 { assert!(providers.capability_snapshot().is_empty()); }
        assert!(started.elapsed() < Duration::from_millis(200), "cold snapshots waited for a native capability probe");
        let waiting = Arc::clone(&providers);
        let admission = std::thread::spawn(move || waiting.capabilities());
        assert!(notification.recv_timeout(Duration::from_secs(5)).unwrap());
        assert_eq!(name(&admission.join().unwrap()), "probe 1");
        assert_eq!(name(&providers.capability_snapshot()), "probe 1");
        assert_eq!(probes.load(SeqCst), 1, "cold UI and admission duplicated probes");
        assert!(notification.try_recv().is_err(), "completion was published more than once");
    }

    #[test]
    fn invalidation_between_pending_snapshot_and_admission_wait_restarts_current_probe() {
        let probes = Arc::new(AtomicUsize::new(0));
        let providers = Providers::for_test(vec![Arc::new(SlowProbe::new(&probes))]);
        let generation = providers.capability_cache.lock().unwrap().generation;
        assert!(providers.capability_snapshot().is_empty());
        let deadline = Instant::now() + Duration::from_secs(5);
        while probes.load(SeqCst) != 1 && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(1)); }
        assert_eq!(probes.load(SeqCst), 1);
        // Exact reviewed interleaving: a queued invalidation clears the old
        // refreshing flag before the admission reader acquires the cache.
        providers.refresh_capabilities();
        let values = providers.confirmed_capabilities(generation);
        assert_eq!(name(&values), "probe 2");
        assert_eq!(probes.load(SeqCst), 2);
        assert_eq!(name(&providers.capability_snapshot()), "probe 2");
    }
}

#[cfg(test)]
mod delegation_tool_tests {
    use super::*;

    const MCP: ToolNamespace = ToolNamespace::McpThreadterm;
    const GROK: ToolNamespace = ToolNamespace::Threadterm;
    /// One request with the exact title, a non-shell kind and a once-only allow option.
    fn request(title: &str) -> Value {
        json!({"toolCall":{"title":title,"kind":"other"},"options":[{"optionId":"once","kind":"allow_once"}]})
    }

    #[test]
    fn only_exact_delegation_tool_names_are_threadterm_tools() {
        assert!(is_threadterm_tool(MCP, "mcp__threadterm__delegate_start"));
        assert!(is_threadterm_tool(GROK, "threadterm__delegate_wait"));
        assert!(!is_threadterm_tool(MCP, "threadterm__delegate_wait"), "the ACP adapter never reads Grok's spelling");
        assert!(!is_threadterm_tool(GROK, "mcp__threadterm__delegate_start"), "Grok never reads the ACP spelling");
        assert!(!is_threadterm_tool(MCP, "mcp__threadterm__terminal_create"));
        assert!(!is_threadterm_tool(MCP, "mcp__threadterm__delegate_start; rm -rf ."));
        assert!(!is_threadterm_tool(MCP, "Shell: mcp__threadterm__delegate_start"));
        assert!(!is_threadterm_tool(MCP, "mcp__other__delegate_start"));
        assert!(is_threadterm_tool(MCP, "mcp__threadterm__ask_user"));
        assert!(is_threadterm_tool(GROK, "threadterm__session_info"));
        assert!(is_threadterm_tool(MCP, "mcp__threadterm__feedback_check"));
        assert!(!is_threadterm_tool(MCP, "mcp__threadterm__ask_user; rm -rf ."));
    }

    #[test]
    fn only_exact_run_tool_names_are_threadterm_tools() {
        for tool in crate::mcp_delegation::RUN_TOOL_NAMES {
            assert!(is_threadterm_tool(MCP, &format!("mcp__threadterm__{tool}")), "{tool}");
            assert!(is_threadterm_tool(GROK, &format!("threadterm__{tool}")), "{tool}");
        }
        assert!(!is_threadterm_tool(MCP, "mcp__threadterm__run_list_extra"));
        assert!(!is_threadterm_tool(GROK, "threadterm__run_start_extra"));
        assert!(!is_threadterm_tool(MCP, "mcp__threadterm__run_"));
        assert!(!is_threadterm_tool(MCP, "mcp__threadterm__run_list; rm -rf ."));
    }

    #[test]
    fn acp_servers_carry_the_session_identity_as_name_value_env() {
        assert_eq!(acp_mcp_servers(None), json!([]));
        let tools = ChatToolServer {
            name: "threadterm".into(),
            command: "C:/rt/threadterm-v3-mcp.exe".into(),
            args: Vec::new(),
            env: vec![("THREADTERM_SESSION_ID".into(), "s-1".into())],
        };
        assert_eq!(
            acp_mcp_servers(Some(&tools)),
            json!([{"name":"threadterm","command":"C:/rt/threadterm-v3-mcp.exe","args":[],"env":[{"name":"THREADTERM_SESSION_ID","value":"s-1"}]}])
        );
    }

    #[test]
    fn acp_permissions_for_delegation_tools_pick_allow_once_only() {
        let one = |title: &str, kind: &str| {
            json!({"toolCall":{"title":title,"kind":kind},"options":[
                {"optionId":"approve_once","kind":"allow_once"},
                {"optionId":"approve_always","kind":"allow_always"},
                {"optionId":"reject","kind":"reject_once"}
            ]})
        };
        assert_eq!(
            acp_threadterm_permission_option(&one("mcp__threadterm__delegate_start", "other"), MCP),
            Some("approve_once".into())
        );
        assert_eq!(
            acp_threadterm_permission_option(&one("threadterm__delegate_wait", "other"), GROK),
            Some("approve_once".into())
        );
        assert_eq!(
            acp_threadterm_permission_option(&one("mcp__threadterm__delegate_start", "execute"), MCP),
            None,
            "a shell call is never auto-approved, whatever its title"
        );
        assert_eq!(
            acp_threadterm_permission_option(&one("mcp__codegraph__search", "other"), MCP),
            None
        );
        let no_once = json!({"toolCall":{"title":"mcp__threadterm__delegate_start","kind":"other"},"options":[{"optionId":"approve_always","kind":"allow_always"}]});
        assert_eq!(acp_threadterm_permission_option(&no_once, MCP), None);
    }

    #[test]
    fn scoped_permissions_never_approve_a_disabled_app_tool() {
        let ask = request("mcp__threadterm__ask_user");
        assert_eq!(acp_scoped_permission_option(&ask, &ChatToolPolicy { delegation: true, ..Default::default() }, MCP), None);
        assert_eq!(acp_scoped_permission_option(&ask, &ChatToolPolicy { ask: true, ..Default::default() }, MCP), Some("once".into()));
        let shell = json!({"toolCall":{"title":"mcp__threadterm__ask_user","kind":"execute"},"options":[{"optionId":"once","kind":"allow_once"}]});
        assert_eq!(acp_scoped_permission_option(&shell, &ChatToolPolicy { ask: true, ..Default::default() }, MCP), None);
    }

    #[test]
    fn scoped_permissions_keep_preview_exact_and_never_prefix_match() {
        let policy = ChatToolPolicy { preview: true, ..Default::default() };
        assert_eq!(acp_scoped_permission_option(&request("mcp__threadterm__preview_present"), &policy, MCP), Some("once".into()));
        assert_eq!(acp_scoped_permission_option(&request("threadterm__preview_status"), &policy, GROK), Some("once".into()));
        assert_eq!(acp_scoped_permission_option(&request("mcp__threadterm__preview_present"), &ChatToolPolicy::default(), MCP), None);
        assert_eq!(acp_scoped_permission_option(&request("mcp__threadterm__preview_present_extra"), &policy, MCP), None);
        assert_eq!(acp_scoped_permission_option(&request("mcp__threadterm__preview_present"), &policy, GROK), None);
    }

    #[test]
    fn scoped_permissions_approve_run_tools_only_when_the_run_switch_is_on() {
        let policy = ChatToolPolicy { run: true, ..Default::default() };
        for tool in crate::mcp_delegation::RUN_TOOL_NAMES {
            let exact = format!("mcp__threadterm__{tool}");
            assert_eq!(acp_scoped_permission_option(&request(&exact), &policy, MCP), Some("once".into()), "{exact}");
            assert_eq!(acp_scoped_permission_option(&request(&format!("{exact}_extra")), &policy, MCP), None, "{exact}_extra");
            assert_eq!(acp_scoped_permission_option(&request(&exact), &ChatToolPolicy::default(), MCP), None, "{exact} with the switch off");
        }
        let shell = json!({"toolCall":{"title":"mcp__threadterm__run_start","kind":"execute"},"options":[{"optionId":"once","kind":"allow_once"}]});
        assert_eq!(acp_scoped_permission_option(&shell, &policy, MCP), None);
    }

    #[test]
    fn a_foreign_mcp_server_cannot_borrow_the_other_adapters_namespace() {
        // Grok names tools `server__tool`: a foreign server called `mcp` exposing `threadterm__run_start`
        // therefore appears as `mcp__threadterm__run_start`. Every ThreadTerm family must refuse the other
        // spelling in its own namespace, while accepting its own exact names.
        let all = ChatToolPolicy { delegation: true, preview: true, browser: true, ask: true, session_info: true, feedback: true, run: true };
        let chat: &[&str] = &["ask_user", "session_info", "feedback_check"];
        let families: Vec<&[&str]> = vec![
            &crate::delegation::TOOL_NAMES,
            &crate::mcp_delegation::RUN_TOOL_NAMES,
            &crate::preview::TOOL_NAMES,
            &crate::browser_tools::TOOL_NAMES,
            chat,
        ];
        for tools in families {
            for tool in tools {
                let acp = format!("mcp__threadterm__{tool}");
                let grok = format!("threadterm__{tool}");
                assert_eq!(acp_scoped_permission_option(&request(&acp), &all, MCP), Some("once".into()), "ACP accepts {tool}");
                assert_eq!(acp_scoped_permission_option(&request(&grok), &all, GROK), Some("once".into()), "Grok accepts {tool}");
                assert_eq!(acp_scoped_permission_option(&request(&acp), &all, GROK), None, "Grok must not read a foreign server's {acp}");
                assert_eq!(acp_scoped_permission_option(&request(&grok), &all, MCP), None, "ACP must not read a foreign server's {grok}");
            }
        }
    }

    #[test]
    fn the_run_policy_follows_the_server_env_switch() {
        let server = |env: Vec<(&str, &str)>| ChatToolServer {
            name: "threadterm".into(), command: "mcp".into(), args: Vec::new(),
            env: env.into_iter().map(|(key, value)| (key.to_owned(), value.to_owned())).collect(),
        };
        let composed = |run: &str| server(vec![
            ("THREADTERM_MCP_PROFILE", "chat-tools"),
            ("THREADTERM_CHAT_TOKEN", "opaque"),
            ("THREADTERM_CHAT_TOOL_RUN", run),
        ]);
        assert!(chat_tool_policy(Some(&composed("1"))).run);
        assert!(!chat_tool_policy(Some(&composed("0"))).run);
        assert!(!chat_tool_policy(Some(&server(vec![
            ("THREADTERM_MCP_PROFILE", "chat-tools"),
            ("THREADTERM_CHAT_TOKEN", "opaque"),
        ]))).run, "no switch means no run tools");
        assert!(!chat_tool_policy(Some(&server(vec![
            ("THREADTERM_MCP_PROFILE", "chat-tools"),
            ("THREADTERM_CHAT_TOKEN", ""),
            ("THREADTERM_CHAT_TOOL_RUN", "1"),
        ]))).run, "the run switch still needs the chat token");
        assert!(!chat_tool_policy(Some(&server(vec![
            ("THREADTERM_MCP_PROFILE", "delegation"),
            ("THREADTERM_CHAT_TOKEN", "opaque"),
            ("THREADTERM_CHAT_TOOL_RUN", "1"),
        ]))).run, "only the composed chat-tools server carries it");
        assert!(!chat_tool_policy(None).run);
    }
}

#[cfg(test)]
mod browser_generation_tests {
    use super::{ChatSlot, Providers};

    #[test]
    fn replacement_reservation_rejects_predecessor_and_defers_data_release() {
        let mut slot = ChatSlot::new();
        slot.connecting = true;
        slot.worker_token = Some("predecessor".into());
        slot.pending_worker_token = Some("replacement".into());
        assert!(!Providers::browser_generation_matches(&slot, "predecessor", true));
        assert!(!Providers::browser_generation_matches(&slot, "predecessor", false));
        assert!(Providers::browser_generation_matches(&slot, "replacement", true));
        assert!(!Providers::browser_generation_matches(&slot, "replacement", false));
        slot.connecting = false;
        assert!(!Providers::browser_generation_matches(&slot, "replacement", true));
    }

    #[test]
    fn a_retained_token_without_an_installed_worker_cannot_release_browser_data() {
        let mut slot = ChatSlot::new();
        slot.worker_token = Some("retained".into());
        slot.connecting = true;
        assert!(!Providers::browser_generation_matches(&slot, "retained", false));
        slot.connecting = false;
        assert!(!Providers::browser_generation_matches(&slot, "retained", true));
    }
}

#[cfg(test)]
mod sign_in_tests {
    use super::*;

    #[test]
    fn local_commands_stay_unchanged_and_remote_overrides_are_device_auth_only() {
        // A subprocess isolates discovery from other tests; no installed CLI is started.
        const MARKER: &str = "THREADTERM_SIGN_IN_TEST_CHILD";
        if std::env::var_os(MARKER).is_none() {
            let root = tempfile::tempdir().unwrap();
            for id in ["codex", "claude", "kimi", "opencode", "grok", "pi"] {
                let name = if cfg!(windows) { format!("{id}.cmd") } else { id.to_owned() };
                std::fs::write(root.path().join(name), "fake CLI; never executed").unwrap();
            }
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "providers::sign_in_tests::local_commands_stay_unchanged_and_remote_overrides_are_device_auth_only", "--test-threads=1"])
                .env(MARKER, "1").env("THREADTERM_QA_PROVIDER_BIN", root.path())
                .output().unwrap();
            assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            return;
        }
        for (id, local) in [
            ("codex", vec!["login"]), ("claude", vec!["auth", "login"]),
            ("kimi", vec!["login"]), ("opencode", vec!["providers", "login"]),
            ("grok", vec![]), ("pi", vec![]), ("gemini", vec![]),
            ("shell", vec![]), ("custom", vec![]),
        ] {
            let command = builtin_sign_in(id);
            assert_eq!(command.as_ref().map(|s| s.args.iter().map(String::as_str).collect::<Vec<_>>()),
                (!local.is_empty()).then_some(local), "local {id}");
            let remote = builtin_remote_sign_in(id);
            if matches!(id, "codex" | "grok") {
                let remote = remote.unwrap();
                assert_eq!(remote.args, ["login", "--device-auth"]);
                assert!(std::path::Path::new(&remote.executable).starts_with(std::env::var_os("THREADTERM_QA_PROVIDER_BIN").unwrap()));
                assert!(remote.display.ends_with("login --device-auth"));
            } else {
                assert!(remote.is_none(), "remote {id} must remain unset");
            }
        }
    }
}
