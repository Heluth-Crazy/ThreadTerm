use super::*;
impl Dialog {
    pub(super) fn controls(&mut self, zh: bool, _w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let settings = self.store.read(cx).settings.clone();
        let note = settings.notifications.unwrap_or_else(|| json!({}));
        let mut keys = settings.shortcuts.unwrap_or_else(|| json!({}));
        for (key, value) in [
            ("showMainWindow", "CommandOrControl+Shift+Space"),
            ("floatLastSession", "CommandOrControl+Shift+O"),
        ] {
            if keys[key].is_null() {
                keys[key] = json!(value)
            }
        }
        let mut shortcuts=card(p).child(labels(tr(zh,"快捷键","Shortcuts"),tr(zh,"录入组合键后会检查冲突；注册失败时保留已有快捷键。","New combinations are checked for conflicts; an unavailable shortcut keeps its previous assignment."),p));
        for (key, other, cn, en) in [
            (
                "showMainWindow",
                "floatLastSession",
                "命令面板",
                "Command palette",
            ),
            (
                "floatLastSession",
                "showMainWindow",
                "浮窗",
                "Floating window",
            ),
        ] {
            let keys = keys.clone();
            let value = string(&keys, key).replace("CommandOrControl", "Ctrl");
            let capture = self.popup.as_deref() == Some(key);
            let field = button(
                key,
                if capture {
                    tr(zh, "请按组合键…", "Press a shortcut…").into()
                } else {
                    value
                },
                p,
            )
            .w(px(190.))
            .min_h(px(32.))
            .justify_start()
            .on_click(cx.listener(move |s, _, w, cx| {
                s.popup = Some(key.into());
                w.focus(&s.focus, cx);
                cx.notify()
            }));
            shortcuts = shortcuts.child(
                row()
                    .when(key == "showMainWindow", |row| {
                        row.pb(px(12.)).border_b_1().border_color(p.border)
                    })
                    .child(tr(zh, cn, en))
                    .child(field),
            );
            let _ = other;
        }
        let native = note["native"] == true;
        let switch =
            |id: &str, cn: &str, en: &str, default: bool, enabled: bool, cx: &mut Context<Self>| {
                let on = note[id].as_bool().unwrap_or(default);
                let mut next = note.clone();
                next[id] = json!(!on);
                let name = tr(zh, cn, en);
                row().child(name.to_owned()).child(self.settings_toggle(
                    id,
                    name,
                    on,
                    json!({"notifications":next}),
                    enabled,
                    cx,
                ))
            };
        let notifications=card(p).child(labels(tr(zh,"通知","Notifications"),tr(zh,"ThreadTerm 在后台时显示；点击通知会打开对应会话。你在 ThreadTerm 里时，由待处理和应用内提醒告诉你。","Shown while ThreadTerm is in the background; click one to open its session. While you are in ThreadTerm, the inbox and in-app banners tell you instead."),p))
            .child(switch("native","允许系统通知","Allow system notifications",false,true,cx))
            .child(switch("attention","需要你处理（批准、等待、失败）","Needs your attention (approvals, waiting, failures)",true,native,cx))
            .child(switch("completed","完成（回复、终端结束）","Finished (replies, ended terminals)",true,native,cx))
            .child(switch("sound","播放提示音","Play a sound",false,native,cx))
            .child(div().flex().child(button("test-notification",tr(zh,"发送测试通知","Send test notification"),p).on_click(cx.listener(move|s,_,_,cx|{
                let sent = native && s.shell.upgrade().is_some_and(|sh| sh.read(cx).test_notification("ThreadTerm",tr(zh,"测试通知","Test notification")));
                s.issue=Some(tr(zh,if sent{"测试通知已发送。"}else{"未发送测试通知。"},if sent{"Test notification sent."}else{"Test notification was not sent."}).into());cx.notify()
            }))));
        let island=card(p).child(labels(tr(zh,"任务岛","Task island"),tr(zh,"ThreadTerm 在后台时，在屏幕顶部显示运行中和需要你处理的任务。","While ThreadTerm is in the background, the top of the screen shows what is running and what needs you."),p))
            .child(switch("island","任务岛","Task island",true,true,cx)).child(switch("islandAlert","需要你处理时展开提醒","Expand when something needs you",true,true,cx))
            .child(switch("islandToasts","任务岛显示时也弹出系统通知","Also show system notifications while the island is on",false,native,cx))
            .child(switch("taskbarBadge","任务栏图标显示运行和待处理状态","Show running and needs-you on the taskbar icon",true,true,cx));
        let light = settings.lightweight_mode;
        let title = tr(zh, "轻量模式", "Lightweight mode");
        let compat = settings
            .extra
            .get("terminalCompatibility")
            .is_some_and(|v| v["aiCompletionHints"] == true);
        let compatibility = tr(
            zh,
            "启用补全兼容启发式",
            "Enable completion compatibility heuristic",
        );
        let bundled = settings.extra.get("conptyHost").and_then(Value::as_str) != Some("system");
        let host = tr(zh, "使用随附的 OpenConsole", "Use the bundled OpenConsole");
        column().child(shortcuts).child(notifications).child(island).child(card(p).child(row().child(title)
            .child(self.settings_toggle("lightweight",title,light,json!({"lightweightMode":!light}),true,cx)))
            .child(hint(format!("{} {}",tr(zh,"浮窗热键","Floating window hotkey"),string(&keys,"floatLastSession").replace("CommandOrControl","Ctrl")),p)))
            .child(card(p).child(labels(tr(zh,"AI 补全兼容性","AI completion compatibility"),"",p))
                .child(row().child(compatibility).child(self.settings_toggle("completion-hints",compatibility,compat,json!({"terminalCompatibility":{"aiCompletionHints":!compat}}),true,cx)))
                .child(hint(tr(zh,"控制终端补全的输入兼容策略，不启用监督或后台检查。","Controls terminal completion input compatibility without enabling supervision or background checks."),p)))
            .when(cfg!(windows),|d|d.child(card(p).child(labels(tr(zh,"终端控制台主机","Terminal console host"),"",p))
                .child(row().child(host).child(self.settings_toggle("conpty-host",host,bundled,json!({"conptyHost":if bundled{"system"}else{"bundled"}}),true,cx)))
                .child(hint(tr(zh,"重新启动 ThreadTerm（包括后台运行时）后生效。","Takes effect after ThreadTerm, including its background runtime, restarts."),p)))).child(self.quick_messages(zh,_w,cx))
    }
    pub(super) fn capture_shortcut(&mut self, key: &str, k: &Keystroke, cx: &mut Context<Self>) {
        let mut parts = Vec::new();
        if k.modifiers.control || k.modifiers.platform {
            parts.push("CommandOrControl")
        }
        if k.modifiers.alt {
            parts.push("Alt")
        }
        if parts.is_empty() {
            return;
        }
        if k.modifiers.shift {
            parts.push("Shift")
        }
        let name = if k.key == "space" {
            "Space".into()
        } else {
            k.key.to_uppercase()
        };
        parts.push(&name);
        let value = parts.join("+");
        let parsed = crate::desktop::parse_accelerator(&value);
        if parsed.is_none() {
            return;
        }
        let mut keys = self
            .store
            .read(cx)
            .settings
            .shortcuts
            .clone()
            .unwrap_or_else(|| json!({}));
        let other = if key == "showMainWindow" {
            keys["floatLastSession"]
                .as_str()
                .unwrap_or("CommandOrControl+Shift+O")
        } else {
            keys["showMainWindow"]
                .as_str()
                .unwrap_or("CommandOrControl+Shift+Space")
        };
        if [other, "Ctrl+K", "Ctrl+Alt+N", "Ctrl+S"]
            .iter()
            .any(|v| crate::desktop::parse_accelerator(v) == parsed)
        {
            self.issue = Some(
                tr(
                    self.store.read(cx).zh(),
                    "此组合键已被占用，请选择其他组合。",
                    "This combination is already assigned. Choose another shortcut.",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let default = if key == "showMainWindow" {
            "CommandOrControl+Shift+Space"
        } else {
            "CommandOrControl+Shift+O"
        };
        if crate::desktop::parse_accelerator(keys[key].as_str().unwrap_or(default)) == parsed {
            self.popup = None;
            cx.notify();
            return;
        }
        if !self.store.read(cx).is_peer()
            && !self
                .shell
                .upgrade()
                .is_some_and(|sh| sh.read(cx).shortcut_available(&value))
        {
            self.issue = Some(tr(self.store.read(cx).zh(),"系统无法注册此快捷键，已保留原设置。","The system could not register this shortcut. The previous assignment was kept.").into());
            cx.notify();
            return;
        }
        keys[key] = json!(value);
        self.popup = None;
        self.patch(json!({"shortcuts":keys}), cx)
    }
}
