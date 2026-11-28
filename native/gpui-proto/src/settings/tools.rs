use super::*;
const TOOLS: [(&str, &str, &str, &str, &str); 6] = [
    (
        "ask",
        "提问",
        "Ask",
        "向你提问，并提供可选答案。",
        "Ask you a question with selectable answers.",
    ),
    (
        "sessionInfo",
        "会话信息",
        "Session info",
        "读取你引用的会话信息和近期对话。",
        "Read a referenced session and its recent conversation.",
    ),
    (
        "feedback",
        "反馈",
        "Feedback",
        "在长任务的步骤之间查看你发送的反馈。",
        "Check for your notes between steps of a long task.",
    ),
    (
        "run",
        "运行",
        "Run",
        "启动、停止并读取此工作树的运行项。检测到的运行项会先询问你。",
        "Start, stop and read the Run entries of this worktree. Detected entries ask you first.",
    ),
    (
        "delegation",
        "任务委派",
        "Delegation",
        "将任务委派给其他受支持的智能体。",
        "Delegate a task to another supported agent.",
    ),
    (
        "autoWake",
        "子任务有结果时自动叫醒主 Agent",
        "Wake the main agent when a subtask has news",
        "子任务完成、需要决定或长时间没动静时，自动叫醒主 Agent。",
        "The main agent is woken when a subtask finishes, needs a decision or goes quiet.",
    ),
];
impl Dialog {
    pub(super) fn tools(&mut self, zh: bool, _w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let store = self.store.read(cx);
        let projects = store.projects.clone();
        let peer = store.is_peer();
        let settings = store.settings.clone();
        let mut chat = card(p).child(labels(
            tr(zh, "会话内工具", "In-conversation tools"),
            tr(
                zh,
                "设置适用于之后连接的会话。",
                "Applies to chats connected afterwards.",
            ),
            p,
        ));
        for (id, cn, en, hcn, hen) in TOOLS {
            let key = format!("chatTools.{id}");
            let on = settings.extra.get(&key).and_then(Value::as_bool) != Some(false);
            let name = tr(zh, cn, en);
            chat = chat.child(
                row()
                    .py(px(5.))
                    .border_t_1()
                    .border_color(p.border)
                    .child(labels(name, tr(zh, hcn, hen), p))
                    .child(self.settings_toggle(
                        &key,
                        name,
                        on,
                        json!({(key.clone()):!on}),
                        true,
                        cx,
                    )),
            )
        }

        let selected = projects
            .iter()
            .find(|p| p.id == string(&self.draft, "toolProject"))
            .or(projects.first());
        let mut ext=card(p).child(labels(tr(zh,"外部工具连接","External tool connections"),tr(zh,"资源管理器和本地 Git 使用选中的项目；终端只会在你选择的本地目录中创建。","Use the selected project for Explorer and local Git. Terminal creation stays local to the directory you choose."),p));
        if let Some(project) = selected {
            let path = project.path.clone();
            ext = ext.child(
                row()
                    .child(tr(zh, "已登记项目", "Registered project"))
                    .child(
                        self.select(
                            "tool-project",
                            projects
                                .iter()
                                .map(|p| (p.id.clone(), p.name.clone()))
                                .collect(),
                            &project.id,
                            |s, v, _, _| s.draft["toolProject"] = json!(v),
                            cx,
                        ),
                    ),
            );
            if !peer {
                ext = ext.child(
                    row()
                        .child(labels(
                            tr(zh, "资源管理器", "Explorer"),
                            tr(
                                zh,
                                "在资源管理器中打开选中的已登记项目。",
                                "Open the selected registered project in Explorer.",
                            ),
                            p,
                        ))
                        .child(
                            button(
                                "tool-explorer",
                                tr(zh, "打开资源管理器", "Open Explorer"),
                                p,
                            )
                            .on_click(move |_, _, cx| cx.reveal_path(std::path::Path::new(&path))),
                        ),
                );
            }
        }
        column().child(chat).child(ext)
    }
}
