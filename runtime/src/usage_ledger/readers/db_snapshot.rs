//! Read-only SQLite snapshots for provider-owned databases.
//!
//! The OpenCode snapshot flow, shared by the other usage readers. SQLite opens
//! only a disposable copy of the database and its matching write-ahead log.
use anyhow::{anyhow, Result};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    path.with_file_name(format!(
        "{}{}",
        path.file_name()
            .and_then(|v| v.to_str())
            .unwrap_or("usage.db"),
        suffix
    ))
}

fn fingerprint(path: &Path) -> Result<Vec<(u64, Option<SystemTime>)>> {
    [path.to_owned(), sidecar(path, "-wal")]
        .into_iter()
        .filter(|p| p.is_file())
        .map(|p| {
            let meta = fs::symlink_metadata(&p)?;
            if meta.file_type().is_symlink() {
                return Err(anyhow!("provider database sidecar is a symlink"));
            }
            Ok((meta.len(), meta.modified().ok()))
        })
        .collect()
}

/// Copies a coherent database/WAL pair. The caller owns the returned directory
/// and must remove it after closing its SQLite connection.
pub fn snapshot(source: &Path, provider: &str) -> Result<(PathBuf, PathBuf, u64)> {
    let meta = fs::symlink_metadata(source)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(anyhow!("provider database is not a regular file"));
    }
    let base = std::env::temp_dir().join("threadterm-usage-snapshots");
    fs::create_dir_all(&base)?;
    let dir = base.join(format!(
        "{provider}-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    fs::create_dir(&dir)?;
    let target = dir.join("usage.db");
    let result = (|| {
        for _ in 0..2 {
            let before = fingerprint(source)?;
            let mut bytes = fs::copy(source, &target)?;
            let wal = sidecar(source, "-wal");
            let target_wal = sidecar(&target, "-wal");
            let _ = fs::remove_file(&target_wal);
            if wal.is_file() {
                bytes += fs::copy(wal, target_wal)?;
            }
            if before == fingerprint(source)? {
                return Ok((dir.clone(), target.clone(), bytes));
            }
        }
        Err(anyhow!("provider database changed during snapshot read"))
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&dir);
    }
    result
}
