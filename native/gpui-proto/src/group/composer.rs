use super::*;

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
        self.extra = vec![reference];
        self.excluded.clear();
        self.handoff = None;
        let text = to.map(|h| format!("@{h} ")).unwrap_or_default();
        self.manual = None;
        self.composer.update(cx, |s, cx| {
            s.set_value(text, w, cx);
            s.focus_handle(cx).focus(w, cx);
        });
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

    pub(super) fn compose(&self, g: &Group, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let zh = self.store.read(cx).zh();
        let active = !self.busy && !g.archived && self.store.read(cx).client().is_some();
        let c = self.composition(g, cx);
        let key = c.mentions.leading.clone();
        let to = c.mentions.to.clone();
        let mut chips = line().flex_wrap().child(tr(zh, "To:", "发送给："));
        for handle in &to {
            let remaining = to.iter().filter(|h| *h != handle).cloned().collect::<Vec<_>>();
            let key = key.clone();
            chips = chips.child(
                button(
                    format!("to-{handle}"),
                    format!("@{} ×", if handle == "all" { "All" } else { handle }),
                    p,
                    active,
                )
                .when(active, |b| {
                    b.on_click(cx.listener(move |s, _, _, cx| {
                        s.manual = Some((key.clone(), remaining.clone()));
                        cx.notify();
                    }))
                }),
            );
        }
        chips = chips.child(
            button("add-recipient", tr(zh, "Add recipient ⌄", "添加接收者 ⌄"), p, active).when(active, |b| {
                b.on_click(cx.listener(|s, _, _, cx| {
                    s.recipients = !s.recipients;
                    cx.notify();
                }))
            }),
        );
        if self.recipients {
            for handle in std::iter::once("all").chain(g.summary.members.iter().map(|m| m.handle.as_str())) {
                let mut next = to.iter().filter(|h| h.as_str() != "all").cloned().collect::<Vec<_>>();
                if handle == "all" {
                    next = vec!["all".into()];
                } else if !next.iter().any(|h| h == handle) {
                    next.push(handle.to_owned());
                }
                let key = key.clone();
                chips = chips.child(
                    button(format!("pick-{handle}"), format!("@{handle}"), p, true).on_click(cx.listener(move |s, _, _, cx| {
                        s.manual = Some((key.clone(), next.clone()));
                        s.recipients = false;
                        cx.notify();
                    })),
                );
            }
        }
        let mut body = column()
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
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
                    let mut added = false;
                    for path in paths.paths() {
                        if let Some(path) = model::file_in_folder(&g.cwd, &path.to_string_lossy()) {
                            let reference = json!({"kind":"file","path":path});
                            if !s.extra.contains(&reference) {
                                s.extra.push(reference);
                            }
                            added = true;
                        }
                    }
                    if !added {
                        s.issue = Some(
                            tr(
                                s.store.read(cx).zh(),
                                "Choose a file inside the group folder.",
                                "请选择群聊目录中的文件。",
                            )
                            .into(),
                        );
                    }
                    cx.notify();
                }))
            })
            .flex_none()
            .w_full()
            .mb(px(14.))
            .mt(px(8.))
            .p(px(10.))
            .border_1()
            .border_color(p.border)
            .rounded(px(12.))
            .bg(p.composer)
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
                    b.on_click(cx.listener(move |s, _, w, cx| s.edit(None, h.clone(), w, cx)))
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
        if let Some(input) = &self.attachment {
            body =
                body.child(line().child(div().flex_1().child(Input::new(input))).child(
                    button("include", tr(zh, "Include", "附加"), p, true).on_click(cx.listener(|s, _, _, cx| s.attach(cx))),
                ));
        }
        let send = active && c.ready();
        body.child(
            Textarea::new(&self.composer)
                .accessibility_id("group-message")
                .aria_label(tr(zh, "Message the group", "给群聊发送消息"))
                .appearance(false)
                .bordered(false)
                .text_size(px(13.5))
                .disabled(!active),
        )
        .child(
            line()
                .child(
                    button("attachment", tr(zh, "＋ Attach", "＋ 附加"), p, active).when(active, |b| {
                        b.on_click(cx.listener(move |s, _, w, cx| {
                            s.attachment = if s.attachment.is_some() {
                                None
                            } else {
                                Some(field("", tr(zh, "File path or URL", "文件路径或链接"), w, cx))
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
                            tr(zh, "This group is archived.", "此群聊已归档。")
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
                    button("send", tr(zh, "Send ↑", "发送 ↑"), p, send)
                        .bg(p.primary)
                        .text_color(gpui_kit::white())
                        .when(send, |b| b.on_click(cx.listener(|s, _, w, cx| s.send(w, cx)))),
                ),
        )
    }
}
