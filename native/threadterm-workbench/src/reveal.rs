//! Show a file or a folder in the system's file manager (#90).
//!
//! GPUI's `reveal_path` parses the path with the shell API on a background thread and only logs a failure. The
//! workbench hands it canonical paths, which on Windows carry the `\\?\` prefix the shell cannot parse, so "在文件夹中
//! 显示" and "在资源管理器中显示" silently did nothing. This starts Explorer itself, with a plain path, and reports a
//! failure to start it to the caller.

use std::path::{Path, PathBuf};

/// `\\?\C:\x` → `C:\x` and `\\?\UNC\server\share\x` → `\\server\share\x`; any other path is returned as it is.
pub fn plain_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\").filter(|rest| rest.as_bytes().get(1) == Some(&b':')) {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

/// The Explorer arguments: a folder opens, a file opens its folder with the file selected.
fn explorer_arguments(path: &Path, is_dir: bool) -> String {
    let path = plain_path(path);
    if is_dir { format!("\"{}\"", path.display()) } else { format!("/select,\"{}\"", path.display()) }
}

/// Opens Explorer on `path`. Only a failure to start Explorer is an error: its exit code says nothing about success.
/// `THREADTERM_QA_REVEAL_LOG` (test only) appends the command to that file instead of starting Explorer, so a check on
/// a hidden QA desktop never opens a window on the owner's desktop.
pub fn reveal(path: &Path) -> std::io::Result<()> {
    let arguments = explorer_arguments(path, path.is_dir());
    if let Some(log) = std::env::var_os("THREADTERM_QA_REVEAL_LOG") {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
        return writeln!(file, "explorer.exe {arguments}");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        let explorer = std::env::var_os("SystemRoot")
            .map(|root| Path::new(&root).join("explorer.exe"))
            .unwrap_or_else(|| PathBuf::from("explorer.exe"));
        std::process::Command::new(explorer).raw_arg(arguments).spawn().map(|_| ())
    }
    #[cfg(not(windows))]
    {
        let _ = arguments;
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "no file manager on this system"))
    }
}

#[cfg(test)]
mod tests {
    use super::{explorer_arguments, plain_path};
    use std::path::Path;

    #[test]
    fn verbatim_paths_become_plain_for_explorer() {
        assert_eq!(plain_path(Path::new(r"\\?\D:\work\a b\x.rs")), Path::new(r"D:\work\a b\x.rs"));
        assert_eq!(plain_path(Path::new(r"\\?\UNC\server\share\x.rs")), Path::new(r"\\server\share\x.rs"));
        assert_eq!(plain_path(Path::new(r"D:\work\x.rs")), Path::new(r"D:\work\x.rs"));
        assert_eq!(explorer_arguments(Path::new(r"\\?\D:\work\a b\x.rs"), false), r#"/select,"D:\work\a b\x.rs""#);
        assert_eq!(explorer_arguments(Path::new(r"D:\work"), true), r#""D:\work""#);
    }
}
