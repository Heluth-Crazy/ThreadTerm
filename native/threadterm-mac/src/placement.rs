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
    anchored().anchor(menu_corner).attach(bounds, trigger_corner)
        .offset(point(px(0.), px(MENU_GAP)))
        .snap_to_window_with_margin(px(WINDOW_MARGIN))
}

/// Place an upward-opening dropdown beside the composer.
pub fn menu_above(bounds: Bounds<Pixels>, alignment: MenuAlignment) -> Anchored {
    let (menu_corner, trigger_corner) = match alignment {
        MenuAlignment::Leading => (Anchor::BottomLeft, Anchor::TopLeft),
        MenuAlignment::Trailing => (Anchor::BottomRight, Anchor::TopRight),
    };
    anchored().anchor(menu_corner).attach(bounds, trigger_corner)
        .offset(point(px(0.), px(-MENU_GAP)))
        .snap_to_window_with_margin(px(WINDOW_MARGIN))
}

/// Context menus start at the pointer, with both axes able to flip at an edge.
pub fn context_menu(at: Point<Pixels>) -> Anchored {
    anchored().attach(Bounds::new(at, Size::default()), Anchor::BottomRight)
        .snap_to_window_with_margin(px(WINDOW_MARGIN))
}
