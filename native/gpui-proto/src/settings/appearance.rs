use super::*;
use theme::{PRESETS, family_mode, mode, selection};
use threadterm_client::protocol::Settings;

pub(super) fn system_dark(w: &Window) -> bool {
    matches!(
        w.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

fn current_theme_name(settings: &Settings, dark: bool) -> String {
    let selected = selection(settings);
    if let Some(name) = selected.strip_prefix("custom:")
        && settings
            .extra
            .get("customThemes")
            .and_then(|themes| themes.get(name))
            .is_some()
    {
        return name.to_owned();
    }
    theme::concrete(settings, dark).name.clone()
}

fn current_mode(settings: &Settings, active: &theme::Preset) -> &'static str {
    match mode(selection(settings)) {
        "system" => "system",
        "light" => "light",
        "dark" => "dark",
        _ if active.mode == "dark" => "dark",
        _ => "light",
    }
}

fn selection_for_mode(family: &str, preferred: &str) -> String {
    let selected = family_mode(family, preferred);
    if mode(&selected) == preferred {
        selected
    } else {
        preferred.to_owned()
    }
}

pub(super) fn appearance_row(narrow: bool) -> Div {
    mac::group_row().min_w_0().when(narrow, |row| {
        row.flex_col().items_start().gap(px(8.)).py(px(8.))
    })
}

pub(super) fn appearance_choice(
    id: String,
    label: String,
    selected: bool,
    p: Palette,
) -> gpui_kit::base::Button {
    let tokens: mac::Tokens = p.into();
    mac::style_button(
        gpui_kit::base::Button::new(SharedString::from(id.clone()))
            .role(Role::Button)
            .accessibility_id(id)
            .aria_label(label)
            .aria_selected(selected),
        tokens,
        mac::ButtonKind::Ghost,
    )
    .border_1()
    .border_color(if selected {
        p.primary
    } else {
        tokens.hairline()
    })
    .when(selected, |button| button.bg(p.fill_selected))
}

/// 自动: the light sample with its right half in the dark theme.
fn auto_sample(height: f32) -> Div {
    let night = Palette::dark();
    theme_sample(Palette::light(), height).relative().child(
        mac::edge_fill(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(relative(0.5))
                .py(px(4.))
                .pr(px(4.))
                .bg(night.tabbar),
            mac::radius::FIELD - 1.,
            0.,
            mac::Edge::Right,
        )
        .child(
            div()
                .size_full()
                .bg(night.bg)
                .p(px(5.))
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(div().w(px(12.)).h(px(3.)).rounded_full().bg(night.text))
                        .child(div().w(px(8.)).h(px(3.)).rounded_full().bg(night.muted)),
                )
                .child(div().self_end().size(px(8.)).rounded_full().bg(night.primary)),
        ),
    )
}

fn theme_sample(p: Palette, height: f32) -> Div {
    mac::edge_fill(
        div()
            .flex_none()
            .h(px(height))
            .w_full()
            .flex()
            .gap(px(4.))
            .p(px(4.))
            .bg(p.tabbar)
            .border_1()
            .border_color(p.border),
        mac::radius::FIELD,
        0.,
        mac::Edge::All,
    )
    .child(div().w(px(20.)).h_full().bg(p.sidebar))
    .child(
        div()
            .flex_1()
            .min_w_0()
            .bg(p.bg)
            .flex()
            .flex_col()
            .justify_between()
            .p(px(5.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(div().w(px(23.)).h(px(3.)).rounded_full().bg(p.text))
                    .child(div().w(px(17.)).h(px(3.)).rounded_full().bg(p.muted)),
            )
            .child(div().self_end().size(px(8.)).rounded_full().bg(p.primary)),
    )
}

impl Dialog {
    pub(super) fn dismiss_appearance_editor(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.close_colors(w, cx)
            || self.close_custom_accent(w, cx)
            || self.close_theme_pack(w, cx)
        {
            return true;
        }
        if self.draft["themeGallery"] == true {
            self.draft["themeGallery"] = Value::Null;
            self.popup_trigger_focus("browse-themes", cx).focus(w, cx);
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn update_appearance_preview(&self, cx: &mut Context<Self>) {
        let mut settings = self.store.read(cx).settings.clone();
        let was_preview = self.preview_background(&mut settings);
        let accent = self.draft["accentPreview"].as_str();
        if let Some(accent) = accent {
            settings.appearance_accent = Some(accent.to_owned());
        }
        let has_colors = self.preview_color_settings(&mut settings, cx);
        let preview = (was_preview || accent.is_some() || has_colors).then_some(settings);
        let shell = self.shell.clone();
        cx.defer(move |cx| {
            let _ = shell.update(cx, |shell, cx| {
                shell.preview_appearance_settings(preview, cx)
            });
        });
    }

    fn apply_selection(&mut self, selected: &str, w: &mut Window, cx: &mut Context<Self>) {
        let settings = &self.store.read(cx).settings;
        let mut next = settings.clone();
        next.extra.insert("themeSelection".into(), json!(selected));
        let active = theme::concrete(&next, system_dark(w));
        let mode = current_mode(&next, active);
        self.end_colors(cx);
        self.draft["accentPreview"] = Value::Null;
        self.draft["accentCustom"] = Value::Null;
        self.draft["backgroundEditor"] = Value::Null;
        self.update_appearance_preview(cx);
        self.appearance_patch(json!({"themeSelection":selected, "theme":mode}), cx);
    }

    fn theme_options(&self, settings: &Settings, dark: bool) -> Vec<(String, String)> {
        let mut options = vec![(
            selection(settings).to_owned(),
            current_theme_name(settings, dark),
        )];
        options.extend(PRESETS.iter().filter_map(|preset| {
            let key = format!("preset:{}", preset.id);
            (key != selection(settings)).then(|| (key, preset.name.clone()))
        }));
        if let Some(custom) = settings
            .extra
            .get("customThemes")
            .and_then(Value::as_object)
        {
            options.extend(custom.keys().filter_map(|name| {
                let key = format!("custom:{name}");
                (key != selection(settings)).then(|| (key, name.clone()))
            }));
        }
        options
    }

    fn theme_gallery(
        &mut self,
        settings: &Settings,
        dark: bool,
        columns: usize,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.p;
        let active = theme::concrete(settings, dark);
        let selected = selection(settings);
        let is_system = current_mode(settings, active) == "system";
        let mut themes: Vec<(String, String, &'static str, Palette)> = PRESETS
            .iter()
            .map(|preset| {
                let id = format!("preset:{}", preset.id);
                let mut sample = Settings::default();
                sample.extra.insert("themeSelection".into(), json!(id));
                (
                    id,
                    preset.name.clone(),
                    if preset.mode == "dark" {
                        "dark"
                    } else {
                        "light"
                    },
                    theme::resolve_theme(&sample, dark),
                )
            })
            .collect();
        if let Some(custom) = settings
            .extra
            .get("customThemes")
            .and_then(Value::as_object)
        {
            for name in custom.keys() {
                let mut sample = settings.clone();
                let id = format!("custom:{name}");
                sample.extra.insert("themeSelection".into(), json!(id));
                let palette = theme::resolve_theme(&sample, dark);
                themes.push((
                    id,
                    name.clone(),
                    if palette.dark { "dark" } else { "light" },
                    palette,
                ));
            }
        }
        let mut gallery = card(p);
        for (group, label) in [
            ("light", tr(zh, "浅色", "Light")),
            ("dark", tr(zh, "深色", "Dark")),
        ] {
            let items: Vec<_> = themes
                .iter()
                .filter(|(_, _, mode, _)| *mode == group)
                .collect();
            gallery = gallery.child(hint(label, p));
            for chunk in items.chunks(columns) {
                let mut line = div().flex().gap(px(8.));
                for (id, name, _, palette) in chunk {
                    let current = id == selected
                        || (selected.starts_with("custom:") == false
                            && id.strip_prefix("preset:") == Some(active.id.as_str()));
                    let target = id
                        .strip_prefix("preset:")
                        .and_then(theme::preset)
                        .filter(|preset| is_system && preset.mode == active.mode)
                        .map(|preset| family_mode(&preset.family, "system"))
                        .unwrap_or_else(|| id.clone());
                    let label = if current {
                        format!("{name}, {}", tr(zh, "当前", "Current"))
                    } else {
                        name.clone()
                    };
                    line = line.child(
                        appearance_choice(id.replace(':', "-"), label, current, p)
                            .flex_1()
                            .min_w_0()
                            .h(px(80.))
                            .p(px(5.))
                            .gap(px(3.))
                            .flex_col()
                            .items_stretch()
                            .justify_start()
                            .whitespace_normal()
                            .child(theme_sample(*palette, 36.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .line_height(px(15.))
                                    .line_clamp(2)
                                    .child(name.clone()),
                            )
                            .on_click(
                                cx.listener(move |s, _, w, cx| s.apply_selection(&target, w, cx)),
                            ),
                    );
                }
                for _ in chunk.len()..columns {
                    line = line.child(div().flex_1().min_w_0());
                }
                gallery = gallery.child(line);
            }
        }
        gallery
    }

    pub(super) fn appearance(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let tokens: mac::Tokens = p.into();
        let settings = self.store.read(cx).settings.clone();
        let dark = system_dark(w);
        let active = theme::concrete(&settings, dark);
        let mode_now = current_mode(&settings, active);
        let viewport = f32::from(w.viewport_size().width);
        let nav = if viewport < 760. { 170. } else { 228. };
        let body = (viewport * 0.9).min(880.) - nav - 67.;
        let narrow = body < 440.;
        let mut modes = div().flex().flex_wrap().gap(px(8.));
        for (mode, cn, en) in [
            ("system", "自动", "Auto"),
            ("light", "浅色", "Light"),
            ("dark", "深色", "Dark"),
        ] {
            let label = tr(zh, cn, en);
            let target = selection_for_mode(&active.family, mode);
            modes = modes.child(
                appearance_choice(format!("theme-{mode}"), label.into(), mode_now == mode, p)
                    // 4 + 44 sample + 2 + 20 label line + 4: the label never touches the edge.
                    .w(px(74.))
                    .h(px(74.))
                    .p(px(4.))
                    .gap(px(2.))
                    .flex_col()
                    .justify_start()
                    .child(match mode {
                        "light" => theme_sample(Palette::light(), 44.),
                        "dark" => theme_sample(Palette::dark(), 44.),
                        _ => auto_sample(44.),
                    })
                    .child(label)
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if mode_now != mode {
                            s.apply_selection(&target, w, cx);
                        }
                    })),
            );
        }
        let gallery_open = self.draft["themeGallery"] == true;
        let gallery_focus = self.popup_trigger_focus("browse-themes", cx);
        let theme_options = self.theme_options(&settings, dark);
        let selector = self.select(
            "settings-theme",
            theme_options,
            selection(&settings),
            |s, value, w, cx| s.apply_selection(value, w, cx),
            cx,
        );
        let mode_row = self.indexed_card(
            "settings-appearance-mode",
            appearance_row(narrow)
                .child(labels(tr(zh, "外观模式", "Appearance mode"), "", p))
                .child(modes),
        );
        let theme_row = appearance_row(narrow)
            .child(labels(tr(zh, "主题", "Theme"), "", p))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(selector)
                    .child(
                        mac::button(
                            "browse-themes",
                            tr(zh, "浏览主题", "Browse themes"),
                            tokens,
                            mac::ButtonKind::Default,
                        )
                        .aria_expanded(gallery_open)
                        .track_focus(&gallery_focus)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.draft["themeGallery"] = json!(!gallery_open);
                            cx.notify();
                        })),
                    ),
            );
        column()
            .when_some(self.appearance_conflict(zh, cx), |body, conflict| {
                body.child(conflict)
            })
            .child(
                mac::group(tokens)
                    .child(mode_row)
                    .child(mac::inset_separator(tokens))
                    .child(theme_row)
                    .child(mac::inset_separator(tokens))
                    .child(self.quick_accent(zh, narrow, w, cx)),
            )
            .when(gallery_open, |page| {
                page.child(self.theme_gallery(&settings, dark, if narrow { 2 } else { 4 }, zh, cx))
            })
            .child(self.typography(zh, w, cx))
            .child(self.backgrounds(zh, narrow, w, cx))
            .child(self.motion(zh, narrow, w, cx))
            .child(self.colors(zh, narrow, w, cx))
            .child(self.theme_packs(zh, narrow, w, cx))
            .child(
                mac::group(tokens).child(
                    appearance_row(narrow)
                        .child(labels(tr(zh, "显示语言", "Display language"), "", p))
                        .child(self.select(
                            "settings-language",
                            vec![
                                ("zh-CN".into(), "中文".into()),
                                ("en".into(), "English".into()),
                            ],
                            if zh { "zh-CN" } else { "en" },
                            |s, value, _, cx| s.patch(json!({"language":value}), cx),
                            cx,
                        )),
                ),
            )
    }
}

pub(super) fn copied_theme(p: Palette, base: &str) -> Value {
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
mod tests {
    use super::{Settings, copied_theme, current_theme_name, json, selection_for_mode};
    use crate::palette::Palette;

    #[test]
    fn copied_stock_theme_keeps_its_hairline_border() {
        let light = copied_theme(Palette::light(), "threadterm-light");
        assert_eq!(light["border"], concat!("#", "e7e7e7"));
        let dark = copied_theme(Palette::dark(), "threadterm-dark");
        assert_eq!(dark["border"], concat!("#", "313131"));
        assert_eq!(light["base"], "threadterm-light");
    }

    #[test]
    fn theme_name_changes_with_system_mode_and_preserves_custom_names() {
        let settings: Settings =
            serde_json::from_value(json!({"themeSelection":"system"})).unwrap();
        assert_eq!(current_theme_name(&settings, false), "ThreadTerm Light");
        assert_eq!(current_theme_name(&settings, true), "ThreadTerm Dark");
        let custom: Settings = serde_json::from_value(
            json!({"themeSelection":"custom:Ocean","customThemes":{"Ocean":{}}}),
        )
        .unwrap();
        assert_eq!(current_theme_name(&custom, true), "Ocean");
    }

    #[test]
    fn mode_action_uses_stock_when_a_family_has_no_matching_variant() {
        assert_eq!(selection_for_mode("dracula", "system"), "system");
        assert_eq!(
            selection_for_mode("dracula", "light"),
            "preset:threadterm-light"
        );
        assert_eq!(selection_for_mode("github", "system"), "system:github");
    }
}
