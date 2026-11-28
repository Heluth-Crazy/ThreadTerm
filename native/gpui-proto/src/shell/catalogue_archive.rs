//! Live sessions can be shelved without a process operation on older runtimes.
//! Each machine has its own native profile. Independent marker files also let
//! detached windows change different rows without overwriting each other's data.
use crate::store::{Store, StoreEvent};
use gpui_kit::Context;
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

fn marker(root: &Path, id: &str) -> PathBuf {
    let name: String = id
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    root.join("catalogue-archive").join(name)
}

fn change(root: &Path, id: &str, archived: bool) -> io::Result<()> {
    let path = marker(root, id);
    if archived {
        fs::create_dir_all(path.parent().unwrap())?;
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
    } else if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(error);
    }
    Ok(())
}

fn load(root: &Path) -> HashSet<String> {
    let mut ids = HashSet::new();
    if let Ok(entries) = fs::read_dir(root.join("catalogue-archive")) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|n| n.is_ascii() && n.len() % 2 == 0) else {
                continue;
            };
            let bytes: Option<Vec<_>> = (0..name.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&name[i..i + 2], 16).ok())
                .collect();
            if let Some(id) = bytes.and_then(|bytes| String::from_utf8(bytes).ok()) {
                ids.insert(id);
            }
        }
    }
    ids
}

impl Store {
    pub(crate) fn project_live_archive(&mut self) {
        if self.endpoint().is_none() {
            return;
        }
        let Some(root) = self.browser_profile_root() else {
            return;
        };
        self.overlay_archives(&root);
    }

    fn overlay_archives(&mut self, root: &Path) {
        for id in load(root) {
            let key = ("session".to_owned(), id);
            if self
                .visibility
                .get(&key)
                .is_none_or(|state| state != "removed")
            {
                // A marker exists only for the fallback path. It must remain
                // authoritative across a fresh runtime snapshot until restore.
                self.visibility.insert(key, "archived".into());
            }
        }
    }

    pub(super) fn change_live_archive(
        &mut self,
        id: &str,
        archived: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let root = self
            .browser_profile_root()
            .ok_or_else(|| "无法保存归档位置".to_owned())?;
        change(&root, id, archived).map_err(|e| e.to_string())?;
        let key = ("session".to_owned(), id.to_owned());
        if archived {
            self.visibility.insert(key, "archived".into());
        } else if self
            .visibility
            .get(&key)
            .is_some_and(|state| state == "archived")
        {
            self.visibility.remove(&key);
        }
        self.inbox = self.pending_count();
        cx.emit(StoreEvent::Changed);
        cx.notify();
        Ok(())
    }

    pub(super) fn has_live_archive(&self, id: &str) -> bool {
        self.browser_profile_root()
            .is_some_and(|root| marker(&root, id).is_file())
    }
}

#[cfg(test)]
mod tests {
    use super::{change, load, marker};
    #[test]
    fn fresh_catalogue_preserves_live_archive_until_undo_and_respects_removed_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = crate::store::Store::fixture(vec![], vec![]);
        let key = ("session".into(), "live".into());
        change(tmp.path(), "live", true).unwrap();
        store.overlay_archives(tmp.path());
        assert_eq!(store.visibility[&key], "archived");
        store.visibility.insert(key.clone(), "removed".into());
        store.overlay_archives(tmp.path());
        assert_eq!(store.visibility[&key], "removed");
        change(tmp.path(), "live", false).unwrap();
        store.visibility.clear();
        store.overlay_archives(tmp.path());
        assert!(!store.visibility.contains_key(&key));
    }

    #[test]
    fn separate_windows_can_shelve_and_restore_different_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        change(root, "a/../B", true).unwrap();
        change(root, "b", true).unwrap();
        change(root, "a/../B", true).unwrap();
        assert!(marker(root, "a/../B").starts_with(root.join("catalogue-archive")));
        assert_eq!(load(root).len(), 2);
        change(root, "b", false).unwrap();
        change(root, "b", false).unwrap();
        assert_eq!(load(root).into_iter().collect::<Vec<_>>(), vec!["a/../B"]);
    }
}
