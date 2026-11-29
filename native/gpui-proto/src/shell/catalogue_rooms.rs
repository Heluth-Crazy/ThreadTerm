//! Local archive-shelf metadata for group chats.
//!
//! The shared release runtime deliberately omits archived rooms from `group.list`.
//! Keep the last successful `group.archive` receipt locally so the sidebar can
//! offer the required restore entry without changing that runtime contract.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write as _;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context as _, Result, anyhow};
use serde::{Deserialize, Serialize};
use threadterm_client::protocol::group::{Group, GroupSummary};

const FILE_PREFIX: &str = "catalogue-archived-rooms";
static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ArchivedRoom {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) project_id: Option<String>,
    pub(super) worktree_path: Option<String>,
    pub(super) updated_at: String,
}

impl ArchivedRoom {
    fn from_group(group: &Group) -> Self {
        let GroupSummary {
            id,
            title,
            project_id,
            worktree_path,
            updated_at,
            ..
        } = &group.summary;
        Self {
            id: id.clone(),
            title: title.clone(),
            project_id: project_id.clone(),
            worktree_path: worktree_path.clone(),
            updated_at: updated_at.clone(),
        }
    }
}

/// Per-machine observations held in catalogue state. Shelf rendering reads this
/// cache and never reaches the filesystem.
#[derive(Default)]
pub(super) struct RoomsState {
    pub(super) entries: Vec<ArchivedRoom>,
    pub(super) hydrated: bool,
    revisions: std::collections::HashMap<String, u64>,
}

impl RoomsState {
    pub(super) fn hydrate(&mut self, root: Option<&Path>, machine: &str) {
        if !self.hydrated {
            self.entries = load(root, machine);
            self.hydrated = true;
        }
    }

    /// Reads, mutation replies and other windows can arrive out of order.
    /// The runtime revision orders observations of this room alone.
    pub(super) fn observe(&mut self, group: &Group) -> bool {
        let key = &group.summary.id;
        if self
            .revisions
            .get(key)
            .is_some_and(|revision| *revision > group.revision)
        {
            return false;
        }
        self.revisions.insert(key.clone(), group.revision);
        self.entries.retain(|room| room.id != *key);
        if group.archived {
            self.entries.push(ArchivedRoom::from_group(group));
        }
        true
    }
}

fn path(root: &Path, machine: &str) -> std::path::PathBuf {
    let mut hasher = DefaultHasher::new();
    machine.hash(&mut hasher);
    root.join(format!("{FILE_PREFIX}-{:016x}.json", hasher.finish()))
}

pub(super) fn load(root: Option<&Path>, machine: &str) -> Vec<ArchivedRoom> {
    let Some(root) = root else { return Vec::new() };
    let mut rooms: Vec<ArchivedRoom> = std::fs::read(path(root, machine))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    rooms.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
    rooms
}

fn save(root: &Path, machine: &str, rooms: &[ArchivedRoom]) -> Result<()> {
    std::fs::create_dir_all(root)
        .with_context(|| format!("creating native data directory {}", root.display()))?;
    let mut file = tempfile::NamedTempFile::new_in(root)
        .with_context(|| format!("creating room archive metadata in {}", root.display()))?;
    file.write_all(&serde_json::to_vec_pretty(rooms)?)?;
    file.persist(path(root, machine))
        .map_err(|error| anyhow!(error.error))?;
    Ok(())
}

pub(super) fn record(root: Option<&Path>, machine: &str, group: &Group) -> Result<()> {
    let Some(root) = root else { return Ok(()) };
    let _guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut rooms = load(Some(root), machine);
    rooms.retain(|room| room.id != group.summary.id);
    if group.archived {
        rooms.push(ArchivedRoom::from_group(group));
    }
    save(root, machine, &rooms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn group(archived: bool) -> Group {
        serde_json::from_value(json!({
            "id":"room-a", "title":"Release discussion", "projectId":"project-a",
            "worktreePath":"D:/work", "updatedAt":"2026-11-28T12:00:00Z", "members":[],
            "cwd":"D:/work", "revision":3, "messages":[], "archived":archived,
            "filesCheck":null, "before":null
        }))
        .unwrap()
    }

    #[test]
    fn missing_room_archive_file_is_empty() {
        let root = tempfile::tempdir().unwrap();
        assert!(load(Some(root.path()), "local").is_empty());
    }

    #[test]
    fn archive_receipt_survives_restart_and_restore_removes_it() {
        let root = tempfile::tempdir().unwrap();
        record(Some(root.path()), "local", &group(true)).unwrap();
        let rooms = load(Some(root.path()), "local");
        assert_eq!(rooms.len(), 1);
        assert_eq!(rooms[0].id, "room-a");
        assert_eq!(rooms[0].project_id.as_deref(), Some("project-a"));

        record(Some(root.path()), "local", &group(false)).unwrap();
        assert!(load(Some(root.path()), "local").is_empty());
    }

    #[test]
    fn room_archive_files_are_separate_for_each_machine() {
        let root = tempfile::tempdir().unwrap();
        record(Some(root.path()), "machine-a", &group(true)).unwrap();
        assert_eq!(load(Some(root.path()), "machine-a").len(), 1);
        assert!(load(Some(root.path()), "machine-b").is_empty());
    }

    #[test]
    fn stale_discovery_cannot_replace_a_newer_room_observation() {
        let mut rooms = RoomsState::default();
        rooms.hydrate(None, "local");
        let archive = group(true);
        let mut restore = group(false);
        restore.revision += 1;
        assert!(rooms.observe(&restore));
        assert!(!rooms.observe(&archive));
        assert!(rooms.entries.is_empty());
    }

    #[test]
    fn independent_room_receipts_can_complete_in_any_order() {
        let mut state = RoomsState::default();
        let first = group(true);
        let mut other = group(true);
        other.summary.id = "room-b".into();
        other.revision += 2;
        assert!(state.observe(&other));
        assert!(state.observe(&first));
        assert_eq!(state.entries.len(), 2);
    }
}
