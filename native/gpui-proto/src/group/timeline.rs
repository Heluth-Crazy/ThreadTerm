use super::*;
use chrono::{DateTime, Local, Utc};
use threadterm_mac as mac;
use threadterm_client::protocol::Session;

fn status(state: &str, zh: bool, p: Palette) -> Div {
    let color = match state {
        "working" => p.running,
        "needs_user" => p.warning,
        "failed" => p.danger,
        _ => p.muted,
    };
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(6.))
        .rounded_full()
        .text_size(px(11.))
        .text_color(color)
        .bg(color.opacity(0.12))
        .child(div().size(px(6.)).rounded_full().bg(color))
        .child(state_label(state, zh).to_owned())
}

struct ReferencePresentation {
    label: String,
    tooltip: String,
}

fn byte_label(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.)
    }
}

fn reference_presentation(title: &str, zh: bool) -> ReferencePresentation {
    if !zh {
        return ReferencePresentation {
            label: title.into(),
            tooltip: title.into(),
        };
    }
    if title == "Earlier message" {
        return ReferencePresentation {
            label: "引用的消息".into(),
            tooltip: "引用的消息".into(),
        };
    }
    if title == "URL" {
        return ReferencePresentation {
            label: "网址".into(),
            tooltip: "网址".into(),
        };
    }
    if let Some(path) = title.strip_prefix("File ") {
        let title = format!("文件 {path}");
        return ReferencePresentation {
            label: title.clone(),
            tooltip: title,
        };
    }
    let Some((handle, topic)) = title
        .strip_prefix('@')
        .and_then(|title| title.split_once("'s reply (to: \""))
        .and_then(|(handle, topic)| topic.strip_suffix("\")").map(|topic| (handle, topic)))
    else {
        return ReferencePresentation {
            label: title.into(),
            tooltip: title.into(),
        };
    };
    if !(1..=24).contains(&handle.len())
        || !handle.bytes().all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || character == b'-')
    {
        return ReferencePresentation {
            label: title.into(),
            tooltip: title.into(),
        };
    }
    ReferencePresentation {
        label: format!("@{handle} 的回复"),
        tooltip: format!("@{handle} 的回复（回复：“{topic}”）"),
    }
}

fn reference_chip(id: impl Into<ElementId>, reference: &GroupReference, zh: bool, p: Palette) -> Stateful<Div> {
    let presentation = reference_presentation(&reference.title, zh);
    let tooltip = presentation.tooltip;
    mac::edge_fill(line().id(id), mac::radius::ROW, 0., mac::Edge::All)
        .px(px(8.))
        .h(px(20.))
        .min_w_0()
        .max_w_full()
        .bg(p.soft)
        .text_size(px(11.))
        .text_color(p.muted)
        .tooltip(move |window, cx| crate::tooltip(tooltip.clone(), window, cx))
        .child(icon("file", 12., p.muted))
        .child(div().min_w_0().truncate().child(presentation.label))
        .child(div().flex_none().child(format!("· {}", byte_label(reference.bytes))))
}

fn member_status<'a>(member: &'a GroupMember, session: Option<&Session>, messages: &'a [GroupMessage]) -> &'a str {
    let activity = session.and_then(|s| s.activity.as_ref()).map(|a| a.state.as_str());
    let unread = activity == Some("awaiting_input") && session.is_some_and(|s| s.status != "waiting");
    let states = || {
        messages
            .iter()
            .flat_map(|m| &m.deliveries)
            .filter(|d| d.session_id == member.session_id)
            .map(|d| d.state.as_str())
    };
    if matches!(activity, Some("awaiting_approval" | "awaiting_parent"))
        || !unread && (activity == Some("awaiting_input") || member.state == "needs_user")
        || states().any(|s| s == "needs_user")
    {
        return "needs_user";
    }
    if activity == Some("running") || member.state == "working" || states().any(|s| s == "working") {
        return "working";
    }
    if member.state == "queued" || states().any(|s| s == "queued") {
        return "queued";
    }
    if member.state == "failed" {
        return "failed";
    }
    states()
        .next_back()
        .filter(|s| matches!(*s, "failed" | "replied" | "stopped"))
        .unwrap_or("idle")
}

impl Room {
    pub(super) fn member_strip(&self, g: &Group, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let t: mac::Tokens = p.into();
        let store = self.store.read(cx);
        let zh = store.zh();
        let enabled = !self.busy && !g.archived && store.client().is_some();
        line()
            .gap(px(8.))
            .flex_wrap()
            .px(px(24.))
            .py(px(12.))
            .border_b_1()
            .border_color(p.border)
            .children(g.summary.members.iter().map(|m| {
                let state = member_status(m, store.session(&m.session_id), &g.messages);
                let id = m.session_id.clone();
                let member = m.clone();
                let shell = self.shell.clone();
                line()
                    .px(px(4.))
                    .flex_1().flex_basis(px(260.))
                    .max_w(px(300.))
                    .min_w(px(180.))
                    .h(px(36.))
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(8.))
                    .child(
                        line()
                            .flex_1().min_w_0().h(px(22.)).justify_center().rounded(px(6.)).border_1().border_color(p.border).bg(p.control)
                            .id(SharedString::from(format!("chat-{id}")))
                            .accessibility_id(format!("chat-{id}"))
                            .role(Role::Button)
                            .aria_label(format!("@{}", m.handle))
                            .focusable()
                            .tab_stop(true)
                            .cursor_pointer()
                            .child(div().size(px(16.)).relative().top(px(1.)).child(tile(&m.provider, 16., &p)))
                            .child(format!("@{}", m.handle))
                            .on_click(move |_, w, cx| {
                                let _ = shell.update(cx, |s, cx| s.open_session(id.clone(), w, cx));
                            }),
                    )
                    .child(status(state, zh, p).min_w(px(60.)).h(px(20.)).flex().items_center().justify_center())
                    .when(m.mode.as_deref() == Some("read_only"), |b| {
                        let read_only_note = match m.read_only.as_deref() {
                            Some("enforced") => tr(zh, "Read-only enforced", "已强制只读"),
                            _ => tr(zh, "Read-only by instruction", "按说明只读"),
                        };
                        b.child(
                            div()
                                .id(SharedString::from(format!("read-only-{}", m.session_id)))
                                .w(px(28.))
                                .h(px(20.))
                                .rounded_full()
                                .bg(p.soft)
                                .flex()
                                .items_center()
                                .justify_center()
                                .accessibility_id(format!("read-only-{}", m.session_id))
                                .role(Role::Image)
                                .aria_label(read_only_note)
                                .tooltip(move |window, cx| crate::tooltip(read_only_note, window, cx))
                                .child(icon("shield", 12., p.muted)),
                        )
                    })
                    .child(
                        mac::round_icon_button(
                            format!("edit-{}", m.session_id),
                            tr(zh, "More member actions", "更多成员操作"),
                            t,
                            icon("ellipsis", 14., p.muted),
                            mac::RoundButtonKind::Ghost,
                            26.,
                        )
                        .accessibility_id(format!("edit-{}", m.session_id))
                        .disabled(!enabled)
                        .when(enabled, |b| {
                            b.on_click(cx.listener(move |s, _, w, cx| {
                                s.edit(Some(member.clone()), String::new(), w, cx)
                            }))
                        }),
                    )
            }))
    }

    fn open_output(&mut self, path: String, w: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = &self.group else {
            return;
        };
        let Some(member) = g.summary.members.first() else {
            return;
        };
        let Some(client) = self.store.read(cx).client() else {
            return;
        };
        let read = client.call::<Value>("filesystem.resolve", json!({"sessionId": member.session_id, "path":path}));
        let shell = self.shell.clone();
        let tab = super::tab_key(&self.id);
        self.file_task = Some(cx.spawn_in(w, async move |this, cx| match read.await {
            Ok(file) => {
                if let Some(path) = file["path"].as_str() {
                    let _ = shell.update_in(cx, |s, w, cx| s.group_file(&tab, path.to_owned(), w, cx));
                }
            }
            Err(error) => {
                let _ = this.update(cx, |room, cx| {
                    room.issue = Some(error.to_string());
                    cx.notify();
                });
            }
        }));
    }

    fn file_chip(&self, id: String, path: &str, disabled: bool, cx: &Context<Self>) -> Button {
        let path = path.to_owned();
        button(id, path.clone(), self.p, !disabled).when(!disabled, |b| {
            b.on_click(cx.listener(move |s, _, w, cx| s.open_output(path.clone(), w, cx)))
        })
    }

    fn outputs(&self, m: &GroupMessage, o: &GroupOutputs, zh: bool, cx: &Context<Self>) -> Div {
        let p = self.p;
        let mut out = column().gap(px(4.));
        let mut links = line().flex_wrap();
        let details: Vec<(&str, &str)> = match &o.changed_details {
            Some(rows) => rows.iter().map(|r| (r.path.as_str(), r.status.as_str())).collect(),
            None => o.changed.iter().map(|s| (s.as_str(), "changed")).collect(),
        };
        for (i, path) in o.files.iter().enumerate() {
            links = links.child(self.file_chip(
                format!("file-{}-{i}", m.id),
                path,
                details.contains(&(path.as_str(), "deleted")),
                cx,
            ));
        }
        for (i, url) in o.urls.iter().enumerate() {
            let url = url.clone();
            let safe = url.starts_with("https://") || url.starts_with("http://");
            let shell = self.shell.clone();
            links = links.child(
                button(format!("url-{}-{i}", m.id), url.clone(), p, safe)
                    .when(safe, |b| b.on_click(move |_, window, cx| {
                        let _ = shell.update(cx, |shell, cx| shell.open_link(url.clone(), window, cx));
                    })),
            );
        }
        out = out.child(links);
        for (kind, rows) in [
            ("changed", details),
            ("possible", o.possibly_changed.iter().map(|s| (s.as_str(), "")).collect()),
        ] {
            if rows.is_empty() && !(kind == "changed" && o.changed_incomplete) {
                continue;
            }
            let id = format!("{kind}-{}", m.id);
            let label = if kind == "changed" {
                tr(zh, "Changed", "已更改")
            } else {
                tr(zh, "Possibly changed", "可能已更改")
            };
            out = out.child(
                button(id.clone(), format!("{label} ({}) ⌄", rows.len()), p, true).on_click(cx.listener({
                    let id = id.clone();
                    move |s, _, _, cx| {
                        if !s.expanded.remove(&id) {
                            s.expanded.insert(id.clone());
                        }
                        cx.notify();
                    }
                })),
            );
            if kind == "changed" && o.changed_incomplete {
                out = out.child(tr(zh, "Some changes may be missing", "可能缺少部分更改"));
            }
            if self.expanded.contains(&id) {
                for (i, (path, state)) in rows.iter().enumerate() {
                    out = out.child(
                        line()
                            .child(self.file_chip(format!("{id}-{i}"), path, kind == "possible" || *state == "deleted", cx))
                            .child(
                                match *state {
                                    "added" => tr(zh, "Added", "已添加"),
                                    "modified" => tr(zh, "Modified", "已修改"),
                                    "deleted" => tr(zh, "Deleted", "已删除"),
                                    "changed" => tr(zh, "Changed", "已更改"),
                                    value => value,
                                }
                                .to_owned(),
                            ),
                    );
                }
            }
        }
        out
    }

    pub(super) fn message(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(g) = &self.group else {
            return div().into_any_element();
        };
        let Some(m) = g.messages.get(index) else {
            return div().into_any_element();
        };
        let p = self.p;
        let store = self.store.read(cx);
        let zh = store.zh();
        let writable = !g.archived && !self.busy && store.client().is_some();
        let timestamp = DateTime::parse_from_rfc3339(&m.created_at)
            .ok()
            .map(|d| d.with_timezone(&Local).format("%H:%M").to_string())
            .unwrap_or_default();
        let action_group = SharedString::from(format!("group-message-{}", m.id));
        let newest_member = m.author == "member"
            && g.messages
                .iter()
                .rposition(|message| message.author == "member")
                == Some(index);
        let hide_actions = m.author == "user" || !newest_member;
        let mut wrap = column().w_full().py(px(8.)).group(action_group.clone());
        if m.author == "system" {
            return wrap
                .child(
                    line()
                        .p(px(8.))
                        .border_1()
                        .border_color(p.border)
                        .rounded(px(8.))
                        .child(icon("info", 14., p.muted))
                        .child(format!("{}  {}", tr(zh, "Group", "群聊"), model::system_message(&m.body, zh))),
                )
                .into_any_element();
        }
        let mut actions = line().id(SharedString::from(format!("message-actions-{}", m.id))).gap(px(4.)).when(hide_actions, |actions| {
            actions
                .focusable()
                .tab_stop(false)
                .opacity(0.)
                .in_focus(|actions| actions.opacity(1.))
                .group_hover(action_group, |actions| actions.opacity(1.))
        });
        let body = m.body.clone();
        let quote = json!({"kind":if m.author=="member"{"reply"}else{"message"},"messageId":m.id});
        let message_action = |id: String, label: &'static str, enabled: bool| {
            mac::button(id.clone(), label, p.into(), mac::ButtonKind::Ghost)
                .accessibility_id(id)
                .h(px(22.))
                .px(px(8.))
                .disabled(!enabled)
        };
        if let Some(id) = m.session_id.clone() {
            let shell = self.shell.clone();
            actions = actions.child(
                message_action(format!("open-{}", m.id), tr(zh, "Open chat", "打开对话"), true)
                    .child(icon("external-link", 12., p.muted))
                    .on_click(move |_, w, cx| {
                        let _ = shell.update(cx, |s, cx| s.open_session(id.clone(), w, cx));
                    }),
            );
        }
        if m.author == "member" {
            let id = m.id.clone();
            actions = actions.child(
                message_action(format!("handoff-{id}"), tr(zh, "Hand off to…", "交接给…"), writable)
                    .child(icon("chevron-down", 12., p.muted))
                    .when(writable, |b| {
                    b.on_click(cx.listener(move |s, _, _, cx| {
                        s.handoff = if s.handoff.as_ref() == Some(&id) {
                            None
                        } else {
                            Some(id.clone())
                        };
                        cx.notify();
                    }))
                }),
            );
        }
        actions = actions
            .child(
                message_action(format!("quote-{}", m.id), tr(zh, "Quote", "引用"), writable)
                    .when(writable, |b| {
                    b.on_click(cx.listener({
                        let quote = quote.clone();
                        move |s, _, w, cx| s.quote(quote.clone(), None, w, cx)
                    }))
                }),
            )
            .child(
                message_action(format!("copy-{}", m.id), tr(zh, "Copy", "复制"), true)
                    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(body.clone()))),
            );
        if m.author == "user" {
            wrap = wrap
                .items_end()
                .child(
                    div()
                        .px(px(16.))
                        .py(px(10.))
                        .max_w(relative(0.78))
                        .rounded(px(mac::radius::BUBBLE))
                        .bg(p.bubble)
                        .line_height(px(21.))
                        .child(m.body.clone()),
                )
                .child(
                    line()
                        .flex_wrap()
                        .child(timestamp)
                        .children(
                            m.deliveries
                                .iter()
                                .map(|d| line().child(format!("@{}", d.handle)).child(status(&d.state, zh, p))),
                        )
                        .children(m.references.iter().enumerate().map(|(reference_index, reference)| {
                            reference_chip(
                                format!("reference-{}-{reference_index}", m.id),
                                reference,
                                zh,
                                p,
                            )
                        }))
                        .child(actions),
                );
        } else {
            let state = match self.markdown.get(&m.id) {
                Some((body, state)) if *body == m.body => state.clone(),
                _ => {
                    let state = crate::chat::markdown_state(&m.body, cx);
                    self.markdown.insert(m.id.clone(), (m.body.clone(), state.clone()));
                    state
                }
            };
            let provider = g
                .summary
                .members
                .iter()
                .find(|row| Some(&row.session_id) == m.session_id.as_ref())
                .map(|m| m.provider.as_str())
                .unwrap_or("shell");
            let link_room = cx.weak_entity();
            let link_shell = self.shell.clone();
            let key = format!("reply-{}", m.id);
            let expanded = self.expanded.contains(&key);
            let overflow = self.overflowing.contains(&key);
            let room = cx.weak_entity();
            let measured = key.clone();
            let body = div()
                .overflow_hidden()
                .when(!expanded, |b| b.max_h(px(300.)))
                .on_children_prepainted(move |bounds, _, cx| {
                    let tall = bounds.first().is_some_and(|b| b.size.height > px(301.));
                    if tall != overflow {
                        let room = room.clone();
                        let key = measured.clone();
                        cx.defer(move |cx| {
                            let _ = room.update(cx, |s, cx| {
                                if tall {
                                    s.overflowing.insert(key);
                                } else {
                                    s.overflowing.remove(&key);
                                }
                                cx.notify();
                            });
                        });
                    }
                });
            let mut card = column()
                .px(px(16.))
                .py(px(14.))
                .border_1()
                .border_color(p.border)
                .rounded(px(mac::radius::TAB))
                .bg(p.raised)
                .child(
                    line()
                        .flex_wrap()
                        .child(tile(provider, 16., &p))
                        .child(format!("@{}", m.handle.as_deref().unwrap_or("")))
                        .child(status("replied", zh, p))
                        .child(div().flex_1())
                        .child(actions)
                        .child(timestamp),
                )
                .child(
                    body.child(
                        TextView::new(&state)
                            .selectable(true)
                            .image_source(|_| ImageSource::Custom(std::sync::Arc::new(|_, _| None)))
                            .on_link_click(move |href, _, w, cx| {
                                if href.starts_with("https://") || href.starts_with("http://") {
                                    let _ = link_shell.update(cx, |s, cx| s.open_link(href.to_string(), w, cx));
                                } else if model::relative_file(href) {
                                    let _ = link_room.update(cx, |s, cx| s.open_output(href.to_string(), w, cx));
                                }
                            })
                            .code_block_actions(|_, _, _| div()),
                    ),
                );
            if !m.references.is_empty() {
                card = card.child(
                    line()
                        .flex_wrap()
                        .children(m.references.iter().enumerate().map(|(reference_index, reference)| {
                            reference_chip(
                                format!("reference-{}-{reference_index}", m.id),
                                reference,
                                zh,
                                p,
                            )
                        })),
                );
            }
            if overflow || expanded {
                card = card.child(
                    line().child(
                        button(
                            key.clone(),
                            if expanded {
                                tr(zh, "Show less", "收起")
                            } else {
                                tr(zh, "Show more", "展开")
                            },
                            p,
                            true,
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if !s.expanded.remove(&key) {
                                s.expanded.insert(key.clone());
                            }
                            s.list.remeasure_items(index..index + 1);
                            cx.notify();
                        })),
                    ),
                );
            }
            if let Some(outputs) = &m.outputs {
                card = card.child(self.outputs(m, outputs, zh, cx));
            }
            let mut choices = Vec::new();
            if self.handoff.as_ref() == Some(&m.id) {
                choices.extend(g.summary.members.iter().map(|m| (m.handle.clone(), format!("@{}", m.handle))));
            } else {
                for s in &m.suggestions {
                    if !choices.iter().any(|(h, _)| *h == s.handle) {
                        choices.push((
                            s.handle.clone(),
                            format!("{} @{}", tr(zh, "Suggested next:", "建议下一步："), s.handle),
                        ));
                    }
                }
            }
            if !choices.is_empty() {
                card = card.child(line().flex_wrap().children(choices.into_iter().map(|(h, label)| {
                    let quote = quote.clone();
                    button(format!("route-{}-{h}", m.id), label, p, writable).when(writable, |b| {
                        b.on_click(cx.listener(move |s, _, w, cx| s.quote(quote.clone(), Some(h.clone()), w, cx)))
                    })
                })));
            }
            wrap = wrap.child(card);
        }
        for d in m.deliveries.iter().filter(|d| d.state != "replied") {
            let id = d.session_id.clone();
            let shell = self.shell.clone();
            let mut row = line()
                .flex_wrap()
                .child(format!("@{}", d.handle))
                .child(status(&d.state, zh, p));
            if let Some(error) = &d.error {
                row = row.child(model::issue_text(error, zh).to_owned());
            }
            if d.state == "working"
                && let Some(start) = d.started_at.as_ref().and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            {
                row = row.child(crate::turns::duration(
                    (Utc::now() - start.with_timezone(&Utc)).num_milliseconds().max(0) as f64,
                    zh,
                ));
            }
            row = row.child(div().flex_1()).child(
                button(
                    format!("delivery-{}-{id}", m.id),
                    if d.state == "needs_user" {
                        tr(zh, "Respond in Chat", "在对话中处理")
                    } else {
                        tr(zh, "Open chat", "打开对话")
                    },
                    p,
                    true,
                )
                .on_click(move |_, w, cx| {
                    let _ = shell.update(cx, |s, cx| s.open_session(id.clone(), w, cx));
                }),
            );
            let retry = matches!(d.state.as_str(), "failed" | "stopped");
            if retry || matches!(d.state.as_str(), "working" | "queued") {
                let payload = json!({"messageId":m.id,"handle":d.handle});
                let enabled = !self.busy && (!retry || !g.archived);
                row = row.child(
                    button(
                        format!("action-{}-{}", m.id, d.session_id),
                        if retry {
                            tr(zh, "Resend", "重新发送")
                        } else {
                            tr(zh, "Stop", "停止")
                        },
                        p,
                        enabled,
                    )
                    .when(enabled, |b| {
                        b.on_click(cx.listener(move |s, _, w, cx| {
                            s.mutate(if retry { "group.resend" } else { "group.stop" }, payload.clone(), w, cx)
                        }))
                    }),
                );
            }
            wrap = wrap.child(row);
        }
        wrap.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{byte_label, reference_presentation};

    #[test]
    fn localizes_only_runtime_generated_reference_titles() {
        assert_eq!(
            reference_presentation("@codex's reply (to: \"Review the diff\")", true).label,
            "@codex 的回复"
        );
        assert_eq!(
            reference_presentation("@codex's reply (to: \"Review the diff\")", true).tooltip,
            "@codex 的回复（回复：“Review the diff”）"
        );
        assert_eq!(reference_presentation("Earlier message", true).label, "引用的消息");
        assert_eq!(reference_presentation("File report.md", true).label, "文件 report.md");
        assert_eq!(reference_presentation("URL", true).label, "网址");
        assert_eq!(
            reference_presentation("File alice's reply (to: \"draft\")", true).label,
            "文件 alice's reply (to: \"draft\")"
        );
        assert_eq!(byte_label(1023), "1023 B");
        assert_eq!(byte_label(1024), "1.0 KB");
    }
}
