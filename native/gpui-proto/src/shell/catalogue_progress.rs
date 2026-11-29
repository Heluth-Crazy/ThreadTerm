//! Major updates requested by a session's 关注关键进展 action.
use super::*;
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Progress {
    Decision,
    Delivery,
    Failure,
}

impl Progress {
    fn classify(event: &str, data: &Value, mode: &str) -> Option<Self> {
        match event {
            // The runtime emits one inbox notice per request or completed turn.
            "inbox.created" => match data["kind"].as_str()? {
                "approval" | "waiting" => Some(Self::Decision),
                "reply" => Some(Self::Delivery),
                "error" => Some(Self::Failure),
                _ => None,
            },
            // A PTY has no chat turn receipt. A release/explicit stop can
            // have no exit code and is not evidence of a delivery.
            "session.status" if mode == "terminal" && data["status"] != data["previousStatus"] => {
                match data["status"].as_str()? {
                    "error" | "interrupted" => Some(Self::Failure),
                    "exited" => data["exitCode"].as_i64().map(|code| {
                        if code == 0 {
                            Self::Delivery
                        } else {
                            Self::Failure
                        }
                    }),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub(super) fn message(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::Decision, true) => "有决定等你处理",
            (Self::Delivery, true) => "已完成，可以查看结果",
            (Self::Failure, true) => "出错了，需要查看",
            (Self::Decision, false) => "A decision needs your attention",
            (Self::Delivery, false) => "Completed. The result is ready",
            (Self::Failure, false) => "An error needs your attention",
        }
    }
}

/// A followed parent's delegated work is part of its progress, too.
pub(super) fn followed_progress(
    event: &str,
    data: &Value,
    session: &Session,
    sessions: &[Session],
) -> Option<Progress> {
    let parent_followed = session.delegation.as_ref().is_some_and(|d| {
        sessions
            .iter()
            .any(|s| s.id == d.parent_session_id && s.followed)
    });
    (session.followed || parent_followed)
        .then(|| Progress::classify(event, data, &session.mode))
        .flatten()
}

impl Shell {
    pub(super) fn announce_progress(
        &mut self,
        id: String,
        title: String,
        progress: Progress,
        cx: &mut Context<Self>,
    ) {
        let text = format!("{} · {}", title, progress.message(self.zh));
        let expires = cx.spawn(async move |shell, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = shell.update(cx, |shell, cx| {
                shell.progress_notice = None;
                cx.notify();
            });
        });
        self.progress_notice = Some((id, text, expires));
        cx.notify();
    }

    pub(super) fn render_progress(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (id, label, _) = self.progress_notice.as_ref()?;
        let p = self.p;
        let id = id.clone();
        Some(
            div()
                .id("follow-progress")
                .accessibility_id("follow-progress")
                .role(Role::Button)
                .focusable()
                .tab_stop(true)
                .absolute()
                .right(px(18.))
                .bottom(px(48.))
                .max_w(px(420.))
                .px(px(12.))
                .py(px(7.))
                .rounded(px(8.))
                .bg(p.raised)
                .border_1()
                .border_color(p.border)
                .shadow_md()
                .text_size(px(12.5))
                .text_color(p.text)
                .cursor_pointer()
                .hover(move |s| s.bg(p.fill_hover))
                .active(move |s| s.bg(p.fill_selected))
                .focus_visible(move |s| s.border_2().border_color(p.primary))
                .on_click(cx.listener(move |shell, _, w, cx| {
                    shell.progress_notice = None;
                    shell.open_session(id.clone(), w, cx);
                }))
                .child(label.clone())
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Progress, Session, followed_progress};
    use serde_json::json;
    #[test]
    fn followed_sessions_announce_decisions_deliveries_and_failures_only() {
        let mut s: Session = serde_json::from_value(json!({"id":"a","title":"A","mode":"chat","provider":"codex","status":"running","followed":true})).unwrap();
        for (kind, expected) in [
            ("approval", Some(Progress::Decision)),
            ("waiting", Some(Progress::Decision)),
            ("reply", Some(Progress::Delivery)),
            ("error", Some(Progress::Failure)),
            ("quiet", None),
            ("stalled", None),
        ] {
            assert_eq!(
                followed_progress("inbox.created", &json!({"kind":kind}), &s, &[]),
                expected
            );
        }
        s.followed = false;
        assert_eq!(
            followed_progress("inbox.created", &json!({"kind":"reply"}), &s, &[]),
            None
        );
        assert_eq!(
            Progress::classify("chat.text.delta", &json!({}), "chat"),
            None
        );
    }
    #[test]
    fn terminal_delivery_requires_a_real_exit_and_ignores_lifecycle_repeats() {
        for (code, expected) in [
            (Some(0), Some(Progress::Delivery)),
            (Some(1), Some(Progress::Failure)),
            (None, None),
        ] {
            assert_eq!(
                Progress::classify(
                    "session.status",
                    &json!({"status":"exited","previousStatus":"running","exitCode":code}),
                    "terminal"
                ),
                expected
            );
        }
        assert_eq!(
            Progress::classify(
                "session.status",
                &json!({"status":"exited","previousStatus":"exited","exitCode":0}),
                "terminal"
            ),
            None
        );
    }
}
