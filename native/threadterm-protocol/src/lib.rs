//! The runtime wire types a native ThreadTerm client reads. Names and shapes follow `protocol/index.ts`; only the
//! fields the native UI uses are typed, and unknown fields are ignored, so a newer runtime still parses.

pub mod group;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The wire protocol version used in the HMAC handshake (`PROTOCOL_VERSION` in `runtime/src/lib.rs`).
pub const PROTOCOL_VERSION: u32 = 1;
/// The semantic contract (`PROTOCOL_CONTRACT` in `runtime/src/lib.rs`, `protocol/contract.json`). The runtime
/// refuses a client of another contract, so this has to follow the runtime it talks to.
pub const PROTOCOL_CONTRACT: u32 = 27;
/// Contracts whose methods this client uses unchanged: it answers a runtime of any of them in that runtime's contract.
/// 22 added `pageComments.add`; 23 adds optional session handoff; 24 adds native usage queries and metrics.
/// 25 adds stable usage trend ranks and linked request details.
/// 26 adds the optional appearance (typography, accent, motion) and per-host worktree-preference settings.
/// 27 adds native-session browser page access and its tab registration branch.
/// The app feature-detects additive capabilities, so old runtimes stay usable.
pub const SUPPORTED_CONTRACTS: [u32; 7] = [21, 22, 23, 24, 25, 26, 27];

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
}

/// One row of `project.catalog.list`: a project with its sidebar order and Git summary.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCatalogItem {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub sort_order: f64,
    #[serde(default)]
    pub git: Option<CatalogGit>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogGit {
    #[serde(default)]
    pub available: bool,
    pub branch: Option<String>,
    #[serde(default)]
    pub pending: bool,
}

/// `worktree.list`: a project's Git worktrees (its branches in the sidebar).
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Worktree {
    pub id: String,
    pub path: String,
    pub branch: Option<String>,
    #[serde(default)]
    pub is_main: bool,
    #[serde(default)]
    pub missing: bool,
}

/// `catalog.visibility.list` rows: archived or removed projects, worktrees and sessions.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogVisibility {
    pub kind: String,
    pub id: String,
    pub visibility: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionActivity {
    pub state: String,
    #[serde(default)]
    pub revision: i64,
    pub turn_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDelegation {
    /// The sidebar tree preset sends only parentSessionId and state.
    #[serde(default)]
    pub id: String,
    pub parent_session_id: String,
    /// `starting`, `running`, `awaiting_parent`, `awaiting_user`, `cancelling`, `cancel_failed`, `completed`,
    /// `failed`, `cancelled` or `interrupted`.
    #[serde(default)]
    pub state: String,
    pub branch: Option<String>,
    /// `read_only`, `ask_before_writes`, `writes_in_workspace` or `full_access`.
    pub authority: Option<String>,
    /// Preview of the delegated turn's outcome, for finished delegates.
    pub outcome: Option<String>,
    /// Present only while the runtime reports the delegate quiet (the UI never infers quiet itself).
    pub last_activity_at: Option<String>,
}

/// A turn's captured change: checkpoints before and after it and how many files differ.
#[derive(Clone, Debug, PartialEq, Deserialize)] // ux-w3: Turn retains the captured review range.
#[serde(rename_all = "camelCase")]
pub struct ChatTurnReview {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub file_count: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub project_id: Option<String>,
    pub worktree_path: Option<String>,
    pub title: String,
    pub provider: String,
    /// `terminal` or `chat`.
    pub mode: String,
    pub status: String,
    pub cols: Option<u16>, pub rows: Option<u16>, // parity-p3: recorded PTY grid for archived replay
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub bookmarked: bool,
    /// The revision `session.organize` (pin, bookmark) and the catalogue compare against.
    #[serde(default)]
    pub organization_revision: i64,
    /// The agent's own conversation id; without it the session cannot be continued later (nor released).
    pub native_id: Option<String>,
    /// `review`, `fix`, `research`, `test` or `docs` (整理 → 意图).
    pub intent: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub followed: bool,
    /// The process tree was stopped to free resources; the conversation resumes when it is opened (status `exited`).
    #[serde(default)]
    pub released: bool,
    pub sort_order: Option<f64>,
    pub activity: Option<SessionActivity>,
    pub delegation: Option<SessionDelegation>,
    pub group: Option<group::SessionGroup>,
    pub run: Option<Value>,
    pub code_review: Option<Value>,
    pub terminal_agent: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCapability {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub chat: bool,
    #[serde(default)]
    pub terminal: bool,
    pub version: Option<String>,
    /// `none` when the tool cannot continue a terminal later (such a terminal cannot be released).
    pub terminal_resume_capture: Option<String>,
    /// `authenticated`, `unauthenticated` or `unknown`.
    pub auth: Option<String>,
    pub reason: Option<String>,
    /// The command lines the runtime offers for installing and signing in (`ProviderCommand::display`).
    pub install: Option<Value>,
    #[serde(rename = "signIn")]
    pub sign_in: Option<Value>,
    pub remote_sign_in: Option<Value>, // ux-w3: prefer the remote command on paired computers.
    pub homepage: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceTypography {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_size: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_size: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub composer_follow_chat: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub composer_family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub composer_size: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_size: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_follow_code: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_size: Option<u8>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default)]
    pub revision: i64,
    /// `light`, `dark` or `system`.
    pub theme: Option<String>,
    /// `theme` or a normalized hex color. Missing uses the theme's accent.
    pub appearance_accent: Option<String>,
    /// `system`, `normal`, `reduced` or `off`. Missing follows the system setting.
    pub appearance_motion: Option<String>,
    /// `zh-CN` or `en`.
    pub language: Option<String>,
    #[serde(default)]
    pub appearance_typography: Option<AppearanceTypography>,
    /// Notification switches (`native`, `attention`, `completed`, `sound`, `island`, `islandAlert`, `islandToasts`, …).
    #[serde(default)]
    pub notifications: Option<Value>,
    /// Global shortcut accelerators by action (`showMainWindow`, `floatLastSession`).
    #[serde(default)]
    pub shortcuts: Option<Value>,
    #[serde(default, rename = "lightweightMode")]
    pub lightweight_mode: bool,
    #[serde(default)]
    pub remote_machines: Value,
    /// Preferences for the runtime host that owns this settings snapshot.
    pub worktree_preferences: Option<WorktreePreferences>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Default, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreePreferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_folder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_prefix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_point: Option<String>,
}

/// One 待处理 entry: a session that needs the user or finished (`kind`: approval, waiting, reply, error, quiet,
/// stalled, completed, failed, interrupted, …).
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxItem {
    pub id: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub read: bool,
}

/// `runtime.snapshot`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub epoch: String,
    pub revision: i64,
    pub projects: Vec<Project>,
    pub sessions: Vec<Session>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub providers: Vec<ProviderCapability>,
    /// Items waiting for the user (待处理).
    #[serde(default)]
    pub inbox: Vec<InboxItem>,
}

/// A runtime-resolved local source location attached to a chat part.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub struct FileReference {
    pub path: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
    #[serde(default)]
    pub source_search: bool,
}

// Historical parts may predate reference validation. A malformed optional
// reference should not keep the message itself out of a transcript snapshot.
fn file_references<'de, D>(deserializer: D) -> Result<Vec<FileReference>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let Value::Array(references) = Value::deserialize(deserializer)? else {
        return Ok(Vec::new());
    };
    Ok(references
        .into_iter()
        .take(256)
        .filter_map(|reference| serde_json::from_value(reference).ok())
        .collect())
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatPart {
    /// `text`, `thinking`, `tool`, `approval`, `usage`, `error`, `status`, `subagent` or `plan`.
    #[serde(rename = "type")]
    pub kind: String,
    pub text: Option<String>,
    pub tool_name: Option<String>,
    pub tool_id: Option<String>,
    pub status: Option<String>,
    pub data: Option<Value>,
    #[serde(default, deserialize_with = "file_references")]
    pub file_references: Vec<FileReference>,
    /// Codex marks prose as `commentary` or `final_answer`.
    pub phase: Option<String>,
    #[serde(default)]
    pub automatic: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatItem {
    pub id: String,
    /// `user`, `assistant`, `system` or `tool`.
    pub role: String,
    #[serde(default)]
    pub parts: Vec<ChatPart>,
    #[serde(default)]
    pub created_at: String,
    pub turn_id: Option<String>,
    pub elapsed_ms: Option<f64>,
    /// `completed`, `interrupted`, `failed`, `inProgress` or `unknown`.
    pub turn_status: Option<String>,
    pub turn_origin: Option<String>,
    pub turn_model: Option<String>,
    /// `ChatContextUsage`: input, output, cache and generation time of the turn.
    pub turn_usage: Option<Value>,
    pub turn_review: Option<ChatTurnReview>,
}

/// `chat.snapshot`: the newest page, or the page before `before`. `revision` is the outbox sequence read in the same
/// transaction, so live `chat.item` events with a higher `seq` apply on top of it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSnapshot {
    pub items: Vec<ChatItem>,
    pub revision: i64,
    #[serde(default)]
    pub has_earlier: bool,
    pub next_before: Option<String>,
}

/// A runtime event frame on the control pipe.
#[derive(Clone, Debug, Deserialize)]
pub struct RuntimeEvent {
    pub event: String,
    #[serde(default)]
    pub epoch: String,
    #[serde(default)]
    pub seq: i64,
    #[serde(default)]
    pub data: Value,
}

/// `chat.item` event data: a whole item that replaces the one with the same id (a user item with no parts removes it).
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatItemEvent {
    pub session_id: String,
    pub item: ChatItem,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_chat_item_event_and_ignores_unknown_fields() {
        let event: RuntimeEvent = serde_json::from_value(serde_json::json!({
            "v": 1, "event": "chat.item", "epoch": "e", "seq": 7,
            "data": {"sessionId": "s", "item": {"id": "i", "role": "tool", "createdAt": "t", "future": true,
                "parts": [{"type": "tool", "toolName": "Read", "status": "completed", "data": {"x": 1}}]}}
        }))
        .unwrap();
        let data: ChatItemEvent = serde_json::from_value(event.data).unwrap();
        assert_eq!(data.item.parts[0].tool_name.as_deref(), Some("Read"));
        assert_eq!(event.seq, 7);
    }

    #[test]
    fn appearance_typography_is_optional_and_omits_absent_fields() {
        let legacy: Settings = serde_json::from_value(serde_json::json!({"revision": 4})).unwrap();
        assert_eq!(legacy.appearance_typography, None);

        let typography: AppearanceTypography = serde_json::from_value(serde_json::json!({
            "uiFamily": "Segoe UI", "uiSize": 13, "composerFollowChat": true,
            "codeSize": 12, "terminalSize": 13
        }))
        .unwrap();
        assert_eq!(typography.ui_family.as_deref(), Some("Segoe UI"));
        assert_eq!(typography.ui_size, Some(13));
        assert_eq!(typography.composer_follow_chat, Some(true));
        assert_eq!(
            serde_json::to_value(&typography).unwrap(),
            serde_json::json!({
                "uiFamily": "Segoe UI", "uiSize": 13, "composerFollowChat": true,
                "codeSize": 12, "terminalSize": 13
            })
        );
    }
}
