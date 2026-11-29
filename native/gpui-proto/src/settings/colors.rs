use super::*;
use gpui_kit::component::{
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    input::{Textarea, TextareaState},
};
const ROLES: [(&str, &str, &str, &str); 8] = [
    ("background", "frame", "窗口背景", "Window background"),
    ("sidebar", "sidebar", "侧栏背景", "Sidebar background"),
    ("surface", "panel", "面板背景", "Panel background"),
    ("editor", "editor", "编辑器背景", "Editor background"),
    ("text", "text", "文字", "Text"),
    ("muted", "muted", "次要文字", "Secondary text"),
    ("border", "border", "边框", "Border"),
    ("accent", "accent", "强调色", "Accent"),
];
fn normalize(s: &str) -> Option<String> {
    let s = s.trim().to_ascii_lowercase();
    let s = s.strip_prefix('#')?;
    if !matches!(s.len(), 3 | 6) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(if s.len() == 3 {
        format!("#{}", s.chars().flat_map(|c| [c, c]).collect::<String>())
    } else {
        format!("#{s}")
    })
}
// The release runtime stores only six-digit custom colours. Leaving a
// translucent preset border inherited preserves its alpha on every surface.
fn edit_token(tokens: &mut Value, key: &str, input: &str) -> bool {
    if let Some(value) = normalize(input) {
        tokens[key] = json!(value);
        return true;
    }
    if key == "border"
        && let Some(base) = tokens["base"].as_str().and_then(theme::preset)
        && let Some(border) = base.colors["border"].as_str()
        && border.len() == 9
        && input.trim().eq_ignore_ascii_case(border)
        && let Some(map) = tokens.as_object_mut()
    {
        map.remove(key);
        return true;
    }
    false
}
fn copy_name(name: &str, themes: &Value) -> String {
    let root = name.split(" (custom").next().unwrap_or(name);
    (1..)
        .map(|n| {
            if n == 1 {
                format!("{root} (custom)")
            } else {
                format!("{root} (custom {n})")
            }
        })
        .find(|n| themes.get(n).is_none())
        .unwrap()
}
fn export_color_pack(themes: &Value) -> Value {
    let mut colors = themes.clone();
    for theme in colors
        .as_object_mut()
        .into_iter()
        .flat_map(|themes| themes.values_mut())
    {
        if let Some(tokens) = theme.as_object_mut() {
            tokens.remove("backgrounds");
        }
    }
    json!({"threadtermThemePack": 2, "themes": colors, "images": {}})
}
fn color_pack(text: &str) -> anyhow::Result<Value> {
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
    let mut entries = if v["threadtermThemePack"] == 2 {
        anyhow::ensure!(
            v["images"].is_null() || v["images"].as_object().is_some_and(|m| m.is_empty()),
            "This theme pack includes background pictures"
        );
        v["themes"].clone()
    } else if let Some(name) = v["name"].as_str() {
        let mut base = json!({"background":"#f7f8f8","surface":"#ffffff","text":"#282a30","muted":"#6b6f76","accent":"#5655d9","border":"#e3e4e8"});
        let colors = v.get("colors").unwrap_or(&v);
        for (k, val) in colors.as_object().into_iter().flatten() {
            if k != "name" {
                base[k] = val.clone()
            }
        }
        json!({(name):base})
    } else {
        v
    };
    let Some(themes) = entries.as_object_mut() else {
        anyhow::bail!("Invalid theme pack")
    };
    anyhow::ensure!(!themes.is_empty(), "Empty theme pack");
    for (name, theme) in themes {
        anyhow::ensure!(
            !name.trim().is_empty()
                && name.chars().count() <= 64
                && !name.chars().any(char::is_control),
            "Invalid theme name"
        );
        for (k, _, _, _) in ROLES {
            if theme[k].is_null()
                && (matches!(k, "sidebar" | "editor")
                    || (k == "border" && theme["base"].as_str().and_then(theme::preset).is_some()))
            {
                continue;
            }
            anyhow::ensure!(
                theme[k].as_str().and_then(theme::hex).is_some(),
                "Invalid {k} in {name}"
            )
        }
    }
    Ok(entries)
}
impl Dialog {
    fn preview_colors(&self, cx: &mut Context<Self>) {
        let mut tokens = self.draft["colorEditor"]["tokens"].clone();
        if tokens.is_null() {
            return;
        }
        for (key, _, _, _) in ROLES {
            edit_token(&mut tokens, key, &self.value(&format!("color-{key}"), cx));
        }
        let mut settings = self.store.read(cx).settings.clone();
        settings
            .extra
            .insert("themeSelection".into(), json!("custom:preview"));
        settings
            .extra
            .insert("customThemes".into(), json!({"preview":tokens}));
        let palette = theme::resolve(&settings, self.p.dark);
        let shell = self.shell.clone();
        cx.defer(move |cx| {
            let _ = shell.update(cx, |s, cx| s.preview_settings_palette(Some(palette), cx));
        });
    }
    pub(super) fn end_colors(&mut self, cx: &mut Context<Self>) {
        if self.draft["colorEditor"].is_null() {
            return;
        }
        self.draft["colorEditor"] = Value::Null;
        let shell = self.shell.clone();
        cx.defer(move |cx| {
            let _ = shell.update(cx, |s, cx| s.preview_settings_palette(None, cx));
        });
    }
    fn begin_colors(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let settings = self.store.read(cx).settings.clone();
        let sel = theme::selection(&settings);
        let base = theme::concrete(&settings, self.p.dark);
        let themes = settings
            .extra
            .get("customThemes")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let original = sel.strip_prefix("custom:");
        let mut tokens = original
            .and_then(|n| themes.get(n))
            .cloned()
            .unwrap_or_else(|| json!({"base":base.id}));
        let mut defaults = json!({});
        for (k, role, _, _) in ROLES {
            let v = base.colors[role]
                .as_str()
                .filter(|s| s.starts_with('#'))
                .unwrap_or(if base.mode == "dark" {
                    "#313131"
                } else {
                    "#e7e7e7"
                });
            defaults[k] = json!(v);
            if tokens[k].is_null() {
                tokens[k] = if k == "editor" && !tokens["surface"].is_null() {
                    tokens["surface"].clone()
                } else if k == "sidebar" && original.is_some() {
                    tokens["background"].clone()
                } else {
                    json!(v)
                }
            }
            let id = format!("color-{k}");
            let subscribe = !self.fields.contains_key(&id);
            let input = self.field(&id, "", w, cx);
            if subscribe {
                self._subscriptions
                    .push(cx.subscribe(&input, |s, _, e: &InputEvent, cx| {
                        if matches!(e, InputEvent::Change) {
                            s.preview_colors(cx);
                            cx.notify();
                        }
                    }));
            }
            input.update(cx, |i, cx| {
                i.set_value(string(&tokens, k).to_owned(), w, cx)
            });
        }
        let name = original
            .map(str::to_owned)
            .unwrap_or_else(|| copy_name(&base.name, &themes));
        self.field("color-name", "", w, cx)
            .update(cx, |i, cx| i.set_value(name, w, cx));
        self.draft["colorEditor"] =
            json!({"tokens":tokens,"original":original,"defaults":defaults});
        cx.notify();
    }
    fn save_colors(&mut self, as_new: bool, cx: &mut Context<Self>) {
        let zh = self.store.read(cx).zh();
        let draft = &self.draft["colorEditor"];
        let mut themes = self
            .store
            .read(cx)
            .settings
            .extra
            .get("customThemes")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let typed = self.value("color-name", cx);
        let original = draft["original"].as_str();
        let mut name = if as_new {
            typed.trim()
        } else {
            original.unwrap_or(typed.trim())
        }
        .to_owned();
        if as_new && themes.get(&name).is_some() {
            name = copy_name(&name, &themes)
        }
        let mut tokens = draft["tokens"].clone();
        if name.is_empty()
            || name.chars().count() > 60
            || (Some(name.as_str()) != original && themes.get(&name).is_some())
        {
            self.issue = Some(
                tr(
                    zh,
                    "请使用 1–60 个字符的未使用名称。",
                    "Use an unused name of 1–60 characters.",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        for (k, _, _, _) in ROLES {
            if !edit_token(&mut tokens, k, &self.value(&format!("color-{k}"), cx)) {
                self.issue =
                    Some(tr(zh, "请输入 #rrggbb 或 #rgb。", "Enter #rrggbb or #rgb.").into());
                cx.notify();
                return;
            }
        }
        themes[&name] = tokens;
        self.patch_then(
            json!({"themeSelection":format!("custom:{name}"),"customThemes":themes}),
            |s, cx| s.end_colors(cx),
            cx,
        )
    }
    pub(super) fn colors(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let title = tr(zh, "自定义颜色", "Customize colours");
        let draft = self.draft["colorEditor"].clone();
        if draft.is_null() {
            return card(p).child(
                row()
                    .child(labels(
                        tr(zh, "主题颜色", "Theme colours"),
                        tr(
                            zh,
                            "调整当前主题的颜色。",
                            "Adjust the current theme’s colours.",
                        ),
                        p,
                    ))
                    .child(
                        button("customize-colors", title, p)
                            .on_click(cx.listener(|s, _, w, cx| s.begin_colors(w, cx))),
                    ),
            );
        }
        let name = self.field("color-name", "", w, cx);
        let mut c = card(p).child(labels(title, "", p)).child(
            row()
                .child(tr(zh, "主题名称", "Theme name"))
                .child(Input::new(&name).accessibility_id("color-name")),
        );
        for (key, _, cn, en) in ROLES {
            let id = format!("color-{key}");
            let input = self.field(&id, "", w, cx);
            let color = theme::surface_color(input.read(cx).value().as_ref())
                .map(crate::palette::packed)
                .or_else(|| normalize(input.read(cx).value().as_ref()).and_then(|v| theme::hex(&v)))
                .unwrap_or_default();
            let picker = self
                .color_pickers
                .entry(id.clone())
                .or_insert_with(|| {
                    let state = cx.new(|cx| ColorPickerState::new(w, cx));
                    let field = input.clone();
                    self._subscriptions.push(cx.subscribe_in(
                        &state,
                        w,
                        move |_, _, event: &ColorPickerEvent, w, cx| {
                            if let ColorPickerEvent::Change(Some(v)) = event {
                                let hex = format!("#{:06x}", crate::palette::packed(*v));
                                field.update(cx, |field, cx| field.set_value(hex, w, cx));
                            }
                        },
                    ));
                    state
                })
                .clone();
            if picker.read(cx).value().map(crate::palette::packed) != Some(color) {
                picker.update(cx, |picker, cx| picker.set_value(rgb(color), w, cx));
            }
            let reset = string(&draft["defaults"], key).to_owned();
            c = c.child(
                row()
                    .child(div().flex_1().child(tr(zh, cn, en)))
                    .child(ColorPicker::new(&picker).accessibility_label(format!(
                        "{} {}",
                        tr(zh, cn, en),
                        tr(zh, "选色器", "colour picker")
                    )))
                    .child(
                        div()
                            .w(px(140.))
                            .child(Input::new(&input).accessibility_id(id)),
                    )
                    .child(
                        button(format!("reset-{key}"), tr(zh, "重置", "Reset"), p).on_click(
                            cx.listener(move |_, _, w, cx| {
                                input.update(cx, |i, cx| i.set_value(reset.clone(), w, cx))
                            }),
                        ),
                    ),
            );
        }
        c.child(
            row()
                .child(
                    button("color-reset-all", tr(zh, "全部重置", "Reset all"), p).on_click(
                        cx.listener(|s, _, w, cx| {
                            for (key, _, _, _) in ROLES {
                                let reset =
                                    string(&s.draft["colorEditor"]["defaults"], key).to_owned();
                                s.fields[&format!("color-{key}")]
                                    .update(cx, |i, cx| i.set_value(reset, w, cx))
                            }
                        }),
                    ),
                )
                .child(
                    button("color-cancel", tr(zh, "取消", "Cancel"), p).on_click(cx.listener(
                        |s, _, _, cx| {
                            s.end_colors(cx);
                            cx.notify()
                        },
                    )),
                )
                .when(draft["original"].is_string(), |r| {
                    r.child(
                        button("color-copy", tr(zh, "另存为新主题", "Save as new"), p)
                            .on_click(cx.listener(|s, _, _, cx| s.save_colors(true, cx))),
                    )
                })
                .child(
                    button("color-save", tr(zh, "保存", "Save"), p)
                        .on_click(cx.listener(|s, _, _, cx| s.save_colors(false, cx))),
                ),
        )
    }
    pub(super) fn packs(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let settings = self.store.read(cx).settings.clone();
        let themes = settings
            .extra
            .get("customThemes")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let export = export_color_pack(&themes);
        let mut c = card(p).child(
            row()
                .child(labels(
                    tr(zh, "主题包", "Theme packs"),
                    tr(
                        zh,
                        "导入或导出自定义配色。导出的主题包仅包含颜色。",
                        "Import or export custom colors. Exported packs contain colors only.",
                    ),
                    p,
                ))
                .child(
                    button("theme-import", tr(zh, "导入主题", "Import theme"), p).on_click(
                        cx.listener(|s, _, w, cx| {
                            s.notes.insert(
                                "theme-json",
                                cx.new(|cx| TextareaState::new(w, cx).auto_grow(4, 9)),
                            );
                            cx.notify()
                        }),
                    ),
                )
                .child(
                    button("theme-export", tr(zh, "导出主题", "Export theme"), p).when(
                        themes.as_object().is_some_and(|m| !m.is_empty()),
                        |d| {
                            d.on_click(cx.listener(move |s, _, _, cx| {
                                s.export_json("threadterm-themes.json", export.clone(), cx)
                            }))
                        },
                    ),
                ),
        );
        for (name, tokens) in themes.as_object().into_iter().flatten() {
            let key = name.clone();
            let k = name.clone();
            let del = self.draft["deleteTheme"] == name.as_str();
            let mut line =
                row()
                    .child(
                        div()
                            .size(px(12.))
                            .rounded_full()
                            .bg(rgb(string(tokens, "accent")
                                .strip_prefix('#')
                                .and_then(|s| u32::from_str_radix(s, 16).ok())
                                .unwrap_or(0))),
                    )
                    .child(button(format!("custom-{name}"), name.clone(), p).on_click(
                        cx.listener(move |s, _, _, cx| {
                            s.patch(json!({"themeSelection":format!("custom:{key}")}), cx)
                        }),
                    ));
            if del {
                let mut next = themes.clone();
                next.as_object_mut().unwrap().remove(name);
                let mut patch = json!({"customThemes":next});
                if theme::selection(&settings) == format!("custom:{name}") {
                    patch["themeSelection"] =
                        json!(format!("preset:{}", theme::concrete(&settings, p.dark).id));
                }
                line = line
                    .child(
                        button("theme-keep", tr(zh, "保留主题", "Keep theme"), p).on_click(
                            cx.listener(|s, _, _, cx| {
                                s.draft["deleteTheme"] = Value::Null;
                                cx.notify()
                            }),
                        ),
                    )
                    .child(
                        button(
                            "theme-delete-confirm",
                            tr(zh, "确认删除", "Confirm delete"),
                            p,
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.patch_then(
                                patch.clone(),
                                |s, _| s.draft["deleteTheme"] = Value::Null,
                                cx,
                            )
                        })),
                    )
            } else {
                line = line.child(
                    button(format!("delete-{name}"), tr(zh, "删除", "Delete"), p).on_click(
                        cx.listener(move |s, _, _, cx| {
                            s.draft["deleteTheme"] = json!(k);
                            cx.notify()
                        }),
                    ),
                )
            }
            c = c.child(line)
        }
        if let Some(note) = self.notes.get("theme-json").cloned() {
            let window = w.window_handle();
            c = c
                .child(tr(zh, "主题 JSON", "Theme JSON"))
                .child(Textarea::new(&note).accessibility_id("theme-json"))
                .child(
                    row()
                        .child(
                            button(
                                "theme-import-file",
                                tr(zh, "从文件读取", "Read from a file"),
                                p,
                            )
                            .on_click(cx.listener(
                                move |_, _, _, cx| {
                                    let path = cx.prompt_for_paths(PathPromptOptions {
                                        files: true,
                                        directories: false,
                                        multiple: false,
                                        prompt: None,
                                    });
                                    cx.spawn(async move |this, cx| {
                                        if let Ok(Ok(Some(paths))) = path.await
                                            && let Some(path) = paths.first()
                                        {
                                            let text = std::fs::read_to_string(path);
                                            let _ = window.update(cx, |_, w, cx| {
                                                let _ = this.update(cx, |s, cx| match text {
                                                    Ok(v) => {
                                                        if let Some(note) =
                                                            s.notes.get("theme-json")
                                                        {
                                                            note.update(cx, |i, cx| {
                                                                i.set_value(v, w, cx)
                                                            });
                                                        }
                                                    }
                                                    Err(e) => {
                                                        s.issue = Some(e.to_string());
                                                        cx.notify()
                                                    }
                                                });
                                            });
                                        }
                                    })
                                    .detach()
                                },
                            )),
                        )
                        .child(
                            button("theme-import-cancel", tr(zh, "取消", "Cancel"), p).on_click(
                                cx.listener(|s, _, _, cx| {
                                    s.notes.remove("theme-json");
                                    cx.notify()
                                }),
                            ),
                        )
                        .child(
                            button(
                                "theme-import-apply",
                                tr(zh, "验证并导入", "Validate & import"),
                                p,
                            )
                            .on_click(cx.listener(
                                move |s, _, _, cx| match color_pack(note.read(cx).value().as_ref())
                                {
                                    Ok(v) => {
                                        let mut merged = themes.clone();
                                        for (k, t) in v.as_object().unwrap() {
                                            merged[k] = t.clone()
                                        }
                                        s.patch_then(
                                            json!({"customThemes":merged}),
                                            |s, _| {
                                                s.notes.remove("theme-json");
                                            },
                                            cx,
                                        )
                                    }
                                    Err(e) => {
                                        s.issue = Some(e.to_string());
                                        cx.notify()
                                    }
                                },
                            )),
                        ),
                );
        }
        c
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
                    s.issue =
                        Some(result.map_or_else(|e| e.to_string(), |_| path.display().to_string()));
                    cx.notify()
                });
            }
        })
        .detach()
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn copied_preset_border_can_remain_translucent_or_be_overridden() {
        let mut tokens = super::json!({"base":"code-blue-dark", "border":"#010203"});
        assert!(super::edit_token(&mut tokens, "border", "#ffffff14"));
        assert!(tokens.get("border").is_none());
        assert!(super::edit_token(&mut tokens, "border", "#141414"));
        assert_eq!(tokens["border"], "#141414");
        assert!(!super::edit_token(&mut tokens, "border", "#112233aa"));
    }
    use super::{color_pack, export_color_pack, json, normalize};
    #[test]
    fn exported_colors_do_not_leave_dangling_background_references() {
        let themes = json!({"Ocean":{"accent":"#334455","base":"nord","backgrounds":{"window":{"image":"pic"}}}});
        let bundle = export_color_pack(&themes);
        assert!(bundle["themes"]["Ocean"].get("backgrounds").is_none());
        assert_eq!(bundle["themes"]["Ocean"]["base"], "nord");
        assert!(themes["Ocean"].get("backgrounds").is_some());
    }
    #[test]
    fn short_hex_and_legacy_packs() {
        assert_eq!(normalize(" #AbC "), Some("#aabbcc".into()));
        assert!(normalize("red").is_none());
        assert_eq!(
            color_pack(r##"{"name":"Ocean","accent":"#334455"}"##).unwrap()["Ocean"]["accent"],
            "#334455"
        );
    }
}
