use super::*;
static COPY: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("provider-copy.json")).expect("bundled copy")
});
fn valid_proxy(url: &str) -> bool {
    !url.chars().any(char::is_control)
        && url::Url::parse(url).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.has_host()
                && u.username().is_empty()
                && u.password().is_none()
                && u.path() == "/"
                && u.query().is_none()
                && u.fragment().is_none()
        })
}
impl Dialog {
    pub(super) fn proxy(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let text = &COPY["ProviderNetworkSettings"][if zh { "cn" } else { "en" }];
        let t = |k: &str| string(text, k);
        let stored = self
            .store
            .read(cx)
            .settings
            .extra
            .get("providerNetwork")
            .map(|v| v["grok"].clone())
            .unwrap_or_default();
        let mode = self.draft["proxyMode"]
            .as_str()
            .unwrap_or(if stored["mode"] == "custom" {
                "custom"
            } else {
                "inherit"
            })
            .to_owned();
        let custom = mode == "custom";
        let mut c = card(p)
            .child(
                row()
                    .child(labels(t("title"), t("description"), p))
                    .child(hint(
                        t(if custom {
                            "customShort"
                        } else {
                            "inheritShort"
                        }),
                        p,
                    )),
            )
            .child(t("mode"));
        for (value, label, help) in [
            ("inherit", "inherit", "inheritHint"),
            ("custom", "custom", "customHint"),
        ] {
            c = c.child(
                div()
                    .id(format!("proxy-{value}"))
                    .accessibility_id(format!("proxy-{value}"))
                    .role(Role::RadioButton)
                    .cursor_pointer()
                    .p(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if value == mode { p.primary } else { p.border })
                    .bg(if value == mode {
                        p.primary.opacity(0.10)
                    } else {
                        p.bg
                    })
                    .child(labels(t(label), t(help), p))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.draft["proxyMode"] = json!(value);
                        cx.notify()
                    })),
            )
        }
        if custom {
            for (key, field, h) in [
                ("proxyUrl", "grok-proxy-url", "proxyHint"),
                ("noProxy", "grok-no-proxy", "noProxyHint"),
            ] {
                let initial = if key == "noProxy" && string(&stored, key).is_empty() {
                    "localhost,127.0.0.1,::1"
                } else {
                    string(&stored, key)
                };
                let input = self.field(field, initial, w, cx);
                let anchor = self.scroll_anchor(field);
                let highlighted = self.target_is(field);
                c = c.child(
                    div().child(
                        column()
                            .id(SharedString::from(format!("settings-anchor-{field}")))
                            .anchor_scroll(Some(anchor))
                            .when(highlighted, |field| {
                                field
                                    .p(px(6.))
                                    .rounded(px(6.))
                                    .border_2()
                                    .border_color(p.primary)
                            })
                            .child(t(key))
                            .child(Input::new(&input).accessibility_id(field))
                            .child(hint(t(h), p)),
                    ),
                );
            }
        }
        let draft_mode = mode.to_owned();
        let c = c.child(hint(t("applyNote"),p)).child(row().child(button("proxy-discard",t("discard"),p).on_click(cx.listener(|s,_,_,cx|{
            s.draft["proxyMode"]=Value::Null;s.fields.remove("grok-proxy-url");s.fields.remove("grok-no-proxy");s.issue=None;cx.notify()
        }))).child(button("proxy-save",t("save"),p).on_click(cx.listener(move|s,_,_,cx|{
            let field=|id:&str,key:&str|if s.fields.contains_key(id){s.value(id,cx)}else{string(&stored,key).into()};
            let addr=field("grok-proxy-url","proxyUrl");let bypass=field("grok-no-proxy","noProxy");
            if custom && (!valid_proxy(addr.trim()) || bypass.chars().any(char::is_control) || bypass.len()>4096){s.issue=Some(t("saveFailed").into());cx.notify();return}
            s.patch_then(json!({"providerNetwork":{"grok":{"mode":draft_mode,"proxyUrl":addr.trim(),"noProxy":bypass.trim()}}}),|s,_|s.draft["proxyMode"]=Value::Null,cx)
        }))));
        self.indexed_card("grok-proxy-mode", c)
    }
    pub(super) fn provider_auth(
        &mut self,
        zh: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let a = items(self.resource("provider.list"))
            .find(|v| v["id"] == "antigravity" && items(&v["authMethods"]).count() > 0)?
            .clone();
        let p = self.p;
        let copy = &COPY["AntigravitySettings"][if zh { "cn" } else { "en" }];
        let t = |k: &str| string(copy, k);
        let stored = self
            .store
            .read(cx)
            .settings
            .extra
            .get("providerAuth")
            .map(|v| v["antigravity"].clone())
            .unwrap_or_default();
        let method = self.draft["authMethod"]
            .as_str()
            .unwrap_or(string(&stored, "method"))
            .to_owned();
        let acknowledged =
            self.draft["authAcknowledged"] == true || stored["method"] == "oauth-personal";
        let label = if string(&stored, "method").is_empty() {
            t("notChosen")
        } else {
            string(&copy["short"], string(&stored, "method"))
        };
        let mut c = card(p)
            .child(
                row()
                    .child(labels(t("title"), t("description"), p))
                    .child(hint(label, p)),
            )
            .child(t("method"));
        for value in [
            "oauth-personal",
            "oauth-business",
            "gemini-api-key",
            "agent-platform",
        ] {
            c = c.child(
                div()
                    .id(format!("auth-{value}"))
                    .accessibility_id(format!("auth-{value}"))
                    .role(Role::RadioButton)
                    .cursor_pointer()
                    .p(px(8.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(if method == value { p.primary } else { p.border })
                    .child(labels(
                        string(&copy["names"], value),
                        string(&copy["hints"], value),
                        p,
                    ))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.draft["authMethod"] = json!(value);
                        s.draft["authAcknowledged"] = json!(false);
                        cx.notify()
                    })),
            )
        }
        if method == "oauth-personal" {
            c = c
                .child(labels(t("riskTitle"), t("risk"), p))
                .child(
                    button("auth-terms", t("terms"), p)
                        .on_click(|_, _, cx| cx.open_url("https://antigravity.google/terms")),
                )
                .when(stored["method"] != "oauth-personal", |v| {
                    v.child(row().child(hint(t("acknowledge"), p)).child(
                        toggle("auth-ack", t("acknowledge"), acknowledged, p).on_click(
                            cx.listener(move |s, _, _, cx| {
                                s.draft["authAcknowledged"] = json!(!acknowledged);
                                cx.notify()
                            }),
                        ),
                    ))
                });
        }
        if method == "agent-platform" {
            for k in ["project", "location"] {
                let id = format!("auth-{k}");
                let input = self.field(&id, string(&stored, k), w, cx);
                let anchor = self.scroll_anchor(&id);
                let highlighted = self.target_is(&id);
                c = c.child(
                    div().child(
                        column()
                            .id(SharedString::from(format!("settings-anchor-{id}")))
                            .anchor_scroll(Some(anchor))
                            .when(highlighted, |field| {
                                field
                                    .p(px(6.))
                                    .rounded(px(6.))
                                    .border_2()
                                    .border_color(p.primary)
                            })
                            .child(t(k))
                            .child(Input::new(&input).accessibility_id(id)),
                    ),
                )
            }
        }
        if matches!(method.as_str(), "agent-platform" | "gemini-api-key") {
            let secret = self
                .fields
                .entry("auth-secret".into())
                .or_insert_with(|| cx.new(|cx| InputState::new(w, cx).masked(true)))
                .clone();
            if self.target_is("auth-secret") {
                secret.update(cx, |field, cx| field.focus(w, cx));
            }
            let secret_anchor = self.scroll_anchor("auth-secret");
            let secret_highlighted = self.target_is("auth-secret");
            c = c
                .child(
                    div().child(
                        column()
                            .id("settings-anchor-auth-secret")
                            .anchor_scroll(Some(secret_anchor))
                            .when(secret_highlighted, |field| {
                                field
                                    .p(px(6.))
                                    .rounded(px(6.))
                                    .border_2()
                                    .border_color(p.primary)
                            })
                            .child(labels(
                                t("apiKey"),
                                t(if a["apiKeySet"] == true {
                                    "keyStored"
                                } else {
                                    "keyMissing"
                                }),
                                p,
                            ))
                            .child(Input::new(&secret).accessibility_id("auth-secret")),
                    ),
                )
                .child(
                    row()
                        .child(
                            button("auth-save-key", t("saveKey"), p).on_click(cx.listener(
                                |s, _, _, cx| {
                                    let value = s.value("auth-secret", cx);
                                    if !value.trim().is_empty() {
                                        s.secret(json!(value), cx)
                                    }
                                },
                            )),
                        )
                        .when(a["apiKeySet"] == true, |r| {
                            r.child(
                                button("auth-remove-key", t("removeKey"), p)
                                    .on_click(cx.listener(|s, _, _, cx| s.secret(Value::Null, cx))),
                            )
                        }),
                )
                .child(hint(t("keyNote"), p));
            if method == "gemini-api-key" {
                c = c.child(
                    button("auth-get-key", t("getKey"), p)
                        .on_click(|_, _, cx| cx.open_url("https://aistudio.google.com/apikey")),
                )
            }
        }
        let c = c.child(hint(t("applyNote"),p)).child(row().child(button("auth-discard",t("discard"),p).on_click(cx.listener(|s,_,_,cx|{s.draft["authMethod"]=Value::Null;s.draft["authAcknowledged"]=Value::Null;for k in ["auth-project","auth-location","auth-secret"]{s.fields.remove(k);}cx.notify()})))
            .child(button("auth-save",t("save"),p).when(!method.is_empty() && (method!="oauth-personal" || acknowledged),|d|d.on_click(cx.listener(move|s,_,_,cx|{
                let get=|k:&str|if s.fields.contains_key(&format!("auth-{k}")){s.value(&format!("auth-{k}"),cx).trim().to_owned()}else{string(&stored,k).into()};
                let (project,location)=(get("project"),get("location"));
                if method=="agent-platform" && (!regex::Regex::new("^[a-z0-9.:-]{1,100}$").unwrap().is_match(&project)||!regex::Regex::new("^[a-z0-9-]{0,40}$").unwrap().is_match(&location)){s.issue=Some(t("saveFailed").into());cx.notify();return}
                s.patch_then(json!({"providerAuth":{"antigravity":{"method":method,"project":project,"location":location}}}),|s,_|s.draft["authMethod"]=Value::Null,cx)
            })))));
        Some(self.indexed_card("auth-method", c))
    }
    fn secret(&mut self, value: Value, cx: &mut Context<Self>) {
        self.run(
            "provider.secret.set",
            json!({"provider":"antigravity","value":value}),
            "auth-secret",
            |s, _, cx| {
                s.fields.remove("auth-secret");
                s.load("provider.list", cx)
            },
            cx,
        )
    }
}
#[cfg(test)]
mod tests {
    use super::valid_proxy;
    #[test]
    fn valid_proxy_only_accepts_plain_http_endpoints() {
        assert!(valid_proxy("http://[::1]:1234"));
        for s in [
            "ftp://host",
            "http://user:pass@host",
            "http://host/path",
            "https://host/?q",
            "http://host/#x",
        ] {
            assert!(!valid_proxy(s));
        }
    }
}
