use super::*;
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::Sizable;
use threadterm_client::protocol::Settings;

const ROLES: [(&str, &str, &str); 8] = [
    ("background", "窗口背景", "Window background"),
    ("sidebar", "侧栏背景", "Sidebar background"),
    ("surface", "面板背景", "Panel background"),
    ("editor", "编辑器背景", "Editor background"),
    ("text", "文字", "Text"),
    ("muted", "次要文字", "Secondary text"),
    ("border", "边框", "Border"),
    ("accent", "强调色", "Accent"),
];

pub(super) fn normalize(value: &str) -> Option<String> {
    let hex = value.trim().strip_prefix('#')?;
    if !matches!(hex.len(), 3 | 6) || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let hex = hex.to_ascii_lowercase();
    Some(if hex.len() == 3 {
        format!("#{}", hex.chars().flat_map(|c| [c, c]).collect::<String>())
    } else {
        format!("#{hex}")
    })
}

fn unique_copy_name(name: &str, themes: &Value) -> String {
    let root = name.split(" (custom").next().unwrap_or(name);
    (1..)
        .map(|n| {
            let suffix = if n == 1 {
                " (custom)".to_owned()
            } else {
                format!(" (custom {n})")
            };
            let root: String = root
                .chars()
                .scan(64 - suffix.len(), |bytes, ch| {
                    *bytes = bytes.checked_sub(ch.len_utf8())?;
                    Some(ch)
                })
                .collect();
            format!("{root}{suffix}")
        })
        .find(|name| themes.get(name).is_none())
        .unwrap()
}

fn put_role(tokens: &mut Value, key: &str, value: Option<&Value>) {
    if let Some(value) = value {
        tokens[key] = value.clone();
    } else if let Some(tokens) = tokens.as_object_mut() {
        tokens.remove(key);
    }
}

fn restore_base_border(tokens: &mut Value, base: &theme::Preset) {
    let inherited = base.colors["border"]
        .as_str()
        .and_then(normalize)
        .map(Value::String)
        .or_else(|| {
            tokens["base"]
                .as_str()
                .and_then(theme::preset)
                .is_none()
                .then(|| Value::String(base_border_hex(base)))
        });
    put_role(tokens, "border", inherited.as_ref());
}

fn base_border_hex(base: &theme::Preset) -> String {
    let mut preset = Settings::default();
    preset.extra.insert(
        "themeSelection".into(),
        json!(format!("preset:{}", base.id)),
    );
    role_hex(theme::resolve_theme(&preset, base.mode == "dark"), "border")
}

fn border_is_custom(tokens: &Value, base: &theme::Preset) -> bool {
    tokens["border"].as_str().is_some_and(|value| {
        let mut inherited = tokens.clone();
        restore_base_border(&mut inherited, base);
        inherited["border"].as_str() != Some(value) && value != base_border_hex(base)
    })
}

fn role_hex(p: Palette, role: &str) -> String {
    let fill = match role {
        "background" => p.tabbar,
        "sidebar" => p.sidebar,
        "surface" => p.bg,
        "editor" => p.editor,
        "text" => p.text,
        "muted" => p.muted,
        "border" => p.bg.alpha(1.).blend(p.border),
        _ => p.primary,
    };
    format!("#{:06x}", crate::palette::packed(fill))
}

fn preview_settings(settings: &mut Settings, selection_at_open: &str, tokens: &Value) -> bool {
    if theme::selection(settings) != selection_at_open {
        return false;
    }
    let name = selection_at_open
        .strip_prefix("custom:")
        .unwrap_or("Preview");
    let mut saved = settings
        .extra
        .get("customThemes")
        .cloned()
        .unwrap_or_else(|| json!({}));
    saved[name] = tokens.clone();
    settings
        .extra
        .insert("themeSelection".into(), json!(format!("custom:{name}")));
    settings.extra.insert("customThemes".into(), saved);
    true
}

impl Dialog {
    pub(super) fn preview_color_settings(&self, settings: &mut Settings, _: &App) -> bool {
        let editor = &self.draft["colorEditor"];
        editor["selection"]
            .as_str()
            .is_some_and(|selected| preview_settings(settings, selected, &editor["tokens"]))
    }

    pub(super) fn end_colors(&mut self, cx: &mut Context<Self>) {
        if self.draft["colorEditor"].is_null() {
            return;
        }
        self.draft["colorEditor"] = Value::Null;
        self.update_appearance_preview(cx);
    }

    pub(super) fn close_colors(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.draft["colorEditor"].is_null() {
            return false;
        }
        if let Some(picker) = self.color_pickers.get("theme-role-picker")
            && picker.read(cx).is_open()
        {
            picker.update(cx, |picker, cx| picker.set_open(false, cx));
            return true;
        }
        self.end_colors(cx);
        w.focus(&self.popup_trigger_focus("customize-colors", cx), cx);
        cx.notify();
        true
    }

    fn begin_colors(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let settings = self.store.read(cx).settings.clone();
        let selected = theme::selection(&settings);
        let base = theme::concrete(&settings, appearance::system_dark(w));
        let themes = settings
            .extra
            .get("customThemes")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let original = selected
            .strip_prefix("custom:")
            .filter(|name| themes.get(*name).is_some());
        let mut stock = Settings::default();
        stock.extra.insert(
            "themeSelection".into(),
            json!(format!("preset:{}", base.id)),
        );
        let mut defaults =
            appearance::copied_theme(theme::resolve_theme(&stock, base.mode == "dark"), &base.id);
        restore_base_border(&mut defaults, base);
        let initial = original
            .and_then(|n| themes.get(n))
            .cloned()
            .unwrap_or_else(|| defaults.clone());
        let name = original
            .map(str::to_owned)
            .unwrap_or_else(|| unique_copy_name(&base.name, &themes));
        let name_field = self.field("color-name", "", w, cx);
        name_field.update(cx, |input, cx| input.set_value(name, w, cx));

        let subscribe = !self.fields.contains_key("color-role-hex");
        let field = self.field("color-role-hex", "", w, cx);
        if subscribe {
            self._subscriptions
                .push(cx.subscribe(&field, |s, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change)
                        && let Some(key) =
                            s.draft["colorEditor"]["role"].as_str().map(str::to_owned)
                        && let Some(hex) = normalize(&s.value("color-role-hex", cx))
                        && s.draft["colorEditor"]["roleDisplay"] != hex
                    {
                        s.draft["colorEditor"]["tokens"][&key] = json!(hex);
                        s.draft["colorEditor"]["roleDisplay"] = json!(hex);
                        s.update_appearance_preview(cx);
                        cx.notify();
                    }
                }));
        }
        self.draft["colorEditor"] = json!({"selection":selected,"tokens":initial,"initial":initial,"original":original,"defaults":defaults});
        self.select_color_role("background", w, cx);
        name_field.read(cx).focus_handle(cx).focus(w, cx);
    }

    fn editor_palette(&self, w: &Window, cx: &App) -> Palette {
        let mut settings = self.store.read(cx).settings.clone();
        self.preview_color_settings(&mut settings, cx);
        theme::resolve_theme(&settings, appearance::system_dark(w))
    }

    fn select_color_role(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        let p = self.editor_palette(w, cx);
        let hex = self.draft["colorEditor"]["tokens"][key]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| role_hex(p, key));
        self.draft["colorEditor"]["role"] = json!(key);
        self.draft["colorEditor"]["roleDisplay"] = json!(hex);
        self.field("color-role-hex", "", w, cx)
            .update(cx, |input, cx| input.set_value(hex, w, cx));
        cx.notify();
    }

    fn reset_color_role(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        let editor = &mut self.draft["colorEditor"];
        if key == "border"
            && let Some(base) = editor["defaults"]["base"].as_str().and_then(theme::preset)
        {
            restore_base_border(&mut editor["tokens"], base);
        } else {
            let default = editor["defaults"].get(key).cloned();
            put_role(&mut editor["tokens"], key, default.as_ref());
        }
        self.select_color_role(key, w, cx);
        self.update_appearance_preview(cx);
    }

    fn restore_saved_border(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let settings = &self.store.read(cx).settings;
        let Some(name) = theme::selection(settings).strip_prefix("custom:") else {
            return;
        };
        let Some(mut themes) = settings.extra.get("customThemes").cloned() else {
            return;
        };
        let base = theme::concrete(settings, appearance::system_dark(w));
        restore_base_border(&mut themes[name], base);
        self.appearance_patch(json!({"customThemes":themes}), cx);
    }

    fn save_colors(&mut self, as_new: bool, cx: &mut Context<Self>) {
        let zh = self.store.read(cx).zh();
        let draft = &self.draft["colorEditor"];
        let current = &self.store.read(cx).settings;
        if draft["selection"].as_str() != Some(theme::selection(current)) {
            self.end_colors(cx);
            cx.notify();
            return;
        }
        if normalize(&self.value("color-role-hex", cx)).is_none() {
            self.issue = Some(tr(zh, "请输入十六进制颜色。", "Enter a hex colour.").into());
            cx.notify();
            return;
        }
        let mut themes = current
            .extra
            .get("customThemes")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let typed = self.value("color-name", cx);
        let original = draft["original"].as_str();
        let name = if as_new {
            typed.trim()
        } else {
            original.unwrap_or(typed.trim())
        };
        if name.is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
            self.issue = Some(tr(zh, "请输入有效的主题名称。", "Enter a valid theme name.").into());
            cx.notify();
            return;
        }
        let mut name = name.to_owned();
        if (as_new || original.is_none()) && themes.get(&name).is_some() {
            name = unique_copy_name(&name, &themes);
        }
        let tokens = draft["tokens"].clone();
        if !as_new
            && let Some(original) = original
            && let Some(saved) = themes.get_mut(original)
        {
            let defaults = &draft["initial"];
            for (key, _, _) in ROLES.into_iter().chain([("base", "", "")]) {
                if defaults.get(key) != tokens.get(key) {
                    put_role(saved, key, tokens.get(key));
                }
            }
        } else {
            themes[&name] = tokens;
        }
        self.appearance_patch_then(
            json!({"customThemes":themes, "themeSelection":format!("custom:{name}")}),
            |s, cx| s.end_colors(cx),
            cx,
        );
    }

    fn color_wireframe(
        &self,
        palette: Palette,
        selected: &str,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let region = |key: &'static str, cn, en, fill, ink| {
            appearance::appearance_choice(
                format!("wireframe-{key}"),
                tr(zh, cn, en).into(),
                selected == key,
                self.p,
            )
            .h(px(28.))
            .p(px(4.))
            .bg(fill)
            .text_color(ink)
            .child(tr(zh, cn, en))
            .on_click(cx.listener(move |s, _, w, cx| s.select_color_role(key, w, cx)))
        };
        mac::edge_fill(
            div()
                .w(px(240.))
                .max_w_full()
                .h(px(150.))
                .flex_none()
                .p(px(8.))
                .bg(palette.tabbar)
                .border_1()
                .border_color(palette.border)
                .flex()
                .flex_col()
                .gap(px(6.)),
            mac::radius::FIELD,
            0.,
            mac::Edge::All,
        )
        .child(region("background", "窗口", "Window", palette.tabbar, palette.text).w_full())
        .child(
            div()
                .flex_1()
                .flex()
                .gap(px(6.))
                .child(
                    region("sidebar", "侧栏", "Sidebar", palette.sidebar, palette.text)
                        .w(px(57.))
                        .h_full(),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            region("editor", "编辑器", "Editor", palette.editor, palette.text)
                                .w_full(),
                        )
                        .child(region("text", "文字", "Text", palette.bg, palette.text).w_full())
                        .child(
                            region("muted", "次要文字", "Secondary", palette.bg, palette.muted)
                                .w_full(),
                        ),
                )
                .child(
                    region("surface", "面板", "Panel", palette.bg, palette.text)
                        .w(px(51.))
                        .h_full(),
                ),
        )
    }

    pub(super) fn colors(
        &mut self,
        zh: bool,
        narrow: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.p;
        let t: mac::Tokens = p.into();
        let settings = &self.store.read(cx).settings;
        let has_custom_border = theme::selection(settings)
            .strip_prefix("custom:")
            .and_then(|name| settings.extra.get("customThemes")?.get(name))
            .is_some_and(|tokens| {
                border_is_custom(
                    tokens,
                    theme::concrete(settings, appearance::system_dark(w)),
                )
            });
        let draft = self.draft["colorEditor"].clone();
        let focus = self.popup_trigger_focus("customize-colors", cx);
        if draft.is_null() {
            let group = mac::group(t).child(
                appearance::appearance_row(narrow)
                    .child(labels(tr(zh, "主题颜色", "Theme colours"), "", p))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .when(has_custom_border, |actions| {
                                actions.child(
                                    mac::button(
                                        "restore-base-border",
                                        tr(zh, "恢复基准边框", "Restore base border"),
                                        t,
                                        mac::ButtonKind::Default,
                                    )
                                    .on_click(
                                        cx.listener(|s, _, w, cx| s.restore_saved_border(w, cx)),
                                    ),
                                )
                            })
                            .child(
                                mac::button(
                                    "customize-colors",
                                    tr(zh, "编辑颜色", "Edit colours"),
                                    t,
                                    mac::ButtonKind::Default,
                                )
                                .min_w(px(88.))
                                .track_focus(&focus)
                                .on_click(cx.listener(|s, _, w, cx| s.begin_colors(w, cx))),
                            ),
                    ),
            );
            return self.indexed_card("settings-theme-colors", group);
        }
        let palette = self.editor_palette(w, cx);
        let selected = draft["role"].as_str().unwrap_or("background");
        let mut roles = div().flex_1().min_w_0().flex().flex_wrap().gap(px(4.));
        for (key, cn, en) in ROLES {
            let label = tr(zh, cn, en);
            let is_selected = selected == key;
            let swatch = role_hex(palette, key);
            roles = roles.child(
                appearance::appearance_choice(
                    format!("select-role-{key}"),
                    label.into(),
                    is_selected,
                    p,
                )
                .px(px(6.))
                .gap(px(4.))
                .child(
                    div()
                        .size(px(12.))
                        .rounded_full()
                        .bg(rgb(theme::hex(&swatch).unwrap_or_default())),
                )
                .child(label)
                .on_click(cx.listener(move |s, _, w, cx| s.select_color_role(key, w, cx))),
            );
        }
        let field = self.field("color-role-hex", "", w, cx);
        let picker = self
            .color_pickers
            .entry("theme-role-picker".into())
            .or_insert_with(|| {
                let picker = cx.new(|cx| ColorPickerState::new(w, cx));
                let field = field.clone();
                self._subscriptions.push(cx.subscribe_in(
                    &picker,
                    w,
                    move |_, _, event: &ColorPickerEvent, w, cx| {
                        if let ColorPickerEvent::Change(Some(color)) = event {
                            let hex = format!("#{:06x}", crate::palette::packed(*color));
                            field.update(cx, |input, cx| input.set_value(hex, w, cx));
                        }
                    },
                ));
                picker
            })
            .clone();
        let picked = theme::hex(&role_hex(palette, selected));
        if picked != picker.read(cx).value().map(crate::palette::packed)
            && !picker.read(cx).is_open()
            && let Some(color) = picked
        {
            picker.update(cx, |picker, cx| picker.set_value(rgb(color), w, cx));
        }
        let name = self.field("color-name", "", w, cx);
        let contrast = mac::contrast_ratio(palette.text, palette.bg);
        let muted = mac::contrast_ratio(palette.muted, palette.bg);
        let chosen = selected.to_owned();
        let wireframe = self.color_wireframe(palette, selected, zh, cx);
        let group = card(p)
            .child(
                appearance::appearance_row(narrow)
                    .child(labels(tr(zh, "主题名称", "Theme name"), "", p))
                    .child(
                        div()
                            .w(px(240.))
                            .max_w_full()
                            .when(narrow, |input| input.w_full())
                            .child(
                                mac::inline_control(Input::new(&name))
                                    .accessibility_id("color-name")
                                    .aria_label(tr(zh, "主题名称", "Theme name")),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .when(narrow, |d| d.flex_col())
                    .child(roles)
                    .child(wireframe),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(ColorPicker::new(&picker).with_size(px(mac::FIELD_HEIGHT)).accessibility_label(tr(
                        zh,
                        "主题颜色选色器",
                        "Theme colour picker",
                    )))
                    .child(
                        div().w(px(100.)).child(
                            mac::inline_control(Input::new(&field))
                                .accessibility_id("color-role-hex")
                                .aria_label(tr(zh, "角色十六进制值", "Colour role hex value")),
                        ),
                    )
                    .child(
                        mac::button(
                            "reset-role",
                            tr(zh, "恢复", "Reset"),
                            t,
                            mac::ButtonKind::Default,
                        )
                        .on_click(
                            cx.listener(move |s, _, w, cx| s.reset_color_role(&chosen, w, cx)),
                        ),
                    ),
            )
            .child(hint(
                format!(
                    "{} {contrast:.2}:1 · {} {muted:.2}:1{}",
                    tr(zh, "文字", "Text"),
                    tr(zh, "次要文字", "Secondary text"),
                    if contrast.min(muted) < 4.5 {
                        tr(zh, " · 低于 4.5:1", " · Below 4.5:1")
                    } else {
                        ""
                    }
                ),
                p,
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        mac::button(
                            "color-cancel",
                            tr(zh, "取消", "Cancel"),
                            t,
                            mac::ButtonKind::Default,
                        )
                        .on_click(cx.listener(|s, _, w, cx| {
                            s.close_colors(w, cx);
                        })),
                    )
                    .when(draft["original"].is_string(), |buttons| {
                        buttons.child(
                            mac::button(
                                "color-copy",
                                tr(zh, "另存为新主题", "Save as new"),
                                t,
                                mac::ButtonKind::Default,
                            )
                            .on_click(cx.listener(|s, _, _, cx| s.save_colors(true, cx))),
                        )
                    })
                    .child(
                        mac::button(
                            "color-save",
                            tr(zh, "保存", "Save"),
                            t,
                            mac::ButtonKind::Primary,
                        )
                        .on_click(cx.listener(|s, _, _, cx| s.save_colors(false, cx))),
                    ),
            );
        self.indexed_card("settings-theme-colors", group)
    }

    pub(super) fn export_json(&mut self, filename: &str, json: Value, cx: &mut Context<Self>) {
        let pick = cx.prompt_for_new_path(std::path::Path::new("."), Some(filename));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = pick.await {
                let result = (|| -> anyhow::Result<()> {
                    use std::io::Write;
                    let mut temp = tempfile::NamedTempFile::new_in(
                        path.parent().unwrap_or(std::path::Path::new(".")),
                    )?;
                    temp.write_all(&serde_json::to_vec_pretty(&json)?)?;
                    temp.persist(&path)?;
                    Ok(())
                })();
                let _ = this.update(cx, |s, cx| {
                    // A saved file is good news: the muted status line, not the red issue (standard §5).
                    match result {
                        Ok(()) => s.saved_to(&path, cx),
                        Err(e) => s.issue = Some(raw_issue(e)),
                    }
                    cx.notify()
                });
            }
        })
        .detach()
    }
}
#[cfg(test)]
mod tests {
    use super::{
        Settings, border_is_custom, normalize, preview_settings, put_role, restore_base_border,
        theme,
    };
    use serde_json::json;

    #[test]
    fn normalizes_short_hex() {
        assert_eq!(normalize(" #AbC "), Some(concat!("#", "aabbcc").into()));
        assert!(normalize("red").is_none());
    }

    #[test]
    fn restores_only_the_stock_border_role() {
        let base = theme::preset("threadterm-light").unwrap();
        let initial = json!({"base":base.id,"border":concat!("#", "000000"),"accent":"unchanged"});
        let mut draft = initial.clone();
        assert!(border_is_custom(&draft, base));
        restore_base_border(&mut draft, base);
        assert!(!border_is_custom(&draft, base));
        assert_eq!(draft["accent"], initial["accent"]);
        assert!(initial.get("border").is_some());
    }

    #[test]
    fn reset_role_keeps_other_roles_and_backgrounds() {
        let mut draft = json!({"text":"edited", "muted":"keep", "backgrounds":{"window":"keep"}});
        put_role(&mut draft, "text", Some(&json!("base")));
        assert_eq!(
            draft,
            json!({"text":"base", "muted":"keep", "backgrounds":{"window":"keep"}})
        );
    }

    #[test]
    fn preview_does_not_change_the_saved_theme_and_obeys_theme_switch() {
        let saved = Settings::default();
        let mut preview = saved.clone();
        assert!(preview_settings(
            &mut preview,
            "system",
            &json!({"text":"draft"})
        ));
        assert_eq!(theme::selection(&preview), "custom:Preview");
        assert_eq!(theme::selection(&saved), "system");
        assert!(!preview_settings(
            &mut preview,
            "system",
            &json!({"text":"late"})
        ));
        assert_eq!(preview.extra["customThemes"]["Preview"]["text"], "draft");
    }
}
