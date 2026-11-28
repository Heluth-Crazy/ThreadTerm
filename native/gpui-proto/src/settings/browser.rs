use super::*;
use crate::browser::Preferences;
impl Dialog {
    pub(super) fn browser(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let on = self.store.read(cx).settings.extra.get("browserEvalEnabled")
            == Some(&Value::Bool(true));
        let mut view=column().child(card(p).child(row().child(labels(tr(zh,"浏览器页面代码执行","Browser page code execution"),
            tr(zh,"默认关闭。开启后，具备支持能力的智能体可请求在已授权 Control 的页面中执行代码。每段确切代码仍需单独批准一次，且可能修改页面或产生外部影响。关闭会使待处理的代码审批失效。","Off by default. When enabled, supported agents can request code execution in pages already shared with Control. Each exact snippet still requires approval once and may change the page or have external effects. Turning this off invalidates pending code approvals."),p))
            .child(self.settings_toggle("browser-eval",tr(zh,"允许请求浏览器页面代码执行","Allow browser page code requests"),on,json!({"browserEvalEnabled":!on}),true,cx))));
        let prefs = Preferences::load();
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
                        let mut prefs = Preferences::load();
                        if let Ok(v) = input.read(cx).value().trim().parse::<u32>() {
                            if prefs.unload_after_minutes != v {
                                prefs.unload_after_minutes = v;
                                if let Err(e) = prefs.save() {
                                    s.issue = Some(e.to_string());
                                    cx.notify()
                                }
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
        view=view.child(card(p).child(row().child(labels(tr(zh,"闲置页面卸载","Unload inactive pages"),tr(zh,"隐藏的页面会在指定分钟数后卸载。设置为 0 可一直保留。","Hidden pages unload after this many minutes. Set 0 to keep them loaded."),p))
            .child(div().w(px(85.)).child(Input::new(&self.fields["unload-minutes"]).accessibility_id("unload-minutes")))))
            .child(card(p).child(row().child(labels(tr(zh,"链接打开位置","Open links in"),tr(zh,"终端和聊天中的 HTTP(S) 链接默认在内置浏览器中打开。","HTTP(S) links from terminals and Chat open here by default."),p))
                .child(self.select("link-target",vec![("builtin".into(),tr(zh,"内置浏览器","Built-in browser").into()),("system".into(),tr(zh,"系统浏览器","System browser").into())],&prefs.link_target,|s,v,_,cx|{
                    let mut prefs=Preferences::load();prefs.link_target=v.into();if let Err(e)=prefs.save(){s.issue=Some(e.to_string())}cx.notify()
                },cx))));
        view
    }
}
