use std::{cell::Cell, rc::Rc};

use gpui_kit::*;

const MENU_GAP: f32 = 4.;
const WINDOW_MARGIN: f32 = 8.;

/// A popup trigger keeps its tooltip out of the popup and out of the current hover.
pub fn menu_trigger<E: InteractiveElement>(mut element: E, open: bool) -> E {
    element.interactivity().tooltip_trigger(open);
    element
}

/// Window-relative bounds measured during prepaint, including for keyboard activation.
#[derive(Clone, Default)]
pub struct MenuTrigger(Rc<Cell<Option<Bounds<Pixels>>>>);

impl MenuTrigger {
    pub fn track<E: ParentElement>(&self, element: E) -> E {
        let bounds = self.clone();
        element.child(
            canvas(move |rect, _, _| bounds.0.set(Some(rect)), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
    }

    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.0.get()
    }
}

#[derive(Clone, Copy)]
pub enum MenuAlignment {
    Leading,
    Trailing,
}

#[derive(Clone, Copy)]
pub enum MenuPosition {
    Context(Point<Pixels>),
    Below(Bounds<Pixels>, MenuAlignment),
    Beside(Bounds<Pixels>),
}

impl From<Point<Pixels>> for MenuPosition {
    fn from(position: Point<Pixels>) -> Self {
        Self::Context(position)
    }
}

impl MenuPosition {
    pub fn anchor(self) -> Anchored {
        match self {
            Self::Context(position) => context_menu(position),
            Self::Below(bounds, alignment) => menu_below(bounds, alignment),
            Self::Beside(bounds) => anchored()
                .attach(bounds, Anchor::TopRight)
                .offset(point(px(MENU_GAP), px(0.)))
                .snap_to_window_with_margin(px(WINDOW_MARGIN)),
        }
    }
}

/// Place a dropdown below its trigger, flipping vertically as space requires.
pub fn menu_below(bounds: Bounds<Pixels>, alignment: MenuAlignment) -> Anchored {
    let (menu_corner, trigger_corner) = match alignment {
        MenuAlignment::Leading => (Anchor::TopLeft, Anchor::BottomLeft),
        MenuAlignment::Trailing => (Anchor::TopRight, Anchor::BottomRight),
    };
    anchored()
        .anchor(menu_corner)
        .attach(bounds, trigger_corner)
        .offset(point(px(0.), px(MENU_GAP)))
        .snap_to_window_with_margin(px(WINDOW_MARGIN))
}

/// Place an upward-opening dropdown beside the composer.
pub fn menu_above(bounds: Bounds<Pixels>, alignment: MenuAlignment) -> Anchored {
    let (menu_corner, trigger_corner) = match alignment {
        MenuAlignment::Leading => (Anchor::BottomLeft, Anchor::TopLeft),
        MenuAlignment::Trailing => (Anchor::BottomRight, Anchor::TopRight),
    };
    anchored()
        .anchor(menu_corner)
        .attach(bounds, trigger_corner)
        .offset(point(px(0.), px(-MENU_GAP)))
        .snap_to_window_with_margin(px(WINDOW_MARGIN))
}

/// Context menus start at the pointer, with both axes able to flip at an edge.
pub fn context_menu(at: Point<Pixels>) -> Anchored {
    anchored()
        .attach(Bounds::new(at, Size::default()), Anchor::BottomRight)
        .snap_to_window_with_margin(px(WINDOW_MARGIN))
}

#[cfg(test)]
mod tests {
    use super::{Anchored, MenuAlignment, MenuPosition, menu_above, menu_below};
    use gpui_kit::{Bounds, Pixels, Point, point, px, size};

    fn trigger(x: f32, y: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(100.), px(20.)))
    }

    fn origin(menu: Anchored) -> Point<Pixels> {
        menu.placement_bounds(
            Bounds::default(),
            size(px(200.), px(100.)),
            size(px(800.), px(600.)),
            px(0.),
        )
        .origin
    }

    #[test]
    fn menu_stays_below_when_there_is_room() {
        let menu = MenuPosition::Below(trigger(100., 460.), MenuAlignment::Leading);
        assert_eq!(origin(menu.anchor()), point(px(100.), px(484.)));
    }

    #[test]
    fn menu_flips_only_when_it_would_overflow_and_has_more_space_above() {
        // The right edges align when there's room and stay aligned after the flip.
        let menu = MenuPosition::Below(trigger(250., 500.), MenuAlignment::Trailing);
        assert_eq!(origin(menu.anchor()), point(px(150.), px(396.)));

        let tall_menu = menu_below(trigger(100., 20.), MenuAlignment::Leading);
        let bounds = tall_menu.placement_bounds(
            Bounds::default(),
            size(px(200.), px(570.)),
            size(px(800.), px(600.)),
            px(0.),
        );
        assert_eq!(bounds.origin, point(px(100.), px(22.)));
    }

    #[test]
    fn composer_menu_prefers_above_and_flips_below_near_the_top() {
        assert_eq!(
            origin(menu_above(trigger(250., 300.), MenuAlignment::Trailing)),
            point(px(150.), px(196.))
        );
        assert_eq!(
            origin(menu_above(trigger(100., 20.), MenuAlignment::Leading)),
            point(px(100.), px(44.))
        );
    }

    #[test]
    fn menu_clamps_to_horizontal_edge_without_switching_sides() {
        let menu = MenuPosition::Below(trigger(760., 100.), MenuAlignment::Leading);
        assert_eq!(origin(menu.anchor()), point(px(592.), px(124.)));
    }

    #[test]
    fn context_menu_uses_the_pointer_and_flips_at_the_edges() {
        let at = point(px(300.), px(200.));
        assert_eq!(origin(MenuPosition::from(at).anchor()), at);

        let near_corner = point(px(789.), px(589.));
        assert_eq!(
            origin(MenuPosition::from(near_corner).anchor()),
            point(px(589.), px(489.))
        );
    }
}
