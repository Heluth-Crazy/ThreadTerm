use super::*;
use crate::browser::Preferences;
use threadterm_mac as mac;
impl Dialog {
    pub(super) fn browser(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let on = self.store.read(cx).settings.extra.get("browserEvalEnabled")
            == Some(&Value::Bool(true));
        let mut behavior=mac::group(p.into()).child(mac::group_row().child(labels(tr(zh,"浏览器页面代码执行","Browser page code execution"),
            tr(zh,"默认关闭。开启后，具备支持能力的智能体可请求在已授权 Control 的页面中执行代码。每段确切代码仍需单独批准一次，且可能修改页面或产生外部影响。关闭会使待处理的代码审批失效。","Off by default. When enabled, supported agents can request code execution in pages already shared with Control. Each exact snippet still requires approval once and may change the page or have external effects. Turning this off invalidates pending code approvals."),p))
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
                                    s.issue = Some(e.to_string());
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
                        "隐藏的页面会在指定分钟数后卸载。设置为 0 可一直保留。",
                        "Hidden pages unload after this many minutes. Set 0 to keep them loaded.",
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
                                Input::new(&self.fields["unload-minutes"])
                                    .accessibility_id("unload-minutes"),
                            ),
                        )
                        .child(hint(tr(zh, "分钟", "min"), p)),
                ),
        );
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
                            "终端和聊天中的 HTTP(S) 链接默认在内置浏览器中打开。",
                            "HTTP(S) links from terminals and Chat open here by default.",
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
                                Err(e) => s.issue = Some(e.to_string()),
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
            let offers=mac::group_row().child(labels(name,tr(zh,"在终端输出本机开发服务器地址时显示可选的浏览器标签页操作。","Offer a browser-tab action when terminal output shows a loopback development server."),p))
                .child(toggle("dev-server-offers",name,enabled,p).on_click(cx.listener(move|s,_,_,cx|{
                    let root=s.store.read(cx).browser_profile_root();
                    let mut prefs=Preferences::load(root.as_deref());prefs.dev_server_offers=!enabled;
                    match prefs.save(root.as_deref()) {Ok(())=>{s.browser_prefs=Some(prefs);let _=s.shell.update(cx,|sh,cx|sh.set_terminal_offers(!enabled,cx));},Err(e)=>s.issue=Some(e.to_string())}
                    cx.notify()
                })));
            behavior = behavior.child(mac::inset_separator(p.into())).child(offers);
        }
        let mut view = column().child(self.indexed_card("browser-eval", behavior));
        #[cfg(windows)]
        {
            let clear = card(p).child(row().child(labels(tr(zh,"清除浏览数据","Clear browsing data"),tr(zh,"清除内置浏览器的 Cookie、网站存储和缓存。","Clear cookies, site storage, and cache from the built-in browser profile."),p))
                .child(button("clear-browser-data",tr(zh,"清除数据","Clear data"),p).on_click(cx.listener(|s,_,w,cx| {
                    if !s.busy.insert("clear-browser") { return; }
                    let Ok(rx)=s.shell.update(cx,|sh,cx|sh.clear_browser_profile(w,cx)) else { s.busy.remove("clear-browser");return; };
                    cx.spawn(async move |this,cx|{
                        let result=rx.await.unwrap_or_else(|e|Err(e.to_string()));
                        let _=this.update(cx,|s,cx|{s.busy.remove("clear-browser");s.issue=result.err();cx.notify()});
                    }).detach();
                }))));
            view = view.child(self.indexed_card("clear-browser-data", clear));
        }
        view
    }
}
