//! Resolves the checkout line on a flat session card.
//!
//! A catalogue session can name a canonical worktree, only a project root, or
//! an historical path that Git no longer reports. Keeping that distinction in
//! one resolver prevents cards and rooms from disagreeing about their scope.

use std::collections::HashMap;

use threadterm_client::protocol::Worktree;

use crate::sidebar::{ProjectRow, canonical};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CheckoutMetadata {
    pub(super) display: String,
    pub(super) tooltip: String,
    pub(super) icon: &'static str,
}

fn folder_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(trimmed)
        .to_owned()
}

fn unbound(zh: bool) -> CheckoutMetadata {
    CheckoutMetadata {
        display: if zh {
            "未关联工作树"
        } else {
            "No linked worktree"
        }
        .into(),
        tooltip: if zh {
            "此会话没有关联的项目工作树"
        } else {
            "This session has no linked project worktree"
        }
        .into(),
        icon: "folder-git-2",
    }
}

/// Uses a session's recorded path when available, otherwise the project root.
/// A branch wins over a folder name. Identical branch names gain their final
/// directory component so two linked worktrees remain distinguishable.
pub(super) fn resolve_checkout(
    project_id: Option<&str>,
    worktree_path: Option<&str>,
    projects: &[ProjectRow],
    trees: &HashMap<String, Vec<Worktree>>,
    zh: bool,
) -> CheckoutMetadata {
    let Some(project_id) = project_id else {
        return unbound(zh);
    };
    let Some(project) = projects.iter().find(|project| project.id == project_id) else {
        return unbound(zh);
    };
    let path = worktree_path.unwrap_or(&project.path);
    let known_trees = trees.get(project_id).map(Vec::as_slice).unwrap_or_default();
    let matching = known_trees
        .iter()
        .find(|tree| canonical(&tree.path) == canonical(path));

    let Some(tree) = matching else {
        return CheckoutMetadata {
            display: folder_name(path),
            tooltip: path.into(),
            icon: "folder-git-2",
        };
    };

    if tree.missing {
        let state = if zh {
            "工作树已删除"
        } else {
            "Missing worktree"
        };
        return CheckoutMetadata {
            display: format!("{state} · {}", folder_name(path)),
            tooltip: path.into(),
            icon: "folder-git-2",
        };
    }

    let display = match tree.branch.as_deref() {
        Some(branch) => {
            let duplicate = known_trees
                .iter()
                .filter(|candidate| {
                    !candidate.missing && candidate.branch.as_deref() == Some(branch)
                })
                .count()
                > 1;
            if duplicate {
                format!("{branch} · {}", folder_name(path))
            } else {
                branch.into()
            }
        }
        None if project.git => format!(
            "{} · {}",
            if zh { "已分离" } else { "Detached" },
            folder_name(path)
        ),
        None => folder_name(path),
    };
    CheckoutMetadata {
        display,
        tooltip: path.into(),
        icon: if tree.branch.is_some() {
            "git-branch"
        } else {
            "folder-git-2"
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> ProjectRow {
        ProjectRow {
            id: "p".into(),
            name: "Project".into(),
            path: "D:/project".into(),
            git: true,
            pinned: false,
        }
    }

    fn tree(path: &str, branch: Option<&str>, missing: bool) -> Worktree {
        Worktree {
            id: path.into(),
            path: path.into(),
            branch: branch.map(str::to_owned),
            is_main: false,
            missing,
        }
    }

    #[test]
    fn resolves_branch_with_canonical_path_and_absolute_tooltip() {
        let trees = HashMap::from([(
            "p".into(),
            vec![tree("D:/project/feature", Some("feat/login"), false)],
        )]);
        let metadata = resolve_checkout(
            Some("p"),
            Some(r"d:\project\feature\"),
            &[project()],
            &trees,
            true,
        );
        assert_eq!(metadata.display, "feat/login");
        assert_eq!(metadata.tooltip, r"d:\project\feature\");
        assert_eq!(metadata.icon, "git-branch");
    }

    #[test]
    fn duplicate_branches_include_the_worktree_directory() {
        let trees = HashMap::from([(
            "p".into(),
            vec![
                tree("D:/project/one", Some("main"), false),
                tree("D:/project/two", Some("main"), false),
            ],
        )]);
        let metadata = resolve_checkout(
            Some("p"),
            Some("D:/project/two"),
            &[project()],
            &trees,
            false,
        );
        assert_eq!(metadata.display, "main · two");
    }

    #[test]
    fn distinguishes_missing_detached_and_unbound_worktrees() {
        let trees = HashMap::from([(
            "p".into(),
            vec![
                tree("D:/project/gone", Some("old"), true),
                tree("D:/project/head", None, false),
            ],
        )]);
        let missing = resolve_checkout(
            Some("p"),
            Some("D:/project/gone"),
            &[project()],
            &trees,
            true,
        );
        assert_eq!(missing.display, "工作树已删除 · gone");
        let detached = resolve_checkout(
            Some("p"),
            Some("D:/project/head"),
            &[project()],
            &trees,
            false,
        );
        assert_eq!(detached.display, "Detached · head");
        assert_eq!(
            resolve_checkout(Some("p"), Some("D:/elsewhere"), &[project()], &trees, false).display,
            "elsewhere"
        );
        assert_eq!(
            resolve_checkout(None, None, &[project()], &trees, true).display,
            "未关联工作树"
        );
    }
}
