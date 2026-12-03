//! The running ring (owner 12-01; rules agreed with Astra, `.trellis/tasks/12-01-picture-chrome/` in the main
//! checkout): one signal for "this agent is executing" wherever an agent mark appears — session rows, machine rows,
//! tabs, session cards and the task island.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use gpui_kit::*;

/// The gap between the mark and the ring, and the ring's stroke.
pub const RING_GAP: f32 = 1.;
pub const RING_STROKE: f32 = 2.;

static STATUS_RING_TURNS: AtomicBool = AtomicBool::new(true);

/// Updates the process-wide status-ring motion policy when appearance settings
/// change. Status rings render in several independent surfaces, some without a
/// direct settings store, so the policy lives at their shared primitive.
pub fn set_status_ring_turns(turn: bool) {
    STATUS_RING_TURNS.store(turn, Ordering::Relaxed);
}

/// Whether repeated "still working" motion may run (status rings, loaders): the same policy for every surface.
pub fn status_ring_turns() -> bool {
    STATUS_RING_TURNS.load(Ordering::Relaxed)
}

/// The ring's outer size around a mark of `size` px: the box `status_ring` takes.
pub fn ring_box(size: f32) -> f32 {
    size + 2. * (RING_GAP + RING_STROKE)
}

/// The ring's green: the theme's running colour in dark (and on the black island); in light the desktop's running
/// text green `#1f8a3b`, which keeps 3:1 on the sidebar and its frost where the bright `#34c759` reads at about 2:1.
pub fn ring_ink(dark: bool, running: Hsla) -> Hsla {
    if dark { running } else { rgb(0x1f8a3b).into() }
}

/// `mark` (`size` px) centred in a box of the ring's outer size. With `ring`, a 180° arc around it turns clockwise
/// once every 1.2 s — the desktop's `.session-attention-ring` (top and right border of a circle) — and holds still
/// under reduced motion (GPUI renders a repeating animation at its start then). The ring paints only inside the
/// box, so a parent keeps it uncovered by giving the box room: at least 2 px from any clipping edge.
pub fn status_ring(
    id: impl Into<ElementId>,
    mark: impl IntoElement,
    size: f32,
    ring: Option<Hsla>,
) -> Div {
    status_ring_with_motion(
        id,
        mark,
        size,
        ring,
        STATUS_RING_TURNS.load(Ordering::Relaxed),
    )
}

/// Draw a static ring segment when the application's motion policy suppresses
/// repeated turns. The static segment retains the running affordance without
/// making reduced-motion users track movement.
pub fn status_ring_with_motion(
    id: impl Into<ElementId>,
    mark: impl IntoElement,
    size: f32,
    ring: Option<Hsla>,
    turn: bool,
) -> Div {
    let outer = ring_box(size);
    let base = div()
        .relative()
        .flex_none()
        .size(px(outer))
        .flex()
        .items_center()
        .justify_center()
        .child(mark);
    let Some(color) = ring else { return base };
    if !turn {
        return base.child(ring_arc(color, 225.));
    }
    base.child(div().absolute().inset_0().with_animation(
        id,
        Animation::new(Duration::from_millis(1200)).repeat(),
        move |layer, turn| layer.child(ring_arc(color, 225. + 360. * turn)),
    ))
}

fn ring_arc(color: Hsla, start: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let center = bounds.center();
            let radius = (f32::from(bounds.size.width) - RING_STROKE) / 2.;
            let at = |degrees: f32| {
                let angle = degrees.to_radians();
                point(
                    center.x + px(radius * angle.cos()),
                    center.y + px(radius * angle.sin()),
                )
            };
            let radii = point(px(radius), px(radius));
            let mut arc = PathBuilder::stroke(px(RING_STROKE));
            arc.move_to(at(start));
            arc.arc_to(radii, px(0.), false, true, at(start + 90.));
            arc.arc_to(radii, px(0.), false, true, at(start + 180.));
            if let Ok(arc) = arc.build() {
                window.paint_path(arc, color);
            }
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use super::ring_box;

    #[test]
    fn the_ring_box_follows_the_agreed_sizes() {
        // 16 px marks (rows, tabs, cards) → 22, the island pill's 18 → 24, panel rows' 26 → 32.
        assert_eq!(ring_box(16.), 22.);
        assert_eq!(ring_box(18.), 24.);
        assert_eq!(ring_box(26.), 32.);
    }
}
