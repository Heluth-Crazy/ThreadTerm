//! Compact, textual session state for the sidebar, tabs, and task pages.

use gpui_kit::*;

use crate::palette::Palette;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusWord {
    Approve,
    Answer,
    Error,
    Accept,
    Working,
    Interrupted,
    Idle,
    Ended,
}

impl StatusWord {
    pub(crate) fn from_state(state: &str) -> Self {
        match state {
            "needs" | "needs_user" | "waiting" | "awaiting_approval" | "awaiting_input" | "awaiting_user" => Self::Answer,
            "error" | "failed" | "cancel_failed" => Self::Error,
            "stalled" | "interrupted" => Self::Interrupted,
            "running" | "working" | "starting" | "queued" | "awaiting_parent" => Self::Working,
            "exited" | "ended" | "completed" | "replied" | "stopped" => Self::Ended,
            _ => Self::Idle,
        }
    }

    fn interrupted(session: &threadterm_client::protocol::Session) -> bool {
        session.status == "interrupted"
            || session.delegation.as_ref().is_some_and(|delegate| delegate.state == "interrupted")
    }

    pub(crate) fn display_for_session(session: &threadterm_client::protocol::Session, store: &crate::store::Store) -> Self {
        Self::for_session(session, store).map_or_else(|| {
            if session.read_only {
                Self::Ended
            } else {
                match Self::from_state(crate::sidebar::activity_state(session)) {
                    Self::Idle => Self::from_state(&session.status),
                    activity => activity,
                }
            }
        }, Self::display)
    }

    pub(crate) fn display(self) -> Self {
        match self {
            Self::Approve | Self::Accept => Self::Answer,
            other => other,
        }
    }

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
                Self::Error | Self::Interrupted => 2,
                Self::Accept => 1,
                _ => 0,
            });
        if let Some(word) = inbox_status {
            return Some(if word == Self::Error && Self::interrupted(session) {
                Self::Interrupted
            } else {
                word
            });
        }
        let activity = crate::sidebar::activity_state(session);
        match activity {
            "awaiting_approval" => return Some(Self::Approve),
            "awaiting_input" | "awaiting_user" => return Some(Self::Answer),
            _ => {}
        }
        let delegate = session.delegation.as_ref();
        if Self::interrupted(session) {
            return Some(Self::Interrupted);
        }
        if Self::from_state(&session.status) == Self::Error
            || session.exit_code.is_some_and(|code| code != 0)
            || delegate.is_some_and(|d| {
                Self::from_state(&d.state) == Self::Error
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
            // 待批准 and 待验收 are 待回答 to the reader (standard §5); the kinds still rank and route.
            (Self::Approve | Self::Answer | Self::Accept, true) => "待回答",
            (Self::Error, true) => "出错",
            (Self::Working, true) => "进行中",
            (Self::Interrupted, true) => "已中断",
            (Self::Idle, true) => "空闲",
            (Self::Ended, true) => "已结束",
            (Self::Approve | Self::Answer | Self::Accept, false) => "Reply",
            (Self::Error, false) => "Error",
            (Self::Working, false) => "Working",
            (Self::Interrupted, false) => "Interrupted",
            (Self::Idle, false) => "Idle",
            (Self::Ended, false) => "Ended",
        }
    }

    pub(crate) fn ink(self, palette: Palette) -> Hsla {
        self.colors(palette).1
    }

    /// Pill tint, its strength and the ink, as `label` reads them; the grey words have none.
    fn hue(self, dark: bool) -> Option<(u32, f32, u32)> {
        Some(match self {
            Self::Interrupted => (0xff9f0a, 0.16, if dark { 0xffd59a } else { 0x8a5300 }),
            Self::Approve | Self::Answer | Self::Accept => (0x007aff, 0.12, if dark { 0x82bcff } else { 0x0b5cc7 }),
            Self::Error => (0xff3b30, 0.12, if dark { 0xffaaa5 } else { 0xb3261e }),
            Self::Working => (0x34c759, 0.15, if dark { 0x94e8aa } else { 0x1f7a3a }),
            Self::Idle | Self::Ended => return None,
        })
    }

    /// The word's tint at full strength (inbox kinds use it); None for 空闲 and 已结束.
    pub(crate) fn hue_color(self) -> Option<Hsla> {
        self.hue(false).map(|(tint, ..)| rgb(tint).into())
    }

    fn colors(self, palette: Palette) -> (Hsla, Hsla) {
        match self.hue(palette.dark) {
            Some((background, alpha, foreground)) => (
                Hsla::from(rgb(background)).opacity(alpha),
                rgb(foreground).into(),
            ),
            None => (palette.muted.opacity(0.12), palette.muted),
        }
    }
}

/// The shared 18 px status pill.  A small textual state is more useful than a
/// colour-only marker and remains readable in both themes.
pub fn status_word(kind: StatusWord, zh: bool, p: Palette) -> Div {
    let (background, foreground) = kind.colors(p);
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

#[cfg(test)]
mod tests {
    use super::StatusWord;
    use crate::store::Store;
    use threadterm_client::protocol::Session;

    #[test]
    fn session_status_vocabulary_distinguishes_interrupted_and_idle() {
        let cases = [
            ("starting", "进行中"), ("running", "进行中"), ("waiting", "待回答"),
            ("error", "出错"), ("interrupted", "已中断"), ("idle", "空闲"), ("exited", "已结束"),
        ];
        for (raw, label) in cases {
            let session: Session = serde_json::from_value(serde_json::json!({
                "id":"session", "title":"Session", "mode":"chat", "provider":"codex", "status":raw,
                "exitCode": (raw == "interrupted").then_some(1)
            })).unwrap();
            let store = Store::fixture(vec![], vec![session.clone()]);
            assert_eq!(StatusWord::display_for_session(&session, &store).label(true), label);
        }
    }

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
            Some(StatusWord::Interrupted)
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
            Some(StatusWord::Interrupted)
        );
    }
}
