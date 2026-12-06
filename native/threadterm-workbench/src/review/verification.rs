use std::path::{Component, Path};
use std::time::SystemTime;

use chrono::{DateTime, Local};
use serde::Deserialize;
use serde_json::{Value, json};
use threadterm_client::{
    Client,
    protocol::{Project, Session},
};

use super::Verification;
use crate::{Language, Scope};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Run {
    entry_id: String,
    command: String,
    state: String,
    started_at: String,
    ended_at: Option<String>,
    exit_code: Option<i32>,
}

#[derive(Deserialize)]
struct Recent {
    runs: Vec<Run>,
}

#[derive(Deserialize)]
struct Snapshot {
    projects: Vec<Project>,
    sessions: Vec<Session>,
}

pub(super) fn directory_key(path: &str) -> String {
    let path = path.trim_end_matches(['/', '\\']);
    if path.contains('\\') || path.as_bytes().get(1) == Some(&b':') {
        let path = path.replace('/', "\\");
        if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{unc}").to_lowercase();
        }
        return path.trim_start_matches(r"\\?\").to_lowercase();
    }
    path.to_owned()
}

fn historical_command(config: &Value) -> Option<String> {
    let args = config["args"].as_array()?;
    let last = args.last()?.as_str()?;
    // Quick Launch writes the exact script as the final shell argument.
    let shell_arg = args.iter().rev().nth(1)?.as_str()?.to_ascii_lowercase();
    matches!(shell_arg.as_str(), "/c" | "-c" | "-lc" | "-command").then(|| last.to_owned())
}

/// The recent feed has a seven-day retention window. The launch configuration
/// of an older run still records the command that actually ran on this machine.
async fn older_run(
    client: &Client,
    snapshot: Snapshot,
    project: &str,
    cwd: &str,
) -> anyhow::Result<Option<Run>> {
    let key = directory_key(cwd);
    let Some(session) = snapshot
        .sessions
        .into_iter()
        .filter(|s| {
            s.project_id.as_deref() == Some(project)
                && s.run.is_some()
                && s.worktree_path
                    .as_deref()
                    .is_some_and(|p| directory_key(p) == key)
        })
        .max_by_key(|s| DateTime::parse_from_rfc3339(&s.created_at).ok())
    else {
        return Ok(None);
    };
    let Some(entry) = session.run.as_ref().and_then(|r| r["commandId"].as_str()) else {
        return Ok(None);
    };
    let config: Value = client
        .call("session.config.read", json!({"sessionId": session.id}))
        .await?;
    let Some(command) = historical_command(&config) else {
        return Ok(None);
    };
    let active = matches!(
        session.status.as_str(),
        "starting" | "running" | "waiting" | "idle"
    );
    let state = match (session.status.as_str(), session.exit_code) {
        ("exited", Some(0)) => "completed",
        ("exited", Some(_)) => "failed",
        (status, _) => status,
    };
    Ok(Some(Run {
        entry_id: entry.to_owned(),
        command,
        state: state.to_owned(),
        started_at: session.created_at,
        ended_at: (!active).then_some(session.updated_at),
        exit_code: session.exit_code,
    }))
}

fn result_label(run: &Run, zh: bool) -> String {
    let (cn, en) = match run.state.as_str() {
        "starting" => ("启动中", "Starting"),
        "running" => ("进行中", "Running"),
        "ready" => ("已就绪", "Ready"),
        "completed" => ("通过", "Passed"),
        "failed" => ("出错", "Failed"),
        "stopped" => ("已结束", "Stopped"),
        "interrupted" => ("已中断", "Interrupted"),
        "exited" => ("已结束", "Exited"),
        _ => return run.state.clone(),
    };
    let text = if zh { cn } else { en };
    match run.exit_code {
        Some(code) if code != 0 => format!("{text} ({code})"),
        _ => text.to_owned(),
    }
}

fn changed_since(folder: &Path, paths: &[String], time: SystemTime) -> (usize, bool) {
    // The status response uses repository-relative names. Do not follow Windows
    // paths or symlinks outside the selected worktree to determine freshness.
    let Ok(root) = folder.canonicalize() else {
        return (0, true);
    };
    let mut changed = 0;
    let mut unknown = false;
    for relative in paths {
        let relative = Path::new(relative);
        if !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        {
            unknown = true;
            continue;
        }
        let target = root.join(relative);
        match target.canonicalize() {
            Ok(path) if path.starts_with(&root) => match target
                .symlink_metadata()
                .and_then(|metadata| metadata.modified())
            {
                Ok(modified) => changed += usize::from(modified > time),
                Err(_) => unknown = true,
            },
            Ok(_) => unknown = true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // A deleted or renamed-away path has no file timestamp. Its
                // nearest existing parent's directory-entry timestamp tells
                // whether that absence happened after the successful run.
                let mut parent = target.parent();
                let mut observed = false;
                while let Some(candidate) = parent.filter(|path| path.starts_with(&root)) {
                    match candidate.canonicalize() {
                        Ok(path) if path.starts_with(&root) => {
                            match candidate
                                .symlink_metadata()
                                .and_then(|metadata| metadata.modified())
                            {
                                Ok(modified) => changed += usize::from(modified > time),
                                Err(_) => unknown = true,
                            }
                            observed = true;
                            break;
                        }
                        Ok(_) => {
                            unknown = true;
                            observed = true;
                            break;
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            parent = candidate.parent();
                        }
                        Err(_) => {
                            unknown = true;
                            observed = true;
                            break;
                        }
                    }
                }
                if !observed {
                    unknown = true;
                }
            }
            Err(_) => unknown = true,
        }
    }
    (changed, unknown)
}

/// Called on the background executor after an authoritative branch status read.
pub(super) async fn read(
    client: Client,
    scope: Scope,
    paths: Vec<String>,
    lang: Language,
) -> anyhow::Result<(Verification, Option<String>)> {
    let mut snapshot = None;
    let cwd = match scope.worktree_path {
        Some(path) => path,
        None => {
            let value: Snapshot = client.call("runtime.snapshot", json!({})).await?;
            let Some(project) = value.projects.iter().find(|p| p.id == scope.project_id) else {
                return Ok((Verification::default(), None));
            };
            let path = project.path.clone();
            snapshot = Some(value);
            path
        }
    };
    let recent: Recent = client
        .call(
            "quickLaunch.recent",
            json!({"projectId": scope.project_id, "cwd": cwd}),
        )
        .await?;
    let run = match recent.runs.into_iter().next() {
        Some(run) => run,
        None => {
            let value = match snapshot {
                Some(snapshot) => snapshot,
                None => client.call("runtime.snapshot", json!({})).await?,
            };
            let Some(run) = older_run(&client, value, &scope.project_id, &cwd).await? else {
                return Ok((Verification::default(), None));
            };
            run
        }
    };
    let zh = matches!(lang, Language::Chinese);
    let stamp = run.ended_at.as_ref().unwrap_or(&run.started_at);
    let time = DateTime::parse_from_rfc3339(stamp).ok();
    let remote_freshness_unknown = client.principal.starts_with("peer:") && run.ended_at.is_some();
    let (changed_after_run, local_freshness_unknown) =
        if remote_freshness_unknown || run.ended_at.is_none() {
            (0, false)
        } else if let Some(time) = time.as_ref() {
            changed_since(Path::new(&cwd), &paths, (*time).into())
        } else {
            (0, true)
        };
    let freshness_unknown = remote_freshness_unknown || local_freshness_unknown;
    let result = result_label(&run, zh);
    Ok((
        Verification {
            command: Some(run.command),
            result: Some(result),
            time: Some(time.map_or_else(
                || stamp.clone(),
                |t| t.with_timezone(&Local).format("%m-%d %H:%M").to_string(),
            )),
            changed_after_run,
            freshness_unknown,
        },
        Some(run.entry_id),
    ))
}

#[cfg(test)]
mod tests {
    use super::{Run, changed_since, result_label};
    use std::{
        fs,
        time::{Duration, SystemTime},
    };

    #[test]
    fn verification_counts_changes_after_run_and_clears_after_rerun() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        fs::write(root.join("changed.txt"), "edited").unwrap();
        let names = ["changed.txt".into(), "missing".into()];
        assert_eq!(
            changed_since(&root, &names, SystemTime::UNIX_EPOCH),
            (2, false)
        );
        assert_eq!(
            changed_since(&root, &names, SystemTime::now() + Duration::from_secs(10)),
            (0, false)
        );
        fs::remove_file(root.join("changed.txt")).unwrap();
        fs::remove_dir(root).unwrap();
    }
    #[test]
    fn verification_only_counts_newer_files_inside_its_worktree() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let worktree = root.join("worktree");
        let sibling = root.join("sibling");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&worktree).unwrap();
        fs::create_dir(&sibling).unwrap();
        fs::write(worktree.join("changed.txt"), "edited").unwrap();
        fs::write(sibling.join("outside.txt"), "outside").unwrap();
        let names = [
            "changed.txt".into(),
            "../sibling/outside.txt".into(),
            "missing.txt".into(),
        ];
        assert_eq!(
            changed_since(&worktree, &names, SystemTime::UNIX_EPOCH),
            (2, true)
        );
        fs::remove_file(sibling.join("outside.txt")).unwrap();
        fs::remove_file(worktree.join("changed.txt")).unwrap();
        fs::remove_dir(&sibling).unwrap();
        fs::remove_dir(&worktree).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn unverifiable_relative_path_makes_freshness_unknown() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        assert_eq!(
            changed_since(&root, &["../elsewhere".into()], SystemTime::UNIX_EPOCH),
            (0, true)
        );
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn missing_worktree_makes_verification_freshness_unknown() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        assert_eq!(
            changed_since(&root, &["deleted.txt".into()], SystemTime::UNIX_EPOCH),
            (0, true)
        );
    }

    #[test]
    fn shows_the_actual_failed_command_exit_status() {
        let run: Run =
            serde_json::from_value(serde_json::json!({"command":"npm test", "entryId":"c",
            "state":"failed", "startedAt":"2026-11-28T10:00:00Z", "exitCode":2}))
            .unwrap();
        assert_eq!(result_label(&run, true), "出错 (2)");
    }

    #[test]
    fn older_runs_match_the_exact_folder_and_show_the_recorded_script() {
        use super::{directory_key, historical_command};
        assert_eq!(
            directory_key(r"\\?\D:\Repo\App"),
            directory_key("d:/repo/app/")
        );
        assert_ne!(directory_key("/repo/App"), directory_key("/repo/app"));
        assert_eq!(
            historical_command(&serde_json::json!({"args":["/D","/S","/C","npm test"]})).as_deref(),
            Some("npm test")
        );
        assert_eq!(
            historical_command(&serde_json::json!({"args":["-l"]})),
            None
        );
    }
}
