use super::*;
fn local_time(value: &Value, zh: bool) -> String {
    value
        .as_str()
        .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
        .map(|v| {
            v.with_timezone(&chrono::Local)
                .format(if zh {
                    "%Y/%m/%d %H:%M"
                } else {
                    "%m/%d/%Y %I:%M %p"
                })
                .to_string()
        })
        .unwrap_or_else(|| "—".into())
}
impl Dialog {
    fn phone_offer(&mut self, permission: String, cx: &mut Context<Self>) {
        if self.busy.contains("phone-offer") {
            return;
        }
        if let Some(id) = self.resource("phone-offer")["id"].as_str() {
            self.run(
                "device.pairing.cancel",
                json!({"pairingId":id,"operationId":operation_id()}),
                "phone-offer",
                move |s, _, cx| {
                    s.resources.remove("phone-offer");
                    s.phone_offer(permission, cx)
                },
                cx,
            );
            return;
        }
        self.run(
            "device.pairing.create",
            json!({"permission":permission,"operationId":operation_id()}),
            "phone-offer",
            |s, v, cx| {
                if let Some(expiry) = v["expiresAt"]
                    .as_str()
                    .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
                {
                    let delay = (expiry.to_utc() - chrono::Utc::now())
                        .to_std()
                        .unwrap_or_default();
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(delay).await;
                        let _ = this.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                }
                s.resources.insert("phone-offer", v);
            },
            cx,
        );
    }
    fn phone_enable(&mut self, enable: bool, cx: &mut Context<Self>) {
        self.run(
            if enable {
                "device.enable"
            } else {
                "device.disable"
            },
            json!({"operationId":operation_id()}),
            "device.status",
            move |s, status, cx| {
                let enabled = status["enabled"] == true;
                s.resources.insert("device.status", status);
                if enabled {
                    s.phone_offer(
                        s.draft["permission"].as_str().unwrap_or("readonly").into(),
                        cx,
                    )
                } else if let Some(id) = s
                    .resources
                    .remove("phone-offer")
                    .and_then(|v| v["id"].as_str().map(str::to_owned))
                {
                    s.call(
                        "device.pairing.cancel",
                        json!({"pairingId":id,"operationId":operation_id()}),
                        "phone-cancel",
                        cx,
                    )
                }
                s.load("device.list", cx);
            },
            cx,
        )
    }
    pub(super) fn mobile(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let st = self.resource("device.status").clone();
        let enabled = st["enabled"] == true;
        let tail = st["tailscaleOnly"] == true;
        let label = tr(zh, "启用移动访问", "Enable mobile access");
        let policy = tr(
            zh,
            "仅接受我的 Tailscale 网络中的设备",
            "Only accept devices on my Tailscale network",
        );
        let ready = !st.is_null() && !self.busy.contains("device.status");
        let local_scope = tr(
            zh,
            "作用于本机及由本机配对的手机。",
            "Applies to this computer and phones paired from it.",
        );
        let enable_anchor = self.scroll_anchor("phone-enable");
        let enable_focus = self.popup_trigger_focus("phone-enable", cx);
        let enable_highlighted = self.target_is("phone-enable");
        let enable_row = row()
            .id("settings-anchor-phone-enable")
            .anchor_scroll(Some(enable_anchor))
            .when(enable_highlighted, |row| {
                row.bg(p.primary.opacity(0.28))
                    .border_2()
                    .border_color(p.primary)
            })
            .child(labels(label, local_scope, p))
            .child(toggle("phone-enable", label, enabled, p).track_focus(&enable_focus)
                .focus_visible(move |toggle| mac::focus_ring(toggle, p.into())).when(ready, |d| {
                d.on_click(cx.listener(move |s, _, _, cx| s.phone_enable(!enabled, cx)))
            }));
        let tailscale_anchor = self.scroll_anchor("phone-tailscale");
        let tailscale_focus = self.popup_trigger_focus("phone-tailscale", cx);
        let tailscale_highlighted = self.target_is("phone-tailscale");
        let tailscale_row = row()
            .id("settings-anchor-phone-tailscale")
            .anchor_scroll(Some(tailscale_anchor))
            .when(tailscale_highlighted, |row| {
                row.bg(p.primary.opacity(0.28))
                    .border_2()
                    .border_color(p.primary)
            })
            .child(labels(policy, local_scope, p))
            .child(toggle("phone-tailscale", policy, tail, p).track_focus(&tailscale_focus)
                .focus_visible(move |toggle| mac::focus_ring(toggle, p.into())).when(ready, |d| {
                d.on_click(cx.listener(move |s, _, _, cx| {
                    s.call(
                        "device.tailscaleOnly.set",
                        json!({"enabled":!tail,"operationId":operation_id()}),
                        "device.status",
                        cx,
                    )
                }))
            }));
        let mut c = card(p)
            .child(labels(
                tr(zh, "桌面移动连接", "Desktop mobile access"),
                "",
                p,
            ))
            .child(enable_row)
            .child(tailscale_row);
        if enabled {
            let offer = self.resource("phone-offer").clone();
            let permission = self.draft["permission"]
                .as_str()
                .unwrap_or("readonly")
                .to_owned();
            let perm = permission.clone();
            let active = offer["expiresAt"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .is_some_and(|dt| dt > chrono::Utc::now());
            c=c.child(row().when(!offer.is_null(),|r|r.child(labels(format!("{}  {}",tr(zh,"配对码","Pairing code"),string(&offer,"code")),if active{local_time(&offer["expiresAt"],zh)}else{tr(zh,"已过期","Expired").into()},p)))
                .child(button("phone-create",if offer.is_null(){tr(zh,"创建 5 分钟配对码","Create a 5-minute pairing code")}else{tr(zh,"续期","Renew")},p).on_click(cx.listener(move|s,_,_,cx|s.phone_offer(perm.clone(),cx))))
                .when(active,|r|r.child(button("phone-expire",tr(zh,"立即使配对码过期","Expire pairing code"),p).on_click(cx.listener(|s,_,_,cx|{
                    s.run("device.pairing.cancel",json!({"pairingId":s.resource("phone-offer")["id"],"operationId":operation_id()}),"phone-offer",|s,_,_|{s.resources.remove("phone-offer");},cx)
                })))));
            if active && let Ok(qr) = qrcode::QrCode::new(string(&offer, "qrPayload").as_bytes()) {
                let data = qr.render::<qrcode::render::svg::Color>().build();
                c = c.child(
                    img(std::sync::Arc::new(Image::from_bytes(
                        ImageFormat::Svg,
                        data.into_bytes(),
                    )))
                    .size(px(196.)),
                );
                for (id, cn, en) in [
                    ("code", "复制配对码", "Copy code"),
                    ("qrPayload", "复制配对链接", "Copy pairing link"),
                ] {
                    let v = string(&offer, id).to_owned();
                    c = c.child(
                        button(format!("phone-copy-{id}"), tr(zh, cn, en), p).on_click(
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(v.clone()))
                            },
                        ),
                    )
                }
            }
            c = c
                .child(
                    row()
                        .child(tr(zh, "新设备权限", "New device access"))
                        .child(self.select(
                            "phone-permission",
                            vec![
                                ("readonly".into(), tr(zh, "只读", "Read-only").into()),
                                (
                                    "fullcontrol".into(),
                                    tr(zh, "完全控制", "Full control").into(),
                                ),
                            ],
                            &permission,
                            |s, v, _, cx| {
                                s.draft["permission"] = json!(v);
                                if !s.resource("phone-offer").is_null() {
                                    s.phone_offer(v.into(), cx)
                                }
                            },
                            cx,
                        )),
                )
                .child(hint(
                    if permission == "readonly" {
                        tr(
                            zh,
                            "可查看会话和终端输出。",
                            "Can view sessions and terminal output.",
                        )
                    } else {
                        tr(
                            zh,
                            "可创建、输入、调整大小和停止终端会话。",
                            "Can create, type into, resize and stop terminal sessions.",
                        )
                    },
                    p,
                ))
                .child(
                    row()
                        .child(
                            button(
                                "phone-disconnect",
                                tr(zh, "断开所有设备", "Disconnect all devices"),
                                p,
                            )
                            .on_click(cx.listener(|s, _, _, cx| s.phone_enable(false, cx))),
                        )
                        .child(
                            button(
                                "phone-refresh",
                                tr(zh, "刷新设备状态", "Refresh device status"),
                                p,
                            )
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.load("device.status", cx);
                                s.load("device.list", cx)
                            })),
                        ),
                )
                .child(
                    button(
                        "phone-certificate",
                        tr(zh, "连接地址与证书", "Connection address & certificate"),
                        p,
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.draft["certificate"] = json!(s.draft["certificate"] != true);
                        cx.notify()
                    })),
                )
                .when(self.draft["certificate"] == true, |v| {
                    v.child(hint(
                        format!(
                            "{}\n{}\n{}",
                            string(&st, "url"),
                            tr(
                                zh,
                                "在设备上核对此证书指纹。",
                                "Verify this certificate fingerprint on your device."
                            ),
                            string(&st, "tlsFingerprint")
                        ),
                        p,
                    ))
                });
        } else {
            c = c.child(hint(
                tr(
                    zh,
                    "启用后生成二维码和短期配对码。",
                    "Enable access to generate a QR code and short-lived pairing code.",
                ),
                p,
            ))
        }
        if let Some(err) = st["identityError"].as_str().or(st["error"].as_str()) {
            c = c.child(hint(err.to_owned(), p))
        }
        if st["identityError"].is_string() {
            let confirm = self.draft["confirmIdentityReset"] == true;
            if confirm {
                c = c.child(hint(tr(zh,"将生成新的证书和密钥。所有已配对设备会立即失效，需要重新配对。","A new certificate and key will be generated. Every paired device is revoked and must pair again."),p))
                    .child(confirm_row().child(button("cancel-phone-reset",tr(zh,"取消","Cancel"),p).on_click(cx.listener(|s,_,_,cx| {s.draft["confirmIdentityReset"] = json!(false);cx.notify()})))
                    .child(button_as("confirm-phone-reset",tr(zh,"重置","Reset"),p,mac::ButtonKind::Destructive).on_click(cx.listener(|s,_,_,cx| {
                        s.run("device.identity.reset",json!({"operationId":operation_id()}),"reset-identity",|s,v,cx|{
                            s.resources.insert("device.status",v); s.resources.remove("phone-offer"); s.draft["confirmIdentityReset"]=json!(false); s.load("device.list",cx);
                        },cx)
                    }))));
            } else {
                c = c.child(
                    button(
                        "phone-reset",
                        tr(zh, "重置远程身份", "Reset remote identity"),
                        p,
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.draft["confirmIdentityReset"] = json!(true);
                        cx.notify()
                    })),
                );
            }
        }
        let devices: Vec<_> = items(self.resource("device.list"))
            .filter(|a| a["profile"].as_str().unwrap_or("phone") == "phone")
            .cloned()
            .collect();
        if devices.is_empty() {
            c = c.child(hint(tr(zh, "没有已配对设备", "No paired devices"), p))
        }
        for device in devices {
            let id = string(&device, "id");
            let expired = device["expiresAt"]
                .as_str()
                .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
                .is_some_and(|v| v <= chrono::Utc::now());
            let state = if device["revokedAt"].is_string() {
                tr(zh, "已撤销", "Revoked")
            } else if expired {
                tr(zh, "授权已过期", "Access expired")
            } else {
                tr(zh, "授权有效", "Access active")
            };
            let permission = if device["permission"] == "readonly" {
                tr(zh, "只读", "Read-only")
            } else {
                tr(zh, "完全控制", "Full control")
            };
            let mut detail = format!(
                "{permission} · {state} · {}",
                local_time(&device["expiresAt"], zh)
            );
            if device["lastSeenAt"].is_string() {
                detail.push_str(&format!(
                    "\n{} {}",
                    tr(zh, "上次访问", "Last seen"),
                    local_time(&device["lastSeenAt"], zh)
                ));
            }
            let mut r = row().child(labels(string(&device, "name").to_owned(), detail, p));
            for (method, cn, en) in [
                ("device.rename", "改名", "Rename"),
                ("device.renew", "续期授权", "Renew access"),
                ("device.revoke", "撤销", "Revoke"),
            ] {
                let dev = id.to_owned();
                let enabled = method == "device.rename" || device["revokedAt"].is_null();
                r = r.child(button(format!("{method}-{dev}"), tr(zh, cn, en), p)
                    .when(!enabled, |v| v.opacity(0.45).cursor_default().tab_stop(false))
                    .when(
                    enabled,
                    |v| {
                        v.on_click(cx.listener(move |s, _, _, cx| {
                            if method == "device.rename" {
                                s.draft["renamePhone"] = json!(dev);
                                cx.notify()
                            } else {
                                s.run(
                                    method,
                                    json!({"deviceId":dev,"operationId":operation_id()}),
                                    "phone-device",
                                    |s, _, cx| s.load("device.list", cx),
                                    cx,
                                )
                            }
                        }))
                    },
                ));
            }
            c = c.child(r);
            if self.draft["renamePhone"] == id {
                let key = format!("phone-name-{id}");
                let input = self.field(&key, string(&device, "name"), w, cx);
                let id = id.to_owned();
                let cancel = key.clone();
                c=c.child(hint(tr(zh, "设备名称", "Device name"), p)).child(row().child(threadterm_mac::inline_control(Input::new(&input)).accessibility_id("phone-rename-value"))
                .child(button("phone-rename-cancel",tr(zh,"取消","Cancel"),p).on_click(cx.listener(move|s,_,_,cx|{s.fields.remove(&cancel);s.draft["renamePhone"]=Value::Null;cx.notify()})))
                .child(button_as("phone-rename-save",tr(zh,"保存","Save"),p,mac::ButtonKind::Primary).on_click(cx.listener(move|s,_,_,cx|{
                    let name=s.value(&key,cx);if !name.trim().is_empty() && name.trim().encode_utf16().count()<=80{s.run("device.rename",json!({"deviceId":id,"name":name.trim(),"operationId":operation_id()}),"phone-device",|s,_,cx|{s.fields.retain(|k,_|!k.starts_with("phone-name-"));s.draft["renamePhone"]=Value::Null;s.load("device.list",cx)},cx)}
                }))));
            }
        }
        c
    }
}
