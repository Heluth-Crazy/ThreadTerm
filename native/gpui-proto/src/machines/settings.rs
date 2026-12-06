use super::*;
use crate::pages::{labels, row, section};
use crate::settings::widgets::{card as settings_card, divider, toggle};
fn card(p: Palette) -> Div { settings_card(p).gap(px(8.)) }
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder as _;
use threadterm_mac as mac;

pub(super) fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    p: Palette,
) -> Stateful<Div> {
    let id = id.into();
    mac::style_button(div().id(id.clone()), p.into(), mac::ButtonKind::Default)
        .accessibility_id(id.to_string()).role(Role::Button)
        .flex_none()
        .rounded(px(6.))
        .px(px(10.))
        .py(px(4.))
        .text_size(px(12.))
        .text_color(p.text)
        .cursor_pointer()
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.store.read(cx).zh();
        let t = |en, cn| if zh { cn } else { en };
        let enabled = self.enabled;
        let ready = !self.busy && !self.status.is_null();
        let tailscale = self.status["tailscaleOnly"] == true;
        let across = self.status["irohEnabled"] == true && !tailscale;
        let local_scope = t(
            "Applies to this computer and devices paired from it.",
            "作用于本机及由本机配对的设备。",
        );
        // Blocks sit inside cards, which give the padding (a padding here indented them 14 px past the rows).
        let block = || div().flex_none().flex().flex_col().gap(px(8.));
        let hint = |s: &str| {
            div()
                .text_size(px(12.))
                .text_color(p.muted)
                .child(s.to_owned())
        };
        let mut content = div()
            .w_full()
            .flex().flex_col().gap(px(12.))
            .child(
                card(p)
                    .child(div().flex().items_center().gap(px(6.)).font_weight(FontWeight::SEMIBOLD).text_size(px(14.)).child(t("Computers","电脑"))
                        .child(div().rounded(px(4.)).bg(p.soft).px(px(5.)).text_size(px(11.)).text_color(p.muted).child(t("Preview","预览"))))
                    .child(div().flex().items_center().justify_between().child(labels(t("Enable Computers preview","启用电脑连接预览"), Some(local_scope), p)).child(toggle("machine-preview-setting",t("Enable Computers preview","启用电脑连接预览"),enabled,p)
                        .on_click(cx.listener(move|s,_,_,cx|s.set_enabled(!enabled,cx)))))
                    .when(!enabled,|v|v.child(hint(t("Use this PC from another ThreadTerm computer, or use another computer from here.","让另一台装有 ThreadTerm 的电脑使用本机，或从这里使用另一台电脑。"))))
            );
        if enabled {
            let policy = row(p)
                .px_0()
                .child(labels(
                    t(
                        "Only accept devices on my Tailscale network",
                        "仅接受我的 Tailscale 网络中的设备",
                    ),
                    Some(local_scope),
                    p,
                ))
                .child(toggle("machine-tailscale",t("Only accept devices on my Tailscale network","仅接受我的 Tailscale 网络中的设备"),tailscale,p).when(ready, |button| {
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
                .px_0()
                .child(labels(
                    t("Connect across networks", "跨网络连接"),
                    Some(&format!("{local_scope} {across_hint}")),
                    p,
                ))
                .child(toggle("machine-across",t("Cross-network connections","跨网络连接"),across,p)
                    .when(tailscale, |button| button.opacity(0.45))
                    .when(!tailscale && ready, |button| button.on_click(cx.listener(move |s, _, _, cx| {
                        s.command("device.iroh.set", json!({
                            "enabled": !across, "relayUrl": s.status["irohRelayUrl"], "operationId": operation_id()
                        }), cx);
                    }))));
            let mut network = card(p).child(policy).child(divider(p)).child(cross_network);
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
                        .child(mac::inline_control(Input::new(&self.relay)))
                        .child(save),
                );
                if let Some(err) = self.status["irohError"].as_str() {
                    // A one-line summary; the raw text under 技术细节 + 复制 (standard §5).
                    network = network
                        .child(hint(t("Connecting across networks did not start.", "跨网络连接没有启动。")))
                        .child(mac::technical_details_keyed("machine-iroh-technical", err.to_owned(), zh, p.into(), window, cx));
                }
            }
            if let Some(error) = self.status["identityError"].as_str() {
                let reset = if self.confirm_reset {
                    // The destructive step is filled red (standard §2); Esc or 取消 leave it without acting (§6).
                    mac::style_button(
                        div().id("confirm-reset").accessibility_id("confirm-reset").role(Role::Button).tab_stop(true),
                        p.into(),
                        mac::ButtonKind::Destructive,
                    )
                    .child(t("Confirm reset", "确认重置"))
                    .on_click(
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
                network = network.child(block()
                    .child(hint(t("The remote identity cannot be used.", "远程身份不可用。")))
                    .child(mac::technical_details_keyed("machine-identity-technical", error.to_owned(), zh, p.into(), window, cx))
                    .child(hint(t("Resetting creates a new certificate and key. Every paired device must pair again.",
                                  "重置将生成新的证书和密钥。所有已配对设备都需要重新配对。")))
                    .child(reset).when(self.confirm_reset,|r|r.child(button("cancel-reset",t("Cancel","取消"),p)
                        .on_click(cx.listener(|s,_,_,cx|{s.confirm_reset=false;cx.notify();})))));
            } else if let Some(error) = self.status["error"].as_str() {
                network = network.child(block()
                    .child(hint(t("The connection status could not be read.", "无法读取连接状态。")))
                    .child(mac::technical_details_keyed("machine-status-technical", error.to_owned(), zh, p.into(), window, cx)));
            }
            content = content.child(network).child(section(
                t("Let another computer connect", "让另一台电脑连接"),
                p,
            ));
            let offer_hint = t(
                "A paired computer can use this PC as you. Share the offer only with a computer you trust.",
                "配对的电脑可以用你的身份使用本机全部功能，请只与可信的电脑分享。",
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
                host = host.child(divider(p)).child(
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
                                            .line_height(px(16.))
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
                // A readable local time, not the stored RFC 3339 string.
                let seen = d["lastSeenAt"].as_str().map(|at| {
                    chrono::DateTime::parse_from_rfc3339(at)
                        .map(|at| {
                            at.with_timezone(&chrono::Local)
                                .format("%Y-%m-%d %H:%M")
                                .to_string()
                        })
                        .unwrap_or_else(|_| at.to_owned())
                });
                let detail = format!(
                    "{} · {}",
                    t("Last used", "上次访问"),
                    seen.as_deref().unwrap_or(t("Never", "尚未使用"))
                );
                host = host.child(divider(p)).child(
                    row(p)
                        .child(labels(
                            d["name"].as_str().unwrap_or_default(),
                            Some(&detail),
                            p,
                        ))
                        // A removed device states it; only a live one offers the action.
                        .when(revoked, |r| r.child(hint(t("Removed", "已移除"))))
                        .when(!revoked, |r| {
                            r.child(button(format!("revoke-{id}"), t("Remove", "移除"), p).on_click(
                                cx.listener(move |s, _, _, cx| {
                                    s.command(
                                        "device.revoke",
                                        json!({"deviceId":id,"operationId":operation_id()}),
                                        cx,
                                    );
                                }),
                            ))
                        }),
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
                .child(mac::inline_control(Input::new(&self.text)).accessibility_id("machine-pairing-text"))
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .child(hint(t("Name", "名称")))
                                .child(mac::inline_control(Input::new(&self.name))),
                        )
                        .child(
                            div()
                                .w(px(124.))
                                .child(hint(t("Color", "颜色")))
                                .child(mac::inline_control(Input::new(&self.color))),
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
            }
            if let Some(details) = &self.pairing_issue {
                add = add.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(6.))
                        .child(div().text_color(p.danger).child(t(
                            "Paste the full pairing text from ThreadTerm on the other computer, then check again.",
                            "请粘贴另一台电脑上 ThreadTerm 生成的完整配对文本，再检查一次。",
                        )))
                        .child(mac::technical_details(
                            "machine-pairing-details",
                            details.clone(),
                            self.pairing_details,
                            zh,
                            p.into(),
                            None,
                            cx,
                            cx.listener(|s, _, _, cx| {
                                s.pairing_details = !s.pairing_details;
                                cx.notify();
                            }),
                        )),
                );
            }
            if self.checked.is_none() {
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
                computers = computers.child(divider(p)).child(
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
                v.child(div().text_color(p.danger).child(t("That did not finish.", "没有完成。")))
                    .child(mac::technical_details_keyed("machine-issue-technical", e, zh, p.into(), window, cx))
            })
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && s.confirm_reset {
                    s.confirm_reset = false;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .when_some(self.notice.clone(), |v, s| v.child(hint(&s)));
        content
    }
}
fn t_static(zh: bool, en: &'static str, cn: &'static str) -> &'static str {
    if zh { cn } else { en }
}
