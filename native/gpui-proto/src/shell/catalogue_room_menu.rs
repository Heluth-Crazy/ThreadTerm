//! Room actions shared by both catalogue projections.
use super::*;
use threadterm_mac as mac;

pub(super) struct RoomMenu {
    pub(super) id: String,
    anchor: mac::MenuPosition,
    selected: usize,
}

impl Shell {
    pub(super) fn open_group_menu(
        &mut self,
        id: &str,
        at: impl Into<mac::MenuPosition>,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        self.catalogue_state.scope_open = false;
        self.catalogue_state.selected_row = Some(format!("group-row-{id}"));
        self.catalogue_state.room_menu = Some(RoomMenu {
            id: id.to_owned(),
            anchor: at.into(),
            selected: 0,
        });
        self.menu_needs_focus = true;
        cx.notify();
    }

    fn select_room_action(&mut self, action: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.catalogue_state.room_menu.take() else {
            return;
        };
        if action == 0 {
            self.open_group(&menu.id, window, cx);
        } else {
            self.archive_room(&menu.id, cx);
            self.catalogue_state.tree_focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn room_menu_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = self.catalogue_state.room_menu.as_mut() else {
            return false;
        };
        match event.keystroke.key.as_str() {
            "up" | "down" | "tab" => menu.selected = 1 - menu.selected,
            "enter" | "space" => {
                let action = menu.selected;
                self.select_room_action(action, window, cx);
            }
            "escape" => {
                self.catalogue_state.room_menu = None;
                if self.catalogue_scope.is_some() {
                    self.restore_focus(window, cx);
                } else {
                    self.catalogue_state.tree_focus.focus(window, cx);
                }
            }
            _ => return false,
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    pub(super) fn room_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.catalogue_state.room_menu.as_ref()?;
        let p = self.p;
        let zh = self.zh;
        let actions = [
            (if zh { "打开" } else { "Open" }, "messages-square"),
            (
                if zh {
                    "归档群聊"
                } else {
                    "Archive group chat"
                },
                "archive",
            ),
        ];
        Some(
            deferred(
                menu.anchor
                    .anchor()
                    .child(
                        mac::menu(p.into())
                            .id("catalogue-room-menu")
                            .accessibility_id("catalogue-room-menu")
                            .role(Role::Menu)
                            .aria_label(if zh { "群聊操作" } else { "Group actions" })
                            .track_focus(&self.menu_focus)
                            .on_mouse_down_out(cx.listener(|shell, _, _, cx| {
                                shell.catalogue_state.room_menu = None;
                                cx.notify();
                            }))
                            .w(px(178.))
                            .children(actions.into_iter().enumerate().map(
                                |(index, (label, glyph))| {
                                    let active = menu.selected == index;
                                    mac::menu_item(
                                        ("room-menu-action", index),
                                        label,
                                        p.into(),
                                        active,
                                        false,
                                    )
                                    .on_click(cx.listener(move |shell, _, w, cx| {
                                        shell.select_room_action(index, w, cx)
                                    }))
                                    .child(mac::menu_ink(
                                        crate::icon(glyph, 15., p.muted),
                                        p.muted,
                                        active,
                                    ))
                                    .child(label)
                                },
                            )),
                    ),
            )
            .into_any_element(),
        )
    }
}
