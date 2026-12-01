use super::*;
impl Dialog {
    pub(super) fn terminal(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let s = self.store.read(cx).settings.clone();
        let current = s
            .extra
            .get("defaultShell")
            .and_then(Value::as_str)
            .unwrap_or("cmd");
        let mut shells = vec![
            ("cmd".into(), tr(zh, "命令提示符", "Command Prompt").into()),
            ("powershell".into(), "Windows PowerShell".into()),
        ];
        let available = self.resource("terminal.host")["pwshAvailable"].as_bool();
        if current == "pwsh" || available == Some(true) {
            shells.push(("pwsh".into(), "PowerShell 7".into()))
        }
        let compatibility = s
            .extra
            .get("terminalCompatibility")
            .is_some_and(|value| value["aiCompletionHints"] == true);
        let compatibility_label = tr(
            zh,
            "启用补全兼容启发式",
            "Enable completion compatibility heuristic",
        );
        let bundled_host = s.extra.get("conptyHost").and_then(Value::as_str) != Some("system");
        let host_label = tr(zh, "使用随附的 OpenConsole", "Use the bundled OpenConsole");
        let font_focus = self.popup_trigger_focus("terminal-typography-link", cx);
        let font_anchor = self.scroll_anchor("terminal-typography-link");
        column()
            .child(
                // Title and description beside the control, as every other single-setting card.
                card(self.p).child(
                    row()
                        .child(labels(
                            tr(zh, "默认 Shell", "Default shell"),
                            tr(
                                zh,
                                "用于新终端。已有终端保留原来的 Shell。",
                                "Used for new terminals. Existing terminals keep their shell.",
                            ),
                            self.p,
                        ))
                        .child(self.select(
                            "default-shell",
                            shells,
                            current,
                            |s, v, _, cx| s.patch(json!({"defaultShell":v}), cx),
                            cx,
                        )),
                )
                    .when(current == "pwsh" && available == Some(false), |d| {
                        d.child(hint(
                            tr(
                                zh,
                                "未找到 PowerShell 7，将使用 Windows PowerShell。",
                                "PowerShell 7 was not found. Using Windows PowerShell.",
                            ),
                            self.p,
                        ))
                    })
                    .child(divider(self.p))
                    .child(
                        row()
                            .child(labels(
                                tr(zh, "终端字体与字号", "Terminal font & size"),
                                tr(zh, "在外观与语言中设置。", "Set in Appearance & language."),
                                self.p,
                            ))
                            .child(
                                button(
                                    "terminal-typography-link",
                                    tr(zh, "字体与字号…", "Font & size…"),
                                    self.p,
                                )
                                .track_focus(&font_focus)
                                .anchor_scroll(Some(font_anchor))
                                .on_click(cx.listener(|s, _, w, cx| s.open_terminal_typography(w, cx))),
                            ),
                    ),
            )
            .child(
                card(self.p)
                    .child(labels(
                        tr(zh, "补全兼容性", "Completion compatibility"),
                        tr(
                            zh,
                            "用于新终端，也会更新已打开终端的补全输入。",
                            "Applies to new terminals and updates completion input in open terminals.",
                        ),
                        self.p,
                    ))
                    .child(
                        row().child(compatibility_label).child(self.settings_toggle(
                            "completion-hints",
                            compatibility_label,
                            compatibility,
                            json!({"terminalCompatibility":{"aiCompletionHints":!compatibility}}),
                            true,
                            cx,
                        )),
                    ),
            )
            .when(cfg!(windows), |content| {
                content.child(
                    card(self.p)
                        .child(labels(
                            tr(zh, "终端控制台主机", "Terminal console host"),
                            tr(
                                zh,
                                "用于新终端的 Windows 控制台主机。",
                                "Windows console host used for new terminals.",
                            ),
                            self.p,
                        ))
                        .child(row().child(host_label).child(self.settings_toggle(
                            "conpty-host",
                            host_label,
                            bundled_host,
                            json!({"conptyHost":if bundled_host{"system"}else{"bundled"}}),
                            true,
                            cx,
                        )))
                        .child(hint(
                            tr(
                                zh,
                                "运行时重启后生效。",
                                "Takes effect after the runtime restarts.",
                            ),
                            self.p,
                        )),
                )
            })
            .child(self.terminal_icons(zh, w, cx))
    }
}
