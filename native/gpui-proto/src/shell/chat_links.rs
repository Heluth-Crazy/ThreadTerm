//! Route transcript actions through the shell that owns the session.
use super::{content::Content, *};
use threadterm_client::protocol::{ChatTurnReview, FileReference};

enum LinkTarget {
    Web,
    Mail,
    File { path: String, line: Option<u32>, column: Option<u32> },
}

/// Parse source locations carried by Markdown hrefs.
pub(crate) fn file_location(href: &str) -> (&str, Option<u32>, Option<u32>) {
    let position = |value: &str| value.parse::<u32>().ok().filter(|line| *line > 0);
    if let Some((path, fragment)) = href.rsplit_once("#L")
        && !path.is_empty()
    {
        let (line, column) = fragment.split_once('C').unwrap_or((fragment, ""));
        if let Some(line) = position(line) {
            return (path, Some(line), position(column));
        }
    }
    let Some((path, suffix)) = href.rsplit_once(':') else {
        return (href, None, None);
    };
    let Some(last) = position(suffix) else {
        return (href, None, None);
    };
    let (path, line, column) = path
        .rsplit_once(':')
        .and_then(|(path, line)| position(line).map(|line| (path, line, Some(last))))
        .unwrap_or((path, last, None));
    if path.is_empty() {
        return (href, None, None);
    }
    (path, Some(line), column)
}

fn link_target(href: &str) -> Option<LinkTarget> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') || href.chars().any(char::is_control) {
        return None;
    }
    if let Ok(url) = url::Url::parse(href) {
        match url.scheme() {
            "https" | "http" => return Some(LinkTarget::Web),
            "mailto" => return Some(LinkTarget::Mail),
            "file" => {
                let path = url.to_file_path().ok()?;
                let (_, line, column) = file_location(href);
                return Some(LinkTarget::File {
                    path: path.to_str()?.to_owned(),
                    line,
                    column,
                });
            }
            "javascript" | "vbscript" | "data" | "blob" | "about" => return None,
            _ => {}
        }
    }

    let (path, line, column) = file_location(href);
    let path = percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .ok()?;
    // Normalize only the Markdown form of an absolute Windows drive href.
    let path = path
        .strip_prefix('/')
        .filter(|path| {
            let bytes = path.as_bytes();
            bytes.first().is_some_and(u8::is_ascii_alphabetic)
                && matches!(bytes.get(1..3), Some(b":/" | b":\\"))
                && !matches!(bytes.get(3), Some(b'/' | b'\\'))
        })
        .unwrap_or(&path);
    if path.is_empty() || path.chars().any(char::is_control) {
        return None;
    }
    if !std::path::Path::new(path).is_absolute() && (path.contains(':') || path.starts_with("//")) {
        return None;
    }
    Some(LinkTarget::File {
        path: path.to_owned(),
        line,
        column,
    })
}

pub(crate) fn is_chat_link(href: &str) -> bool {
    link_target(href).is_some()
}

impl Shell {
    // ux2-c: this transcript hook survives A replacing right_panel.rs. It
    // matches ReviewEvent::OpenDiff's `Content::Diff` destination while
    // retaining the exact persisted checkpoint pair.
    fn open_turn_file(
        &mut self,
        range: &ChatTurnReview,
        path: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_content(
            Content::Diff {
                path,
                scope: format!("checkpoint:{}:{}", range.from, range.to),
            },
            w,
            cx,
        );
    }

    pub(super) fn open_chat_link(
        &mut self,
        session: &str,
        href: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match link_target(&href) {
            Some(LinkTarget::Web) => self.open_link(href, w, cx),
            Some(LinkTarget::Mail) => cx.open_url(&href),
            Some(LinkTarget::File { path, line, column }) => {
                self.open_chat_file_reference(
                    session,
                    FileReference {
                        path,
                        line,
                        column,
                        source_search: false,
                    },
                    w,
                    cx,
                );
            }
            None => {}
        }
    }

    pub(super) fn open_chat_file_reference(
        &mut self,
        session: &str,
        reference: FileReference,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let origin = session.to_owned();
        let mut params =
            serde_json::json!({"sessionId": origin.clone(), "path": reference.path.clone()});
        if let Some(line) = reference.line {
            params["line"] = serde_json::json!(line);
        }
        if let Some(column) = reference.column {
            params["column"] = serde_json::json!(column);
        }
        if reference.source_search {
            params["sourceSearch"] = serde_json::json!(true);
        }
        let request = self.store.read(cx).request("filesystem.resolve", params);
        cx.spawn_in(w, async move |shell, cx| {
            let result = request.await;
            let _ = shell.update_in(cx, |s, w, cx| {
                if s.page != Page::Session
                    || s.active.as_deref() != Some(&origin)
                    || s.catalogue_scope.is_some()
                {
                    return;
                }
                match result {
                    Ok(file) => {
                        if let Some(path) = file["path"].as_str() {
                            s.open_surface(
                                Surface::File {
                                    path: path.to_owned(),
                                    line: reference.line,
                                },
                                w,
                                cx,
                            );
                        }
                    }
                    Err(_) => s.show_issue(
                        if s.zh {
                            "无法在此会话的位置打开文件。"
                        } else {
                            "Could not open this file in the session folder."
                        }
                        .into(),
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    pub(super) fn show_turn_changes(
        &mut self,
        session: &str,
        range: ChatTurnReview,
        file: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active.as_deref() != Some(session) {
            return;
        }
        // ux2-c: defer the surface change until the originating ChatView is released.
        // A's `choose_turn_range`
        // hook consumes this immutable pair without switching to live Git.
        let owner = session.to_owned();
        let shell = cx.entity().downgrade();
        w.defer(cx, move |w, cx| {
            let _ = shell.update(cx, |shell, cx| {
                if shell.active.as_deref() == Some(&owner) {
                    shell.open_surface(
                        Surface::Review {
                            scope: ReviewScope::ThisTurn,
                        },
                        w,
                        cx,
                    );
                    shell.choose_turn_range(&range, w, cx);
                    if let Some(path) = file {
                        shell.open_turn_file(&range, path, w, cx);
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{LinkTarget, link_target};
    #[test]
    fn transcript_links_keep_files_in_the_session() {
        assert!(
            matches!(link_target("src/auth.rs"), Some(LinkTarget::File { path, line: None, .. }) if path == "src/auth.rs")
        );
        assert!(matches!(
            link_target("native/gpui-proto/src/chat.rs#L1000"),
            Some(LinkTarget::File { path, line: Some(1000), .. }) if path == "native/gpui-proto/src/chat.rs"
        ));
        assert!(matches!(
            link_target("docs/My%20File.md#L10C2"),
            Some(LinkTarget::File { path, line: Some(10), column: Some(2) }) if path == "docs/My File.md"
        ));
        assert!(matches!(
            link_target("/D:/docs/My%2520File.md#L5"),
            Some(LinkTarget::File { path, line: Some(5), .. }) if path == "D:/docs/My%20File.md"
        ));
        assert!(matches!(
            link_target("README.md:17"),
            Some(LinkTarget::File { path, line: Some(17), .. }) if path == "README.md"
        ));
        assert!(matches!(
            link_target("src/auth.rs:17"),
            Some(LinkTarget::File { path, line: Some(17), column: None }) if path == "src/auth.rs"
        ));
        assert!(matches!(
            link_target("src/auth.rs:17:3"),
            Some(LinkTarget::File { path, line: Some(17), column: Some(3) }) if path == "src/auth.rs"
        ));
        assert!(matches!(
            link_target(r"C:\project\src\auth.rs:21"),
            Some(LinkTarget::File { path, line: Some(21), .. }) if path == r"C:\project\src\auth.rs"
        ));
        assert!(link_target("src/auth.rs:0").is_none());
        assert!(matches!(
            link_target("https://example.test/readme"),
            Some(LinkTarget::Web)
        ));
        assert!(link_target("javascript:alert(1)").is_none());
        assert!(link_target("javascript:123").is_none());
        assert!(link_target("#local-heading").is_none());
    }
}
