//! Presentation state for requests received through a paired computer watcher.

use super::Computers;
use crate::{palette::Palette, shell::Shell};
use chrono::{DateTime, Utc};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;
use std::time::Duration;
use threadterm_mac as mac;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Card {
    pub machine_id: String,
    pub machine_name: String,
    pub request_id: String,
    pub session_id: String,
    pub title: String,
    pub project_name: String,
    pub branch: String,
    expires_at: DateTime<Utc>,
    expired: bool,
}

#[derive(Default)]
pub(crate) struct Handoffs {
    cards: Vec<Card>,
    folded: usize,
}

impl Handoffs {
    pub(crate) fn receive(&mut self, machine_id: String, machine_name: &str, data: &Value) {
        let required = |name: &str| data[name].as_str().map(str::to_owned);
        let (Some(request_id), Some(session_id), Some(expires_at)) = (
            required("requestId"),
            required("sessionId"),
            required("expiresAt"),
        ) else {
            return;
        };
        let Ok(expires_at) = DateTime::parse_from_rfc3339(&expires_at) else {
            return;
        };
        self.cards
            .retain(|card| !(card.machine_id == machine_id && card.request_id == request_id));
        self.cards.insert(
            0,
            Card {
                machine_id,
                machine_name: required("fromName").unwrap_or_else(|| machine_name.into()),
                request_id,
                session_id,
                title: required("title").unwrap_or_else(|| "Untitled session".into()),
                project_name: required("projectName").unwrap_or_default(),
                branch: required("branch").unwrap_or_default(),
                expires_at: expires_at.with_timezone(&Utc),
                expired: false,
            },
        );
        self.expire();
        self.folded = self.cards.len().saturating_sub(3);
    }

    pub(crate) fn remove(&mut self, machine_id: &str, request_id: &str) {
        self.cards
            .retain(|card| !(card.machine_id == machine_id && card.request_id == request_id));
        self.folded = self.cards.len().saturating_sub(3);
    }

    pub(crate) fn actionable(&self, machine_id: &str, request_id: &str) -> bool {
        self.cards.iter().any(|card| {
            card.machine_id == machine_id
                && card.request_id == request_id
                && !card.expired
                && card.expires_at > Utc::now()
        })
    }

    pub(crate) fn expire(&mut self) {
        let now = Utc::now();
        for card in &mut self.cards {
            if card.expires_at <= now {
                card.expired = true;
            }
        }
        self.cards
            .retain(|card| card.expires_at + chrono::Duration::seconds(5) > now);
        self.folded = self.cards.len().saturating_sub(3);
    }

    pub(crate) fn next_expiry(&self) -> Option<Duration> {
        self.cards
            .iter()
            .map(|card| {
                let deadline = if card.expired {
                    card.expires_at + chrono::Duration::seconds(5)
                } else {
                    card.expires_at
                };
                (deadline - Utc::now()).to_std().unwrap_or_default()
            })
            .min()
    }

    fn visible(&self) -> impl Iterator<Item = Card> + '_ {
        self.cards.iter().take(3).cloned()
    }
}

/// The caller is the local shell. A peer window never owns `Computers`, so it
/// cannot display or acknowledge a request addressed to the local installation.
pub(crate) fn render_notices(
    hub: Entity<Computers>,
    p: Palette,
    cx: &mut Context<Shell>,
) -> Option<AnyElement> {
    let (cards, folded, zh) = {
        let hub = hub.read(cx);
        (
            hub.handoffs.visible().collect::<Vec<_>>(),
            hub.handoffs.folded,
            hub.zh(cx),
        )
    };
    if cards.is_empty() {
        return None;
    }
    let mut stack = div()
        .id("handoff-notices")
        .absolute()
        .bottom(px(18.))
        .right(px(18.))
        .w(px(320.))
        .flex()
        .flex_col()
        .gap(px(8.));
    for card in cards {
        let open_machine = card.machine_id.clone();
        let open_request = card.request_id.clone();
        let open_session = card.session_id.clone();
        let open_title = card.title.clone();
        let decline_machine = card.machine_id.clone();
        let decline_request = card.request_id.clone();
        let summary = [
            card.title.as_str(),
            card.project_name.as_str(),
            card.branch.as_str(),
        ]
        .iter()
        .filter(|part| !part.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" · ");
        let open_hub = hub.clone();
        let decline_hub = hub.clone();
        let summary_id = SharedString::from(format!("handoff-summary-{}", card.request_id));
        stack =
            stack.child(
                crate::shell::corner_notice(p)
                    .id(SharedString::from(format!(
                        "handoff-{}-{}",
                        card.machine_id, card.request_id
                    )))
                    .accessibility_id(SharedString::from(format!(
                        "handoff-notice-{}",
                        card.request_id
                    )))
                    .role(Role::Status)
                    .aria_label(if zh {
                        format!("{} 发来一个会话", card.machine_name)
                    } else {
                        format!("{} sent a session", card.machine_name)
                    })
                    .px(px(12.))
                    .py(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child(if zh {
                                format!("{} 发来一个会话", card.machine_name)
                            } else {
                                format!("{} sent a session", card.machine_name)
                            }),
                    )
                    .child(
                        div()
                            .id(summary_id.clone())
                            .accessibility_id(summary_id)
                            .role(Role::Label)
                            .aria_value(summary.clone())
                            .truncate()
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child(summary),
                    )
                    .when(card.expired, |notice| {
                        let text = if zh { "已过期" } else { "Expired" };
                        let id = SharedString::from(format!("handoff-expired-{}", card.request_id));
                        notice.child(
                            div()
                                .id(id.clone())
                                .accessibility_id(id)
                                .role(Role::Label)
                                .aria_value(text)
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child(text),
                        )
                    })
                    .when(!card.expired, |notice| {
                        notice.child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(
                                    mac::style_button(
                                        gpui_kit::base::Button::new(SharedString::from(format!(
                                            "handoff-open-{}",
                                            card.request_id
                                        ))),
                                        p.into(),
                                        mac::ButtonKind::Primary,
                                    )
                                    .role(Role::Button)
                                    .accessibility_id(SharedString::from(format!(
                                        "handoff-open-{}",
                                        card.request_id
                                    )))
                                    .aria_label(if zh { "打开会话" } else { "Open session" })
                                    .tab_stop(true)
                                    .cursor_pointer()
                                    .rounded(px(5.))
                                    .px(px(10.))
                                    .py(px(4.))
                                    .bg(p.primary)
                                    .text_size(px(12.))
                                    .text_color(p.on_accent)
                                    .child(if zh { "打开" } else { "Open" })
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        let _ = open_hub.update(cx, |computers, cx| {
                                            computers.open_handoff(
                                                open_machine.clone(),
                                                open_request.clone(),
                                                open_session.clone(),
                                                open_title.clone(),
                                                cx,
                                            );
                                        });
                                    })),
                                )
                                .child(
                                    mac::style_button(
                                        gpui_kit::base::Button::new(SharedString::from(format!(
                                            "handoff-decline-{}",
                                            card.request_id
                                        ))),
                                        p.into(),
                                        mac::ButtonKind::Default,
                                    )
                                    .role(Role::Button)
                                    .accessibility_id(SharedString::from(format!(
                                        "handoff-decline-{}",
                                        card.request_id
                                    )))
                                    .aria_label(if zh { "忽略会话" } else { "Ignore session" })
                                    .tab_stop(true)
                                    .cursor_pointer()
                                    .rounded(px(5.))
                                    .px(px(10.))
                                    .py(px(4.))
                                    .text_size(px(12.))
                                    .text_color(p.text)
                                    .child(if zh { "忽略" } else { "Ignore" })
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        let _ = decline_hub.update(cx, |computers, cx| {
                                            computers.decline_handoff(
                                                decline_machine.clone(),
                                                decline_request.clone(),
                                                cx,
                                            );
                                        });
                                    })),
                                ),
                        )
                    }),
            );
    }
    if folded > 0 {
        let summary = if zh {
            format!("还有 {folded} 个")
        } else {
            format!("{folded} more")
        };
        stack = stack.child(
            crate::shell::corner_notice(p)
                .id("handoff-folded")
                .accessibility_id("handoff-folded")
                .role(Role::Label)
                .aria_value(summary.clone())
                .px(px(12.))
                .py(px(4.))
                .text_size(px(12.))
                .text_color(p.muted)
                .child(summary),
        );
    }
    Some(stack.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::{Handoffs, Utc};
    use serde_json::{Value, json};

    fn request(id: &str) -> Value {
        json!({"requestId":id,"sessionId":"s","title":"Cards","projectName":"UI parity","branch":"main","expiresAt":"2999-01-01T00:00:00Z"})
    }

    #[test]
    fn newest_three_are_visible_and_replacement_is_idempotent() {
        let mut notices = Handoffs::default();
        for id in ["one", "two", "three", "four"] {
            notices.receive("m".into(), "Office", &request(id));
        }
        assert_eq!(
            notices
                .visible()
                .map(|card| card.request_id)
                .collect::<Vec<_>>(),
            ["four", "three", "two"]
        );
        assert_eq!(notices.folded, 1);
        notices.receive("m".into(), "Office", &request("four"));
        assert_eq!(notices.cards.len(), 4);
    }

    #[test]
    fn expiry_disables_actions_and_removal_is_scoped_to_the_machine() {
        let mut notices = Handoffs::default();
        notices.receive("one".into(), "Office", &request("same"));
        notices.receive("two".into(), "Laptop", &request("same"));
        notices.cards[0].expires_at = Utc::now() - chrono::Duration::seconds(1);
        notices.expire();
        assert!(!notices.actionable("two", "same"));
        assert!(notices.actionable("one", "same"));
        notices.remove("one", "same");
        assert_eq!(notices.cards.len(), 1);
        assert_eq!(notices.cards[0].machine_id, "two");
    }
}
