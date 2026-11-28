use super::*;
use theme::{PRESETS, family_mode, mode, selection};
impl Dialog {
    fn apply_selection(&mut self, sel: &str, cx: &mut Context<Self>) {
        let mode = if sel.starts_with("custom:") {
            self.store
                .read(cx)
                .settings
                .theme
                .as_deref()
                .unwrap_or("system")
        } else {
            mode(sel)
        };
        self.patch(json!({"themeSelection":sel,"theme":mode}), cx)
    }
    pub(super) fn appearance(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let s = self.store.read(cx).settings.clone();
        let current = selection(&s);
        let active = theme::concrete(
            &s,
            matches!(
                w.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        );
        let family = &active.family;
        let mode_now = mode(current);
        let mut modes = row().w_auto().gap(px(18.));
        for (m, cn, en) in [
            ("system", "自动", "Auto"),
            ("light", "浅色", "Light"),
            ("dark", "深色", "Dark"),
        ] {
            let sel = family_mode(family, m);
            let light = m != "dark";
            let mini = if light {
                Palette::light()
            } else {
                Palette::dark()
            };
            let thumb = div()
                .relative()
                .w(px(74.))
                .h(px(50.))
                .rounded(px(7.))
                .border_2()
                .border_color(if mode_now == m { p.primary } else { p.border })
                .bg(mini.bg)
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(22.))
                        .bg(mini.sidebar),
                )
                .when(m == "system", |v| {
                    v.child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right_0()
                            .w(px(30.))
                            .bg(Palette::dark().bg),
                    )
                })
                .child(
                    div()
                        .absolute()
                        .left(px(27.))
                        .top(px(9.))
                        .w(px(32.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(mini.muted),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(27.))
                        .top(px(17.))
                        .w(px(22.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(mini.faint),
                )
                .child(
                    div()
                        .absolute()
                        .right(px(7.))
                        .bottom(px(7.))
                        .size(px(10.))
                        .rounded_full()
                        .bg(p.primary),
                );
            modes = modes.child(
                div()
                    .id(format!("theme-{m}"))
                    .role(Role::Button)
                    .accessibility_id(format!("theme-{m}"))
                    .aria_label(tr(zh, cn, en))
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .on_click(cx.listener(move |s, _, _, cx| s.apply_selection(&sel, cx)))
                    .child(thumb)
                    .child(tr(zh, cn, en)),
            );
        }
        let mut options = vec![
            ("system".into(), "ThreadTerm".into()),
            ("light".into(), tr(zh, "浅色", "Light").into()),
            ("dark".into(), tr(zh, "深色", "Dark").into()),
        ];
        options.extend(
            PRESETS
                .iter()
                .map(|p| (format!("preset:{}", p.id), p.name.clone())),
        );
        if let Some(custom) = s.extra.get("customThemes").and_then(Value::as_object) {
            options.extend(custom.keys().map(|n| (format!("custom:{n}"), n.clone())))
        }
        let mut gallery = card(p);
        for (group, cn, en) in [("light", "浅色", "Light"), ("dark", "深色", "Dark")] {
            let mut grid = div().flex().flex_wrap().gap(px(8.));
            for preset in PRESETS.iter().filter(|p| p.mode == group) {
                let color = |k: &str| {
                    rgb(preset.colors[k]
                        .as_str()
                        .and_then(theme::hex)
                        .unwrap_or_default())
                };
                let id = &preset.id;
                let sel = if mode_now == "system" {
                    family_mode(&preset.family, "system")
                } else {
                    format!("preset:{id}")
                };
                let selected = !current.starts_with("custom:") && active.id == *id;
                grid = grid.child(
                    div()
                        .id(format!("preset-{id}"))
                        .role(Role::Button)
                        .accessibility_id(format!("preset-{id}"))
                        .aria_label(preset.name.clone())
                        .cursor_pointer()
                        .w(px(130.))
                        .p(px(5.))
                        .border_1()
                        .border_color(if selected { p.primary } else { p.border })
                        .rounded(px(7.))
                        .on_click(cx.listener(move |s, _, _, cx| s.apply_selection(&sel, cx)))
                        .child(
                            div()
                                .h(px(36.))
                                .rounded(px(4.))
                                .p(px(4.))
                                .flex()
                                .gap(px(3.))
                                .bg(color("frame"))
                                .child(div().w(px(25.)).h_full().bg(color("sidebar")))
                                .child(
                                    div()
                                        .flex_1()
                                        .h_full()
                                        .bg(color("panel"))
                                        .flex()
                                        .items_end()
                                        .justify_end()
                                        .p(px(4.))
                                        .child(
                                            div()
                                                .w(px(14.))
                                                .h(px(4.))
                                                .rounded_full()
                                                .bg(color("accent")),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .child(preset.name.clone())
                                .when(selected, |v| v.child(tr(zh, " · 当前", " · Current"))),
                        ),
                );
            }
            gallery = gallery.child(hint(tr(zh, cn, en), p)).child(grid)
        }
        column()
            .child(
                card(p).child(
                    row()
                        .child(labels(tr(zh, "外观", "Appearance"), "", p))
                        .child(modes),
                ),
            )
            .child(
                card(p).child(
                    row()
                        .child(labels(
                            tr(zh, "主题", "Theme"),
                            tr(
                                zh,
                                "选择预设或保留当前主题。",
                                "Choose a preset or keep the current theme.",
                            ),
                            p,
                        ))
                        .child(self.select(
                            "settings-theme",
                            options,
                            current,
                            |s, v, _, cx| s.apply_selection(v, cx),
                            cx,
                        )),
                ),
            )
            .child(gallery)
            .child(self.colors(zh, w, cx))
            .child(self.packs(zh, w, cx))
            .child(
                card(p).child(
                    row()
                        .child(labels(
                            tr(zh, "显示语言", "Display language"),
                            tr(
                                zh,
                                "切换所有窗口的界面语言。",
                                "Change the interface language across your windows.",
                            ),
                            p,
                        ))
                        .child(self.select(
                            "settings-language",
                            vec![
                                ("zh-CN".into(), "中文".into()),
                                ("en".into(), "English".into()),
                            ],
                            if zh { "zh-CN" } else { "en" },
                            |s, v, _, cx| s.patch(json!({"language":v}), cx),
                            cx,
                        )),
                ),
            )
            .child(self.terminal_icons(zh, w, cx))
    }
}
