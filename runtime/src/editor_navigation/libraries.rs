//! Per-navigation-context readonly grants for library definition results.
//!
//! This module intentionally does not discover arbitrary directories.  The
//! manager supplies already selected tool/runtime roots and each server result
//! must fall below one of them before it receives an opaque target id.

use super::{
    lsp::MAX_TARGETS,
    lsp::{self, ExternalLocation},
};
use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    io::Read,
    path::{Path, PathBuf},
};

pub(super) const MAX_LIBRARY_GRANTS: usize = 100;
pub(super) const MAX_LIBRARY_BYTES: u64 = 1024 * 1024;
const MAX_JDT_URI_BYTES: usize = 4_096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum LibraryTarget {
    File(PathBuf),
    /// JDT LS owns `jdt:` contents.  The transport must fetch this by the
    /// narrow `java/classFileContents` request; it is never a filesystem path.
    Jdt(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct GrantedTarget {
    file_identity: Option<(u64, u64)>,
    pub(super) id: String,
    pub(super) target: LibraryTarget,
    pub(super) line: u64,
    pub(super) column: u64,
    pub(super) end_line: u64,
    pub(super) end_column: u64,
}

impl GrantedTarget {
    pub(super) fn wire_value(&self) -> Value {
        let mut value = json!({
            "targetId": self.id,
            "line": self.line,
            "column": self.column,
            "endLine": self.end_line,
            "endColumn": self.end_column,
            "readOnly": true,
        });
        match &self.target {
            LibraryTarget::File(path) => {
                value["path"] = json!(crate::git_read::plain_path(path).to_string_lossy())
            }
            // `Location.path` is the established renderer contract.  The
            // jdt URI stays opaque and is never treated as a filesystem path.
            LibraryTarget::Jdt(uri) => value["path"] = json!(uri),
        }
        value
    }
}

/// Context-owned grants.  IDs are meaningful only through the owning context
/// token; they do not identify a path independently.
#[derive(Default)]
pub(super) struct LibraryGrants {
    roots: Vec<PathBuf>,
    entries: HashMap<String, GrantedTarget>,
    next_id: u64,
}

impl LibraryGrants {
    /// Discover only fixed, conventional readonly dependency roots.  This does
    /// not read a project manifest, shell configuration, or launcher.
    pub(super) fn for_project(root: &Path) -> Self {
        let mut roots = vec![root.join("node_modules")];
        for venv in [root.join(".venv"), root.join("venv")] {
            roots.extend(venv_site_packages(&venv));
        }
        roots.extend(super::python_env::site_package_roots(root));
        if let Some(tools) = env::var_os("THREADTERM_LANGUAGE_TOOLS_ROOT")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
        {
            roots.extend(application_library_roots(&tools));
        }
        let cargo_home = env::var_os("CARGO_HOME")
            .map(PathBuf::from)
            .or_else(|| user_home_dir().map(|home| home.join(".cargo")));
        if let Some(cargo_home) = cargo_home {
            roots.push(cargo_home.join("registry").join("src"));
        }
        if let Some(rust_src) = env::var_os("RUST_SRC_PATH") {
            roots.push(PathBuf::from(rust_src));
        }
        let rustup_home = env::var_os("RUSTUP_HOME")
            .map(PathBuf::from)
            .or_else(|| user_home_dir().map(|home| home.join(".rustup")));
        if let Some(rustup_home) = rustup_home {
            let toolchains = rustup_home.join("toolchains");
            if let Ok(entries) = fs::read_dir(toolchains) {
                for entry in entries.flatten().take(64) {
                    roots.push(
                        entry
                            .path()
                            .join("lib")
                            .join("rustlib")
                            .join("src")
                            .join("rust")
                            .join("library"),
                    );
                }
            }
        }
        Self::with_roots(roots)
    }

    /// Ignore unavailable roots.  A tool installation may be removed between
    /// detection and navigation; it must not make a broader root eligible.
    pub(super) fn with_roots(roots: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut canonical = Vec::new();
        for root in roots {
            if let Ok(root) = root.canonicalize() {
                if fs::metadata(&root)
                    .map(|metadata| metadata.is_dir())
                    .unwrap_or(false)
                    && !canonical.iter().any(|known: &PathBuf| known == &root)
                {
                    canonical.push(root);
                }
            }
        }
        Self {
            roots: canonical,
            ..Self::default()
        }
    }

    pub(super) fn grant_file(&mut self, location: ExternalLocation) -> Result<GrantedTarget> {
        if !self
            .roots
            .iter()
            .any(|root| location.canonical.starts_with(root))
        {
            return Err(anyhow!("navigation_target_outside_scope"));
        }
        if let Some(existing) = self.entries.values().find(|entry| {
            matches!(&entry.target, LibraryTarget::File(path) if path == &location.canonical)
                && entry.line == location.line
                && entry.column == location.column
                && entry.end_line == location.end_line
                && entry.end_column == location.end_column
        }) {
            return Ok(existing.clone());
        }
        if self.entries.len() >= MAX_LIBRARY_GRANTS {
            return Err(anyhow!(
                "navigation_target_limit: library result limit reached"
            ));
        }
        let granted = GrantedTarget {
            file_identity: Some(file_identity(&fs::File::open(&location.canonical)?)?),
            id: self.next_id(),
            target: LibraryTarget::File(location.canonical),
            line: location.line,
            column: location.column,
            end_line: location.end_line,
            end_column: location.end_column,
        };
        self.entries.insert(granted.id.clone(), granted.clone());
        Ok(granted)
    }

    /// A JDT result is not converted to a local path.  This accepts only the
    /// server's class-file URI shape and grants the exact URI, not a prefix.
    pub(super) fn grant_jdt(
        &mut self,
        uri: &str,
        line: u64,
        column: u64,
        end_line: u64,
        end_column: u64,
    ) -> Result<GrantedTarget> {
        if !valid_jdt_uri(uri) {
            return Err(anyhow!("navigation_unsupported_target"));
        }
        if let Some(existing) = self.entries.values().find(|entry| {
            matches!(&entry.target, LibraryTarget::Jdt(value) if value == uri)
                && entry.line == line
                && entry.column == column
                && entry.end_line == end_line
                && entry.end_column == end_column
        }) {
            return Ok(existing.clone());
        }
        if self.entries.len() >= MAX_LIBRARY_GRANTS {
            return Err(anyhow!(
                "navigation_target_limit: library result limit reached"
            ));
        }
        let granted = GrantedTarget {
            file_identity: None,
            id: self.next_id(),
            target: LibraryTarget::Jdt(uri.to_owned()),
            line,
            column,
            end_line,
            end_column,
        };
        self.entries.insert(granted.id.clone(), granted.clone());
        Ok(granted)
    }

    pub(super) fn target(&self, id: &str) -> Result<&GrantedTarget> {
        self.entries
            .get(id)
            .ok_or_else(|| anyhow!("navigation_unknown_library_target"))
    }

    /// Normalize a definition-like LSP reply.  Project source remains a normal
    /// writable target; dependency results, including dependencies nested under
    /// the project root, become opaque readonly grants.
    pub(super) fn normalize_result(&mut self, root: &Path, response: &Value) -> Result<Value> {
        // Old results lose authority when a new result set replaces the chooser.
        // Keep IDs monotonic so an expired token can never alias a newer grant.
        self.entries.clear();
        let values = if response.is_null() {
            Vec::new()
        } else if let Some(values) = response.as_array() {
            values.iter().collect::<Vec<_>>()
        } else {
            vec![response]
        };
        let has_candidates = !values.is_empty();
        let root = root
            .canonicalize()
            .context("canonicalizing registered root")?;
        let mut targets = Vec::new();
        let mut seen = HashSet::new();
        let mut truncated = false;
        for value in values {
            let Some((uri, range)) = lsp::location_parts(value) else {
                continue;
            };
            let target = if uri.starts_with("jdt://") {
                let (line, column, end_line, end_column) = lsp::wire_range(range)?;
                self.grant_jdt(uri, line, column, end_line, end_column)?
                    .wire_value()
            } else {
                let location = match lsp::external_file_location(uri, range) {
                    Ok(location) => location,
                    Err(_) => continue,
                };
                if self
                    .roots
                    .iter()
                    .any(|library| location.canonical.starts_with(library))
                {
                    self.grant_file(location)?.wire_value()
                } else if location.canonical.starts_with(&root) {
                    let relative = lsp::relative_path(&root, &location.canonical)?;
                    json!({
                        "path": relative,
                        "line": location.line,
                        "column": location.column,
                        "endLine": location.end_line,
                        "endColumn": location.end_column,
                    })
                } else {
                    continue;
                }
            };
            let key = target.to_string();
            if !seen.insert(key) {
                continue;
            }
            if targets.len() == MAX_TARGETS {
                truncated = true;
                break;
            }
            targets.push(target);
        }
        if targets.is_empty() && has_candidates {
            return Err(anyhow!("navigation_unsupported_target: the definition is not an accessible source or granted library target"));
        }
        Ok(json!({"targets": targets, "truncated": truncated}))
    }

    /// Read a granted native-library file after re-canonicalizing it, so an
    /// archive replacement or symlink swap cannot reuse the old grant.
    pub(super) fn read_file(&self, id: &str) -> Result<String> {
        let target = self.target(id)?;
        let LibraryTarget::File(path) = &target.target else {
            return Err(anyhow!("navigation_library_target_requires_server"));
        };
        let current = path
            .canonicalize()
            .context("canonicalizing granted library target")?;
        if &current != path
            || !self.roots.iter().any(|root| current.starts_with(root))
            || !fs::metadata(&current)?.is_file()
        {
            return Err(anyhow!("navigation_library_target_changed"));
        }
        let metadata = fs::metadata(&current)?;
        if metadata.len() > MAX_LIBRARY_BYTES {
            return Err(anyhow!(
                "navigation_document_too_large: library file exceeds 1 MiB"
            ));
        }
        let file = fs::File::open(&current)?;
        if path.canonicalize()? != current
            || file.metadata()?.len() > MAX_LIBRARY_BYTES
            || Some(file_identity(&file)?) != target.file_identity
        {
            return Err(anyhow!("navigation_library_target_changed"));
        }
        let mut bytes = Vec::new();
        file.take(MAX_LIBRARY_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_LIBRARY_BYTES {
            return Err(anyhow!(
                "navigation_document_too_large: library file exceeds 1 MiB"
            ));
        }
        String::from_utf8(bytes)
            .map_err(|_| anyhow!("navigation_unsupported_target: library file is not UTF-8 text"))
    }

    fn next_id(&mut self) -> String {
        self.next_id = self.next_id.checked_add(1).unwrap_or(1);
        format!("library-{}", self.next_id)
    }
}

fn application_library_roots(tools: &Path) -> [PathBuf; 2] {
    [
        tools.join("typescript").join("lib"),
        tools.join("pyright").join("dist").join("typeshed-fallback"),
    ]
}

#[cfg(windows)]
fn file_identity(file: &fs::File) -> Result<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let mut information: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut information) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok((
        information.dwVolumeSerialNumber as u64,
        ((information.nFileIndexHigh as u64) << 32) | information.nFileIndexLow as u64,
    ))
}

#[cfg(unix)]
fn file_identity(file: &fs::File) -> Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    Ok((metadata.dev(), metadata.ino()))
}

fn user_home_dir() -> Option<PathBuf> {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// A Python environment's executable and scripts are never library roots.
/// On Unix Python's minor-version directory is enumerated with a small bound,
/// because the environment itself may contain unrelated `bin`/configuration
/// files alongside its packages.
fn venv_site_packages(venv: &Path) -> Vec<PathBuf> {
    let mut roots = vec![venv.join("Lib").join("site-packages")];
    let lib = venv.join("lib");
    if let Ok(entries) = fs::read_dir(lib) {
        for entry in entries.flatten().take(16) {
            let name = entry.file_name();
            if name.to_string_lossy().starts_with("python") {
                roots.push(entry.path().join("site-packages"));
            }
        }
    }
    roots
}

fn valid_jdt_uri(uri: &str) -> bool {
    if uri.len() > MAX_JDT_URI_BYTES
        || uri.contains(['\\', '\0'])
        || !uri.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return false;
    }
    // JDTUtils.toUri places the class handle in the query. Preserve the exact
    // URI (including that handle) rather than interpreting it as a local path.
    reqwest::Url::parse(uri).is_ok_and(|value| {
        value.scheme() == "jdt"
            && value.host_str() == Some("contents")
            && value.username().is_empty()
            && value.password().is_none()
            && value.path() != "/"
            && value.fragment().is_none()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_navigation::lsp::external_file_location;

    #[test]
    fn bundled_standard_library_inside_an_application_project_is_readonly() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path().join("resources/language-tools/node_modules");
        let declaration = tools.join("typescript/lib/lib.es5.d.ts");
        fs::create_dir_all(declaration.parent().unwrap()).unwrap();
        fs::write(&declaration, "interface Array<T> {}").unwrap();
        let mut grants = LibraryGrants::with_roots(application_library_roots(&tools));
        let response = json!({"uri":lsp::file_uri(&declaration),"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":9}}});
        let result = grants.normalize_result(temp.path(), &response).unwrap();
        let target = &result["targets"][0];
        assert_eq!(target["readOnly"], true);
        assert_eq!(
            grants
                .read_file(target["targetId"].as_str().unwrap())
                .unwrap(),
            "interface Array<T> {}"
        );
    }
    use serde_json::json;

    fn location(path: &Path) -> ExternalLocation {
        external_file_location(
            &crate::editor_navigation::lsp::file_uri(path),
            &json!({"start":{"line":0,"character":0},"end":{"line":0,"character":1}}),
        )
        .unwrap()
    }

    #[test]
    fn grants_only_exact_files_under_trusted_roots_and_reads_them_readonly() {
        let temporary = tempfile::tempdir().unwrap();
        let libraries = temporary.path().join("libraries");
        let outside = temporary.path().join("outside.rs");
        fs::create_dir(&libraries).unwrap();
        let source = libraries.join("package.d.ts");
        fs::write(&source, "export declare const packageValue: string;").unwrap();
        fs::write(&outside, "pub fn no() {}").unwrap();
        let mut grants = LibraryGrants::with_roots([libraries]);
        let granted = grants.grant_file(location(&source)).unwrap();
        assert!(granted.wire_value()["readOnly"].as_bool().unwrap());
        assert_eq!(granted.wire_value().as_object().unwrap().len(), 7);
        assert_eq!(
            grants.read_file(&granted.id).unwrap(),
            "export declare const packageValue: string;"
        );
        assert!(grants.grant_file(location(&outside)).is_err());
        assert!(grants.read_file("library-999").is_err());
    }

    #[test]
    fn a_swapped_target_cannot_reuse_a_library_grant() {
        let temporary = tempfile::tempdir().unwrap();
        let libraries = temporary.path().join("libraries");
        let replacement = temporary.path().join("replacement");
        fs::create_dir(&libraries).unwrap();
        fs::create_dir(&replacement).unwrap();
        let source = libraries.join("package.py");
        fs::write(&source, "value = 1\n").unwrap();
        let mut grants = LibraryGrants::with_roots([libraries.clone()]);
        let granted = grants.grant_file(location(&source)).unwrap();
        fs::rename(&source, replacement.join("package.py")).unwrap();
        fs::write(&source, "value = 2\n").unwrap();
        assert!(grants
            .read_file(&granted.id)
            .unwrap_err()
            .to_string()
            .contains("changed"));
    }

    #[test]
    fn jdt_grants_are_exact_opaque_uris() {
        let mut grants = LibraryGrants::default();
        let granted = grants
            .grant_jdt("jdt://other/java.base/java/lang/String.class?x", 1, 1, 1, 2)
            .unwrap_err();
        assert!(granted.to_string().contains("unsupported"));
        let granted = grants
            .grant_jdt(
                "jdt://contents/java.base/java/lang/String.class",
                1,
                1,
                1,
                2,
            )
            .unwrap();
        assert_eq!(
            grants.target(&granted.id).unwrap().target,
            LibraryTarget::Jdt("jdt://contents/java.base/java/lang/String.class".into())
        );
        assert!(grants.read_file(&granted.id).is_err());
        let uri = "jdt://contents/java.base/java.lang/String.class?%3Dproject%2Fjdk%3Cjava.lang%28String.class";
        let queried = grants.grant_jdt(uri, 1, 1, 1, 2).unwrap();
        assert_eq!(
            grants.target(&queried.id).unwrap().target,
            LibraryTarget::Jdt(uri.into())
        );
    }

    #[test]
    fn normalization_makes_nested_node_modules_readonly_but_keeps_project_source_normal() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("project");
        let dependency = root.join("node_modules").join("library").join("index.d.ts");
        fs::create_dir_all(dependency.parent().unwrap()).unwrap();
        fs::write(root.join("source.ts"), "export const local = 1;").unwrap();
        fs::write(&dependency, "export declare const dependency: number;").unwrap();
        let response = json!([
            {"uri":crate::editor_navigation::lsp::file_uri(&root.join("source.ts")),"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":5}}},
            {"uri":crate::editor_navigation::lsp::file_uri(&dependency),"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":5}}}
        ]);
        let mut grants = LibraryGrants::for_project(&root);
        let result = grants.normalize_result(&root, &response).unwrap();
        let targets = result["targets"].as_array().unwrap();
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0]["path"], "source.ts");
        assert!(targets[0].get("readOnly").is_none());
        assert_eq!(targets[1]["readOnly"], true);
        assert!(targets[1]["targetId"]
            .as_str()
            .unwrap()
            .starts_with("library-"));
    }

    #[test]
    fn normalization_rejects_file_uri_outside_every_explicit_library_root() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("project");
        fs::create_dir(&root).unwrap();
        let outside = temporary.path().join("outside.py");
        fs::write(&outside, "value = 1\n").unwrap();
        let response = json!({"uri":crate::editor_navigation::lsp::file_uri(&outside),"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}}});
        let error = LibraryGrants::for_project(&root)
            .normalize_result(&root, &response)
            .unwrap_err();
        assert!(error.to_string().contains("unsupported_target"));
    }

    #[test]
    fn virtual_environment_discovery_excludes_executables_and_configuration() {
        let temporary = tempfile::tempdir().unwrap();
        let venv = temporary.path().join(".venv");
        fs::create_dir_all(venv.join("Lib").join("site-packages")).unwrap();
        fs::create_dir_all(venv.join("Scripts")).unwrap();
        let roots = venv_site_packages(&venv);
        assert!(roots.contains(&venv.join("Lib").join("site-packages")));
        assert!(!roots.contains(&venv.join("Scripts")));
        assert!(!roots.contains(&venv));
    }
}
