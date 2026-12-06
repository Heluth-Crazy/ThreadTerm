use super::*;
#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub(crate) struct Message {
    pub id: String,
    pub title: String,
    pub text: String,
}
pub(crate) fn messages(value: Option<&Value>) -> Vec<Message> {
    let mut seen = std::collections::HashSet::new();
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| serde_json::from_value::<Message>(v.clone()).ok())
        .filter(|m| {
            !m.id.is_empty()
                && m.id.chars().count() <= 128
                && !m.id.chars().any(char::is_control)
                && !m.title.trim().is_empty()
                && m.title.chars().count() <= 200
                && !m.text.trim().is_empty()
                && m.text.chars().count() <= 4000
                && seen.insert(m.id.clone())
        })
        .take(50)
        .collect()
}
impl Dialog {
    pub(super) fn quick_messages(
        &mut self,
        zh: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.p;
        let list = messages(self.store.read(cx).settings.extra.get("quickMessages"));
        let mut c = card(p).child(labels(
            tr(zh, "快捷消息", "Quick messages"),
            tr(
                zh,
                "在编写器的 + 菜单或右键菜单中，于光标处插入这些常用内容。",
                "The composer's + menu and right-click menu insert these snippets at the caret.",
            ),
            p,
        ));
        for (i, m) in list.iter().enumerate() {
            let mut r = row().child(labels(m.title.clone(), m.text.clone(), p));
            for (action, cn, en) in [
                ("up", "上移", "Move up"),
                ("down", "下移", "Move down"),
                ("edit", "编辑", "Edit"),
                ("delete", "删除", "Delete"),
            ] {
                let enabled = match action {
                    "up" => i > 0,
                    "down" => i + 1 < list.len(),
                    _ => true,
                };
                let entries = list.clone();
                let click = cx.listener(move |s, _: &ClickEvent, w, cx| {
                    let mut next = entries.clone();
                    match action {
                        "up" => next.swap(i, i - 1),
                        "down" => next.swap(i, i + 1),
                        "delete" => {
                            next.remove(i);
                        }
                        _ => {
                            s.edit_message(&entries[i], w, cx);
                            return;
                        }
                    }
                    s.patch(json!({"quickMessages":next}), cx)
                });
                let id = format!("quick-{}-{action}", m.id);
                // Moves are icon buttons with a tip, never text arrows (standard §3).
                r = r.child(if matches!(action, "up" | "down") {
                    mac::icon_button(
                        SharedString::from(id),
                        tr(zh, cn, en),
                        p.into(),
                        crate::icon(if action == "up" { "arrow-up" } else { "arrow-down" }, 14., p.muted),
                    )
                    .disabled(!enabled)
                    .when(enabled, |v| v.on_click(click))
                    .into_any_element()
                } else {
                    button(id, tr(zh, cn, en), p)
                        .when(enabled, |v| v.on_click(click))
                        .into_any_element()
                })
            }
            c = c.child(r)
        }
        if let Some(id) = self.draft["message"].as_str().map(str::to_owned) {
            let title = self.field("quick-title", "", w, cx);
            let text = self.notes["quick-text"].clone();
            c=c.child(tr(zh,"标题","Title")).child(mac::inline_control(Input::new(&title)).accessibility_id("quick-title")).child(tr(zh,"内容","Text")).child(gpui_kit::component::input::Textarea::new(&text).accessibility_id("quick-text"))
                .child(confirm_row().child(button("quick-cancel",tr(zh,"取消","Cancel"),p).on_click(cx.listener(|s,_,_,cx|{s.draft["message"]=Value::Null;cx.notify()})))
                    .child(button_as("quick-save",tr(zh,"保存","Save"),p,mac::ButtonKind::Primary).on_click(cx.listener(move|s,_,_,cx|{
                        let title=s.value("quick-title",cx).trim().to_owned();let text=s.notes["quick-text"].read(cx).value().trim().to_owned();
                        if title.is_empty() || title.chars().count()>200 || text.is_empty() ||text.chars().count()>4000{
                            s.issue=Some(tr(zh,"标题为 1–200 个字符，内容为 1–4000 个字符。","Enter a title of 1–200 characters and text of 1–4,000 characters.").into());cx.notify();return
                        }
                        let mut list=messages(s.store.read(cx).settings.extra.get("quickMessages"));let item=Message{id:id.clone(),title,text};
                        if let Some(at)=list.iter().position(|m|m.id==id){list[at]=item}else if list.len()<50{list.push(item)}else{return}
                        s.patch_then(json!({"quickMessages":list}),|s,_|s.draft["message"]=Value::Null,cx)
                    }))));
        } else {
            c = c.child(row().child(div().flex_1()).child(
                button("quick-add", tr(zh, "添加", "Add"), p).when(list.len() < 50, |v| {
                    v.on_click(cx.listener(|s, _, w, cx| {
                        s.edit_message(
                            &Message {
                                id: operation_id(),
                                title: String::new(),
                                text: String::new(),
                            },
                            w,
                            cx,
                        )
                    }))
                }),
            ));
        }
        self.indexed_card("quick-add", c)
    }
    fn edit_message(&mut self, m: &Message, w: &mut Window, cx: &mut Context<Self>) {
        self.draft["message"] = json!(m.id);
        let input = self.field("quick-title", "", w, cx);
        input.update(cx, |i, cx| {
            i.set_value(m.title.clone(), w, cx);
            i.focus(w, cx)
        });
        self.notes.insert(
            "quick-text",
            cx.new(|cx| {
                let mut i = gpui_kit::component::input::TextareaState::new(w, cx).auto_grow(3, 6);
                i.set_value(m.text.clone(), w, cx);
                i
            }),
        );
        cx.notify()
    }
}
#[cfg(test)]
mod tests {
    use super::{json, messages};
    #[test]
    fn skip_invalid_and_duplicate_messages() {
        let v = json!([{"id":"a","text":"文","title":"字"},{"id":"a","title":"duplicate","text":"text"},{"id":"x","title":"","text":"text"}]);
        assert_eq!(messages(Some(&v)).len(), 1);
    }
}
