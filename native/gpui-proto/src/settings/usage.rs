use super::*;
const RATES: [(&str, &str, &str); 5] = [
    ("input", "输入", "Input"),
    ("output", "输出", "Output"),
    ("cacheRead", "缓存读取", "Cache read"),
    ("cacheWrite5m", "写入 5m", "Write 5m"),
    ("cacheWrite1h", "写入 1h", "Write 1h"),
];
const LEDGER: &str = "usage.ledger.settings";
use crate::tiles::usage_provider_name as source_name;
fn collisions(base: &Value, stored: &Value, patch: &Value) -> bool {
    patch.as_object().is_some_and(|fields| {
        fields
            .iter()
            .any(|(k, v)| stored[k] != base[k] && stored[k] != *v)
    })
}
impl Dialog {
    fn clear_price_fields(&mut self) {
        self.fields.retain(|id, _| !id.starts_with("price-"));
        self.draft["prices"] = Value::Null;
        self.draft["priceTouched"] = json!(false);
    }
    pub(super) fn receive_ledger(&mut self, result: Value) {
        if result["revision"].as_i64() < self.resource(LEDGER)["revision"].as_i64() {
            return;
        }
        let stored = &result["value"];
        let base = &self.resource(LEDGER)["value"];
        if !base.is_null() && stored["priceOverrides"] != base["priceOverrides"] {
            if self.draft["priceTouched"] == true {
                self.draft["ledgerConflict"] = json!(true);
            } else {
                self.clear_price_fields();
            }
        }
        self.resources.insert(LEDGER, result);
    }
    fn save_usage(&mut self, patch: Value, cx: &mut Context<Self>) {
        if self.busy.contains("ledger-write") || self.draft["ledgerConflict"] == true {
            return;
        }
        let rev = self.resource(LEDGER)["revision"].clone();
        let prior = self.resource(LEDGER)["value"].clone();
        let req = self.store.read(cx).request(
            "usage.ledger.settings.update",
            json!({"value":patch,"expectedRevision":rev,"operationId":operation_id()}),
        );
        let read = self.store.read(cx).request(LEDGER, json!({}));
        self.busy.insert("ledger-write");
        self.issue = None;
        cx.spawn(async move |this, cx| {
            let result = req.await;
            let stored = if result
                .as_ref()
                .err()
                .is_some_and(|e| e.to_string().contains("revision_conflict"))
            {
                read.await.ok()
            } else {
                None
            };
            let _ = this.update(cx, |s, cx| {
                s.busy.remove("ledger-write");
                match (result, stored) {
                    (Ok(v), _) => {
                        if patch.get("priceOverrides").is_some() {
                            s.clear_price_fields();
                        }
                        s.receive_ledger(v);
                        s.draft["ledgerPatch"] = Value::Null;
                    }
                    (Err(_), Some(v)) => {
                        let conflict = collisions(&prior, &v["value"], &patch);
                        s.receive_ledger(v);
                        s.draft["ledgerPatch"] = patch;
                        s.draft["ledgerConflict"] = json!(conflict);
                        if !conflict {
                            s.issue = Some(
                                tr(
                                    s.store.read(cx).zh(),
                                    "设置已更新。请保存你的修改。",
                                    "Settings refreshed. Save your changes.",
                                )
                                .into(),
                            );
                        }
                    }
                    (Err(e), None) => s.issue = Some(raw_issue(e)),
                }
                cx.notify()
            });
        })
        .detach();
        cx.notify()
    }
    pub(super) fn usage(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let response = self.resource("usage.ledger.settings").clone();
        let mut val = response["value"].clone();
        if let Some(patch) = self.draft["ledgerPatch"].as_object() {
            for (k, v) in patch {
                val[k] = v.clone();
            }
        }
        if val.is_null() {
            return card(p).child(labels(
                tr(zh, "用量", "Usage"),
                tr(zh, "正在加载…", "Loading…"),
                p,
            ));
        }
        let incl = val["includeOutside"] == true;
        let name = tr(
            zh,
            "统计 ThreadTerm 外的用量",
            "Include usage from outside ThreadTerm",
        );
        let outside=card(p).child(row().child(labels(name,tr(zh,"读取各提供商本机的历史记录（只读，不会上传）。关闭后只统计 ThreadTerm 会话。","Reads each provider’s local history files (read-only, never uploaded). Turning this off counts ThreadTerm sessions only."),p))
            .child(toggle("usage-outside",name,incl,p).on_click(cx.listener(move|s,_,_,cx|s.save_usage(json!({"includeOutside":!incl}),cx)))));
        let outside = self.indexed_card("usage-outside", outside);
        let mut providers = card(p).child(labels(tr(zh, "各提供商", "Providers"), "", p));
        let mut ids: Vec<_> = self
            .store
            .read(cx)
            .providers
            .iter()
            .filter(|a| a.id != "shell" && a.id != "custom")
            .map(|a| (a.id.clone(), a.name.clone(), a.installed))
            .collect();
        if let Some(map) = val["providers"].as_object() {
            for k in map.keys() {
                if !ids.iter().any(|(id, _, _)| id == k) {
                    ids.push((k.clone(), k.clone(), true))
                }
            }
        }
        let sources = &self.resource("usage.ledger.sources")["providers"];
        for source in items(sources) {
            if let Some(id) = source["provider"].as_str()
                && !ids.iter().any(|(current, _, _)| current == id)
            {
                ids.push((id.to_owned(), source_name(id).to_owned(), false));
            }
        }
        for (id, mut name, installed) in ids {
            if name == id {
                name = source_name(&id).into();
            }
            let found = items(sources)
                .find(|source| source["provider"] == id)
                .and_then(|source| match source["status"].as_str() {
                    Some("ready" | "partial" | "cancelled") => Some(true),
                    Some("not_installed") => Some(false),
                    _ => None,
                })
                .unwrap_or(installed);
            let mut values = val["providers"].clone();
            let on = values[&id] != false;
            values[&id] = json!(!on);
            let state = if found {
                tr(zh, "已找到", "Found")
            } else {
                tr(zh, "未找到", "Not found")
            };
            let history = if incl && on {
                tr(zh, "读取历史", "Read history")
            } else {
                tr(zh, "不读取历史", "Skip history")
            };
            let hint = format!("{state} · {history}");
            providers = providers.child(
                row()
                    .border_t_1()
                    .border_color(p.border)
                    .py(px(6.))
                    .child(crate::tile(&id, 18., &p))
                    .child(labels(name.clone(), hint, p))
                    .child(
                        toggle(format!("usage-{id}"), name, on, p)
                            .when(incl, |d| {
                                d.on_click(cx.listener(move |s, _, _, cx| {
                                    s.save_usage(json!({"providers":values}), cx)
                                }))
                            })
                            .when(!incl, |d| d.opacity(0.4)),
                    ),
            );
        }
        let providers = self.indexed_card("usage-providers", providers);
        let week = card(p).child(
            row()
                .child(labels(
                    tr(zh, "每周起始日", "Week starts on"),
                    tr(
                        zh,
                        "周汇总与日历行从这个日期开始。",
                        "Weekly totals and the calendar rows start on this day.",
                    ),
                    p,
                ))
                .child(
                    self.select(
                        "usage-week",
                        [
                            ("auto", "自动", "Auto"),
                            ("monday", "星期一", "Monday"),
                            ("sunday", "星期日", "Sunday"),
                        ]
                        .map(|(v, c, e)| (v.into(), tr(zh, c, e).into()))
                        .to_vec(),
                        string(&val, "weekStart"),
                        |s, v, _, cx| s.save_usage(json!({"weekStart":v}), cx),
                        cx,
                    ),
                ),
        );
        if self.draft["prices"].is_null() {
            self.draft["prices"] = val["priceOverrides"]
                .as_object()
                .cloned()
                .unwrap_or_default()
                .into()
        }
        let models = self.draft["prices"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        let model_input = self.field("usage-model", "", w, cx);
        let mut prices=card(p).child(labels(tr(zh,"模型单价","Model prices"),tr(zh,"每百万 token 的美元单价，覆盖内置价格表；留空表示使用内置价格。","USD per million tokens, overriding the bundled price list. An empty field keeps the bundled price."),p));
        for (model, rates) in &models {
            prices = prices.child(
                row().child(model.clone()).child(
                    mac::icon_button(
                        SharedString::from(format!("price-remove-{model}")),
                        tr(zh, "删除", "Remove"),
                        p.into(),
                        crate::icon("x", 12., p.muted),
                    )
                        .on_click(cx.listener({
                            let model = model.clone();
                            move |s, _, _, cx| {
                                if let Some(map) = s.draft["prices"].as_object_mut() {
                                    map.remove(&model);
                                    s.draft["priceTouched"] = json!(true);
                                }
                                cx.notify()
                            }
                        })),
                ),
            );
            let mut line = row();
            for (k, cn, en) in RATES {
                let key = format!("price-{model}-{k}");
                let fresh = !self.fields.contains_key(&key);
                let field = self.field(
                    &key,
                    &rates[k].as_f64().map(|x| x.to_string()).unwrap_or_default(),
                    w,
                    cx,
                );
                if fresh {
                    self._subscriptions.push(cx.subscribe(
                        &field,
                        |s, _, event: &InputEvent, _| {
                            if matches!(event, InputEvent::Change) {
                                s.draft["priceTouched"] = json!(true);
                            }
                        },
                    ));
                }
                line = line.child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(hint(tr(zh, cn, en), p))
                        .child(threadterm_mac::inline_control(Input::new(&field)).accessibility_id(key)),
                )
            }
            prices = prices.child(line)
        }
        prices = prices
            .child(
                row()
                    .child(threadterm_mac::inline_control(Input::new(&model_input)).accessibility_id("usage-model"))
                    .child(
                        button("add-price", tr(zh, "添加模型", "Add model"), p).on_click(
                            cx.listener(|s, _, w, cx| {
                                let key = s.value("usage-model", cx);
                                let key = key.trim();
                                if key.is_empty()
                                    || key.len() > 128
                                    || key.contains(char::is_whitespace)
                                {
                                    s.issue = Some(
                                        tr(
                                            s.store.read(cx).zh(),
                                            "请输入有效的模型名称。",
                                            "Enter a valid model name.",
                                        )
                                        .into(),
                                    )
                                } else {
                                    if s.draft["prices"][key].is_null() {
                                        s.draft["prices"][key] = json!({});
                                        s.draft["priceTouched"] = json!(true);
                                    }
                                    s.fields["usage-model"]
                                        .update(cx, |v, cx| v.set_value("", w, cx));
                                }
                                cx.notify()
                            }),
                        ),
                    ),
            )
            .child(
                button("save-prices", tr(zh, "保存", "Save"), p).on_click(cx.listener(
                    move |s, _, _, cx| {
                        let mut overrides = json!({});
                        for model in models.keys() {
                            for (k, _, _) in RATES {
                                let raw = s.value(&format!("price-{model}-{k}"), cx);
                                let raw = raw.trim();
                                if raw.is_empty() {
                                    continue;
                                }
                                let Some(rate) = raw
                                    .parse::<f64>()
                                    .ok()
                                    .filter(|v| v.is_finite() && *v >= 0.)
                                else {
                                    s.issue = Some(
                                        tr(zh, "请输入非负单价。", "Enter a non-negative price.")
                                            .into(),
                                    );
                                    cx.notify();
                                    return;
                                };
                                overrides[model][k] = json!(rate);
                            }
                        }
                        s.save_usage(json!({"priceOverrides":overrides}), cx)
                    },
                )),
            );
        let prices = self.indexed_card("usage-prices", prices);
        let conflict = self.draft["ledgerConflict"] == true;
        column()
            .when(conflict,|v|v.child(card(p).child(hint(tr(zh,"设置已在其他地方更改。保留你的修改，或使用已保存的值。","These settings changed elsewhere. Keep your edits, or use the saved values."),p))
                .child(row().child(button("usage-keep-mine",tr(zh,"保留我的修改","Keep my edits"),p).on_click(cx.listener(|s,_,_,cx|{
                    s.draft["ledgerConflict"]=json!(false);cx.notify()
                }))).child(button("usage-use-stored",tr(zh,"使用已保存的值","Use saved values"),p).on_click(cx.listener(|s,_,_,cx|{
                    s.clear_price_fields();s.draft["ledgerConflict"]=json!(false);s.draft["ledgerPatch"]=Value::Null;cx.notify()
                }))))))
            .when(!conflict && self.draft["ledgerPatch"].is_object(),|v|v.child(button("usage-save-edits",tr(zh,"保存修改","Save changes"),p).on_click(cx.listener(|s,_,_,cx|s.save_usage(s.draft["ledgerPatch"].clone(),cx)))))
            .child(outside)
            .child(providers)
            .child(week)
            .child(prices)
    }
}

#[cfg(test)]
mod tests {
    use super::{collisions, json, source_name};
    #[test]
    fn unrelated_ledger_edits_do_not_conflict() {
        let base = json!({"weekStart":"auto","includeOutside":true});
        let current = json!({"weekStart":"monday","includeOutside":true});
        assert!(!collisions(
            &base,
            &current,
            &json!({"includeOutside":false})
        ));
        assert!(collisions(&base, &current, &json!({"weekStart":"sunday"})));
        assert!(!collisions(&base, &current, &json!({"weekStart":"monday"})));
    }

    #[test]
    fn new_usage_sources_have_readable_settings_names() {
        assert_eq!(source_name("copilot"), "GitHub Copilot CLI");
        assert_eq!(source_name("dsh"), "DeepSeek Harness");
        assert_eq!(source_name("mcode"), "MiniMax Code");
    }
}
