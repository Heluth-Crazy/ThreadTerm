use super::*;
impl Dialog {
    fn export_settings(&mut self, cx: &mut Context<Self>) {
        let path =
            cx.prompt_for_new_path(std::path::Path::new("."), Some("threadterm-settings.json"));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = path.await {
                let _ = this.update(cx, |s, cx| {
                    s.run(
                        "settings.export",
                        json!({}),
                        "export",
                        move |s, v, _| {
                            let result = (|| -> anyhow::Result<()> {
                                use std::io::Write;
                                let mut file = tempfile::NamedTempFile::new_in(
                                    path.parent().unwrap_or(std::path::Path::new(".")),
                                )?;
                                file.write_all(&serde_json::to_vec_pretty(&v)?)?;
                                file.persist(&path)?;
                                Ok(())
                            })();
                            s.issue = Some(match result {
                                Ok(()) => path.display().to_string(),
                                Err(e) => e.to_string(),
                            })
                        },
                        cx,
                    )
                });
            }
        })
        .detach()
    }
    pub(super) fn data(&mut self, zh: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let status = self.resource("data.status");
        let procs = self.resource("session.processes");
        let list = &procs["sessions"];
        let count = items(list).count();
        let val = self
            .store
            .read(cx)
            .settings
            .extra
            .get("sessions.idleReleaseMinutes")
            .and_then(Value::as_i64)
            .unwrap_or(30);
        let title = tr(zh, "运行中的智能体", "Running agents");
        let options = [0, 15, 30, 60, 120]
            .into_iter()
            .map(|v| {
                (
                    v.to_string(),
                    if v == 0 {
                        tr(zh, "关闭", "Off").into()
                    } else {
                        format!("{} {}", v, tr(zh, "分钟", "min"))
                    },
                )
            })
            .collect();
        let mut agents=card(p).child(row().child(labels(title,if count==0{tr(zh,"没有运行中的智能体进程。","No agent processes are running.").into()}else{format!("{count} {}",tr(zh,"个进程","processes"))},p))
            .child(div().child(tr(zh,"空闲会话释放时间","Release idle sessions after")).child(self.select("idle-release",options,&val.to_string(),|s,v,_,cx|s.patch(json!({"sessions.idleReleaseMinutes":v.parse::<u64>().unwrap_or(30)}),cx),cx))));
        if items(list).any(|v| v["idle"] == true) {
            agents = agents.child(
                button(
                    "release-idle",
                    tr(zh, "停止空闲会话", "Stop idle sessions"),
                    p,
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.run(
                        "session.releaseIdle",
                        json!({"operationId":operation_id()}),
                        "release-idle",
                        |s, _, cx| s.load("session.processes", cx),
                        cx,
                    )
                })),
            )
        }
        for v in items(list) {
            let id = string(v, "sessionId").to_owned();
            let open = id.clone();
            let name = self
                .store
                .read(cx)
                .session(&id)
                .map(|s| s.title.as_str())
                .unwrap_or(&id);
            agents =
                agents.child(
                    row()
                        .child(button(format!("open-{id}"), name.to_owned(), p).on_click(
                            cx.listener(move |s, _, w, cx| {
                                let _ = s.shell.update(cx, |sh, cx| {
                                    sh.close_settings(w, cx);
                                    sh.open_session(open.clone(), w, cx)
                                });
                            }),
                        ))
                        .child(
                            button(format!("release-{id}"), tr(zh, "停止", "Stop"), p).when(
                                v["blocked"].is_null(),
                                |d| {
                                    d.on_click(cx.listener(move |s, _, _, cx| {
                                        s.run(
                                            "session.releaseResources",
                                            json!({"sessionId":id,"operationId":operation_id()}),
                                            "release",
                                            |s, _, cx| s.load("session.processes", cx),
                                            cx,
                                        )
                                    }))
                                },
                            ),
                        ),
                );
        }
        let mut inventory = card(p).child(labels(
            tr(zh, "存储", "Storage"),
            string(status, "root").to_owned(),
            p,
        ));
        for (cn, en, size, count) in [
            (
                "会话与项目数据库",
                "Session & project database",
                format!(
                    "{:.1} MB",
                    status["database"]["sizeBytes"].as_f64().unwrap_or(0.) / 1048576.
                ),
                status["counts"]["sessions"].to_string(),
            ),
            (
                "工作区草稿",
                "Workspace drafts",
                tr(zh, "计入数据库", "Included in database").into(),
                status["counts"]["drafts"].to_string(),
            ),
            (
                "主题和偏好",
                "Themes & preferences",
                tr(zh, "计入数据库", "Included in database").into(),
                self.store.read(cx).settings.extra.len().to_string(),
            ),
            ("可重建缓存", "Rebuildable cache", "—".into(), "—".into()),
        ] {
            inventory = inventory.child(
                row()
                    .child(tr(zh, cn, en))
                    .child(hint(size, p))
                    .child(count),
            )
        }
        let bundle = self.field("settings-bundle", "", w, cx);
        let mut import=card(p).child(labels(tr(zh,"设置导入与导出","Import & export settings"),tr(zh,"设置包包含主题、语言、通知、快捷键与终端兼容偏好；不包含会话、输出、密钥、配对设备或审计记录。","Settings bundles include themes, language, notifications, shortcuts and terminal compatibility. They exclude sessions, output, keys, paired devices and audit history."),p))
            .child(button("settings-export",tr(zh,"下载设置 JSON","Download settings JSON"),p).on_click(cx.listener(|s,_,_,cx|s.export_settings(cx))))
            .child(tr(zh,"粘贴设置 JSON 以导入","Paste settings JSON to import")).child(Input::new(&bundle).accessibility_id("settings-bundle"))
            .child(button("import-preview",tr(zh,"验证并查看差异","Validate & preview differences"),p).on_click(cx.listener(|s,_,_,cx|{
                let bundle=s.value("settings-bundle",cx);s.run("settings.import.preview",json!({"bundle":bundle}),"preview",move|s,v,_|{
                    s.draft["importBundle"]=json!(bundle);s.draft["selected"]=json!({});for c in items(&v["changes"]){s.draft["selected"][string(c,"key")]=json!(true)}s.resources.insert("preview",v);
                },cx)
            })));
        let preview = self.resource("preview");
        if preview["valid"] == true {
            for v in items(&preview["changes"]) {
                let k = string(v, "key").to_owned();
                let on = self.draft["selected"][&k] == true;
                import = import.child(
                    row()
                        .child(labels(
                            k.clone(),
                            format!("{} → {}", v["current"], v["incoming"]),
                            p,
                        ))
                        .child(toggle(format!("import-{k}"), k.clone(), on, p).on_click(
                            cx.listener(move |s, _, _, cx| {
                                s.draft["selected"][&k] = json!(!on);
                                cx.notify()
                            }),
                        )),
                )
            }
            import=import.child(button("import-apply",tr(zh,"应用所选栏目","Apply selected sections"),p).on_click(cx.listener(|s,_,_,cx|{
                let keys:Vec<_>=s.draft["selected"].as_object().into_iter().flatten().filter(|(_,on)|**on==true).map(|(k,_)|k).collect();if keys.is_empty(){return}
                s.run("settings.import.apply",json!({"bundle":s.draft["importBundle"],"expectedRevision":s.resource("preview")["currentRevision"],"selected":keys,"operationId":operation_id()}),"apply",|s,_,cx|{s.resources.remove("preview");s.store.update(cx,|s,cx|s.reload(false,cx));},cx)
            })));
        } else if !preview.is_null() {
            import = import.child(hint(
                items(&preview["issues"])
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" · "),
                p,
            ))
        }
        let backup = self.field("backup-path", "", w, cx);
        let backup_card = card(p)
            .child(labels(tr(zh, "备份与诊断", "Backup & diagnostics"), "", p))
            .child(
                button(
                    "backup-save",
                    tr(zh, "备份 ThreadTerm 数据", "Back up ThreadTerm data"),
                    p,
                )
                .on_click(cx.listener(|_, _, _, cx| {
                    let path = cx.prompt_for_new_path(
                        std::path::Path::new("."),
                        Some("threadterm-backup.zip"),
                    );
                    cx.spawn(async move |this, cx| {
                        if let Ok(Ok(Some(path))) = path.await {
                            let _ = this.update(cx, |s, cx| {
                                s.run(
                                    "data.backup",
                                    json!({"targetPath":path,"operationId":operation_id()}),
                                    "backup",
                                    |s, v, _| s.issue = Some(string(&v, "path").to_owned()),
                                    cx,
                                )
                            });
                        }
                    })
                    .detach()
                })),
            )
            .child(tr(zh, "待校验的备份文件", "Backup file to verify"))
            .child(Input::new(&backup).accessibility_id("backup-path"))
            .child(
                button("backup-verify", tr(zh, "校验备份", "Verify backup"), p).on_click(
                    cx.listener(|s, _, _, cx| {
                        s.run(
                            "data.backup.verify",
                            json!({"path":s.value("backup-path",cx)}),
                            "verify",
                            |s, v, _| s.issue = Some(format!("✓ {} bytes", v["sizeBytes"])),
                            cx,
                        )
                    }),
                ),
            );
        column()
            .child(agents)
            .child(inventory)
            .child(import)
            .child(backup_card)
    }
}
