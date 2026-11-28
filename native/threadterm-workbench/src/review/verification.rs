use std::path::{Component, Path};
use std::time::SystemTime;

use chrono::{DateTime, Local};
use serde::Deserialize;
use serde_json::json;
use threadterm_client::Client;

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

fn result_label(run: &Run, zh: bool) -> String {
    let (cn, en) = match run.state.as_str() {
        "starting" => ("启动中", "Starting"),
        "running" => ("运行中", "Running"),
        "ready" => ("已就绪", "Ready"),
        "completed" => ("通过", "Passed"),
        "failed" => ("失败", "Failed"),
        "stopped" => ("已停止", "Stopped"),
        "interrupted" => ("已中断", "Interrupted"),
        "exited" => ("已退出", "Exited"),
        _ => return run.state.clone(),
    };
    let text = if zh { cn } else { en };
    match run.exit_code {
        Some(code) if code != 0 => format!("{text} ({code})"),
        _ => text.to_owned(),
    }
}

fn changed_since(folder: &Path, paths: &[String], time: SystemTime) -> usize {
    // The status response uses repository-relative names. Do not follow Windows
    // paths or symlinks outside the selected worktree to determine freshness.
    let Ok(root) = folder.canonicalize() else {
        return 0;
    };
    paths
        .iter()
        .filter(|relative| {
            let relative = Path::new(relative);
            if !relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
            {
                return false;
            }
            let target = root.join(relative);
            target
                .canonicalize()
                .is_ok_and(|path| path.starts_with(&root))
                && target
                    .symlink_metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|modified| modified > time)
        })
        .count()
}

/// Called on the background executor after an authoritative branch status read.
pub(super) async fn read(
    client: Client,
    scope: Scope,
    paths: Vec<String>,
    lang: Language,
) -> anyhow::Result<(Verification, Option<String>)> {
    let cwd = match scope.worktree_path {
        Some(path) => path,
        None => {
            #[derive(Deserialize)]
            struct Projects {
                projects: Vec<threadterm_client::protocol::Project>,
            }
            let snapshot: Projects = client.call("runtime.snapshot", json!({})).await?;
            let Some(project) = snapshot
                .projects
                .into_iter()
                .find(|p| p.id == scope.project_id)
            else {
                return Ok((Verification::default(), None));
            };
            project.path
        }
    };
    let recent: Recent = client
        .call(
            "quickLaunch.recent",
            json!({"projectId": scope.project_id, "cwd": cwd}),
        )
        .await?;
    let Some(run) = recent.runs.into_iter().next() else {
        return Ok((Verification::default(), None));
    };
    let zh = matches!(lang, Language::Chinese);
    let stamp = run.ended_at.as_ref().unwrap_or(&run.started_at);
    let time = DateTime::parse_from_rfc3339(stamp).ok();
    let changed_after_run = if client.principal.starts_with("peer:") || run.ended_at.is_none() {
        0
    } else {
        time.as_ref()
            .map_or(0, |t| changed_since(Path::new(&cwd), &paths, (*t).into()))
    };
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
    fn verification_only_counts_newer_files_inside_its_worktree() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        fs::write(root.join("changed.txt"), "edited").unwrap();
        let names = [
            "changed.txt".into(),
            "../elsewhere".into(),
            "missing".into(),
        ];
        assert_eq!(changed_since(&root, &names, SystemTime::UNIX_EPOCH), 1);
        assert_eq!(
            changed_since(&root, &names, SystemTime::now() + Duration::from_secs(10)),
            0
        );
        fs::remove_file(root.join("changed.txt")).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn shows_the_actual_failed_command_exit_status() {
        let run: Run =
            serde_json::from_value(serde_json::json!({"command":"npm test", "entryId":"c",
            "state":"failed", "startedAt":"2026-11-28T10:00:00Z", "exitCode":2}))
            .unwrap();
        assert_eq!(result_label(&run, true), "失败 (2)");
    }
}
