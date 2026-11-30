use super::*;
use std::path::{Path, PathBuf};
use threadterm_mac as mac;
use threadterm_workbench::{Language, Scope, View, Workbench, WorkbenchEvent};

fn runs_file() -> Option<PathBuf> {
    crate::browser::native_root().map(|p| p.join("settings-tool-runs.json"))
}

fn remember_run(id: &str, cwd: &str, mode: &str) -> anyhow::Result<Value> {
    use std::io::Write;
    let path = runs_file().ok_or_else(|| anyhow::anyhow!("Native data directory unavailable"))?;
    let mut runs = read_runs();
    runs[id] = json!({"cwd":cwd, "presentation":mode});
    let parent = path.parent().unwrap();
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(&serde_json::to_vec(&runs)?)?;
    file.persist(path)?;
    Ok(runs)
}
fn read_runs() -> Value {
    runs_file()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|v| serde_json::from_slice::<Value>(&v).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}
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
        "子任务有结果时自动叫醒主智能体",
        "Wake the main agent when a subtask has news",
        "子任务完成、需要决定或长时间没动静时，自动叫醒主智能体。",
        "The main agent is woken when a subtask finishes, needs a decision or goes quiet.",
    ),
];
impl Dialog {
    fn git_sheet(&mut self, project_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = self.store.read(cx).client() else {
            return;
        };
        let theme = Shell::panel_theme(&self.p);
        let lang = if self.store.read(cx).zh() {
            Language::Chinese
        } else {
            Language::English
        };
        let view = cx.new(|cx| {
            let mut wb = Workbench::new(
                client,
                Scope {
                    project_id,
                    worktree_path: None,
                },
                lang,
                theme,
                window,
                cx,
            );
            wb.set_strip(true, cx);
            wb.select_view(View::SourceControl, cx);
            wb
        });
        let sub = cx.subscribe(&view, |s, _, _: &WorkbenchEvent, cx| {
            s.tool_git = None;
            cx.notify()
        });
        self.tool_git = Some((view, sub));
        cx.notify();
    }

    fn stop_tool(&mut self, id: String, force: bool, cx: &mut Context<Self>) {
        let mut params = json!({"sessionId":id,"operationId":operation_id()});
        if force {
            params["force"] = json!(true);
        }
        self.run(
            "session.stop",
            params,
            "tool-stop",
            |s, _, cx| {
                s.draft["forceTool"] = Value::Null;
                s.store.update(cx, |st, cx| st.reload(false, cx));
            },
            cx,
        )
    }
    fn show_tool(&mut self, id: String, cwd: String, mode: String, cx: &mut Context<Self>) {
        self.run("session.present",json!({"sessionId":id,"workspacePath":cwd,"placement":"workspace","presentation":mode,"operationId":operation_id()}),"tool-present",move|s,_,cx|{
            if mode=="focused" {let _=s.shell.update(cx,|sh,cx|sh.present_settings_session(id,cx));}
            else {s.store.update(cx,|st,cx|st.reload(false,cx));}
        },cx)
    }
    fn terminal_tools(
        &mut self,
        selected: Option<&crate::sidebar::ProjectRow>,
        zh: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.p;
        let project = selected.cloned();
        let field = self.field("tool-cwd", selected.map_or("", |p| p.path.as_str()), w, cx);
        let mode = self.draft["presentation"]
            .as_str()
            .unwrap_or("background")
            .to_owned();
        let window = w.window_handle();
        let mut c=card(p).child(labels(tr(zh,"Windows 本地终端","Windows local terminal"),tr(zh,"选择本地目录后才会创建 Shell 终端。","Create a Shell terminal only after choosing a local directory."),p))
            .child(row().child(tr(zh,"工作目录","Working directory")).child(div().flex_1().min_w_0().child(Input::new(&field).accessibility_id("tool-cwd"))).child(button("tool-folder",tr(zh,"选择目录","Choose folder"),p).on_click(cx.listener(move|_,_,_,cx|{
                let path=cx.prompt_for_paths(PathPromptOptions{files:false,directories:true,multiple:false,prompt:None});
                cx.spawn(async move|this,cx|{if let Ok(Ok(Some(paths)))=path.await && let Some(path)=paths.first(){
                    let _=window.update(cx,|_,w,cx|{let _=this.update(cx,|s,cx|s.fields["tool-cwd"].update(cx,|v,cx|v.set_value(path.display().to_string(),w,cx)));});
                }}).detach()
            }))))
            .child(row().child(tr(zh,"启动方式","Launch mode")).child(self.select("tool-mode",vec![("background".into(),tr(zh,"后台","Background").into()),("focused".into(),tr(zh,"前台并聚焦","Focused").into())],&mode,|s,v,_,_|s.draft["presentation"]=json!(v),cx)))
            .child(button("tool-create",tr(zh,"创建终端","Create terminal"),p).on_click(cx.listener(move|s,_,_,cx|{
                let cwd=s.value("tool-cwd",cx).trim().to_owned();
                if cwd.is_empty() {s.issue=Some(tr(zh,"请选择本地工作目录。","Choose a local working directory.").into());cx.notify();return;}
                let canonical=crate::sidebar::canonical;
                let id=project.as_ref().filter(|p|canonical(&p.path)==canonical(&cwd)||s.store.read(cx).trees.get(&p.id).is_some_and(|trees|trees.iter().any(|t|canonical(&t.path)==canonical(&cwd)))).map(|p|&p.id);
                let mut params=json!({"cwd":cwd,"provider":"shell","mode":"terminal","title":tr(zh,"本地终端","Local terminal"),"operationId":operation_id()});
                if let Some(id)=id {params["projectId"]=json!(id);}
                let mode=mode.clone();
                s.run("session.create",params,"tool-create",move|s,v,cx|{
                    let id=string(&v,"id").to_owned();
                    let path=v["worktreePath"].as_str().unwrap_or(&cwd).to_owned();
                    match remember_run(&id,&cwd,&mode){Ok(runs)=>s.draft["toolRuns"]=runs,Err(e)=>{s.draft["toolRuns"][&id]=json!({"cwd":cwd,"presentation":mode});s.issue=Some(e.to_string())}}
                    s.store.update(cx,|st,cx|st.reload(false,cx)); s.show_tool(id,path,mode,cx)
                },cx)
            })));
        if self.draft["toolRuns"].is_null() {
            self.draft["toolRuns"] = read_runs();
        }
        let runs = &self.draft["toolRuns"];
        let sessions: Vec<_> = self
            .store
            .read(cx)
            .sessions
            .iter()
            .filter(|s| runs.get(&s.id).is_some())
            .cloned()
            .collect();
        if sessions.is_empty() {
            c = c.child(hint(
                tr(
                    zh,
                    "尚未在此处创建终端。",
                    "No terminals have been created here.",
                ),
                p,
            ));
        }
        for session in sessions {
            let id = &session.id;
            let cwd = string(&runs[id], "cwd").to_owned();
            let show = id.clone();
            let close = id.clone();
            let force = id.clone();
            let mut r = row()
                .child(labels(session.title.clone(), cwd.clone(), p))
                .child(
                    button(format!("tool-show-{id}"), tr(zh, "显示", "Show"), p).on_click(
                        cx.listener(move |s, _, _, cx| {
                            s.show_tool(show.clone(), cwd.clone(), "focused".into(), cx)
                        }),
                    ),
                );
            if !crate::sidebar::ended(&session) {
                r = r
                    .child(
                        button(format!("tool-end-{id}"), tr(zh, "结束", "End"), p).on_click(
                            cx.listener(move |s, _, _, cx| s.stop_tool(close.clone(), false, cx)),
                        ),
                    )
                    .child(
                        button(format!("tool-force-{id}"), tr(zh, "强制", "Force"), p).on_click(
                            cx.listener(move |s, _, _, cx| {
                                s.draft["forceTool"] = json!(force);
                                cx.notify()
                            }),
                        ),
                    );
            }
            c = c.child(r);
            if self.draft["forceTool"] == id.as_str() {
                let id = id.clone();
                c=c.child(labels(tr(zh,"强制停止终端？","Force stop terminal?"),tr(zh,"这会立即停止该终端，未保存的命令行工作可能丢失。","This immediately stops this terminal. Unsaved command-line work may be lost."),p))
                 .child(row().child(button("tool-force-cancel",tr(zh,"取消","Cancel"),p).on_click(cx.listener(|s,_,_,cx|{s.draft["forceTool"]=Value::Null;cx.notify()})))
                 .child(button("tool-force-confirm",tr(zh,"强制","Force"),p).on_click(cx.listener(move|s,_,_,cx|s.stop_tool(id.clone(),true,cx)))));
            }
        }
        c
    }

    pub(super) fn tools(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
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
            if id != "ask" {
                chat = chat.child(mac::inset_separator(p.into()));
            }
            let key = format!("chatTools.{id}");
            let on = settings.extra.get(&key).and_then(Value::as_bool) != Some(false);
            let name = tr(zh, cn, en);
            chat = chat.child(
                row()
                    .min_h(px(42.))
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
        // Generated UI is deliberately opt-in. Unlike the existing tools it
        // lives in the runtime's nested chatTools object, so keep the patch
        // nested as well instead of using the legacy dotted-key convention.
        let generated_ui = settings
            .extra
            .get("chatTools")
            .and_then(Value::as_object)
            .and_then(|tools| tools.get("generatedUi"))
            .and_then(Value::as_bool)
            == Some(true);
        let generated_name = tr(zh, "生成式界面", "Generated UI");
        chat = chat.child(mac::inset_separator(p.into())).child(
            row()
                .min_h(px(42.))
                .child(labels(
                    generated_name,
                    tr(
                        zh,
                        "让后续对话生成卡片和图表。已有内容始终可以显示。",
                        "Enable cards and charts in future chats. Existing blocks always render.",
                    ),
                    p,
                ))
                .child(self.settings_toggle(
                    "generated-ui-switch",
                    generated_name,
                    generated_ui,
                    json!({"chatTools":{"generatedUi":!generated_ui}}),
                    true,
                    cx,
                )),
        );
        let chat = self.indexed_card("settings-tools", chat);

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
            let project_id = project.id.clone();
            let window = w.window_handle();
            let git = row()
                .child(labels(
                    tr(zh, "内建 Git", "Built-in Git"),
                    tr(
                        zh,
                        "检查选中的项目，然后打开本地文件和更改。",
                        "Check the selected project, then open its local files and changes.",
                    ),
                    p,
                ))
                .child(
                    button(
                        "settings-tool-git",
                        tr(zh, "打开文件与更改", "Open files & changes"),
                        p,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let id = project_id.clone();
                        s.run(
                            "git.status",
                            json!({"projectId":id}),
                            "settings-tool-git",
                            move |_, _, cx| {
                                let owner = cx.weak_entity();
                                cx.defer(move |cx| {
                                    let _ = window.update(cx, |_, w, cx| {
                                        let _ = owner.update(cx, |s, cx| s.git_sheet(id, w, cx));
                                    });
                                });
                            },
                            cx,
                        );
                    })),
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
                            .on_click(move |_, _, cx| cx.open_with_system(Path::new(&path))),
                        ),
                );
            }
            ext = ext.child(git);
        }
        column()
            .child(chat)
            .child(ext)
            .when(!peer, |v| v.child(self.terminal_tools(selected, zh, w, cx)))
    }
}
