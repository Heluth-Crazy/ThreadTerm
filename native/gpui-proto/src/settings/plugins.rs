use super::*;
impl Dialog {
    pub(super) fn plugins(&mut self, zh: bool, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let data = self.resource("plugin.list").clone();
        let directory = string(&data, "directory").to_owned();
        let can_open = !directory.is_empty() && !self.store.read(cx).is_peer();
        let actions = row()
            .w_auto()
            .when(can_open, |r| {
                r.child(
                    button(
                        "plugin-folder",
                        tr(zh, "打开插件文件夹", "Open plugins folder"),
                        p,
                    )
                    .on_click(move |_, _, cx| {
                        cx.open_with_system(std::path::Path::new(&directory))
                    }),
                )
            })
            .child(
                button("plugin-reload", tr(zh, "重新加载", "Reload"), p).on_click(cx.listener(
                    |s, _, _, cx| {
                        s.call(
                            "plugin.reload",
                            json!({"operationId":operation_id()}),
                            "plugin.list",
                            cx,
                        )
                    },
                )),
            );
        let header = card(p).child(row().child(labels(tr(zh,"插件","Plugins"),tr(zh,"从此目录安装用户插件。启用插件前会显示它可能运行的命令。","Install user plugins in this directory. ThreadTerm shows commands a plugin may run before you enable it."),p)).child(actions)).child(hint(crate::shell::menus::display_path(string(&data,"directory")),p));
        let mut body = column().child(self.indexed_card("plugin-list", header));
        for plugin in items(&data["plugins"]) {
            let id = string(plugin, "id").to_owned();
            let on = plugin["enabled"] == true;
            let user = plugin["source"] == "user";
            let a = plugin.clone();
            let mut c=card(p).child(row().child(labels(format!("{}  {}",string(plugin,"name"),string(plugin,"version")),format!("{} · {}",string(plugin,"publisher"),if user{tr(zh,"用户","User")}else{tr(zh,"内置","Bundled")}),p))
                .child(toggle(format!("plugin-{id}"),string(plugin,"name").to_owned(),on,p).on_click(cx.listener(move|s,_,_,cx|{if user && !on{s.confirmation=Some(("plugin".into(),a.clone()));cx.notify()}else{s.call("plugin.setEnabled",json!({"pluginId":a["id"],"enabled":!on,"operationId":operation_id()}),"plugin.list",cx)}}))))
                .child(hint(string(plugin,"description").to_owned(),p));
            if let Some(url) = plugin["homepage"]
                .as_str()
                .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
            {
                let url = url.to_owned();
                c = c.child(
                    button(
                        format!("plugin-home-{id}"),
                        tr(zh, "打开主页", "Open homepage"),
                        p,
                    )
                    .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            }
            for a in items(&plugin["agents"]) {
                c = c.child(labels(
                    string(a, "name").to_owned(),
                    items(&a["commands"])
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\n"),
                    p,
                ))
            }
            for b in items(&plugin["browserBindings"]) {
                let binding = b["id"].clone();
                let plugin_id = id.clone();
                c=c.child(row().child(labels(string(b,"id").to_owned(),format!("{} · {} · {}\n{}",string(b,"providerId"),string(b,"transport"),string(b,"availability"),string(b,"workflow")),p))
                .when(on && b["availability"]=="conflict",|r|r.child(button(format!("binding-{id}-{}",string(b,"id")),tr(zh,"使用此绑定","Use this binding"),p).on_click(cx.listener(move|s,_,_,cx|s.call("plugin.selectBrowserBinding",json!({"pluginId":plugin_id,"bindingId":binding,"operationId":operation_id()}),"plugin.list",cx))))))
            }
            for issue in items(&plugin["issues"]).filter_map(Value::as_str) {
                c = c.child(hint(issue.to_owned(), p))
            }
            if self
                .confirmation
                .as_ref()
                .is_some_and(|(k, a)| k == "plugin" && a["id"] == id.as_str())
            {
                c=c.child(labels(tr(zh,"启用用户插件？","Enable user plugin?"),tr(zh,"只启用你信任的插件。该插件可能运行以上命令。","Only enable plugins you trust. This plugin may run the commands above."),p)).child(confirm_row()
                    .child(button("plugin-cancel",tr(zh,"取消","Cancel"),p).on_click(cx.listener(|s,_,_,cx|{s.confirmation=None;cx.notify()})))
                    .child(button_as("plugin-confirm",tr(zh,"启用","Enable"),p,mac::ButtonKind::Primary).on_click(cx.listener(move|s,_,_,cx|{s.confirmation=None;s.call("plugin.setEnabled",json!({"pluginId":id,"enabled":true,"operationId":operation_id()}),"plugin.list",cx)}))));
            }
            body = body.child(c)
        }
        body.when(data["plugins"].as_array().is_some_and(Vec::is_empty), |b| {
            b.child(hint(tr(zh, "尚未找到插件。", "No plugins found."), p))
        })
    }
}
