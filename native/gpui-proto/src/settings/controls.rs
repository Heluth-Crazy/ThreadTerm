use super::*;

fn shortcut_conflicts(parsed: (u32, u32), other: &str) -> bool {
    [other, "Ctrl+K", "Ctrl+Alt+N", "Ctrl+S"]
        .iter()
        .any(|value| crate::desktop::parse_accelerator(value) == Some(parsed))
}

impl Dialog {
    pub(super) fn controls(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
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
            let anchor = self.scroll_anchor(key);
            let trigger = self.popup_trigger_focus(key, cx);
            let highlighted = self.target_is(key);
            let field = button(
                key,
                if capture {
                    tr(zh, "按下组合键", "Press a shortcut").into()
                } else {
                    value
                },
                p,
            )
            .anchor_scroll(Some(anchor))
            .track_focus(&trigger)
            .when(highlighted, |button| {
                button.border_2().border_color(p.primary)
            })
            .w(px(154.))
            .min_h(px(26.))
            .justify_start()
            .on_click(cx.listener(move |s, _, w, cx| {
                s.popup = Some(key.into());
                w.focus(&s.focus, cx);
                cx.notify()
            }));
            shortcuts = shortcuts.child(
                row()
                    .min_h(px(42.))
                    .when(key == "showMainWindow", |row| {
                        row.pb(px(12.)).border_b_1().border_color(p.border)
                    })
                    .child(tr(zh, cn, en))
                    .child(field),
            );
            let _ = other;
        }
        let native = note["native"] == true;
        let test_focus = self.popup_trigger_focus("test-notification", cx);
        let test_anchor = self.scroll_anchor("test-notification");
        let notifications_required = tr(
            zh,
            "启用系统通知后可使用以下选项。",
            "Turn on system notifications to use the options below.",
        );
        let island_notifications_required = tr(
            zh,
            "启用系统通知后可使用此选项。",
            "Turn on system notifications to use this option.",
        );
        let mut switch = |id: &str,
                          cn: &str,
                          en: &str,
                          default: bool,
                          enabled: bool,
                          cx: &mut Context<Self>| {
            let on = note[id].as_bool().unwrap_or(default);
            let mut next = note.clone();
            next[id] = json!(!on);
            let name = tr(zh, cn, en);
            row()
                .min_h(px(42.))
                // A row whose switch cannot be used reads as unavailable, not only its switch.
                .when(!enabled, |row| row.text_color(p.muted))
                .child(name.to_owned())
                .child(
                    self.settings_toggle(id, name, on, json!({"notifications":next}), enabled, cx)
                        .when(!enabled, |toggle| {
                            toggle.aria_description(island_notifications_required)
                        }),
                )
        };
        let notifications=card(p).child(labels(tr(zh,"通知","Notifications"),tr(zh,"ThreadTerm 在后台时显示；点击通知会打开对应会话。你在 ThreadTerm 里时，由待办和应用内提醒告诉你。","Shown while ThreadTerm is in the background; click one to open its session. While you are in ThreadTerm, the inbox and in-app banners tell you instead."),p))
            .child(switch("native","允许系统通知","Allow system notifications",false,true,cx))
            .child(divider(p))
            .when(!native, |card| card.child(hint(notifications_required, p)
                .id("notification-prerequisite")
                .accessibility_id("notification-prerequisite")
                .role(Role::Label)
                .aria_label(notifications_required)))
            .child(switch("attention","待回答和出错（批准、提问、出错）","Needs your attention (approvals, waiting, failures)",true,native,cx))
            .child(divider(p))
            .child(switch("completed","完成（回复、终端结束）","Finished (replies, ended terminals)",true,native,cx))
            .child(divider(p))
            .child(switch("sound","播放提示音","Play a sound",false,native,cx))
            // Test results share the normal Settings status line so success and failure
            // remain in the same predictable location.
            .child(
                div().flex().items_center().gap(px(10.)).child(
                    button("test-notification", tr(zh, "发送测试通知", "Send test notification"), p)
                        .track_focus(&test_focus)
                        .anchor_scroll(Some(test_anchor))
                        .when(!native, |button| button.opacity(0.45).cursor_default().tab_stop(false))
                        .when(native, |button| {
                            button.on_click(cx.listener(move |s, _, _, cx| {
                                let sent = s.shell.upgrade().is_some_and(|shell| {
                                    shell.read(cx).test_notification(
                                        "ThreadTerm",
                                        tr(zh, "测试通知", "Test notification"),
                                    )
                                });
                                s.status = sent.then(|| tr(zh, "已发送测试通知。", "Test notification sent.").into());
                                s.issue = (!sent).then(|| tr(zh, "未发送测试通知。", "Test notification was not sent.").into());
                                cx.notify()
                            }))
                        }),
                ),
            );
        let island=card(p).child(labels(tr(zh,"任务岛","Task island"),tr(zh,"ThreadTerm 在后台时，在屏幕顶部显示进行中和待回答的任务。","While ThreadTerm is in the background, the top of the screen shows what is running and what needs you."),p))
            .child(switch("island","任务岛","Task island",true,true,cx)).child(divider(p)).child(switch("islandAlert","有待回答时展开提醒","Expand when something needs you",true,true,cx))
            .child(divider(p))
            .when(!native, |card| card.child(hint(island_notifications_required, p)
                .id("island-notification-prerequisite")
                .accessibility_id("island-notification-prerequisite")
                .role(Role::Label)
                .aria_label(island_notifications_required)))
            .child(switch("islandToasts","任务岛显示时也弹出系统通知","Also show system notifications while the island is on",false,native,cx))
            .child(divider(p))
            .child(switch("taskbarBadge","任务栏图标显示进行中和待回答状态","Show running and needs-you on the taskbar icon",true,true,cx));
        let supervision_value = settings
            .extra
            .get("supervision")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let supervision_enabled = supervision_value["enabled"] == true;
        let supervision_minutes = supervision_value["rangeMinutes"]
            .as_i64()
            .filter(|value| (5..=60).contains(value))
            .unwrap_or(15);
        let supervision_threshold = supervision_value["threshold"]
            .as_i64()
            .filter(|value| (1..=8).contains(value))
            .unwrap_or(3);
        let (supervision_checks, supervision_alerts) = self.store.read(cx).supervision.summary();
        let supervision_label = tr(zh, "监督进行中的会话", "Supervise running sessions");
        let supervision_status = if supervision_enabled {
            tr(zh, "正在检查", "Checking")
        } else {
            tr(zh, "已关闭", "Off")
        };
        let supervision = card(p)
            .child(labels(
                tr(zh, "监督", "Supervision"),
                tr(
                    zh,
                    "只检查当前电脑上正在运行、等待或空闲的会话。",
                    "Checks running, waiting, and idle sessions on this computer only.",
                ),
                p,
            ))
            .child(row().child(supervision_label).child(self.settings_toggle(
                "supervision-enabled",
                supervision_label,
                supervision_enabled,
                json!({"supervision":{"enabled":!supervision_enabled,"rangeMinutes":supervision_minutes,"threshold":supervision_threshold}}),
                true,
                cx,
            )))
            .child(divider(p))
            .child(row().child(tr(zh, "观察范围", "Observation range")).child(self.select(
                "supervision-minutes",
                (5..=60).step_by(5)
                    .map(|value| (value.to_string(), format!("{value} {}", tr(zh, "分钟", "minutes"))))
                    .collect(),
                &supervision_minutes.to_string(),
                move |s, value, _, cx| s.patch(json!({"supervision":{"enabled":supervision_enabled,"rangeMinutes":value.parse::<i64>().unwrap_or(15),"threshold":supervision_threshold}}), cx),
                cx,
            )))
            .child(divider(p))
            .child(row().child(tr(zh, "提醒阈值", "Alert threshold")).child(self.select(
                "supervision-threshold",
                (1..=8).map(|value| (value.to_string(), format!("{value}"))).collect(),
                &supervision_threshold.to_string(),
                move |s, value, _, cx| s.patch(json!({"supervision":{"enabled":supervision_enabled,"rangeMinutes":supervision_minutes,"threshold":value.parse::<i64>().unwrap_or(3)}}), cx),
                cx,
            )))
            .child(hint(
                if zh {
                    format!("{supervision_status}。当前 {supervision_checks} 个检查，{supervision_alerts} 个警示。")
                } else {
                    format!("{supervision_status}. {supervision_checks} current checks, {supervision_alerts} warnings.")
                },
                p,
            ));
        let light = settings.lightweight_mode;
        let title = tr(zh, "轻量模式", "Lightweight mode");
        let native_root = self.store.read(cx).browser_profile_root();
        let desktop = crate::desktop_preferences::Preferences::load(native_root.as_deref());
        let login_start = crate::desktop_preferences::login_start_enabled().unwrap_or(false);
        let login_anchor = self.scroll_anchor("login-start");
        let login_highlighted = self.target_is("login-start");
        let ring: mac::Tokens = p.into();
        let login_toggle = toggle(
            "login-start",
            tr(zh, "登录时启动", "Start at sign-in"),
            login_start,
            p,
        )
        .anchor_scroll(Some(login_anchor))
        .focusable()
        .focus_visible(move |d| mac::focus_ring(d, ring))
        .when(login_highlighted, |d| {
            d.bg(p.primary.opacity(0.28))
                .border_2()
                .border_color(p.primary)
        })
        .on_click(cx.listener(move |s, _, _, cx| {
            match crate::desktop_preferences::set_login_start(!login_start) {
                Ok(()) => s.issue = None,
                Err(error) => s.issue = Some(raw_issue(error)),
            }
            cx.notify();
        }));
        let start_anchor = self.scroll_anchor("start-in-tray");
        let start_highlighted = self.target_is("start-in-tray");
        let start_root = native_root.clone();
        let start_toggle = toggle(
            "start-in-tray",
            tr(zh, "启动到托盘", "Start in tray"),
            desktop.start_in_tray,
            p,
        )
        .anchor_scroll(Some(start_anchor))
        .focusable()
        .focus_visible(move |d| mac::focus_ring(d, ring))
        .when(start_highlighted, |d| {
            d.bg(p.primary.opacity(0.28))
                .border_2()
                .border_color(p.primary)
        })
        .when_some(start_root, |d, root| {
            d.on_click(cx.listener(move |s, _, _, cx| {
                match crate::desktop_preferences::Preferences::update(
                    &root,
                    crate::desktop_preferences::Preference::StartInTray,
                    !desktop.start_in_tray,
                ) {
                    Ok(_) => s.issue = None,
                    Err(error) => s.issue = Some(raw_issue(error)),
                }
                cx.notify();
            }))
        });
        let close_anchor = self.scroll_anchor("close-to-tray");
        let close_highlighted = self.target_is("close-to-tray");
        let close_toggle = toggle(
            "close-to-tray",
            tr(zh, "关闭到托盘", "Close to tray"),
            desktop.close_to_tray,
            p,
        )
        .anchor_scroll(Some(close_anchor))
        .focusable()
        .focus_visible(move |d| mac::focus_ring(d, ring))
        .when(close_highlighted, |d| {
            d.bg(p.primary.opacity(0.28))
                .border_2()
                .border_color(p.primary)
        })
        .when_some(native_root, |d, root| {
            d.on_click(cx.listener(move |s, _, _, cx| {
                match crate::desktop_preferences::Preferences::update(
                    &root,
                    crate::desktop_preferences::Preference::CloseToTray,
                    !desktop.close_to_tray,
                ) {
                    Ok(_) => s.issue = None,
                    Err(error) => s.issue = Some(raw_issue(error)),
                }
                cx.notify();
            }))
        });
        let startup = card(p)
            .child(labels(tr(zh,"启动与托盘","Startup & tray"),tr(zh,"这些选项只保存在这台电脑上。启动到托盘只在登录启动时生效。","These choices are saved only on this computer. Start in tray applies to sign-in launches."),p))
            .child(row().child(tr(zh,"登录时启动","Start at sign-in")).child(login_toggle))
            .child(row().child(tr(zh,"启动到托盘","Start in tray")).child(start_toggle))
            .child(row().child(tr(zh,"关闭主窗口后继续在托盘运行","Keep running in the tray after closing the main window")).child(close_toggle));
        let background = column()
            .child(notifications)
            .child(island)
            .child(supervision)
            .child(
                card(p)
                    .child(row().child(title).child(self.settings_toggle(
                        "lightweight",
                        title,
                        light,
                        json!({"lightweightMode":!light}),
                        true,
                        cx,
                    )))
                    .child(hint(
                        format!(
                            "{} {}",
                            tr(zh, "浮窗热键", "Floating window hotkey"),
                            string(&keys, "floatLastSession").replace("CommandOrControl", "Ctrl")
                        ),
                        p,
                    )),
            )
            .child(startup);
        if self.tab == "background" {
            background
        } else {
            column()
                .child(shortcuts)
                .child(self.quick_messages(zh, w, cx))
        }
    }
    pub(super) fn capture_shortcut(
        &mut self,
        key: &str,
        k: &Keystroke,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        let Some(parsed) = crate::desktop::parse_accelerator(&value) else {
            return;
        };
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
        if shortcut_conflicts(parsed, other) {
            self.popup = None;
            self.issue = Some(
                tr(
                    self.store.read(cx).zh(),
                    "此组合键已被占用，请选择其他组合。",
                    "This combination is already assigned. Choose another shortcut.",
                )
                .into(),
            );
            if let Some(focus) = self.popup_triggers.get(key) {
                focus.focus(w, cx);
            }
            cx.notify();
            return;
        }
        let default = if key == "showMainWindow" {
            "CommandOrControl+Shift+Space"
        } else {
            "CommandOrControl+Shift+O"
        };
        if crate::desktop::parse_accelerator(keys[key].as_str().unwrap_or(default)) == Some(parsed) {
            self.popup = None;
            if let Some(focus) = self.popup_triggers.get(key) {
                focus.focus(w, cx);
            }
            cx.notify();
            return;
        }
        if !self.store.read(cx).is_peer()
            && !self
                .shell
                .upgrade()
                .is_some_and(|sh| sh.read(cx).shortcut_available(&value))
        {
            self.popup = None;
            self.issue = Some(tr(self.store.read(cx).zh(),"系统无法注册此快捷键，已保留原设置。","The system could not register this shortcut. The previous assignment was kept.").into());
            if let Some(focus) = self.popup_triggers.get(key) {
                focus.focus(w, cx);
            }
            cx.notify();
            return;
        }
        keys[key] = json!(value);
        self.popup = None;
        if let Some(focus) = self.popup_triggers.get(key) {
            focus.focus(w, cx);
        }
        self.patch(json!({"shortcuts":keys}), cx)
    }
}

#[cfg(test)]
mod tests {
    use super::shortcut_conflicts;
    use crate::desktop::parse_accelerator;

    #[test]
    fn recording_rejects_the_other_shortcut_and_reserved_combinations() {
        let existing = "CommandOrControl+Shift+O";
        assert!(shortcut_conflicts(parse_accelerator("Ctrl+Shift+O").unwrap(), existing));
        assert!(shortcut_conflicts(parse_accelerator("Ctrl+K").unwrap(), existing));
        assert!(!shortcut_conflicts(parse_accelerator("Ctrl+Shift+Y").unwrap(), existing));
    }
}
