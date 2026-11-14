//! Safe Python import roots for an editor-navigation project.
//!
//! This deliberately discovers conventional environment directories without
//! invoking Python, Poetry, or a project-defined command. Pyright receives the
//! resulting `python.analysis.extraPaths` as analysis configuration.

use base64::{engine::general_purpose::URL_SAFE, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_POETRY_ENVS: usize = 128;
const MAX_LIB_CHILDREN: usize = 32;

/// Returns only the Pyright settings needed to resolve packages installed in a
/// conventional local virtual environment. It is safe for an untrusted project:
/// all work is bounded directory inspection and no interpreter is launched.
pub(super) fn python_settings(root: &Path) -> Value {
    let paths = site_package_roots(root);
    let paths = paths
        .iter()
        .map(|path| {
            crate::git_read::plain_path(path)
                .to_string_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>();
    json!({"python":{"analysis":{"extraPaths":paths}}})
}

/// The same discovered roots are safe to grant as navigation-result library
/// targets. Callers still choose a read-only grant per concrete result.
pub(super) fn site_package_roots(root: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for environment in [root.join(".venv"), root.join("venv")] {
        add_site_packages(&environment, &mut paths);
    }
    if let Some(prefix) = poetry_prefix(root) {
        for cache in poetry_caches() {
            let entries = match fs::read_dir(cache) {
                Ok(entries) => entries,
                Err(_) => continue,
            };
            for entry in entries.take(MAX_POETRY_ENVS).flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with(&prefix) && entry.path().is_dir() {
                    add_site_packages(&entry.path(), &mut paths);
                }
            }
        }
    }
    paths.sort();
    paths.dedup();
    paths
}

fn add_site_packages(environment: &Path, paths: &mut Vec<PathBuf>) {
    add_directory(&environment.join("Lib").join("site-packages"), paths);
    let lib = environment.join("lib");
    let entries = match fs::read_dir(lib) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.take(MAX_LIB_CHILDREN).flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with("python") {
            add_directory(&entry.path().join("site-packages"), paths);
        }
    }
}

fn add_directory(path: &Path, paths: &mut Vec<PathBuf>) {
    if !path.is_dir() {
        return;
    }
    if let Ok(path) = path.canonicalize() {
        paths.push(crate::git_read::plain_path(&path));
    }
}

fn poetry_caches() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        paths.push(
            PathBuf::from(local)
                .join("pypoetry")
                .join("Cache")
                .join("virtualenvs"),
        );
    }
    if let Some(cache) = env::var_os("XDG_CACHE_HOME") {
        paths.push(PathBuf::from(cache).join("pypoetry").join("virtualenvs"));
    }
    let home = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE"));
    if let Some(home) = home {
        paths.push(
            PathBuf::from(home)
                .join(".cache")
                .join("pypoetry")
                .join("virtualenvs"),
        );
    }
    paths.sort();
    paths.dedup();
    paths
}

fn poetry_prefix(root: &Path) -> Option<String> {
    let metadata = fs::metadata(root.join("pyproject.toml")).ok()?;
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(root.join("pyproject.toml"))
        .ok()?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 1024 * 1024 {
        return None;
    }
    let source = String::from_utf8(bytes).ok()?;
    let document = source.parse::<toml_edit::DocumentMut>().ok()?;
    let name = document
        .get("project")
        .and_then(|item| item.get("name"))
        .and_then(|item| item.as_str())
        .or_else(|| {
            document
                .get("tool")
                .and_then(|item| item.get("poetry"))
                .and_then(|item| item.get("name"))
                .and_then(|item| item.as_str())
        })?;
    // Match Poetry EnvManager.generate_env_name: package name is lowercased,
    // a short set of unsafe characters becomes `_`, then a SHA-256 digest of
    // the normalized real project path supplies the eight-character suffix.
    let sanitized = name
        .to_lowercase()
        .chars()
        .map(|character| match character {
            ' ' | '$' | '`' | '!' | '*' | '@' | '"' | '\\' | '\r' | '\n' | '\t' => '_',
            character => character,
        })
        .take(42)
        .collect::<String>();
    let canonical = crate::git_read::plain_path(&root.canonicalize().ok()?);
    let normalized = normalized_poetry_path(&canonical);
    let digest = URL_SAFE.encode(Sha256::digest(normalized.as_bytes()));
    Some(format!("{sanitized}-{}", &digest[..8]))
}

fn normalized_poetry_path(path: &Path) -> String {
    let value = path.to_string_lossy();
    #[cfg(windows)]
    return value.replace('/', "\\").to_lowercase();
    #[cfg(not(windows))]
    value.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_venv_site_packages_are_returned_without_an_interpreter() {
        let temp = tempfile::tempdir().unwrap();
        let site_packages = temp.path().join(".venv/Lib/site-packages");
        fs::create_dir_all(&site_packages).unwrap();
        let settings = python_settings(temp.path());
        let paths = settings["python"]["analysis"]["extraPaths"]
            .as_array()
            .unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(
            paths[0].as_str().unwrap(),
            crate::git_read::plain_path(&site_packages.canonicalize().unwrap()).to_string_lossy().as_ref()
        );
    }

    #[test]
    fn poetry_prefix_is_bound_to_the_exact_canonical_project_path() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("one/project");
        let second = temp.path().join("two/project");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::write(
            first.join("pyproject.toml"),
            "[project]\nname = 'My project!'\n",
        )
        .unwrap();
        fs::write(
            second.join("pyproject.toml"),
            "[project]\nname = 'My project!'\n",
        )
        .unwrap();
        let first = poetry_prefix(&first).unwrap();
        let second = poetry_prefix(&second).unwrap();
        assert!(first.starts_with("my_project_-"));
        assert!(second.starts_with("my_project_-"));
        assert_ne!(
            first, second,
            "same-name projects must not share Poetry environments"
        );
    }
}
