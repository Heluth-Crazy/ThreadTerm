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
        column()
            .child(
                // Title and description beside the control, as every other single-setting card.
                card(self.p).child(
                    row()
                        .child(labels(
                            tr(zh, "默认 Shell", "Default shell"),
                            tr(
                                zh,
                                "用于新建 Shell 终端。已有终端保留原来的 Shell。",
                                "Used for new Shell terminals. Existing terminals keep their shell.",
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
                    }),
            )
            .child(self.terminal_icons(zh, w, cx))
    }
}
