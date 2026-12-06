//! Sidebar chrome shared by the full catalogue and its compact rail.
//!
//! A compact rail represents either an automatic width response or a manual
//! sidebar collapse. A content pane closing restores only the former.

use super::sidebar_views::pending_badge_label;
use super::*;
use threadterm_mac as mac;

fn sidebar_icon_button(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    p: Palette,
) -> gpui_kit::base::Button {
    mac::icon_button(id, label, p.into(), crate::icon(icon, 15., p.muted))
        .accessibility_id(id)
        .size(px(28.))
}

#[derive(Default)]
pub(super) struct SidebarRailState {
    automatic: bool,
    user_expanded: bool,
}

impl SidebarRailState {
    pub(super) fn update(&mut self, manually_hidden: bool, expanded_width: f32) {
        if expanded_width >= 420. {
            self.automatic = false;
            self.user_expanded = false;
        } else if manually_hidden || self.user_expanded {
            self.automatic = false;
        } else {
            self.automatic = true;
        }
    }

    pub(super) fn expand_by_user(&mut self) {
        self.automatic = false;
        self.user_expanded = true;
    }

    pub(super) fn collapsed_automatically(&self) -> bool {
        self.automatic
    }
}

impl Shell {
    pub(super) fn handle_machine_switcher_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.machine_switcher_open {
            return false;
        }
        let machine_count = self
            .computers
            .as_ref()
            .map(|hub| hub.read(cx).sidebar_machines(cx).len())
            .unwrap_or(1);
        match key {
            "escape" => {
                self.machine_switcher_open = false;
                self.machine_switcher_focus.focus(window, cx);
            }
            "up" => {
                self.machine_switcher_selection =
                    (self.machine_switcher_selection + machine_count - 1) % machine_count;
            }
            "down" => {
                self.machine_switcher_selection =
                    (self.machine_switcher_selection + 1) % machine_count;
            }
            "enter" | "space" => {
                let selected = self.computers.as_ref().and_then(|hub| {
                    hub.read(cx)
                        .sidebar_machines(cx)
                        .get(self.machine_switcher_selection)
                        .map(|machine| machine.id.clone())
                });
                if let (Some(hub), Some(id)) = (&self.computers, selected) {
                    hub.update(cx, |computers, cx| computers.open_from_sidebar(&id, cx));
                }
                self.machine_switcher_open = false;
                self.machine_switcher_focus.focus(window, cx);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// D01 chrome. The draft action carries the active session's exact scope.
    pub(super) fn render_sidebar_top(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        div()
            .h(px(46.))
            .px(px(14.))
            .flex_none()
            .flex()
            .items_center()
            .relative()
            .child(div().absolute().inset_0().window_control_area(WindowControlArea::Drag))
            .child(
                div()
                    .id("brand-home")
                    .accessibility_id("brand-home")
                    .role(Role::Button)
                    .aria_label("ThreadTerm")
                    // A toolbar icon button: 28 px square, mark centred (standard §1).
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .rounded(px(5.))
                    .hover(move |b| b.bg(p.fill_hover))
                    .active(move |b| b.bg(p.fill_selected))
                    .focus_visible(move |b| threadterm_mac::focus_ring(b, p.into()))
                    .tooltip(move |window, cx| crate::tooltip("ThreadTerm", window, cx))
                    .on_click(cx.listener(|shell, _, window, cx| shell.go_home(window, cx)))
                    .child({
                        static MARK: std::sync::OnceLock<std::sync::Arc<Image>> =
                            std::sync::OnceLock::new();
                        let mark = MARK.get_or_init(|| {
                            std::sync::Arc::new(Image::from_bytes(
                                ImageFormat::Png,
                                include_bytes!("../../../../renderer/public/brand-mark.png")
                                    .to_vec(),
                            ))
                        });
                        img(mark.clone()).size(px(18.))
                    }),
            )
            .child(div().flex_1())
            .child(
                sidebar_icon_button(
                    "toggle-sidebar",
                    if zh { "收起侧栏 · Ctrl+B" } else { "Collapse sidebar · Ctrl+B" },
                    "panel-left-close",
                    p,
                )
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.hide_sidebar_by_user();
                    cx.notify();
                })),
            )
            .child(div().w(px(4.)))
            .child(
                sidebar_icon_button("new-group", if zh { "新建群聊" } else { "New group chat" }, "users", p)
                    .on_click(cx.listener(|shell, _, window, cx| {
                        let project = shell.active_draft_scope(cx).project_id;
                        shell.start_group(project, None, window, cx);
                    })),
            )
            .child(
                sidebar_icon_button("new-chat", if zh { "新建会话" } else { "New session" }, "square-pen", p)
                    .on_click(cx.listener(|shell, _, window, cx| {
                        let scope = shell.active_draft_scope(cx);
                        shell.open_new_draft(scope, window, cx);
                    })),
            )
    }

    /// D19. The footer always offers the computer selector and settings. A
    /// disconnected runtime replaces the normal status with a retry action.
    pub(super) fn render_sidebar_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let disconnected = matches!(self.link, crate::store::Link::Failed { .. });
        let machine_name = self
            .machine
            .as_ref()
            .map(|machine| machine.name.clone())
            .unwrap_or_else(|| if zh { "本机" } else { "This computer" }.into());
        let machines = self
            .computers
            .as_ref()
            .map(|hub| hub.read(cx).sidebar_machines(cx))
            .unwrap_or_else(|| {
                vec![crate::machines::SidebarMachine {
                    id: "local".into(),
                    name: machine_name.clone(),
                    online: !disconnected,
                }]
            });
        let active_machine_id = self
            .machine
            .as_ref()
            .map_or_else(|| "local".to_owned(), |machine| machine.id.clone());
        let hub = self.computers.clone();
        let trigger = &self.machine_switcher_anchor;

        div()
            .h(px(if disconnected { 70. } else { 46. }))
            .flex_none()
            .px(px(10.))
            .py(px(8.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .text_size(px(12.5))
            .relative()
            .when(disconnected, |footer| {
                let reconnect = if zh { "重新连接" } else { "Reconnect" };
                footer.child(div().w_full().flex().items_center().gap(px(5.)).text_color(p.muted)
                    .child(crate::icon("circle-alert", 13., p.danger))
                    .child(if zh { "运行时已断开" } else { "Runtime disconnected" }))
                    .child(mac::button("machine-switcher", reconnect, p.into(), mac::ButtonKind::Default)
                        .track_focus(&self.machine_switcher_focus.clone().tab_stop(true))
                        .on_click(cx.listener(|shell, _, _, cx| {
                            shell.store.update(cx, |store, cx| store.retry_connection(cx));
                        })))
                    .child(div().flex_1())
            })
            .when(!disconnected, |footer| footer.child(
                trigger.track(mac::menu_trigger(div()
                    .id("machine-switcher")
                    .accessibility_id("machine-switcher")
                    .track_focus(&self.machine_switcher_focus.clone().tab_stop(true))
                    .tab_stop(true)
                    .role(Role::Button)
                    .aria_label(if zh { "切换电脑" } else { "Switch computer" })
                    .flex_1()
                    .min_w_0()
                    .h(px(mac::BUTTON_HEIGHT))
                    .px(px(7.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .cursor_pointer()
                    .hover(move |row| row.bg(p.fill_hover))
                    .active(move |row| row.bg(p.fill_selected))
                    .focus_visible(move |row| threadterm_mac::focus_ring(row, p.into()))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.machine_switcher_open = !shell.machine_switcher_open;
                        shell.machine_switcher_selection = 0;
                        if shell.machine_switcher_open {
                            shell.machine_switcher_focus.focus(window, cx);
                        }
                        cx.notify();
                    }))
                    .child(crate::icon("monitor", 14., p.muted))
                    .child(div().flex_1().min_w_0().truncate().child(machine_name.clone())), self.machine_switcher_open)),
            ))
            .child(
                sidebar_icon_button("open-usage", if zh { "用量" } else { "Usage" }, "chart-column", p)
                    .on_click(cx.listener(|shell, _, window, cx| shell.show_page(Page::Usage, window, cx))),
            )
            .child(
                sidebar_icon_button("open-settings", if zh { "设置" } else { "Settings" }, "settings", p)
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.open_settings("appearance", window, cx)
                    })),
            )
            .when_some(trigger.bounds().filter(|_| self.machine_switcher_open && !disconnected), |footer, bounds| {
                footer.child(
                    deferred(mac::menu_above(bounds, mac::MenuAlignment::Leading).child(
                    mac::menu(p.into())
                        .id("machine-switcher-menu")
                        .accessibility_id("machine-switcher-menu")
                        .role(Role::Menu)
                        .aria_label(if zh { "切换电脑" } else { "Switch computer" })
                        .w(px(210.))
                        .max_h(px(340.))
                        .overflow_y_scroll()
                        .on_mouse_down_out(cx.listener(|shell, _, _, cx| {
                            shell.machine_switcher_open = false;
                            cx.notify();
                        }))
                        .children(machines.into_iter().enumerate().map(|(index, machine)| {
                            let id = machine.id.clone();
                            let name = machine.name.clone();
                            let target = hub.clone();
                            let selected = machine.id == active_machine_id;
                            let keyboard_active = index == self.machine_switcher_selection;
                            // The check column, then the dot and name: no empty label in between.
                            threadterm_mac::menu_choice_row(
                                SharedString::from(format!("machine-choice-{id}")),
                                name.clone(),
                                p.into(),
                                selected,
                                keyboard_active,
                                false,
                            )
                                .on_click(cx.listener(move |shell, _, _, cx| {
                                    shell.machine_switcher_open = false;
                                    if let Some(hub) = target.as_ref() {
                                        hub.update(cx, |computers, cx| {
                                            computers.open_from_sidebar(&id, cx)
                                        });
                                    }
                                    cx.notify();
                                }))
                                .child(div().size(px(7.)).rounded_full()
                                    .bg(if machine.online { p.running } else { p.muted }))
                                .child(div().flex_1().truncate().child(name))
                                .child(if machine.online {
                                    ""
                                } else if zh {
                                    "离线"
                                } else {
                                    "Offline"
                                })
                        })),
                    )),
                )
            })
    }

    /// D16. The full sidebar is 244 px and either kind of collapse is a 52 px
    /// rail. Only the viewport and a manual action determine the sidebar width.
    pub(super) fn update_sidebar_rail(&mut self, expanded_width: f32) {
        self.sidebar_rail.update(self.sidebar_collapsed, expanded_width);
    }

    pub(super) fn sidebar_is_rail(&self) -> bool {
        self.sidebar_collapsed || self.sidebar_rail.collapsed_automatically()
    }

    pub(super) fn hide_sidebar_by_user(&mut self) {
        self.sidebar_collapsed = true;
    }

    pub(super) fn show_sidebar_by_user(&mut self) {
        self.sidebar_collapsed = false;
        self.sidebar_rail.expand_by_user();
    }

    /// The explicit handle and Ctrl+B share one user-owned toggle. A rail
    /// always expands here, whether it came from a manual or automatic rule.
    pub(super) fn toggle_sidebar_by_user(&mut self) {
        if self.sidebar_is_rail() {
            self.show_sidebar_by_user();
        } else {
            self.hide_sidebar_by_user();
        }
    }

    pub(super) fn render_sidebar_rail(
        &self, cx: &mut Context<Self>, picture: Option<&background::Picture>,
    ) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let pending = self.store.read(cx).pending_count();

        let rail_button = |id: &'static str, label: SharedString, glyph: &'static str| {
            mac::icon_button(id, label, p.into(), crate::icon(glyph, 18., p.muted))
                .accessibility_id(id)
                .size(px(32.))
        };

        div()
            .id("sidebar-rail")
            .w(px(52.))
            .h_full()
            .flex_none()
            .when(picture.is_none(), |rail| rail.bg(p.sidebar))
            .when_some(picture, |rail, picture| rail.child(picture.frost(Pixels::ZERO)))
            .when(picture.is_none(), |rail| rail.border_r_1().border_color(p.border))
            .flex()
            .flex_col()
            .items_center()
            .relative()
            .pt(px(8.))
            .gap(px(6.))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(46.))
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                rail_button(
                    "expand-sidebar-rail",
                    if zh {
                        "展开侧栏 · Ctrl+B"
                    } else {
                        "Expand sidebar · Ctrl+B"
                    }
                    .into(),
                    "panel-left-open",
                )
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.show_sidebar_by_user();
                    cx.notify();
                })),
            )
            .child(
                rail_button(
                    "rail-needs-action",
                    format!(
                        "{} {pending}",
                        if zh { "需要我" } else { "Needs attention" }
                    ).into(),
                    "inbox",
                )
                .relative()
                .on_click(
                    cx.listener(|shell, _, window, cx| shell.show_page(Page::Inbox, window, cx)),
                )
                .when(pending > 0, |button| {
                    button.child(
                        div()
                            .absolute()
                            .right(px(-3.))
                            .top(px(-3.))
                            .min_w(px(14.))
                            .h(px(14.))
                            .rounded_full()
                            .bg(rgb(0xff9f0a))
                            .text_size(px(9.))
                            .text_color(p.bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(pending_badge_label(pending)),
                    )
                }),
            )
            .child(div().flex_1())
            .child(
                div()
                    .size(px(8.))
                    .rounded_full()
                    .bg(if matches!(self.link, crate::store::Link::Connected) {
                        p.running
                    } else {
                        rgb(0xff6961).into()
                    })
                    .mb(px(12.)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::SidebarRailState;

    #[test]
    fn automatic_rail_restores_when_viewport_grows() {
        let mut rail = SidebarRailState::default();
        rail.update(false, 419.);
        assert!(rail.collapsed_automatically());
        rail.update(false, 540.);
        assert!(!rail.collapsed_automatically());
    }

    #[test]
    fn user_expansion_wins_until_the_viewport_grows() {
        let mut rail = SidebarRailState::default();
        rail.update(false, 300.);
        rail.expand_by_user();
        rail.update(false, 300.);
        assert!(!rail.collapsed_automatically());
        rail.update(false, 600.);
        rail.update(false, 300.);
        assert!(rail.collapsed_automatically());
    }

    #[test]
    fn manual_collapse_does_not_depend_on_the_viewport() {
        let mut rail = SidebarRailState::default();
        rail.update(true, 300.);
        assert!(!rail.collapsed_automatically());
        rail.update(true, 700.);
        assert!(!rail.collapsed_automatically());
    }
}
