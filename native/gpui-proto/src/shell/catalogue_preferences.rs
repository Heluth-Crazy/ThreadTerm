//! Durable, native-only catalogue presentation state.
//!
//! The renderer keeps these choices outside runtime settings: they describe how
//! this installation presents the catalogue, not shared project/session data.
//! Keep the file separate from browser and settings preferences so a catalogue
//! click cannot overwrite unrelated options. Each update reloads the latest
//! file and changes one preference family before an atomic replace; detached
//! windows therefore preserve one another's view and shelf changes.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context as _, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Shell;
use super::sidebar_modes::SidebarMode;

const FILE: &str = "catalogue-preferences.json";
static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MachinePreference {
    pub(super) mode: SidebarMode,
    pub(super) project: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
struct SavedSidebar {
    mode: Option<SidebarMode>,
    project: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Preferences {
    pub(super) closed_projects: BTreeSet<String>,
    pub(super) closed_branches: BTreeSet<String>,
    pub(super) open_folds: BTreeSet<String>,
    recent: bool,
    sidebar_by_machine: BTreeMap<String, SavedSidebar>,
    pub(super) settled_open: bool,
    /// Session id → when it was last brought back from 已归档 (Unix seconds). Automatic archiving counts a session as
    /// quiet from this time at the earliest, so a session restored by hand is not archived again at the next sweep.
    pub(super) restored_at: BTreeMap<String, u64>,
    /// Preserve fields written by a newer native build during a downgrade.
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

/// A restore older than the longest automatic-archiving choice (30 days) no longer matters.
const RESTORE_KEEP_SECS: u64 = 31 * 86_400;

impl Default for Preferences {
    fn default() -> Self {
        Self {
            closed_projects: BTreeSet::new(),
            closed_branches: BTreeSet::new(),
            open_folds: BTreeSet::new(),
            recent: false,
            sidebar_by_machine: BTreeMap::new(),
            settled_open: false,
            restored_at: BTreeMap::new(),
            extra: BTreeMap::new(),
        }
    }
}

impl Preferences {
    pub(super) fn machine(&self, id: &str) -> MachinePreference {
        let saved = self.sidebar_by_machine.get(id);
        let legacy = if self.recent {
            SidebarMode::Sessions
        } else {
            SidebarMode::Worktree
        };
        MachinePreference {
            mode: saved.and_then(|p| p.mode).unwrap_or(legacy),
            project: saved.and_then(|p| p.project.clone()),
        }
    }

    pub(super) fn load(root: Option<&Path>) -> Self {
        let Some(path) = root.map(|root| root.join(FILE)) else {
            return Self::default();
        };
        std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self, root: &Path) -> Result<()> {
        std::fs::create_dir_all(root)
            .with_context(|| format!("creating native data directory {}", root.display()))?;
        let mut file = tempfile::NamedTempFile::new_in(root).with_context(|| {
            format!(
                "creating temporary catalogue preferences in {}",
                root.display()
            )
        })?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.persist(root.join(FILE))
            .map_err(|error| anyhow!(error.error))?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) enum FoldKind {
    Project,
    Branch,
    Disclosure,
}

enum Change<'a> {
    Fold {
        kind: FoldKind,
        key: &'a str,
        open: bool,
    },
    AllFolds {
        closed_projects: BTreeSet<String>,
        closed_branches: BTreeSet<String>,
        open_folds: BTreeSet<String>,
    },
    View {
        machine: &'a str,
        mode: SidebarMode,
    },
    Scope {
        machine: &'a str,
        project: Option<&'a str>,
    },
    Settled {
        open: bool,
    },
    Restored {
        ids: &'a [String],
        at: u64,
    },
}

fn update(root: Option<&Path>, change: Change<'_>) -> Result<()> {
    let Some(root) = root else {
        return Ok(());
    };
    // Catalogue writes happen only from click/open actions, never from render.
    // Serializing them also makes the read/modify/write merge safe for every
    // Shell in this process.
    let _guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut preferences = Preferences::load(Some(root));
    match change {
        Change::Fold { kind, key, open } => {
            let set = match kind {
                FoldKind::Project => &mut preferences.closed_projects,
                FoldKind::Branch => &mut preferences.closed_branches,
                FoldKind::Disclosure => &mut preferences.open_folds,
            };
            // Project/branch sets store closed keys; disclosure sets store open keys.
            let present = match kind {
                FoldKind::Project | FoldKind::Branch => !open,
                FoldKind::Disclosure => open,
            };
            if present {
                set.insert(key.to_owned());
            } else {
                set.remove(key);
            }
        }
        Change::AllFolds {
            closed_projects,
            closed_branches,
            open_folds,
        } => {
            preferences.closed_projects = closed_projects;
            preferences.closed_branches = closed_branches;
            preferences.open_folds = open_folds;
        }
        Change::View { machine, mode } => {
            preferences
                .sidebar_by_machine
                .entry(machine.to_owned())
                .or_default()
                .mode = Some(mode);
        }
        Change::Scope { machine, project } => {
            preferences
                .sidebar_by_machine
                .entry(machine.to_owned())
                .or_default()
                .project = project.map(str::to_owned);
        }
        Change::Settled { open } => preferences.settled_open = open,
        Change::Restored { ids, at } => {
            preferences
                .restored_at
                .retain(|_, when| at.saturating_sub(*when) <= RESTORE_KEEP_SECS);
            for id in ids {
                preferences.restored_at.insert(id.clone(), at);
            }
        }
    }
    preferences.save(root)
}

impl Shell {
    fn report_catalogue_preference_error(&self, operation: &str, result: Result<()>) {
        if let Err(error) = result {
            eprintln!("catalogue preferences {operation}: {error:#}");
        }
    }

    pub(super) fn persist_catalogue_fold(&self, kind: FoldKind, key: &str, open: bool) {
        self.report_catalogue_preference_error(
            "write fold",
            update(
                self.catalogue_preferences_root.as_deref(),
                Change::Fold { kind, key, open },
            ),
        );
    }

    pub(super) fn persist_all_catalogue_folds(&self) {
        self.report_catalogue_preference_error(
            "write folds",
            update(
                self.catalogue_preferences_root.as_deref(),
                Change::AllFolds {
                    closed_projects: self.closed_projects.iter().cloned().collect(),
                    closed_branches: self.closed_branches.iter().cloned().collect(),
                    open_folds: self.open_folds.iter().cloned().collect(),
                },
            ),
        );
    }

    pub(super) fn persist_catalogue_view(&self) {
        self.report_catalogue_preference_error(
            "write view",
            update(
                self.catalogue_preferences_root.as_deref(),
                Change::View {
                    machine: self.machine.as_ref().map_or("local", |m| m.id.as_str()),
                    mode: self.catalogue_state.mode,
                },
            ),
        );
    }

    pub(super) fn persist_catalogue_scope(&self) {
        self.report_catalogue_preference_error(
            "write project scope",
            update(
                self.catalogue_preferences_root.as_deref(),
                Change::Scope {
                    machine: self.machine.as_ref().map_or("local", |m| m.id.as_str()),
                    project: self.catalogue_state.scope_project.as_deref(),
                },
            ),
        );
    }

    pub(super) fn persist_restored(&self, ids: &[String], at: u64) {
        self.report_catalogue_preference_error(
            "write restored sessions",
            update(
                self.catalogue_preferences_root.as_deref(),
                Change::Restored { ids, at },
            ),
        );
    }

    pub(super) fn persist_settled_shelf(&self) {
        self.report_catalogue_preference_error(
            "write settled shelf",
            update(
                self.catalogue_preferences_root.as_deref(),
                Change::Settled {
                    open: self.settled_open,
                },
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_invalid_files_use_safe_defaults() {
        let root = tempfile::tempdir().unwrap();
        let missing = Preferences::load(Some(root.path()));
        assert!(!missing.recent);
        assert!(!missing.settled_open);

        std::fs::write(root.path().join(FILE), b"not json").unwrap();
        let invalid = Preferences::load(Some(root.path()));
        assert!(invalid.open_folds.is_empty());
    }

    #[test]
    fn restore_times_persist_and_drop_after_the_longest_archive_choice() {
        let root = tempfile::tempdir().unwrap();
        let ids = ["a".to_owned(), "b".to_owned()];
        update(Some(root.path()), Change::Restored { ids: &ids, at: 1_000 }).unwrap();
        update(Some(root.path()), Change::Settled { open: true }).unwrap();
        let saved = Preferences::load(Some(root.path()));
        assert_eq!(saved.restored_at.get("a"), Some(&1_000));
        assert!(saved.settled_open);
        // 32 days later: a new restore of "c" drops the month-old entries.
        let later = 1_000 + 32 * 86_400;
        update(Some(root.path()), Change::Restored { ids: &["c".to_owned()], at: later }).unwrap();
        let saved = Preferences::load(Some(root.path()));
        assert_eq!(saved.restored_at.keys().collect::<Vec<_>>(), ["c"]);
    }

    #[test]
    fn absent_root_keeps_fixture_state_in_memory_only() {
        update(
            None,
            Change::View {
                machine: "local",
                mode: SidebarMode::Sessions,
            },
        )
        .unwrap();
        update(
            None,
            Change::Fold {
                kind: FoldKind::Disclosure,
                key: "older:fixture",
                open: true,
            },
        )
        .unwrap();
    }

    #[test]
    fn field_level_updates_preserve_other_and_future_preferences() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join(FILE),
            br#"{
                "closedProjects":["project-a"],
                "openFolds":["older:a"],
                "recent":false,
                "settledOpen":true,
                "futureOption":{"kept":true}
            }"#,
        )
        .unwrap();

        update(
            Some(root.path()),
            Change::View {
                machine: "local",
                mode: SidebarMode::Sessions,
            },
        )
        .unwrap();
        update(
            Some(root.path()),
            Change::Fold {
                kind: FoldKind::Disclosure,
                key: "other:a",
                open: true,
            },
        )
        .unwrap();

        let saved = Preferences::load(Some(root.path()));
        assert_eq!(saved.machine("local").mode, SidebarMode::Sessions);
        assert!(saved.settled_open);
        assert!(saved.closed_projects.contains("project-a"));
        assert!(saved.open_folds.contains("older:a"));
        assert!(saved.open_folds.contains("other:a"));
        assert_eq!(saved.extra["futureOption"]["kept"], true);
    }

    #[test]
    fn mode_and_scope_are_local_to_the_machine_and_migrate_legacy_recent() {
        let root = tempfile::tempdir().unwrap();
        let dir = Some(root.path());
        std::fs::write(
            root.path().join(FILE),
            br#"{"recent":true,"settledOpen":true}"#,
        )
        .unwrap();
        assert_eq!(
            Preferences::load(dir).machine("local").mode,
            SidebarMode::Sessions
        );
        update(
            dir,
            Change::View {
                machine: "peer",
                mode: SidebarMode::Worktree,
            },
        )
        .unwrap();
        update(
            dir,
            Change::Scope {
                machine: "local",
                project: Some("p1"),
            },
        )
        .unwrap();
        let saved = Preferences::load(dir);
        assert_eq!(
            saved.machine("peer"),
            MachinePreference {
                mode: SidebarMode::Worktree,
                project: None
            }
        );
        assert_eq!(
            saved.machine("local"),
            MachinePreference {
                mode: SidebarMode::Sessions,
                project: Some("p1".into())
            }
        );
        assert!(saved.settled_open);
        update(
            dir,
            Change::Scope {
                machine: "local",
                project: None,
            },
        )
        .unwrap();
        assert!(Preferences::load(dir).machine("local").project.is_none());
    }

    #[test]
    fn project_and_branch_preferences_store_closed_semantics() {
        let root = tempfile::tempdir().unwrap();
        update(
            Some(root.path()),
            Change::Fold {
                kind: FoldKind::Project,
                key: "project-a",
                open: false,
            },
        )
        .unwrap();
        update(
            Some(root.path()),
            Change::Fold {
                kind: FoldKind::Branch,
                key: "branch-a",
                open: false,
            },
        )
        .unwrap();
        update(
            Some(root.path()),
            Change::Fold {
                kind: FoldKind::Project,
                key: "project-a",
                open: true,
            },
        )
        .unwrap();

        let saved = Preferences::load(Some(root.path()));
        assert!(!saved.closed_projects.contains("project-a"));
        assert!(saved.closed_branches.contains("branch-a"));
    }
}
