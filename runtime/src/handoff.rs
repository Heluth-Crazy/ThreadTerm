//! Ephemeral, device-targeted session handoff requests and receipts.
//!
//! These events deliberately bypass the durable outbox. Outbox events are
//! broadcast to every control connection, while a handoff request is visible
//! only to the selected paired computer and receipts are visible only locally.
use crate::{db::Database, devices::DeviceProfile, domain::RpcError, remote_access::RemoteAccess};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::OptionalExtension;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::broadcast;

const REQUEST_TTL: Duration = Duration::from_secs(2 * 60);
const EVENT_CAPACITY: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EventTarget {
    Local,
    Device(String),
}

#[derive(Clone, Debug)]
pub(crate) struct TargetedEvent {
    pub target: EventTarget,
    pub event: &'static str,
    pub data: Value,
}

impl TargetedEvent {
    pub(crate) fn matches(&self, principal: &str) -> bool {
        match &self.target {
            EventTarget::Local => peer_device(principal).is_none(),
            EventTarget::Device(target) => peer_device(principal) == Some(target.as_str()),
        }
    }
}

#[derive(Default)]
struct State {
    requests: HashMap<String, Request>,
}

struct Request {
    session_id: String,
    device_id: String,
    expires_at: DateTime<Utc>,
    delivered: bool,
    resolution: Option<Resolution>,
    expired: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Resolution {
    Opened,
    Declined,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Start {
    session_id: String,
    device_id: String,
    operation_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Acknowledge {
    request_id: String,
    state: AckState,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum AckState {
    Delivered,
    Opened,
    Declined,
}

pub(crate) struct Handoffs {
    state: Arc<Mutex<State>>,
    events: broadcast::Sender<TargetedEvent>,
    ttl: Duration,
}

impl Default for Handoffs {
    fn default() -> Self {
        Self::new(REQUEST_TTL)
    }
}

impl Handoffs {
    fn new(ttl: Duration) -> Self {
        Self {
            state: Arc::default(),
            events: broadcast::channel(EVENT_CAPACITY).0,
            ttl,
        }
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<TargetedEvent> {
        self.events.subscribe()
    }

    pub(crate) fn dispatch(
        &self,
        db: &Database,
        remote: Option<&Arc<RemoteAccess>>,
        principal: &str,
        method: &str,
        params: &Value,
    ) -> Option<Result<Value, RpcError>> {
        match method {
            "session.handoff" => Some(self.start(db, remote, principal, params)),
            "session.handoffAck" => Some(self.acknowledge(principal, params)),
            _ => None,
        }
    }

    fn start(
        &self,
        db: &Database,
        remote: Option<&Arc<RemoteAccess>>,
        principal: &str,
        params: &Value,
    ) -> Result<Value, RpcError> {
        if peer_device(principal).is_some() {
            return Err(rpc(
                "peer_forbidden",
                "Only this computer can send a session",
            ));
        }
        let request: Start = parse(params)?;
        validate_id(&request.session_id)?;
        validate_id(&request.device_id)?;
        validate_id(&request.operation_id)?;

        {
            let state = self.state.lock().map_err(|_| internal())?;
            if let Some(existing) = state.requests.get(&request.operation_id) {
                if existing.session_id != request.session_id
                    || existing.device_id != request.device_id
                {
                    return Err(rpc(
                        "operation_conflict",
                        "The operation ID belongs to another handoff",
                    ));
                }
                if existing.expired || Utc::now() >= existing.expires_at {
                    return Err(rpc("handoff_expired", "The handoff request has expired"));
                }
                return Ok(json!({
                    "requestId": request.operation_id,
                }));
            }
        }

        let session = db
            .session_by_id(&request.session_id)
            .map_err(|_| internal())?
            .ok_or_else(|| rpc("session_not_found", "The session no longer exists"))?;
        let remote =
            remote.ok_or_else(|| rpc("device_offline", "The selected computer is offline"))?;
        let device = remote
            .devices
            .list()
            .map_err(|_| internal())?
            .into_iter()
            .find(|device| device.id == request.device_id)
            .ok_or_else(|| rpc("device_offline", "The selected computer is offline"))?;
        if device.revoked_at.is_some() {
            return Err(rpc(
                "device_revoked",
                "The selected computer is no longer paired",
            ));
        }
        if device.profile != DeviceProfile::Desktop {
            return Err(rpc(
                "unsupported_device",
                "Session handoff supports paired computers",
            ));
        }
        if !remote.peers.connected(&device.id) {
            return Err(rpc("device_offline", "The selected computer is offline"));
        }

        let (project_name, branch) = session_metadata(db, &session)?;
        let expires_at =
            Utc::now() + chrono::Duration::from_std(self.ttl).map_err(|_| internal())?;
        let expires_at_text = timestamp(&expires_at);
        let request_id = request.operation_id;
        let stored = Request {
            session_id: session.id.clone(),
            device_id: device.id.clone(),
            expires_at,
            delivered: false,
            resolution: None,
            expired: false,
        };
        {
            let mut state = self.state.lock().map_err(|_| internal())?;
            // A concurrent retry can arrive after the initial replay check.
            if let Some(existing) = state.requests.get(&request_id) {
                if existing.session_id != stored.session_id
                    || existing.device_id != stored.device_id
                {
                    return Err(rpc(
                        "operation_conflict",
                        "The operation ID belongs to another handoff",
                    ));
                }
                if existing.expired || Utc::now() >= existing.expires_at {
                    return Err(rpc("handoff_expired", "The handoff request has expired"));
                }
                return Ok(json!({"requestId":request_id}));
            }
            state.requests.insert(request_id.clone(), stored);
        }

        let data = json!({
            "requestId": request_id,
            "sessionId": session.id,
            "title": session.title,
            "projectName": project_name.unwrap_or_default(),
            "branch": branch.unwrap_or_default(),
            "fromName": computer_name(),
            "expiresAt": expires_at_text,
        });
        self.publish(TargetedEvent {
            target: EventTarget::Device(device.id),
            event: "session.handoffRequested",
            data,
        });
        self.schedule_expiry(request_id.clone());
        Ok(json!({"requestId":request_id}))
    }

    fn acknowledge(&self, principal: &str, params: &Value) -> Result<Value, RpcError> {
        let Some(device) = peer_device(principal) else {
            return Err(rpc(
                "peer_forbidden",
                "Only the receiving computer can acknowledge a handoff",
            ));
        };
        let acknowledge: Acknowledge = parse(params)?;
        validate_id(&acknowledge.request_id)?;
        let mut state = self.state.lock().map_err(|_| internal())?;
        let request = state
            .requests
            .get_mut(&acknowledge.request_id)
            .ok_or_else(|| {
                rpc(
                    "handoff_not_found",
                    "The handoff request is no longer available",
                )
            })?;
        if request.device_id != device {
            return Err(rpc(
                "peer_forbidden",
                "This handoff belongs to another computer",
            ));
        }
        if request.expired || Utc::now() >= request.expires_at {
            if !request.expired && request.resolution.is_none() {
                request.expired = true;
                self.publish(receipt(
                    &acknowledge.request_id,
                    &request.device_id,
                    "expired",
                ));
            }
            return Err(rpc("handoff_expired", "The handoff request has expired"));
        }
        let receipt_state = match acknowledge.state {
            AckState::Delivered if request.delivered => None,
            AckState::Delivered if request.resolution.is_some() => {
                return Err(rpc(
                    "handoff_resolved",
                    "The handoff request was already resolved",
                ));
            }
            AckState::Delivered => {
                request.delivered = true;
                Some("delivered")
            }
            AckState::Opened if request.resolution == Some(Resolution::Opened) => None,
            AckState::Declined if request.resolution == Some(Resolution::Declined) => None,
            AckState::Opened if request.resolution.is_none() => {
                request.resolution = Some(Resolution::Opened);
                Some("opened")
            }
            AckState::Declined if request.resolution.is_none() => {
                request.resolution = Some(Resolution::Declined);
                Some("declined")
            }
            AckState::Opened | AckState::Declined => {
                return Err(rpc(
                    "handoff_resolved",
                    "The handoff request was already resolved",
                ));
            }
        };
        if let Some(receipt_state) = receipt_state {
            self.publish(receipt(
                &acknowledge.request_id,
                &request.device_id,
                receipt_state,
            ));
        }
        Ok(Value::Null)
    }

    fn schedule_expiry(&self, request_id: String) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            // Production dispatch always runs under Tokio. Synchronous unit
            // helpers do not need to leave a two-minute background thread.
            return;
        };
        let state = Arc::clone(&self.state);
        let events = self.events.clone();
        let ttl = self.ttl;
        handle.spawn(async move {
            tokio::time::sleep(ttl).await;
            let expires_at = {
                let Ok(mut state) = state.lock() else {
                    return;
                };
                let Some(request) = state.requests.get_mut(&request_id) else {
                    return;
                };
                if !request.expired && request.resolution.is_none() {
                    request.expired = true;
                    let _ = events.send(receipt(&request_id, &request.device_id, "expired"));
                }
                request.expires_at
            };

            // Keep a bounded tombstone for another TTL so duplicate terminal
            // acks and start retries have deterministic results, then reclaim
            // it. The timestamp guard prevents a stale task from deleting a
            // future request if an operation ID is eventually reused.
            tokio::time::sleep(ttl).await;
            if let Ok(mut state) = state.lock() {
                let matches_generation = state
                    .requests
                    .get(&request_id)
                    .is_some_and(|request| request.expires_at == expires_at);
                if matches_generation {
                    state.requests.remove(&request_id);
                }
            }
        });
    }

    fn publish(&self, event: TargetedEvent) {
        // No receiver means that the selected connection closed after the
        // online check. The sender UI owns its ten-second no-delivery state.
        let _ = self.events.send(event);
    }
}

fn receipt(request_id: &str, device_id: &str, state: &str) -> TargetedEvent {
    TargetedEvent {
        target: EventTarget::Local,
        event: "session.handoffReceipt",
        data: json!({"requestId":request_id,"deviceId":device_id,"state":state}),
    }
}

fn peer_device(principal: &str) -> Option<&str> {
    principal
        .strip_prefix("peer:")?
        .split_once(':')
        .map(|(device, _)| device)
}

fn session_metadata(
    db: &Database,
    session: &crate::domain::Session,
) -> Result<(Option<String>, Option<String>), RpcError> {
    let Some(project_id) = session.project_id.as_deref() else {
        return Ok((None, None));
    };
    db.transaction(|tx| {
        let project = tx
            .query_row(
                "SELECT name,path FROM projects WHERE id=?",
                [project_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        let Some((name, project_root)) = project else {
            return Ok((None, None));
        };
        let checkout = session.worktree_path.as_deref().unwrap_or(&project_root);
        #[cfg(windows)]
        let registered = crate::workspace_services::known_worktree_path(tx, project_id, checkout)?;
        #[cfg(not(windows))]
        let registered = Some(checkout.to_owned());
        let branch = registered
            .as_deref()
            .map(|path| {
                tx.query_row(
                    "SELECT branch FROM worktrees WHERE project_id=? AND path=?",
                    rusqlite::params![project_id, path],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()
                .map(Option::flatten)
            })
            .transpose()?
            .flatten();
        Ok((Some(name), branch))
    })
    .map_err(|_| internal())
}

fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "This PC".into())
        .chars()
        .take(80)
        .collect()
}

fn parse<T: for<'de> Deserialize<'de>>(value: &Value) -> Result<T, RpcError> {
    serde_json::from_value(value.clone())
        .map_err(|_| rpc("invalid_request", "Invalid session handoff request"))
}

fn validate_id(value: &str) -> Result<(), RpcError> {
    if value.is_empty() || value.len() > 128 || value.chars().any(char::is_control) {
        Err(rpc("invalid_request", "Invalid session handoff identifier"))
    } else {
        Ok(())
    }
}

fn timestamp(value: &DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn rpc(code: &str, message: &str) -> RpcError {
    RpcError {
        code: code.into(),
        message: message.into(),
        details: None,
    }
}

fn internal() -> RpcError {
    rpc(
        "runtime_error",
        "Session handoff is temporarily unavailable",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(device: &str, expires_at: DateTime<Utc>) -> Request {
        Request {
            session_id: "session".into(),
            device_id: device.into(),
            expires_at,
            delivered: false,
            resolution: None,
            expired: false,
        }
    }

    #[test]
    fn event_targets_distinguish_local_and_exact_peer_device() {
        let local = receipt("request", "device-a", "delivered");
        assert!(local.matches("desktop"));
        assert!(!local.matches("peer:device-a:client-a"));
        let peer = TargetedEvent {
            target: EventTarget::Device("device-a".into()),
            event: "session.handoffRequested",
            data: json!({}),
        };
        assert!(peer.matches("peer:device-a:client-a"));
        assert!(!peer.matches("peer:device-b:client-b"));
        assert!(!peer.matches("desktop"));
    }

    #[tokio::test]
    async fn acknowledgements_are_target_owned_idempotent_resolved_and_expiring() {
        let handoffs = Handoffs::new(Duration::from_millis(30));
        handoffs.state.lock().unwrap().requests.insert(
            "request".into(),
            request("device-a", Utc::now() + chrono::Duration::seconds(1)),
        );
        let mut events = handoffs.subscribe();
        let ack = |principal: &str, state: &str| {
            handoffs.acknowledge(principal, &json!({"requestId":"request","state":state}))
        };
        assert_eq!(
            ack("desktop", "delivered").unwrap_err().code,
            "peer_forbidden"
        );
        assert_eq!(
            ack("peer:device-b:client", "delivered").unwrap_err().code,
            "peer_forbidden"
        );
        assert_eq!(
            ack("peer:device-a:client", "delivered").unwrap(),
            Value::Null
        );
        assert_eq!(events.recv().await.unwrap().data["state"], "delivered");
        assert_eq!(
            ack("peer:device-a:client", "delivered").unwrap(),
            Value::Null
        );
        assert!(
            events.try_recv().is_err(),
            "duplicate ack publishes no duplicate receipt"
        );
        assert_eq!(ack("peer:device-a:client", "opened").unwrap(), Value::Null);
        assert_eq!(events.recv().await.unwrap().data["state"], "opened");
        assert_eq!(ack("peer:device-a:client", "opened").unwrap(), Value::Null);
        assert_eq!(
            ack("peer:device-a:client", "delivered").unwrap(),
            Value::Null
        );
        assert!(
            events.try_recv().is_err(),
            "terminal retries publish no receipt"
        );
        assert_eq!(
            ack("peer:device-a:client", "declined").unwrap_err().code,
            "handoff_resolved"
        );

        handoffs.state.lock().unwrap().requests.insert(
            "terminal-first".into(),
            request("device-a", Utc::now() + chrono::Duration::seconds(1)),
        );
        assert_eq!(
            handoffs
                .acknowledge(
                    "peer:device-a:client",
                    &json!({"requestId":"terminal-first","state":"opened"})
                )
                .unwrap(),
            Value::Null
        );
        assert_eq!(events.recv().await.unwrap().data["state"], "opened");
        handoffs.schedule_expiry("terminal-first".into());
        assert_eq!(
            handoffs
                .acknowledge(
                    "peer:device-a:client",
                    &json!({"requestId":"terminal-first","state":"delivered"})
                )
                .unwrap_err()
                .code,
            "handoff_resolved"
        );
        assert!(
            events.try_recv().is_err(),
            "delivered cannot follow a terminal state"
        );

        handoffs.state.lock().unwrap().requests.insert(
            "expiring".into(),
            request("device-a", Utc::now() + chrono::Duration::milliseconds(15)),
        );
        handoffs.schedule_expiry("expiring".into());
        let expired = tokio::time::timeout(Duration::from_millis(100), async {
            loop {
                let event = events.recv().await.unwrap();
                if event.data["requestId"] == "expiring" {
                    break event;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(expired.data["state"], "expired");
        assert_eq!(
            handoffs
                .acknowledge(
                    "peer:device-a:client",
                    &json!({"requestId":"expiring","state":"opened"})
                )
                .unwrap_err()
                .code,
            "handoff_expired"
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(
            !handoffs
                .state
                .lock()
                .unwrap()
                .requests
                .contains_key("expiring"),
            "expired tombstones are reclaimed after bounded retry retention"
        );
        assert!(
            !handoffs
                .state
                .lock()
                .unwrap()
                .requests
                .contains_key("terminal-first"),
            "resolved tombstones are reclaimed after bounded retry retention"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_delivery_and_open_never_publish_receipts_out_of_order() {
        for index in 0..32 {
            let handoffs = Arc::new(Handoffs::new(Duration::from_secs(1)));
            let request_id = format!("race-{index}");
            handoffs.state.lock().unwrap().requests.insert(
                request_id.clone(),
                request("device-a", Utc::now() + chrono::Duration::seconds(1)),
            );
            let mut events = handoffs.subscribe();
            let barrier = Arc::new(tokio::sync::Barrier::new(3));
            let spawn_ack = |state: &'static str| {
                let handoffs = Arc::clone(&handoffs);
                let barrier = Arc::clone(&barrier);
                let request_id = request_id.clone();
                tokio::spawn(async move {
                    barrier.wait().await;
                    handoffs.acknowledge(
                        "peer:device-a:client",
                        &json!({"requestId":request_id,"state":state}),
                    )
                })
            };
            let delivered = spawn_ack("delivered");
            let opened = spawn_ack("opened");
            barrier.wait().await;
            let delivered = delivered.await.unwrap();
            let opened = opened.await.unwrap();
            assert_eq!(opened.unwrap(), Value::Null);

            let first = events.try_recv().unwrap();
            if delivered.is_ok() {
                assert_eq!(first.data["state"], "delivered");
                assert_eq!(events.try_recv().unwrap().data["state"], "opened");
            } else {
                assert_eq!(delivered.unwrap_err().code, "handoff_resolved");
                assert_eq!(first.data["state"], "opened");
            }
            assert!(events.try_recv().is_err());
        }
    }

    #[test]
    fn metadata_uses_only_the_sessions_exact_checkout_or_project_root() {
        let temp = tempfile::tempdir().unwrap();
        let db = Database::open(&temp.path().join("runtime.sqlite")).unwrap();
        crate::workspace_services::initialize(&db).unwrap();
        let project = db
            .add_project(r"C:\repo", Some("Exact repo"), "metadata-project")
            .unwrap();
        db.transaction(|tx| {
            for (id, path, branch, is_main) in [
                ("main", r"C:\repo", "main", 1),
                ("feature", r"C:\repo-feature", "feature/handoff", 0),
            ] {
                tx.execute(
                    "INSERT INTO worktrees(id,project_id,path,branch,head,is_main,locked) VALUES(?,?,?,?, 'head',?,0)",
                    rusqlite::params![id, project.id, path, branch, is_main],
                )?;
            }
            Ok(())
        })
        .unwrap();
        let session = db
            .create_session(crate::db::CreateSession {
                project_id: Some(&project.id),
                title: Some("Metadata"),
                provider: "shell",
                mode: "terminal",
                native_id: None,
                operation_id: "metadata-session",
            })
            .unwrap();

        let root = db.session_by_id(&session.id).unwrap().unwrap();
        assert_eq!(
            session_metadata(&db, &root).unwrap(),
            (Some("Exact repo".into()), Some("main".into()))
        );

        db.bind_session(&session.id, Some(r"C:\repo-feature"), None)
            .unwrap();
        let linked = db.session_by_id(&session.id).unwrap().unwrap();
        assert_eq!(
            session_metadata(&db, &linked).unwrap(),
            (Some("Exact repo".into()), Some("feature/handoff".into()))
        );

        db.bind_session(&session.id, Some(r"C:\missing-linked-worktree"), None)
            .unwrap();
        let missing = db.session_by_id(&session.id).unwrap().unwrap();
        assert_eq!(
            session_metadata(&db, &missing).unwrap(),
            (Some("Exact repo".into()), None),
            "a missing linked checkout must not borrow the main branch"
        );
    }

    #[cfg(windows)]
    #[test]
    fn metadata_matches_equivalent_windows_paths_only_inside_the_session_project() {
        let temp = tempfile::tempdir().unwrap();
        let db = Database::open(&temp.path().join("runtime.sqlite")).unwrap();
        crate::workspace_services::initialize(&db).unwrap();
        let project = db
            .add_project(r"D:\Repo", Some("Right project"), "windows-path-project")
            .unwrap();
        let other = db
            .add_project(
                r"D:\Other",
                Some("Other project"),
                "windows-path-other-project",
            )
            .unwrap();
        db.transaction(|tx| {
            tx.execute(
                "INSERT INTO worktrees(id,project_id,path,branch,head,is_main,locked) VALUES('right',?,?,'right-branch','head',1,0)",
                rusqlite::params![project.id, r"\\?\D:\Repo"],
            )?;
            // This path has the same Windows key as the right project's row.
            // Project scoping must prevent its different metadata from winning.
            tx.execute(
                "INSERT INTO worktrees(id,project_id,path,branch,head,is_main,locked) VALUES('other',?,?,'wrong-project-branch','head',1,0)",
                rusqlite::params![other.id, "d:/repo/"],
            )?;
            Ok(())
        })
        .unwrap();
        let session = db
            .create_session(crate::db::CreateSession {
                project_id: Some(&project.id),
                title: Some("Windows metadata"),
                provider: "shell",
                mode: "terminal",
                native_id: None,
                operation_id: "windows-path-session",
            })
            .unwrap();
        db.bind_session(&session.id, Some("d:/REPO/"), None)
            .unwrap();
        let session = db.session_by_id(&session.id).unwrap().unwrap();
        assert_eq!(
            session_metadata(&db, &session).unwrap(),
            (Some("Right project".into()), Some("right-branch".into()))
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn metadata_keeps_unix_checkout_matching_case_sensitive() {
        let temp = tempfile::tempdir().unwrap();
        let db = Database::open(&temp.path().join("runtime.sqlite")).unwrap();
        crate::workspace_services::initialize(&db).unwrap();
        let project = db
            .add_project("/Repo", Some("Unix project"), "unix-path-project")
            .unwrap();
        db.transaction(|tx| {
            tx.execute(
                "INSERT INTO worktrees(id,project_id,path,branch,head,is_main,locked) VALUES('unix',?,'/Repo','main','head',1,0)",
                [&project.id],
            )?;
            Ok(())
        })
        .unwrap();
        let session = db
            .create_session(crate::db::CreateSession {
                project_id: Some(&project.id),
                title: Some("Unix metadata"),
                provider: "shell",
                mode: "terminal",
                native_id: None,
                operation_id: "unix-path-session",
            })
            .unwrap();
        db.bind_session(&session.id, Some("/repo"), None).unwrap();
        let session = db.session_by_id(&session.id).unwrap().unwrap();
        assert_eq!(
            session_metadata(&db, &session).unwrap(),
            (Some("Unix project".into()), None)
        );
    }
}
