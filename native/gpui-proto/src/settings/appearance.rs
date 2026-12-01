use super::*;
use theme::{PRESETS, family_mode, mode, selection};
use threadterm_mac as mac;
impl Dialog {
    fn background_copy_name(base: &str, themes: &Value) -> String {
        (1..)
            .map(|number| {
                if number == 1 {
                    format!("{base} (custom)")
                } else {
                    format!("{base} (custom {number})")
                }
            })
            .find(|name| themes.get(name).is_none())
            .unwrap()
    }
    fn background_patch(&self, image: Option<&str>, cx: &App) -> Value {
        let settings = &self.store.read(cx).settings;
        let mut themes = settings
            .extra
            .get("customThemes")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let selection = selection(settings);
        let name = selection
            .strip_prefix("custom:")
            .filter(|name| themes.get(*name).is_some())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                Self::background_copy_name(&theme::concrete(settings, self.p.dark).name, &themes)
            });
        if themes.get(&name).is_none() {
            themes[&name] = copied_theme(self.p, &theme::concrete(settings, self.p.dark).id);
        }
        let token = &mut themes[&name];
        let mut backgrounds = token["backgrounds"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        match image {
            Some(id) => {
                backgrounds.insert("window".into(), json!({"image":id,"opacity":100,"blur":0,"overlay":0,"fit":"cover","focusX":50,"focusY":50,"scale":100}));
            }
            None => {
                backgrounds.remove("window");
            }
        }
        if backgrounds.is_empty() {
            token.as_object_mut().unwrap().remove("backgrounds");
        } else {
            token["backgrounds"] = Value::Object(backgrounds);
        }
        json!({"customThemes":themes,"themeSelection":format!("custom:{name}")})
    }
    fn choose_background(&mut self, cx: &mut Context<Self>) {
        let expected_selection = selection(&self.store.read(cx).settings).to_owned();
        let root = backgrounds::profile_root();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.first() else { return };
            let path = path.clone();
            let result = cx
                .background_spawn(async move {
                    root.ok_or_else(|| anyhow::anyhow!("background_image_unreadable"))
                        .and_then(|root| {
                            backgrounds::import(&root, &path).map(|record| (root, record))
                        })
                })
                .await;
            let _ = this.update(cx, |s, cx| match result {
                Ok((_root, record)) => {
                    if selection(&s.store.read(cx).settings) != expected_selection {
                        s.issue = Some(
                            tr(
                                s.store.read(cx).zh(),
                                "主题已更改，请重新选择背景图片。",
                                "The theme changed. Choose the background picture again.",
                            )
                            .into(),
                        );
                        cx.notify();
                    } else {
                        let patch = s.background_patch(Some(&record.id), cx);
                        s.patch(patch, cx);
                    }
                }
                Err(error) => {
                    s.issue = Some(if s.store.read(cx).zh() {
                        "无法读取背景图片，请选择 PNG、JPEG 或 WebP 文件。".into()
                    } else {
                        format!("Could not import the background picture: {error}")
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn backgrounds(&mut self, zh: bool, cx: &mut Context<Self>) -> Div {
        let image = selection(&self.store.read(cx).settings)
            .strip_prefix("custom:")
            .and_then(|name| {
                self.store
                    .read(cx)
                    .settings
                    .extra
                    .get("customThemes")?
                    .get(name)
            })
            .and_then(|theme| theme["backgrounds"]["window"]["image"].as_str())
            .map(str::to_owned);
        let p = self.p;
        let t: mac::Tokens = p.into();
        mac::group(t).child(
            mac::group_row()
                .child(labels(
                    tr(zh, "背景图片", "Background picture"),
                    tr(
                        zh,
                        "图片会随当前主题保存。",
                        "The picture is saved with the current theme.",
                    ),
                    p,
                ))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            mac::button(
                                "background-quick-choose",
                                tr(zh, "选择…", "Choose…"),
                                t,
                                mac::ButtonKind::Default,
                            )
                            .on_click(cx.listener(|s, _, _, cx| s.choose_background(cx))),
                        )
                        // Remove only when there is a picture: an empty "None" read as a state, not an action.
                        .when(image.is_some(), |buttons| {
                            buttons.child(
                                mac::button(
                                    "background-quick-remove",
                                    tr(zh, "移除", "Remove"),
                                    t,
                                    mac::ButtonKind::Ghost,
                                )
                                .on_click(cx.listener(
                                    |s, _, _, cx| {
                                        let patch = s.background_patch(None, cx);
                                        s.patch(patch, cx);
                                    },
                                )),
                            )
                        }),
                ),
        )
    }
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
        let patch = json!({"themeSelection":sel,"theme":mode});
        self.end_colors(cx);
        self.patch(patch, cx)
    }
    fn theme_options(&self, zh: bool, cx: &App) -> Vec<(String, String)> {
        let mut options = vec![
            ("system".into(), "ThreadTerm".into()),
            ("light".into(), tr(zh, "浅色", "Light").into()),
            ("dark".into(), tr(zh, "深色", "Dark").into()),
        ];
        options.extend(
            PRESETS
                .iter()
                .map(|preset| (format!("preset:{}", preset.id), preset.name.clone())),
        );
        if let Some(custom) = self
            .store
            .read(cx)
            .settings
            .extra
            .get("customThemes")
            .and_then(Value::as_object)
        {
            options.extend(
                custom
                    .keys()
                    .map(|name| (format!("custom:{name}"), name.clone())),
            );
        }
        options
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
                .border_1()
                .border_color(p.border)
                .bg(mini.bg)
                .overflow_hidden()
                .child(mac::edge_fill(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(22.))
                        .bg(mini.sidebar),
                    mac::radius::FIELD,
                    0.,
                    mac::Edge::Left,
                ))
                .when(m == "system", |v| {
                    v.bg(linear_gradient(
                        135.,
                        linear_color_stop(Palette::light().bg, 0.499),
                        linear_color_stop(Palette::dark().bg, 0.501),
                    ))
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
                    .child(
                        mac::edge_fill(
                            div().p(px(3.)).bg(if mode_now == m {
                                p.primary
                            } else {
                                transparent_black()
                            }),
                            mac::radius::WINDOW,
                            0.,
                            mac::Edge::All,
                        )
                        .child(thumb),
                    )
                    .child(tr(zh, cn, en)),
            );
        }
        let options = self.theme_options(zh, cx);
        // The desktop gallery uses four equal cards at the full dialog width.
        // Share the available width so smaller dialogs can switch to two columns.
        let columns = if f32::from(w.viewport_size().width) < 760. {
            2
        } else {
            4
        };
        let appearance_anchor = self.scroll_anchor("settings-appearance-mode");
        let appearance_highlighted = self.target_is("settings-appearance-mode");
        let mut gallery = card(p);
        for (group, cn, en) in [("light", "浅色", "Light"), ("dark", "深色", "Dark")] {
            let mut grid = column().gap(px(8.));
            let mut line = div().flex().gap(px(8.));
            let mut count = 0;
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
                line = line.child(
                    gpui_kit::base::Button::new(SharedString::from(format!("preset-{id}")))
                        .role(Role::Button)
                        .accessibility_id(format!("preset-{id}"))
                        .aria_label(preset.name.clone())
                        .cursor_pointer()
                        .flex_col()
                        .items_stretch()
                        .justify_start()
                        .flex_1()
                        .min_w_0()
                        .p(px(5.))
                        .border_1()
                        .border_color(if selected { p.primary } else { p.border })
                        .focus_visible(move |v| v.border_color(p.primary).bg(p.fill_hover))
                        .rounded(px(7.))
                        .on_click(cx.listener(move |s, _, _, cx| s.apply_selection(&sel, cx)))
                        .child(
                            div()
                                .h(px(51.))
                                .rounded(px(5.))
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
                                        .relative()
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(6.))
                                                .top(px(8.))
                                                .w(px(35.))
                                                .h(px(3.))
                                                .rounded_full()
                                                .bg(color("text")),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(6.))
                                                .top(px(15.))
                                                .w(px(25.))
                                                .h(px(3.))
                                                .rounded_full()
                                                .bg(color("muted")),
                                        )
                                        .flex()
                                        .items_end()
                                        .justify_end()
                                        .p(px(4.))
                                        .child(
                                            div().size(px(10.)).rounded_full().bg(color("accent")),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(3.))
                                .text_size(px(11.))
                                // A truncated label clips to its line: give it room for g, p and y.
                                .line_height(px(16.))
                                .mt(px(4.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(preset.name.clone()),
                                )
                                .when(selected, |v| {
                                    v.child(
                                        div()
                                            .flex_none()
                                            .font_weight(FontWeight::NORMAL)
                                            .text_color(p.primary)
                                            .child(tr(zh, "当前", "Current")),
                                    )
                                }),
                        )
                        .when_some(preset.description.as_ref(), |card, description| {
                            card.child(
                                div()
                                    .mt(px(2.))
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .child(if zh {
                                        description.clone()
                                    } else {
                                        "Based on T3 Code colours".into()
                                    }),
                            )
                        }),
                );
                count += 1;
                if count == columns {
                    grid = grid.child(line);
                    line = div().flex().gap(px(8.));
                    count = 0;
                }
            }
            if count > 0 {
                for _ in count..columns {
                    line = line.child(div().flex_1().min_w_0());
                }
                grid = grid.child(line);
            }
            gallery = gallery.child(hint(tr(zh, cn, en), p)).child(grid)
        }
        column()
            .child(
                div().child(
                    card(p)
                        .id("settings-anchor-appearance-mode")
                        .anchor_scroll(Some(appearance_anchor))
                        .when(appearance_highlighted, |card| {
                            card.border_2().border_color(p.primary)
                        })
                        .child(
                            row()
                                .child(labels(tr(zh, "外观", "Appearance"), "", p))
                                .child(modes),
                        ),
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
            .child(self.typography(zh, w, cx))
            .child(self.backgrounds(zh, cx))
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
    }
}

/// The custom copy a window picture makes of a preset: its eight role colours and the base id, as the desktop's
/// `customThemeFromResolved`. A stock border is translucent ink; packing it alone dropped the alpha and saved pure
/// black (light) or pure white (dark), so every card, field and button of the copy got a black or white outline
/// (owner 12-01). The border is laid over the surface first, as the desktop's `opaqueColour` does.
fn copied_theme(p: Palette, base: &str) -> Value {
    let hex = |color: Hsla| format!("#{:06x}", crate::palette::packed(color));
    json!({
        "base": base,
        "background": hex(p.tabbar),
        "surface": hex(p.bg),
        "sidebar": hex(p.sidebar),
        "editor": hex(p.editor),
        "text": hex(p.text),
        "muted": hex(p.muted),
        "border": hex(p.bg.alpha(1.).blend(p.border)),
        "accent": hex(p.primary),
    })
}

#[cfg(test)]
mod copy_tests {
    use super::copied_theme;
    use crate::palette::Palette;

    #[test]
    fn a_copied_stock_theme_keeps_its_hairline_border() {
        // Black at 9.4% on white is a light grey, not black; white at 8.6% on the dark surface a dark grey, not white.
        let light = copied_theme(Palette::light(), "threadterm-light");
        assert_eq!(light["border"], concat!("#", "e7e7e7"));
        let dark = copied_theme(Palette::dark(), "threadterm-dark");
        assert_eq!(dark["border"], concat!("#", "313131"));
        assert_eq!(light["base"], "threadterm-light");
    }
}
