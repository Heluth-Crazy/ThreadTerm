use super::*;
use base64::Engine;
use std::sync::Arc;
use threadterm_client::protocol::Settings;

const ICONS: [(&str, &str); 8] = [
    ("shell", "Terminal"),
    ("claude", "Claude"),
    ("codex", "Codex"),
    ("gemini", "Gemini"),
    ("kimi", "Kimi"),
    ("opencode", "OpenCode"),
    ("grok", "Grok"),
    ("pi", "Pi"),
];
fn image_format(mime: &str) -> Option<ImageFormat> {
    Some(match mime {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::Webp,
        "image/svg+xml" => ImageFormat::Svg,
        _ => return None,
    })
}
pub(crate) fn mark(id: &str, size: f32, p: Palette, settings: &Settings) -> Div {
    if let Some(key) = id.strip_prefix("image:")
        && let Some(icons) = settings.extra.get("terminalIcons")
        && let Some(url) = items(&icons["images"])
            .find(|v| v["id"] == key)
            .and_then(|v| v["src"].as_str())
        && let Some(image) = icon_image(url)
    {
        return div()
            .size(px(size))
            .flex_none()
            .child(img(image).size(px(size)).object_fit(ObjectFit::Contain));
    }
    crate::tile(id, size, &p)
}
fn icon_image(url: &str) -> Option<Arc<Image>> {
    thread_local! {static IMAGES:std::cell::RefCell<std::collections::VecDeque<(String,Arc<Image>)>>=Default::default();}
    IMAGES.with(|images| {
        let mut images = images.borrow_mut();
        if let Some((_, img)) = images.iter().find(|(k, _)| k == url) {
            return Some(img.clone());
        }
        let (mime, encoded) = url.strip_prefix("data:")?.split_once(";base64,")?;
        if encoded.len() > 87384 {
            return None;
        }
        let image = Arc::new(Image::from_bytes(
            image_format(mime)?,
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .ok()?,
        ));
        if images.len() >= 30 {
            images.pop_front();
        }
        images.push_back((url.to_owned(), image.clone()));
        Some(image)
    })
}
fn unique(base: &str, used: &Value) -> String {
    let stem = regex::Regex::new("[^a-z0-9_-]+")
        .unwrap()
        .replace_all(&base.to_ascii_lowercase(), "-")
        .trim_matches('-')
        .chars()
        .take(30)
        .collect::<String>();
    let stem = if stem.is_empty() { "icon" } else { &stem };
    (1..)
        .map(|n| {
            if n == 1 {
                stem.to_owned()
            } else {
                format!("{stem}-{n}")
            }
        })
        .find(|key| !items(used).any(|v| v["id"] == key.as_str()))
        .unwrap()
}
impl Dialog {
    fn icons(&self, cx: &App) -> Value {
        let v = self.store.read(cx).settings.extra.get("terminalIcons");
        json!({"rules":v.and_then(|v|v["rules"].as_array()).cloned().unwrap_or_default(),"images":v.and_then(|v|v["images"].as_array()).cloned().unwrap_or_default()})
    }
    fn save_icons(&mut self, mut v: Value, cx: &mut Context<Self>) {
        let used: std::collections::HashSet<String> = items(&v["rules"])
            .filter_map(|r| {
                r["icon"]
                    .as_str()?
                    .strip_prefix("image:")
                    .map(str::to_owned)
            })
            .collect();
        v["images"]
            .as_array_mut()
            .unwrap()
            .retain(|i| used.contains(string(i, "id")));
        self.patch(json!({"terminalIcons":v}), cx)
    }
    fn pick_icon(&mut self, id: String, value: &str, cx: &mut Context<Self>) {
        if value == "upload" {
            let pick = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            });
            cx.spawn(async move|this,cx|{
                if let Ok(Ok(Some(paths)))=pick.await && let Some(path)=paths.first(){
                    let data=(||->anyhow::Result<Value>{
                        let mime=match path.extension().and_then(|s|s.to_str()).unwrap_or("").to_ascii_lowercase().as_str(){"png"=>"image/png","jpg"|"jpeg"=>"image/jpeg","svg"=>"image/svg+xml","gif"=>"image/gif","webp"=>"image/webp",_=>anyhow::bail!("Unsupported icon format")};
                        anyhow::ensure!(path.metadata()?.len()<=65536,"Icons are limited to 64 KB");let bytes=std::fs::read(path)?;anyhow::ensure!(bytes.len()<=65536,"Icons are limited to 64 KB");
                        let name=path.file_stem().unwrap_or_default().to_string_lossy().chars().take(60).collect::<String>();
                        Ok(json!({"name":name,"src":format!("data:{mime};base64,{}",base64::engine::general_purpose::STANDARD.encode(bytes))}))
                    })();
                    let _=this.update(cx,|s,cx|match data{Ok(mut image)=>{
                        let mut v=s.icons(cx);if items(&v["images"]).count()>=30{s.issue=Some(tr(s.store.read(cx).zh(),"最多保存 30 个自定义图标。","Up to 30 custom icons can be saved.").into());cx.notify();return}
                        if id.is_empty(){s.draft["pendingIcon"]=image;s.draft["iconChoice"]=json!("pending");cx.notify();return}
                        let key=unique(string(&image,"name"),&v["images"]);image["id"]=json!(key);v["images"].as_array_mut().unwrap().push(image);
                        if let Some(rule)=v["rules"].as_array_mut().unwrap().iter_mut().find(|r|r["id"]==id.as_str()){rule["icon"]=json!(format!("image:{key}"));s.save_icons(v,cx)}
                    },Err(e)=>{s.issue=Some(e.to_string());cx.notify()}});
                }
            }).detach();
        } else if id.is_empty() {
            self.draft["iconChoice"] = json!(value);
            self.draft["pendingIcon"] = Value::Null;
            cx.notify()
        } else {
            let mut v = self.icons(cx);
            if let Some(rule) = v["rules"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|r| r["id"] == id.as_str())
            {
                rule["icon"] = json!(value);
                self.save_icons(v, cx)
            }
        }
    }
    pub(super) fn terminal_icons(
        &mut self,
        zh: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.p;
        let saved = self.icons(cx);
        let mut options: Vec<_> = ICONS
            .iter()
            .map(|(id, name)| {
                (
                    id.to_string(),
                    if zh && *id == "shell" {
                        "终端".into()
                    } else {
                        name.to_string()
                    },
                )
            })
            .collect();
        options.extend(items(&saved["images"]).map(|v| {
            (
                format!("image:{}", string(v, "id")),
                string(v, "name").to_owned(),
            )
        }));
        options.push(("upload".into(), tr(zh, "上传图标…", "Upload icon…").into()));
        let icon_card=card(p).child(labels(tr(zh,"终端图标","Terminal icons"),tr(zh,"用于新终端。运行这些程序时显示对应图标。Claude、Codex、Gemini、Kimi、OpenCode、Grok、Pi 已内置图标，无需添加。","Used for new terminals. A terminal running one of these programs shows its icon. Claude, Codex, Gemini, Kimi, OpenCode, Grok and Pi have built-in icons."),p));
        // The rule rows belong in the card: `indexed_card` wraps it, so wrap only once the rows are in (owner 12-01: the
        // add row hung below the card).
        let mut c = icon_card;
        for rule in items(&saved["rules"]).chain(std::iter::once(&Value::Null)) {
            let id = string(rule, "id").to_owned();
            let new = rule.is_null();
            let input_id = format!("icon-match-{id}");
            let choice = if new {
                self.draft["iconChoice"].as_str().unwrap_or("shell")
            } else {
                string(rule, "icon")
            }
            .to_owned();
            let first = !self.fields.contains_key(&input_id);
            let input = self.field(&input_id, string(rule, "match"), w, cx);
            if new && first {
                input.update(cx, |field, cx| {
                    field.set_placeholder(
                        tr(zh, "程序名，例如 mytool", "Program name, e.g. mytool"),
                        w,
                        cx,
                    )
                });
            }
            // A new rule cannot be added empty: the button says so instead of ignoring the click.
            let empty = new && input.read(cx).value().trim().is_empty();
            if !new && first {
                let id = id.clone();
                self._subscriptions.push(cx.subscribe_in(
                    &input,
                    w,
                    move |s, input, e: &InputEvent, _, cx| {
                        if matches!(e, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                            let program = input.read(cx).value().trim().to_owned();
                            let mut saved = s.icons(cx);
                            if !program.is_empty()
                                && program.chars().count() <= 64
                                && let Some(rule) = saved["rules"]
                                    .as_array_mut()
                                    .unwrap()
                                    .iter_mut()
                                    .find(|r| r["id"] == id.as_str())
                                && rule["match"] != program.as_str()
                            {
                                rule["match"] = json!(program);
                                s.save_icons(saved, cx)
                            }
                        }
                    },
                ))
            }
            let mut opts = options.clone();
            if new && choice == "pending" {
                opts.insert(
                    0,
                    (
                        "pending".into(),
                        string(&self.draft["pendingIcon"], "name").into(),
                    ),
                )
            }
            let pick_id = id.clone();
            c = c.child(
                row()
                    .min_h(px(42.))
                    .child(
                        threadterm_mac::edge_fill(
                            div()
                                .size(px(threadterm_mac::BUTTON_HEIGHT))
                                .bg(p.soft)
                                .border_1()
                                .border_color(p.border)
                                .flex()
                                .items_center()
                                .justify_center(),
                            threadterm_mac::radius::BUTTON,
                            0.,
                            threadterm_mac::Edge::All,
                        )
                            .child(mark(&choice, 18., p, &self.store.read(cx).settings)),
                    )
                    .child(
                        // One height across the rule row (mark, field, select, button): the select and the
                        // button are push buttons, so the field takes their height.
                        mac::field(p.into())
                            .h(px(threadterm_mac::BUTTON_HEIGHT))
                            .when(input.read(cx).focus_handle(cx).is_focused(w), |field| {
                                mac::focus_ring(field, p.into())
                            })
                            .flex_1()
                            .min_w_0()
                            // The field draws the border and the focus ring; the input draws neither (owner 12-01: a
                            // second border and ring showed inside the field).
                            .child(
                                Input::new(&input)
                                    .appearance(false)
                                    .accessibility_id(input_id.clone()),
                            ),
                    )
                    .child(self.select(
                        format!("icon-choice-{id}"),
                        opts,
                        &choice,
                        move |s, v, _, cx| s.pick_icon(pick_id.clone(), v, cx),
                        cx,
                    ))
                    .child(
                        button(
                            format!("icon-action-{id}"),
                            if new {
                                tr(zh, "添加", "Add")
                            } else {
                                tr(zh, "删除", "Remove")
                            },
                            p,
                        )
                        .when(empty, |button| button.opacity(0.45).cursor_default())
                        .on_click(cx.listener(move |s, _, w, cx| {
                            let mut v = s.icons(cx);
                            if new {
                                let program = s.value(&input_id, cx).trim().to_owned();
                                if program.is_empty()
                                    || program.chars().count() > 64
                                    || items(&v["rules"]).count() >= 50
                                {
                                    return;
                                }
                                let mut icon =
                                    s.draft["iconChoice"].as_str().unwrap_or("shell").to_owned();
                                if icon == "pending" {
                                    let mut image = s.draft["pendingIcon"].clone();
                                    let k = unique(string(&image, "name"), &v["images"]);
                                    image["id"] = json!(k);
                                    v["images"].as_array_mut().unwrap().push(image);
                                    icon = format!("image:{k}");
                                }
                                let key = unique(&program, &v["rules"]);
                                v["rules"]
                                    .as_array_mut()
                                    .unwrap()
                                    .push(json!({"id":key,"match":program,"icon":icon}));
                                let window = w.window_handle();
                                let input = input.clone();
                                s.patch_then(
                                    json!({"terminalIcons":v}),
                                    move |s, cx| {
                                        s.draft["iconChoice"] = Value::Null;
                                        s.draft["pendingIcon"] = Value::Null;
                                        let _ = window.update(cx, |_, w, cx| {
                                            input.update(cx, |i, cx| i.set_value("", w, cx))
                                        });
                                    },
                                    cx,
                                )
                            } else {
                                v["rules"]
                                    .as_array_mut()
                                    .unwrap()
                                    .retain(|r| r["id"] != id.as_str());
                                s.save_icons(v, cx)
                            }
                        })),
                    ),
            );
        }
        self.indexed_card("terminal-icons", c)
    }
}
