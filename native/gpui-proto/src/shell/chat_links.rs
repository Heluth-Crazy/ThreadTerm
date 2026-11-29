//! Route transcript actions through the shell that owns the session.
use super::{content::Content, *};
use threadterm_client::protocol::ChatTurnReview;

enum LinkTarget {
    Web,
    Mail,
    File(String),
}

fn link_target(href: &str) -> Option<LinkTarget> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    if std::path::Path::new(href).is_absolute() {
        return Some(LinkTarget::File(href.to_owned()));
    }
    match url::Url::parse(href) {
        Ok(url) => match url.scheme() {
            "https" | "http" => Some(LinkTarget::Web),
            "mailto" => Some(LinkTarget::Mail),
            "file" => Some(LinkTarget::File(
                url.to_file_path().ok()?.to_str()?.to_owned(),
            )),
            _ => None,
        },
        Err(url::ParseError::RelativeUrlWithoutBase) => Some(LinkTarget::File(href.to_owned())),
        _ => None,
    }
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
            Some(LinkTarget::Web) => {
                // ux2-c: route chat URLs through the same retained browser surface.
                self.open_surface(Surface::Browser { service: None }, w, cx);
                self.open_link(href, w, cx);
            }
            Some(LinkTarget::Mail) => cx.open_url(&href),
            Some(LinkTarget::File(path)) => {
                let origin = session.to_owned();
                let request = self.store.read(cx).request(
                    "filesystem.resolve",
                    serde_json::json!({"sessionId":origin,"path":path}),
                );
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
                                    s.open_content(
                                        Content::File {
                                            path: path.to_owned(),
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
            None => {}
        }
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
                    shell.open_surface(Surface::Review { scope: ReviewScope::ThisTurn }, w, cx);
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
            matches!(link_target("src/auth.rs"), Some(LinkTarget::File(p)) if p == "src/auth.rs")
        );
        assert!(matches!(
            link_target("https://example.test/readme"),
            Some(LinkTarget::Web)
        ));
        assert!(link_target("javascript:alert(1)").is_none());
        assert!(link_target("#local-heading").is_none());
    }
}
