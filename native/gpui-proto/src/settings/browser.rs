use super::*;
use crate::browser::Preferences;
use threadterm_mac as mac;

fn resolve_clear_confirmation(draft: &mut Value, confirmed: bool) -> Option<bool> {
    let pending = draft["confirmClearBrowser"] == true;
    if pending {
        draft["confirmClearBrowser"] = json!(false);
    }
    pending.then_some(confirmed)
}

impl Dialog {
    pub(super) fn cancel_browser_clear(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if resolve_clear_confirmation(&mut self.draft, false).is_none() {
            return false;
        }
        self.popup_trigger_focus("clear-browser-data", cx).focus(w, cx);
        cx.notify();
        true
    }

    pub(super) fn browser(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let on = self.store.read(cx).settings.extra.get("browserEvalEnabled")
            == Some(&Value::Bool(true));
        let host = self.setting_computer_name(cx);
        let code_help = if zh {
            format!("用于 {host} 上的智能体。允许它们对已授权控制的页面请求执行代码，每次请求仍需批准。")
        } else {
            format!("Applies to agents on {host}. They can request code execution on pages shared for control. Each request still requires approval.")
        };
        let mut behavior=mac::group(p.into()).child(mac::group_row().child(labels(tr(zh,"浏览器页面代码执行","Browser page code execution"),
            code_help,p))
            .child(self.settings_toggle("browser-eval",tr(zh,"允许请求浏览器页面代码执行","Allow browser page code requests"),on,json!({"browserEvalEnabled":!on}),true,cx)));
        let root = self.store.read(cx).browser_profile_root();
        let prefs = self
            .browser_prefs
            .get_or_insert_with(|| Preferences::load(root.as_deref()))
            .clone();
        if !self.fields.contains_key("unload-minutes") {
            let input = self.field(
                "unload-minutes",
                &prefs.unload_after_minutes.to_string(),
                w,
                cx,
            );
            self._subscriptions.push(cx.subscribe_in(
                &input,
                w,
                |s, input, e: &InputEvent, w, cx| {
                    if matches!(e, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        let root = s.store.read(cx).browser_profile_root();
                        let mut prefs = Preferences::load(root.as_deref());
                        if let Some(v) = input
                            .read(cx)
                            .value()
                            .trim()
                            .parse::<u32>()
                            .ok()
                            .filter(|n| *n <= 1440)
                        {
                            if prefs.unload_after_minutes != v {
                                prefs.unload_after_minutes = v;
                                if let Err(e) = prefs.save(root.as_deref()) {
                                    s.issue = Some(raw_issue(e));
                                } else {
                                    s.browser_prefs = Some(prefs);
                                    let _ =
                                        s.shell.update(cx, |sh, cx| sh.rearm_browser_unload(cx));
                                }
                                cx.notify()
                            }
                        } else {
                            input.update(cx, |i, cx| {
                                i.set_value(prefs.unload_after_minutes.to_string(), w, cx)
                            })
                        }
                    }
                },
            ));
        }
        let unload = mac::group_row().child(
            row()
                .child(labels(
                    tr(zh, "闲置页面卸载", "Unload inactive pages"),
                    tr(
                        zh,
                        "此窗口的内置浏览器会卸载闲置页面。设置为 0 可一直保留。",
                        "This window’s built-in browser unloads hidden pages after this many minutes. Set 0 to keep them loaded.",
                    ),
                    p,
                ))
                // The number carries its unit, so "10" is not left to guess.
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div().w(px(64.)).child(
                                mac::inline_control(Input::new(&self.fields["unload-minutes"]))
                                    .accessibility_id("unload-minutes")
                                    .aria_label(tr(zh, "闲置页面卸载分钟数", "Inactive page unload minutes")),
                            ),
                        )
                        .child(hint(tr(zh, "分钟", "min"), p)),
                ),
        );
        let unload = self.indexed_card("unload-minutes", unload);
        behavior = behavior
            .child(mac::inset_separator(p.into()))
            .child(unload)
            .child(mac::inset_separator(p.into()))
            .child(
                mac::group_row()
                    .child(labels(
                        tr(zh, "链接打开位置", "Open links in"),
                        tr(
                            zh,
                            "选择此窗口中终端和聊天链接的打开位置。",
                            "Choose where terminal and chat links open in this window.",
                        ),
                        p,
                    ))
                    .child(self.select(
                        "link-target",
                        vec![
                            (
                                "builtin".into(),
                                tr(zh, "内置浏览器", "Built-in browser").into(),
                            ),
                            (
                                "system".into(),
                                tr(zh, "系统浏览器", "System browser").into(),
                            ),
                        ],
                        &prefs.link_target,
                        |s, v, _, cx| {
                            let root = s.store.read(cx).browser_profile_root();
                            let mut prefs = Preferences::load(root.as_deref());
                            prefs.link_target = v.into();
                            match prefs.save(root.as_deref()) {
                                Err(e) => s.issue = Some(raw_issue(e)),
                                Ok(()) => s.browser_prefs = Some(prefs),
                            }
                            cx.notify()
                        },
                        cx,
                    )),
            );
        if !self.store.read(cx).is_peer() {
            let name = tr(zh, "本地开发服务器提示", "Local development server offers");
            let enabled = prefs.dev_server_offers;
            let focus = self.popup_trigger_focus("dev-server-offers", cx);
            let offers=mac::group_row().child(labels(name,tr(zh,"在终端输出本机开发服务器地址时显示可选的浏览器标签页操作。","Offer a browser-tab action when terminal output shows a loopback development server."),p))
                .child(toggle("dev-server-offers",name,enabled,p).track_focus(&focus)
                    .focus_visible(move |toggle| mac::focus_ring(toggle, p.into())).on_click(cx.listener(move|s,_,_,cx|{
                    let root=s.store.read(cx).browser_profile_root();
                    let mut prefs=Preferences::load(root.as_deref());prefs.dev_server_offers=!enabled;
                    match prefs.save(root.as_deref()) {Ok(())=>{s.browser_prefs=Some(prefs);let _=s.shell.update(cx,|sh,cx|sh.set_terminal_offers(!enabled,cx));},Err(e)=>s.issue=Some(raw_issue(e))}
                    cx.notify()
                })));
            behavior = behavior.child(mac::inset_separator(p.into())).child(self.indexed_card("dev-server-offers", offers));
        }
        let mut view = column().child(self.indexed_card("browser-eval", behavior));
        #[cfg(windows)]
        {
            let confirming = self.draft["confirmClearBrowser"] == true;
            let clearing = self.busy.contains("clear-browser");
            let clear_focus = self.popup_trigger_focus("clear-browser-data", cx);
            let cancel_focus = self.popup_trigger_focus("cancel-clear-browser-data", cx);
            let confirm_anchor = self.scroll_anchor("browser-clear-confirmation");
            let scroll_to_confirmation = confirm_anchor.clone();
            let begin_clear = move |s: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                s.draft["confirmClearBrowser"] = json!(true);
                s.popup_trigger_focus("cancel-clear-browser-data", cx).focus(w, cx);
                scroll_to_confirmation.scroll_to(w, cx);
                cx.notify();
            };
            let clear_profile = |s: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                if resolve_clear_confirmation(&mut s.draft, true) != Some(true)
                    || !s.busy.insert("clear-browser")
                {
                    return;
                }
                s.popup_trigger_focus("clear-browser-data", cx).focus(w, cx);
                cx.notify();
                let Ok(rx) = s.shell.update(cx, |sh, cx| sh.clear_browser_profile(w, cx)) else {
                    s.busy.remove("clear-browser");
                    return;
                };
                cx.spawn(async move |this, cx| {
                    let result = rx.await.unwrap_or_else(|e| Err(e.to_string()));
                    let _ = this.update(cx, |s, cx| {
                        s.busy.remove("clear-browser");
                        s.draft["confirmClearBrowser"] = json!(false);
                        s.issue = result.err().map(raw_issue);
                        cx.notify();
                    });
                })
                .detach();
            };
            let clear = card(p)
                .child(row().child(labels(
                    tr(zh, "清除浏览数据", "Clear browsing data"),
                    tr(
                        zh,
                        "将删除此窗口的内置浏览器配置中的 Cookie、网站存储和缓存。",
                        "Deletes cookies, site storage, and cache from this window’s built-in browser profile.",
                    ),
                    p,
                )).when(!confirming, |r| r.child(
                    button("clear-browser-data", if clearing {
                        tr(zh, "正在清除", "Clearing")
                    } else {
                        tr(zh, "清除数据", "Clear data")
                    }, p)
                        .track_focus(&clear_focus)
                        .when(clearing, |button| button.opacity(0.5).tab_stop(false))
                        .when(!clearing, |button| button.on_click(cx.listener(move |s, _, w, cx| begin_clear(s, w, cx)))),
                )))
                .when(confirming, |card| card.child(mac::group_row()
                    .id("browser-clear-confirmation")
                    .anchor_scroll(Some(confirm_anchor))
                    .child(
                    row()
                        .child(labels(
                            tr(zh, "确认清除", "Confirm clearing"),
                            tr(
                                zh,
                                "这会删除 Cookie、网站存储和缓存，且无法恢复。",
                                "This deletes cookies, site storage, and cache and cannot be undone.",
                            ),
                            p,
                        ))
                        .child(button("cancel-clear-browser-data", tr(zh, "取消", "Cancel"), p)
                            .track_focus(&cancel_focus)
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.cancel_browser_clear(w, cx);
                            })))
                        .child(button_as("confirm-clear-browser-data", tr(zh, "确认清除", "Clear now"), p, mac::ButtonKind::Destructive)
                            .on_click(cx.listener(move |s, _, w, cx| clear_profile(s, w, cx)))),
                )));
            view = view.child(self.indexed_card("clear-browser-data", clear));
        }
        view
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_clear_confirmation;
    use serde_json::json;

    #[test]
    fn clear_data_requires_a_pending_confirmation_and_cancel_consumes_it() {
        let mut draft = json!({});
        assert_eq!(resolve_clear_confirmation(&mut draft, true), None);
        draft["confirmClearBrowser"] = json!(true);
        assert_eq!(resolve_clear_confirmation(&mut draft, false), Some(false));
        assert_eq!(resolve_clear_confirmation(&mut draft, true), None);
        draft["confirmClearBrowser"] = json!(true);
        assert_eq!(resolve_clear_confirmation(&mut draft, true), Some(true));
        assert_eq!(resolve_clear_confirmation(&mut draft, true), None);
    }
}
