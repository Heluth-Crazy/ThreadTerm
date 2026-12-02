use super::*;
use std::path::Path;
use threadterm_mac as mac;

pub(super) struct Composition {
    text: String,
    mentions: model::Mentions,
    refs: Vec<Value>,
    pub(super) missing: Vec<String>,
}

impl Composition {
    fn ready(&self) -> bool {
        !self.text.trim().is_empty() && !self.mentions.to.is_empty() && self.refs.len() <= 8 && self.missing.is_empty()
    }
}

impl Room {
    pub(super) fn composition(&self, g: &Group, cx: &App) -> Composition {
        let text = self.composer.read(cx).value().to_string();
        let handles = g.summary.members.iter().map(|m| m.handle.as_str()).collect::<Vec<_>>();
        let mut mentions = model::mentions(&text, &handles, &g.last_recipients);
        if let Some((key, to)) = &self.manual
            && *key == mentions.leading
        {
            mentions.to.clone_from(to);
        }
        let mut refs = Vec::new();
        let mut missing = Vec::new();
        for handle in &mentions.references {
            if self.excluded.contains(handle) {
                continue;
            }
            let session = g
                .summary
                .members
                .iter()
                .find(|m| m.handle == *handle)
                .map(|m| m.session_id.as_str());
            let reply = g.messages.iter().rev().find(|m| {
                m.author == "member"
                    && m.session_id
                        .as_deref()
                        .map_or(m.handle.as_ref() == Some(handle), |id| Some(id) == session)
            });
            if let Some(m) = reply
                && m.reply_to
                    .as_ref()
                    .is_none_or(|id| g.messages.iter().any(|row| row.id == *id))
            {
                let r = json!({"kind":"reply","messageId":m.id});
                if !self.excluded.contains(&r.to_string()) {
                    refs.push(r);
                }
            } else {
                missing.push(handle.clone());
            }
        }
        for r in &self.extra {
            if !refs.contains(r) {
                refs.push(r.clone());
            }
        }
        Composition {
            text,
            mentions,
            refs,
            missing,
        }
    }

    fn completions(&self, cx: &App) -> Vec<(usize, String)> {
        if self.completion_hidden {
            return vec![];
        }
        let Some(g) = &self.group else {
            return vec![];
        };
        let value = self.composer.read(cx).value();
        let caret = self.composer.read(cx).cursor();
        let Some(prefix) = value.get(..caret) else {
            return vec![];
        };
        let Some(at) = prefix.rfind('@') else {
            return vec![];
        };
        if at > 0 && !value[..at].ends_with(char::is_whitespace) {
            return vec![];
        }
        let q = prefix[at + 1..].to_lowercase();
        std::iter::once("All")
            .chain(g.summary.members.iter().map(|m| m.handle.as_str()))
            .filter(|s| s.to_lowercase().starts_with(&q))
            .map(|s| (at, s.into()))
            .collect()
    }

    fn complete(&mut self, at: usize, h: &str, w: &mut Window, cx: &mut Context<Self>) {
        let value = self.composer.read(cx).value();
        let caret = self.composer.read(cx).cursor();
        let end = at + h.len() + 2;
        let next = format!("{}@{h} {}", &value[..at], &value[caret..]);
        self.composer.update(cx, |s, cx| {
            s.set_value(next, w, cx);
            s.set_selected_range(end..end, cx);
            s.focus_handle(cx).focus(w, cx);
        });
    }

    pub(super) fn complete_or_send(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let choices = self.completions(cx);
        if let Some((at, h)) = choices.get(self.completion_index.min(choices.len().saturating_sub(1))) {
            self.complete(*at, h, w, cx);
        } else {
            self.send(w, cx);
        }
    }

    fn send(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = &self.group else {
            return;
        };
        let composition = self.composition(g, cx);
        if !g.archived && composition.ready() {
            self.mutate(
                "group.send",
                json!({"text":composition.text,"to":composition.mentions.to,"references":composition.refs}),
                w,
                cx,
            );
        }
    }

    pub(super) fn quote(&mut self, reference: Value, to: Option<String>, w: &mut Window, cx: &mut Context<Self>) {
        let handoff = to.zip(self.group.as_ref()).map(|(handle, group)| (self.composition(group, cx).mentions.leading, handle));
        apply_quote(&mut self.extra, &mut self.manual, reference, handoff);
        self.handoff = None;
        self.composer.update(cx, |s, cx| s.focus_handle(cx).focus(w, cx));
        cx.notify();
    }

    fn attach(&mut self, cx: &mut Context<Self>) {
        let Some(input) = &self.attachment else {
            return;
        };
        let raw = input.read(cx).value().trim().replace('\\', "/");
        let reference = if raw.starts_with("https://") || raw.starts_with("http://") {
            json!({"kind":"url","url":raw})
        } else if let Some(path) = self.group.as_ref().and_then(|g| model::file_in_folder(&g.cwd, &raw)) {
            json!({"kind":"file","path":path})
        } else {
            self.issue = Some(
                tr(
                    self.store.read(cx).zh(),
                    "Enter a group-relative path or an HTTP(S) URL.",
                    "请输入群聊目录中的相对路径或 HTTP(S) 链接。",
                )
                .into(),
            );
            cx.notify();
            return;
        };
        if !self.extra.contains(&reference) {
            self.extra.push(reference);
        }
        self.attachment = None;
        cx.notify();
    }

    pub(super) fn compose(&self, g: &Group, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let zh = self.store.read(cx).zh();
        let active = !self.busy && !g.archived && self.store.read(cx).client().is_some();
        let c = self.composition(g, cx);
        let key = c.mentions.leading.clone();
        let to = c.mentions.to.clone();
        // Keep the recipients visible at the point of composition.
        let mut chips = line().flex_wrap().child(div().text_size(px(12.)).text_color(p.muted).child(tr(zh, "To", "发给")));
        for handle in &to {
            let remaining = to.iter().filter(|h| *h != handle).cloned().collect::<Vec<_>>();
            let key = key.clone();
            chips = chips.child(
                button(
                    format!("to-{handle}"),
                    format!("@{}", if handle == "all" { "All" } else { handle }),
                    p,
                    active,
                )
                .child(icon("x", 12., p.text))
                .min_w(px(66.)).rounded_full().justify_center().bg(p.bg).border_1().border_color(p.border)
                .when(active, |b| {
                    b.on_click(cx.listener(move |s, _, _, cx| {
                        s.manual = Some((key.clone(), remaining.clone()));
                        cx.notify();
                    }))
                }),
            );
        }
        let t: mac::Tokens = p.into();
        let recipient_menu_trigger = self.recipient_menu_trigger.clone();
        let mut recipient_menu = mac::menu(t)
            .id("group-recipient-menu")
            .accessibility_id("group-recipient-menu")
            .role(Role::Menu)
            .w(px(220.))
            .max_h(px(220.))
            .overflow_y_scroll()
            .track_focus(&self.recipient_menu_focus)
            .capture_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| {
                if event.keystroke.key == "escape" {
                    s.recipients = false;
                    s.recipient_trigger_focus.focus(w, cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_down_out(cx.listener({
                let trigger = recipient_menu_trigger.clone();
                move |s, event: &MouseDownEvent, _, cx| {
                    if !trigger.bounds().is_some_and(|bounds| bounds.contains(&event.position)) {
                        s.recipients = false;
                        cx.notify();
                    }
                }
            }));
        for handle in std::iter::once("all").chain(g.summary.members.iter().map(|m| m.handle.as_str())) {
            let mut next = to.iter().filter(|h| h.as_str() != "all").cloned().collect::<Vec<_>>();
            if handle == "all" {
                next = vec!["all".into()];
            } else if !next.iter().any(|h| h == handle) {
                next.push(handle.to_owned());
            }
            let key = key.clone();
            let selected = to.iter().any(|recipient| recipient == handle);
            let id = format!("pick-{handle}");
            recipient_menu = recipient_menu.child(
                mac::menu_item(id.clone(), format!("@{handle}"), t, false, false)
                    .accessibility_id(id)
                    .role(Role::MenuItemCheckBox)
                    .aria_toggled(if selected { Toggled::True } else { Toggled::False })
                    .child(mac::check(selected))
                    .child(format!("@{handle}"))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.manual = Some((key.clone(), next.clone()));
                        s.recipients = false;
                        s.recipient_trigger_focus.focus(w, cx);
                        cx.notify();
                    })),
            );
        }
        chips = chips.child(
            div()
                .child(
                    self.recipient_menu_trigger.track(mac::menu_trigger(
                    button("add-recipient", tr(zh, "Add recipient", "添加接收者"), p, active)
                        .min_w(px(104.)).rounded_full().justify_center().bg(p.fill_hover).border_1().border_color(p.border)
                        .track_focus(&self.recipient_trigger_focus)
                        .when(active, |b| {
                            b.on_click(cx.listener(|s, _, w, cx| {
                                s.recipients = !s.recipients;
                                if s.recipients {
                                    s.recipient_menu_focus.focus(w, cx);
                                }
                                cx.notify();
                            }))
                        }),
                    self.recipients,
                    )))
                .when_some((active && self.recipients).then(|| self.recipient_menu_trigger.bounds()).flatten(), |anchor, bounds| {
                    anchor.child(deferred(mac::menu_above(bounds, mac::MenuAlignment::Leading).child(recipient_menu)))
                }),
        );
        let keyboard_focus = window.last_input_was_keyboard()
            && self.composer.read(cx).focus_handle(cx).is_focused(window);
        let mut body = mac::composer(t, if g.archived { p.raised } else { p.composer }, keyboard_focus && !g.archived)
            .flex().flex_col().gap(px(8.))
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if s.attachment.as_ref().is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(w)) {
                    let composing = s
                        .attachment
                        .as_ref()
                        .is_some_and(|input| input.update(cx, |editor, cx| editor.marked_text_range(w, cx).is_some()));
                    if composing {
                        return;
                    }
                    match e.keystroke.key.as_str() {
                        "enter" => {
                            s.attach(cx);
                            if s.attachment.is_none() {
                                s.composer.read(cx).focus_handle(cx).focus(w, cx);
                            }
                        }
                        "escape" => {
                            s.attachment = None;
                            s.attachment_trigger_focus.focus(w, cx);
                            cx.notify();
                        }
                        _ => return,
                    }
                    w.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if !s.composer.read(cx).focus_handle(cx).is_focused(w) {
                    return;
                }
                let n = s.completions(cx).len();
                if n == 0 {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "up" => s.completion_index = (s.completion_index + n - 1) % n,
                    "down" => s.completion_index = (s.completion_index + 1) % n,
                    "escape" => s.completion_hidden = true,
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .when(active, |b| {
                b.on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                    let Some(g) = &s.group else {
                        return;
                    };
                    let mut added = Vec::new();
                    let mut skipped = Vec::new();
                    for path in paths.paths() {
                        let label = display_path(path);
                        if let Some(path) = model::file_in_folder(&g.cwd, &path.to_string_lossy()) {
                            let reference = json!({"kind":"file","path":path});
                            if !s.extra.contains(&reference) {
                                s.extra.push(reference);
                                added.push(label);
                            } else {
                                skipped.push(format!("{label} ({})", tr(s.store.read(cx).zh(), "already attached", "已附加")));
                            }
                        } else {
                            skipped.push(format!("{label} ({})", tr(s.store.read(cx).zh(), "outside the group folder", "不在群聊目录中")));
                        }
                    }
                    if !added.is_empty() || !skipped.is_empty() {
                        s.issue = Some(dropped_file_notice(&added, &skipped, s.store.read(cx).zh()));
                    }
                    cx.notify();
                }))
            })
            .flex_none()
            .w_full()
            .mb(px(16.))
            .mt(px(8.))
            .px(px(12.)).pt(px(10.)).pb(px(8.))
            .child(chips);
        let mut includes = line().flex_wrap();
        for (i, r) in c.refs.iter().enumerate() {
            let ref_label = r["path"]
                .as_str()
                .or(r["url"].as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    let msg = g.messages.iter().find(|m| r["messageId"] == m.id);
                    msg.and_then(|m| m.handle.as_ref())
                        .map(|h| format!("@{h} · {}", tr(zh, "reply", "回复")))
                        .unwrap_or_else(|| tr(zh, "Quoted message", "引用的消息").into())
                });
            let r = r.clone();
            includes = includes.child(
                button(format!("ref-{i}"), format!("{ref_label} ×"), p, active).on_click(cx.listener(move |s, _, _, cx| {
                    s.extra.retain(|other| *other != r);
                    s.excluded.insert(r.to_string());
                    cx.notify();
                })),
            );
        }
        if !c.refs.is_empty() {
            body = body.child(includes);
        }
        for h in &c.missing {
            let h = h.clone();
            body = body.child(
                line()
                    .child(format!("@{h} · {}", tr(zh, "Missing reply reference", "缺失回复引用")))
                    .when(g.has_more, |b| {
                        b.child(
                            button(format!("find-{h}"), tr(zh, "Find reply", "查找回复"), p, true).on_click(cx.listener({
                                let h = h.clone();
                                move |s, _, _, cx| {
                                    s.finding = Some(h.clone());
                                    s.refresh(true, cx);
                                }
                            })),
                        )
                    })
                    .child(
                        button(format!("omit-{h}"), tr(zh, "Remove", "移除"), p, true).on_click(cx.listener(
                            move |s, _, _, cx| {
                                s.excluded.insert(h.clone());
                                cx.notify();
                            },
                        )),
                    ),
            );
        }
        for h in &c.mentions.unknown {
            let h = h.clone();
            let add = active && g.summary.members.len() < 6;
            body = body.child(
                button(
                    format!("unknown-{h}"),
                    if zh {
                        format!("将 @{h} 加入群聊？")
                    } else {
                        format!("Add @{h} to the group?")
                    },
                    p,
                    add,
                )
                .when(add, |b| {
                    b.on_click(cx.listener(move |s, _, w, cx| s.open_add_members(Some(h.clone()), w, cx)))
                }),
            );
        }
        if active {
            let choices = self.completions(cx);
            if !choices.is_empty() {
                body = body.child(line().children(choices.into_iter().enumerate().map(|(i, (at, h))| {
                    button(format!("complete-{h}"), format!("@{h}"), p, true)
                        .when(i == self.completion_index, |b| b.bg(p.fill_selected))
                        .on_click(cx.listener(move |s, _, w, cx| s.complete(at, &h, w, cx)))
                })));
            }
        }
        if let Some(input) = self.attachment.as_ref().filter(|_| active) {
            body =
                body.child(line().child(div().flex_1().child(Input::new(input).accessibility_id("group-reference-path"))).child(
                    button("include", tr(zh, "Include", "附加"), p, true).on_click(cx.listener(|s, _, _, cx| s.attach(cx))),
                ));
        }
        let send = active && c.ready();
        let composer = body.child(
            Textarea::new(&self.composer)
                .accessibility_id("group-message")
                .aria_label(tr(zh, "Message the group", "发送群聊消息"))
                .appearance(false)
                .bordered(false)
                .px(px(0.)).text_size(px(13.5)).min_h(px(34.))
                .disabled(!active),
        )
        .child(
            line()
                .child(
                    mac::round_icon_button(
                        "attachment",
                        tr(zh, "Attach reference", "附加引用"),
                        t,
                        icon("plus", 14., p.muted),
                        mac::RoundButtonKind::Ghost,
                        mac::BUTTON_HEIGHT,
                    )
                        .accessibility_id("attachment")
                        .track_focus(&self.attachment_trigger_focus)
                        .disabled(!active)
                        .when(active, |b| {
                        b.on_click(cx.listener(move |s, _, w, cx| {
                            s.attachment = if s.attachment.is_some() {
                                None
                            } else {
                                let input = field("", tr(zh, "File path or URL", "文件路径或链接"), w, cx);
                                input.update(cx, |input, cx| input.focus_handle(cx).focus(w, cx));
                                Some(input)
                            };
                            cx.notify();
                        }))
                    }),
                )
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(if g.archived {
                            ""
                        } else if !c.text.trim().is_empty() && to.is_empty() {
                            tr(zh, "Choose at least one recipient.", "请至少选择一个接收者。")
                        } else if c.refs.len() > 8 {
                            tr(zh, "Include up to eight references.", "最多可附加八条引用。")
                        } else {
                            tr(
                                zh,
                                "Only recipients see this message and its references.",
                                "只有接收者能看到此消息及其引用。",
                            )
                        }),
                )
                .child(
                    mac::round_icon_button(
                        "send",
                        tr(zh, "Send", "发送"),
                        t,
                        icon("arrow-up", 14., p.on_accent),
                        mac::RoundButtonKind::Accent,
                        28.,
                    )
                        .accessibility_id("send")
                        .disabled(!send)
                        .when(send, |b| b.on_click(cx.listener(|s, _, w, cx| s.send(w, cx)))),
                ),
        );
        div().flex().flex_col().gap(px(8.))
            .when(g.archived, |section| section.child(
                mac::edge_fill(div(), mac::radius::BUTTON, 0., mac::Edge::All)
                    .id("group-archived-banner").accessibility_id("group-archived-banner")
                    .flex().items_center().gap(px(8.)).px(px(12.)).py(px(6.))
                    .bg(p.warning.opacity(if p.dark { 0.18 } else { 0.12 }))
                    .child(icon("circle-alert", 15., p.warning))
                    .child(div().flex_1().min_w_0().text_size(px(12.)).child(tr(zh, "This group is archived", "此群聊已归档")))
                    .child(mac::button("group-restore", tr(zh, "Restore group", "恢复群聊"), t, mac::ButtonKind::Primary)
                        .accessibility_id("group-restore")
                        .disabled(self.busy || self.store.read(cx).client().is_none())
                        .on_click(cx.listener(|s, _, window, cx| {
                            s.mutate("group.archive", json!({"archived": false}), window, cx);
                        }))),
            ))
            .child(composer.when(g.archived, |body| body.opacity(0.55)))
    }
}

/// Quoting only appends context. An explicit handoff also changes the recipient
/// for the current leading mentions. Both leave the editor and its caret alone.
fn apply_quote(
    references: &mut Vec<Value>,
    recipients: &mut Option<(Vec<String>, Vec<String>)>,
    reference: Value,
    handoff: Option<(Vec<String>, String)>,
) {
    if !references.contains(&reference) {
        references.push(reference);
    }
    if let Some((leading, handle)) = handoff {
        *recipients = Some((leading, vec![handle]));
    }
}

fn display_path(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn dropped_file_notice(added: &[String], skipped: &[String], zh: bool) -> String {
    let mut notice = Vec::new();
    if !added.is_empty() {
        notice.push(if zh {
            format!("已添加：{}。", added.join("、"))
        } else {
            format!("Added: {}.", added.join(", "))
        });
    }
    if !skipped.is_empty() {
        notice.push(if zh {
            format!("已跳过：{}。", skipped.join("、"))
        } else {
            format!("Skipped: {}.", skipped.join(", "))
        });
    }
    notice.join(" ")
}

#[cfg(test)]
mod tests {
    use super::{apply_quote, dropped_file_notice};
    use serde_json::json;

    #[test]
    fn quote_references_accumulate_without_duplicates() {
        let first = json!({"kind":"reply","messageId":"first"});
        let second = json!({"kind":"reply","messageId":"second"});
        let mut references = vec![first.clone()];
        let chosen = Some((vec!["all".to_owned()], vec!["pi".to_owned(), "codex".to_owned()]));
        let mut recipients = chosen.clone();
        apply_quote(&mut references, &mut recipients, second.clone(), None);
        apply_quote(&mut references, &mut recipients, first.clone(), None);
        assert_eq!(references, vec![first, second]);
        assert_eq!(recipients, chosen);
    }

    #[test]
    fn explicit_handoff_selects_the_named_member_even_for_an_existing_reference() {
        let quoted = json!({"kind":"reply","messageId":"first"});
        let mut references = vec![quoted.clone()];
        let mut recipients = None;
        apply_quote(&mut references, &mut recipients, quoted, Some((vec!["pi".into()], "codex".into())));
        assert_eq!(references.len(), 1);
        assert_eq!(recipients, Some((vec!["pi".into()], vec!["codex".into()])));
    }

    #[test]
    fn dropped_file_notice_names_added_and_skipped_files() {
        let text = dropped_file_notice(
            &["notes.md".into()],
            &["secret.md (outside the group folder)".into()],
            false,
        );
        assert_eq!(text, "Added: notes.md. Skipped: secret.md (outside the group folder).");
    }
}
