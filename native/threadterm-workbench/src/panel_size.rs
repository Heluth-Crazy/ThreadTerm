//! The desktop workbench remembers a separate width for each tool.
//! A drag starts at the rendered width, even after resizing the window.
use crate::View;
use gpui_kit::{prelude::FluentBuilder, *};

#[derive(Clone, Copy)]
struct Drag {
    slot: usize,
    start_x: f32,
    width: f32,
}

#[derive(Default)]
pub struct PanelWidths {
    stored: [Option<f32>; 5],
    drag: Option<Drag>,
    focus: Option<FocusHandle>,
}

fn slot(view: Option<View>) -> usize {
    match view {
        Some(View::Files) => 0,
        Some(View::Search) => 1,
        Some(View::SourceControl) => 2,
        Some(View::AgentChanges) => 3,
        None => 4,
    }
}

fn bounded(slot: usize, width: f32, workspace: f32) -> f32 {
    let limit = if slot == 4 { workspace * 0.7 } else { 520. };
    width.clamp(220., limit.min(workspace - 332.).max(220.))
}

impl PanelWidths {
    pub fn width(&self, view: Option<View>, workspace: f32) -> f32 {
        let slot = slot(view);
        bounded(
            slot,
            self.stored[slot].unwrap_or(if slot == 4 { workspace * 0.45 } else { 304. }),
            workspace,
        )
    }

    pub fn divider<T: 'static>(
        &mut self,
        view: Option<View>,
        workspace: f32,
        accent: Hsla,
        window: &Window,
        zh: bool,
        state: fn(&mut T) -> &mut Self,
        cx: &mut Context<T>,
    ) -> Stateful<Div> {
        // Win32 sends a hover-status change and redraw for WM_MOUSELEAVE, even
        // when no mouse-up or MouseExitEvent reaches an element.
        if !window.is_window_hovered() {
            self.drag = None;
        }
        let width = self.width(view, workspace);
        let slot = slot(view);
        let focus = self.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        let active = self.drag.is_some();
        div()
            .id("panel-edge")
            .group("resize-side-panel")
            .accessibility_id("panel-edge")
            .role(Role::Splitter)
            .aria_label(if zh {
                "调整侧栏宽度"
            } else {
                "Resize side bar"
            })
            .aria_orientation(Orientation::Vertical)
            .aria_value(format!("{width:.0}"))
            .track_focus(&focus)
            .tab_stop(true)
            .absolute()
            .left(px(-6.))
            .top_0()
            .bottom_0()
            .w(px(12.))
            .cursor(CursorStyle::ResizeLeftRight)
            .child(
                div()
                    .ml(px(4.))
                    .h_full()
                    .w(px(4.))
                    .rounded(px(4.))
                    .when(active, |line| line.bg(accent))
                    .group_hover("resize-side-panel", move |s| s.bg(accent)),
            )
            .focus_visible(move |style| style.border_l_2().border_color(accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |host, event: &MouseDownEvent, w, cx| {
                    w.focus(&focus, cx);
                    let widths = state(host);
                    if event.click_count == 2 {
                        widths.stored[slot] = None;
                        widths.drag = None;
                    } else {
                        widths.drag = Some(Drag {
                            slot,
                            start_x: event.position.x.into(),
                            width,
                        });
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(move |host, e: &KeyDownEvent, _, cx| {
                let widths = state(host);
                match e.keystroke.key.as_str() {
                    "left" => widths.stored[slot] = Some(bounded(slot, width + 16., workspace)),
                    "right" => widths.stored[slot] = Some(bounded(slot, width - 16., workspace)),
                    "home" => widths.stored[slot] = None,
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
    }

    fn drag_to(&mut self, x: f32, in_window: bool, pressed: bool, workspace: f32) -> bool {
        let Some(drag) = self.drag else { return false };
        if in_window && pressed {
            self.stored[drag.slot] =
                Some(bounded(drag.slot, drag.width + drag.start_x - x, workspace));
        } else {
            self.drag = None;
        }
        true
    }

    pub fn track<T: 'static>(
        &self,
        root: Div,
        workspace: f32,
        state: fn(&mut T) -> &mut Self,
        cx: &mut Context<T>,
    ) -> Div {
        root.when(self.drag.is_some(), |root| {
            root.cursor(CursorStyle::ResizeLeftRight)
        })
        .on_mouse_move(cx.listener(move |host, e: &MouseMoveEvent, window, cx| {
            let size = window.viewport_size();
            let p = e.position;
            let inside = p.x >= px(0.) && p.y >= px(0.) && p.x < size.width && p.y < size.height;
            if state(host).drag_to(
                p.x.into(),
                inside,
                e.pressed_button == Some(MouseButton::Left),
                workspace,
            ) {
                cx.notify();
            }
        }))
        .on_mouse_exit(cx.listener(move |host, _, _, cx| {
            if state(host).drag.take().is_some() {
                cx.notify();
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |host, _, _, cx| {
                if state(host).drag.take().is_some() {
                    cx.notify();
                }
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Drag, PanelWidths, View};

    #[test]
    fn leaving_or_releasing_cancels_a_drag_until_a_new_press() {
        for (inside, pressed) in [(false, true), (true, false)] {
            let mut widths = PanelWidths::default();
            widths.drag = Some(Drag {
                slot: 0,
                start_x: 1125.,
                width: 304.,
            });
            assert!(widths.drag_to(1060., true, true, 1174.));
            assert_eq!(widths.width(Some(View::Files), 1174.), 369.);
            assert!(widths.drag_to(1050., inside, pressed, 1174.));
            assert!(!widths.drag_to(900., true, true, 1174.));
            assert_eq!(widths.width(Some(View::Files), 1174.), 369.);
        }
    }
    #[test]
    fn defaults_and_overrides_follow_the_current_viewport_and_view() {
        let mut widths = PanelWidths::default();
        assert_eq!(widths.width(Some(View::Files), 1174.), 304.);
        assert!((widths.width(None, 1174.) - 528.3).abs() < 0.01);
        widths.stored[0] = Some(500.);
        assert_eq!(widths.width(Some(View::Search), 1174.), 304.);
        assert_eq!(widths.width(Some(View::Files), 650.), 318.);
        widths.stored[0] = None;
        assert_eq!(widths.width(Some(View::Files), 1174.), 304.);
    }
}
