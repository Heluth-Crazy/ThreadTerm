//! The appearance motion preference is local UI behavior.  It deliberately
//! leaves terminal output, cursor painting and typing outside this policy.

use std::time::Duration;

use gpui_kit::{
    base::{ReduceMotionPreference, set_reduce_motion_preference},
    *,
};
use serde_json::json;
use threadterm_client::protocol::Settings;
use threadterm_mac as mac;

use super::{Dialog, labels, tr};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum MotionPreference {
    #[default]
    System,
    Normal,
    Reduced,
    Off,
}

impl MotionPreference {
    pub(crate) fn parse(value: Option<&str>) -> Self {
        match value {
            Some("normal") => Self::Normal,
            Some("reduced") => Self::Reduced,
            Some("off") => Self::Off,
            _ => Self::System,
        }
    }

    pub(crate) const fn value(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Normal => "normal",
            Self::Reduced => "reduced",
            Self::Off => "off",
        }
    }

    pub(crate) const fn duration_ms(self, system_reduced: bool) -> u64 {
        match self {
            Self::System if system_reduced => 0,
            Self::System | Self::Normal => 150,
            Self::Reduced => 75,
            Self::Off => 0,
        }
    }

    pub(crate) const fn has_travel(self, system_reduced: bool) -> bool {
        matches!(self, Self::System | Self::Normal) && !system_reduced
    }

    pub(crate) const fn ring_turns(self, system_reduced: bool) -> bool {
        matches!(self, Self::System | Self::Normal) && !system_reduced
    }

    fn base_preference(self) -> ReduceMotionPreference {
        match self {
            Self::System => ReduceMotionPreference::System,
            Self::Normal | Self::Reduced => ReduceMotionPreference::Allow,
            Self::Off => ReduceMotionPreference::Reduce,
        }
    }
}

pub(crate) fn preference(settings: &Settings) -> MotionPreference {
    MotionPreference::parse(settings.appearance_motion.as_deref())
}

pub(crate) fn apply(preference: MotionPreference, cx: &mut App) {
    set_reduce_motion_preference(preference.base_preference(), cx);
    threadterm_mac::set_status_ring_turns(preference.ring_turns(cx.reduce_motion()));
}

pub(crate) fn animate<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    element: E,
    duration: u64,
    frame: impl Fn(E, f32) -> E + 'static,
) -> AnyElement {
    if duration == 0 {
        element.into_any_element()
    } else {
        element
            .with_animation(id, Animation::new(Duration::from_millis(duration)), frame)
            .into_any_element()
    }
}

impl Dialog {
    pub(super) fn motion(
        &mut self,
        zh: bool,
        narrow: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.p;
        let t: mac::Tokens = p.into();
        let selected = preference(&self.appearance_preference_store(cx).read(cx).settings);
        let replay = self
            .draft
            .get("motionPreviewRevision")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_default();
        let duration = selected.duration_ms(cx.reduce_motion());
        let travel = selected.has_travel(cx.reduce_motion());
        let panel = mac::edge_fill(
            div()
                .absolute()
                .top(px(9.))
                .left(px(12.))
                .w(px(46.))
                .h(px(26.))
                .bg(p.inspector)
                .border_1()
                .border_color(p.border),
            mac::radius::FIELD,
            0.,
            mac::Edge::All,
        );
        let panel = if duration == 0 {
            panel.into_any_element()
        } else {
            panel
                .with_animation(
                    ("settings-motion-preview-panel", replay),
                    Animation::new(Duration::from_millis(duration)),
                    move |panel, progress| {
                        let x = if travel { 24. * (1. - progress) } else { 0. };
                        panel.opacity(progress).left(px(12. + x))
                    },
                )
                .into_any_element()
        };
        let preview = super::appearance::appearance_choice(
            "settings-motion-preview".into(),
            tr(
                zh,
                "动效预览，按 Enter 重播",
                "Motion preview. Press Enter to replay.",
            )
            .into(),
            false,
            p,
        )
        .w(px(96.))
        .h(px(44.))
        .bg(p.fill_hover)
        .border_1()
        .border_color(p.border)
        .cursor_pointer()
        .overflow_hidden()
        .relative()
        .on_click(cx.listener(|this, _, _, cx| {
            let revision = this
                .draft
                .get("motionPreviewRevision")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or_default()
                .saturating_add(1);
            this.draft["motionPreviewRevision"] = json!(revision);
            cx.notify();
        }))
        .child(panel);
        mac::group(t).child(
            super::appearance::appearance_row(narrow)
                .child(labels(
                    tr(zh, "动效", "Motion"),
                    tr(
                        zh,
                        "影响设置、侧栏和工具面板。终端输出和输入不会等待动效。",
                        "Applies to settings, the sidebar, and tool panels. Terminal output and typing never wait.",
                    ),
                    p,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(self.select(
                            "settings-motion",
                            vec![
                                ("system".into(), tr(zh, "跟随系统", "Follow system").into()),
                                ("normal".into(), tr(zh, "正常 · 150 ms", "Normal · 150 ms").into()),
                                ("reduced".into(), tr(zh, "减少 · 75 ms", "Reduced · 75 ms").into()),
                                ("off".into(), tr(zh, "关闭", "Off").into()),
                            ],
                            selected.value(),
                            |this, value, _, cx| {
                                let preference = MotionPreference::parse(Some(value));
                                this.appearance_patch(json!({"appearanceMotion": preference.value()}), cx);
                            },
                            cx,
                        ))
                        .child(preview),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::MotionPreference;

    #[test]
    fn motion_preferences_have_the_specified_timing_and_static_ring_policy() {
        assert_eq!(MotionPreference::System.duration_ms(false), 150);
        assert_eq!(MotionPreference::System.duration_ms(true), 0);
        assert_eq!(MotionPreference::Normal.duration_ms(true), 150);
        assert_eq!(MotionPreference::Reduced.duration_ms(false), 75);
        assert_eq!(MotionPreference::Off.duration_ms(false), 0);
        assert!(MotionPreference::Normal.ring_turns(false));
        assert!(!MotionPreference::Reduced.ring_turns(false));
        assert!(!MotionPreference::Off.ring_turns(false));
    }
}
