use super::*;
use crate::pages::{card, labels, row, section, switch};
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder as _;

pub(super) fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex_none()
        .rounded(px(6.))
        .bg(p.control)
        .px(px(10.))
        .py(px(4.))
        .text_size(px(12.))
        .text_color(p.text)
        .cursor_pointer()
        .hover(move |s| s.bg(p.fill_hover))
        .child(label.into())
}
pub(super) fn state(link: &Link, zh: bool) -> &'static str {
    match link {
        Link::Connected => {
            if zh {
                "已连接"
            } else {
                "Connected"
            }
        }
        Link::Failed { reason, .. } if reason.contains("pin-mismatch") => {
            if zh {
                "需重新配对"
            } else {
                "Pair again"
            }
        }
        Link::Failed { reason, .. } if reason.contains("contract") || reason.contains("alpn") => {
            if zh {
                "版本不一致"
            } else {
                "Version mismatch"
            }
        }
        Link::Failed { .. } => {
            if zh {
                "未连接"
            } else {
                "Disconnected"
            }
        }
        _ => {
            if zh {
                "连接中"
            } else {
                "Connecting"
            }
        }
    }
}
impl Render for Computers {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.store.read(cx).zh();
        let t = |en, cn| if zh { cn } else { en };
        let enabled = self.enabled;
        let ready = !self.busy && !self.status.is_null();
        let tailscale = self.status["tailscaleOnly"] == true;
        let across = self.status["irohEnabled"] == true && !tailscale;
        let block = || div().flex_none().flex().flex_col().gap(px(8.)).p(px(14.));
        let hint = |s: &str| {
            div()
                .text_size(px(12.))
                .text_color(p.muted)
                .child(s.to_owned())
        };
        let mut content = div()
            .w_full()
            .max_w(px(668.))
            .px(px(16.))
            .py(px(24.))
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child(t("Computers", "电脑")),
            )
            .child(section(t("Preview", "预览"), p))
            .child(
                card(p).child(
                    row(p)
                        .id("machine-preview-setting")
                        .cursor_pointer()
                        .on_click(cx.listener(move |s, _, _, cx| s.set_enabled(!enabled, cx)))
                        .child(labels(
                            t("Enable Computers preview", "启用电脑连接预览"),
                            Some(t(
                                "Connect to another ThreadTerm computer, or let it use this PC.",
                                "从这里使用另一台装有 ThreadTerm 的电脑，或让它使用本机。",
                            )),
                            p,
                        ))
                        .child(switch("machine-gate", enabled, p)),
                ),
            );
        if enabled {
            let policy = row(p)
                .child(labels(
                    t(
                        "Only accept devices on my Tailscale network",
                        "仅接受我的 Tailscale 网络中的设备",
                    ),
                    Some(t(
                        "Applies to computers and phones.",
                        "同时适用于电脑和手机。",
                    )),
                    p,
                ))
                .child(switch("tailscale", tailscale, p).when(ready, |button| {
                    button.on_click(cx.listener(move |s, _, _, cx| {
                        s.command(
                            "device.tailscaleOnly.set",
                            json!({"enabled": !tailscale, "operationId": operation_id()}),
                            cx,
                        );
                    }))
                }));
            let across_hint = if tailscale {
                t(
                    "Turn off Tailscale-only to enable this.",
                    "请先关闭仅接受 Tailscale 设备。",
                )
            } else {
                t(
                    "Pair again after enabling cross-network connections.",
                    "开启跨网络连接后请重新配对。",
                )
            };
            let cross_network = row(p)
                .child(labels(t("Connect across networks", "跨网络连接"), Some(across_hint), p))
                .child(switch("across", across, p)
                    .when(tailscale, |button| button.opacity(0.45))
                    .when(!tailscale && ready, |button| button.on_click(cx.listener(move |s, _, _, cx| {
                        s.command("device.iroh.set", json!({
                            "enabled": !across, "relayUrl": s.status["irohRelayUrl"], "operationId": operation_id()
                        }), cx);
                    }))));
            let mut network = card(p).child(policy).child(cross_network);
            if across {
                let save = button("save-relay", t("Save relay", "保存中继"), p)
                    .on_click(cx.listener(|s, _, _, cx| {
                        let relay = s.relay.read(cx).value().trim().to_owned();
                        s.command("device.iroh.set", json!({
                            "enabled": true, "relayUrl": (!relay.is_empty()).then_some(relay), "operationId": operation_id()
                        }), cx);
                    }));
                network = network.child(
                    block()
                        .child(hint(t(
                            "Custom relay (empty uses public relays)",
                            "自建中继地址（留空则使用公共中继）",
                        )))
                        .child(Input::new(&self.relay))
                        .child(save),
                );
                if let Some(err) = self.status["irohError"].as_str() {
                    network = network.child(hint(err));
                }
            }
            if let Some(error) = self.status["identityError"].as_str() {
                let reset = if self.confirm_reset {
                    button("confirm-reset", t("Confirm reset", "确认重置"), p).on_click(
                        cx.listener(|s, _, _, cx| {
                            s.confirm_reset = false;
                            s.command(
                                "device.identity.reset",
                                json!({"operationId":operation_id()}),
                                cx,
                            );
                        }),
                    )
                } else {
                    button(
                        "reset-identity",
                        t("Reset remote identity", "重置远程身份"),
                        p,
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.confirm_reset = true;
                        cx.notify();
                    }))
                };
                network = network.child(block().child(hint(error))
                    .child(hint(t("Resetting creates a new certificate and key. Every paired device must pair again.",
                                  "重置将生成新的证书和密钥。所有已配对设备都需要重新配对。")))
                    .child(reset).when(self.confirm_reset,|r|r.child(button("cancel-reset",t("Cancel","取消"),p)
                        .on_click(cx.listener(|s,_,_,cx|{s.confirm_reset=false;cx.notify();})))));
            } else if let Some(error) = self.status["error"].as_str() {
                network = network.child(block().child(hint(error)));
            }
            content = content.child(network).child(section(
                t("Let another computer connect", "让另一台电脑连接"),
                p,
            ));
            let offer_hint = t(
                "A paired computer can use this PC as you. Share the offer only with a computer you trust.",
                "已配对电脑可以以你的身份使用本机的全部功能。请仅向你信任的电脑分享配对信息。",
            );
            let create = button("create-offer", t("Create pairing offer", "创建配对信息"), p)
                .on_click(cx.listener(|s, _, _, cx| s.create_offer(cx)));
            let mut host = card(p).child(
                row(p)
                    .child(labels(t("Pairing offer", "配对信息"), Some(offer_hint), p))
                    .child(create),
            );
            if let Some(o) = &self.offer {
                let active = o.expires > chrono::Local::now();
                let text = o.payload.clone();
                host = host.child(
                    row(p)
                        .when(active, |r| r.child(img(o.qr.clone()).size(px(172.))))
                        .child(
                            block()
                                .flex_1()
                                .min_w_0()
                                .child(hint(t("Check code", "核对码")))
                                .child(
                                    div()
                                        .font_family(crate::MONO_FONT)
                                        .text_size(px(18.))
                                        .child(o.code.clone()),
                                )
                                .child(hint(&if active {
                                    format!(
                                        "{} {}",
                                        t("Expires", "到期时间"),
                                        o.expires.format("%H:%M:%S")
                                    )
                                } else {
                                    t("Expired — create a new offer", "已过期，请重新创建").into()
                                }))
                                .when(active, |r| {
                                    r.child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.))
                                            .text_color(p.muted)
                                            .child(text.clone()),
                                    )
                                    .child(
                                        button("copy-offer", t("Copy offer", "复制配对信息"), p)
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    text.clone(),
                                                ));
                                                s.notice = Some(
                                                    t_static(zh, "Copied.", "已复制。").into(),
                                                );
                                                cx.notify();
                                            })),
                                    )
                                }),
                        ),
                );
            }
            for d in &self.devices {
                let Some(id) = d["id"].as_str().map(str::to_owned) else {
                    continue;
                };
                let revoked = !d["revokedAt"].is_null();
                let detail = format!(
                    "{} · {}",
                    t("Last used", "上次访问"),
                    d["lastSeenAt"].as_str().unwrap_or(t("Never", "尚未使用"))
                );
                host = host.child(
                    row(p)
                        .child(labels(
                            d["name"].as_str().unwrap_or_default(),
                            Some(&detail),
                            p,
                        ))
                        .child(
                            button(
                                format!("revoke-{id}"),
                                if revoked {
                                    t("Removed", "已移除")
                                } else {
                                    t("Remove", "移除")
                                },
                                p,
                            )
                            .when(!revoked, |b| {
                                b.on_click(cx.listener(move |s, _, _, cx| {
                                    s.command(
                                        "device.revoke",
                                        json!({"deviceId":id,"operationId":operation_id()}),
                                        cx,
                                    );
                                }))
                            }),
                        ),
                );
            }
            content = content
                .child(host)
                .child(section(t("Add a computer", "添加电脑"), p));
            let mut add = block()
                .child(hint(t(
                    "Paste pairing text from the other computer",
                    "粘贴另一台电脑的配对文本",
                )))
                .child(Input::new(&self.text))
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .child(hint(t("Name", "名称")))
                                .child(Input::new(&self.name)),
                        )
                        .child(
                            div()
                                .w(px(124.))
                                .child(hint(t("Color", "颜色")))
                                .child(Input::new(&self.color)),
                        ),
                );
            if let Some(check) = &self.checked {
                add = add
                    .child(hint(t(
                        "Compare this code on both computers before adding",
                        "添加前，请核对两台电脑上的核对码",
                    )))
                    .child(
                        div()
                            .font_family(crate::MONO_FONT)
                            .text_size(px(18.))
                            .child(check.code.clone()),
                    )
                    .child(hint(&check.address))
                    .child(
                        button(
                            "confirm",
                            t("Codes match — Add computer", "核对码一致，添加电脑"),
                            p,
                        )
                        .on_click(cx.listener(|s, _, _, cx| s.confirm(cx))),
                    );
            } else {
                add = add.child(
                    button("check", t("Check computer", "检查电脑"), p)
                        .on_click(cx.listener(|s, _, _, cx| s.check(cx))),
                );
            }
            let mut computers = card(p).child(add);
            for m in self.entries() {
                let id = m.id.clone();
                let remove = id.clone();
                let label = self
                    .watches
                    .get(&id)
                    .map(|w| state(&w.store.read(cx).link, zh));
                computers = computers.child(
                    row(p)
                        .child(div().rounded_full().size(px(9.)).bg(m.tint()))
                        .child(labels(&m.name, label, p))
                        .child(button(format!("open-{id}"), t("Open", "打开"), p).on_click(
                            cx.listener(move |s, _, _, cx| s.show(&id, Action::Open, cx)),
                        ))
                        .child(
                            button(format!("remove-{remove}"), t("Remove", "移除"), p)
                                .on_click(cx.listener(move |s, _, _, cx| s.remove(&remove, cx))),
                        ),
                );
            }
            content = content.child(computers);
        }
        content = content
            .when(self.busy, |v| v.child(hint(t("Working…", "正在处理…"))))
            .when_some(self.issue.clone(), |v, e| {
                v.child(div().text_color(rgb(0xf06565)).child(e))
            })
            .when_some(self.notice.clone(), |v, s| v.child(hint(&s)));
        div()
            .id("computers-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(div().w_full().flex().justify_center().child(content))
    }
}
fn t_static(zh: bool, en: &'static str, cn: &'static str) -> &'static str {
    if zh { cn } else { en }
}
