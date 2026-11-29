//! Compact, textual session state for the sidebar, tabs, and task pages.

use gpui_kit::*;
use std::time::Duration;

use crate::{icon, palette::Palette};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusWord {
    Approve,
    Answer,
    Error,
    Accept,
}

impl StatusWord {
    pub(crate) fn for_session(
        session: &threadterm_client::protocol::Session,
        store: &crate::store::Store,
    ) -> Option<Self> {
        let inbox_status = store.inbox_items.iter()
            .filter(|item| item.session_id == session.id && store.needs_attention(item))
            .filter_map(|item| store.inbox_status_word(item))
            .max_by_key(|word| match word {
                Self::Approve => 4,
                Self::Answer => 3,
                Self::Error => 2,
                Self::Accept => 1,
            });
        if inbox_status.is_some() {
            return inbox_status;
        }
        let activity = crate::sidebar::activity_state(session);
        match activity {
            "awaiting_approval" => return Some(Self::Approve),
            "awaiting_input" | "awaiting_user" => return Some(Self::Answer),
            _ => {}
        }
        let delegate = session.delegation.as_ref();
        if matches!(session.status.as_str(), "error" | "failed" | "interrupted")
            || session.exit_code.is_some_and(|code| code != 0)
            || delegate.is_some_and(|d| {
                matches!(d.state.as_str(), "failed" | "cancel_failed" | "interrupted")
            })
        {
            return Some(Self::Error);
        }
        let delegate = delegate?;
        match delegate.state.as_str() {
            "awaiting_user" => Some(Self::Answer),
            "completed"
                if !store
                    .inbox_receipts
                    .accepted_delegations
                    .contains(&delegate.id) =>
            {
                Some(Self::Accept)
            }
            _ => None,
        }
    }

    pub(crate) fn for_tab(
        session: &threadterm_client::protocol::Session,
        store: &crate::store::Store,
    ) -> Option<Self> {
        Self::for_session(session, store)
            .or_else(|| store.has_pending_acceptance_for(&session.id).then_some(Self::Accept))
    }

    pub fn label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::Approve, true) => "待批准",
            (Self::Answer, true) => "待回答",
            (Self::Error, true) => "出错",
            (Self::Accept, true) => "待验收",
            (Self::Approve, false) => "Approval",
            (Self::Answer, false) => "Reply",
            (Self::Error, false) => "Error",
            (Self::Accept, false) => "Accept",
        }
    }

    fn colors(self, dark: bool) -> (Hsla, Hsla) {
        let (background, alpha, foreground) = match self {
            Self::Approve => (0xff9f0a, 0.16, if dark { 0xffd59a } else { 0x8a5300 }),
            Self::Answer => (0x007aff, 0.12, if dark { 0x82bcff } else { 0x0b5cc7 }),
            Self::Error => (0xff3b30, 0.12, if dark { 0xffaaa5 } else { 0xb3261e }),
            Self::Accept => (0x34c759, 0.15, if dark { 0x94e8aa } else { 0x1f7a3a }),
        };
        (
            Hsla::from(rgb(background)).opacity(alpha),
            rgb(foreground).into(),
        )
    }
}

/// The shared 18 px status pill.  A small textual state is more useful than a
/// colour-only marker and remains readable in both themes.
pub fn status_word(kind: StatusWord, zh: bool, p: Palette) -> Div {
    let (background, foreground) = kind.colors(p.dark);
    div()
        .h(px(18.))
        .px(px(6.))
        .rounded(px(9.))
        .flex_none()
        .flex()
        .items_center()
        .bg(background)
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(foreground)
        .child(kind.label(zh))
}

/// A deliberately low-emphasis progress indicator. Animation pauses whenever
/// GPUI's reduced-motion preference is enabled.
pub fn quiet_spinner(id: impl Into<ElementId>, p: Palette) -> Div {
    div()
        .size(px(12.))
        .flex_none()
        .child(icon("loader-circle", 12., p.muted).with_animation(
            id,
            Animation::new(Duration::from_millis(800)).repeat(),
            |icon, delta| icon.with_transformation(Transformation::rotate(percentage(delta))),
        ))
}

#[cfg(test)]
mod tests {
    use super::StatusWord;
    use crate::store::Store;
    use threadterm_client::protocol::Session;

    #[test]
    fn child_acceptance_leaves_parent_row_and_own_decision_intact() {
        let mut parent: Session = serde_json::from_value(serde_json::json!({
            "id":"parent","title":"Parent","mode":"chat","provider":"codex","status":"idle"
        })).unwrap();
        let child: Session = serde_json::from_value(serde_json::json!({
            "id":"child","title":"Child","mode":"chat","provider":"codex","status":"idle",
            "delegation":{"id":"del","parentSessionId":"parent","state":"completed"}
        })).unwrap();
        let store = Store::fixture(vec![], vec![parent.clone(), child.clone()]);
        assert_eq!(StatusWord::for_session(&child, &store), Some(StatusWord::Accept));
        assert_eq!(StatusWord::for_session(&parent, &store), None);
        assert_eq!(StatusWord::for_tab(&parent, &store), Some(StatusWord::Accept));
        parent.status = "waiting".into();
        assert_eq!(StatusWord::for_tab(&parent, &store), Some(StatusWord::Approve));
    }

    #[test]
    fn pending_receipt_outranks_process_exit_on_the_same_row() {
        let session: Session = serde_json::from_value(serde_json::json!({"id":"a", "title":"A", "mode":"chat", "provider":"codex", "status":"interrupted"})).unwrap();
        let mut store = Store::fixture(vec![], vec![session.clone()]);
        assert_eq!(
            StatusWord::for_session(&session, &store),
            Some(StatusWord::Error)
        );
        store.inbox_items = serde_json::from_value(
            serde_json::json!([{"id":"request","sessionId":"a","kind":"approval"}]),
        )
        .unwrap();
        assert_eq!(
            StatusWord::for_session(&session, &store),
            Some(StatusWord::Approve)
        );
        store.inbox_receipts.resolved("request");
        assert_eq!(
            StatusWord::for_session(&session, &store),
            Some(StatusWord::Error)
        );
    }
}
