use super::*;
use std::path::Path;

// The runtime filters Electron profile names. Give it just the native settings files,
// so WebView2 site storage and DPAPI-protected computer enrollments stay local.
fn backup_preferences(root: &Path, target: &Path) -> anyhow::Result<tempfile::TempDir> {
    std::fs::create_dir_all(root)?;
    let parent = target
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Invalid backup location"))?;
    anyhow::ensure!(
        !parent.canonicalize()?.starts_with(root.canonicalize()?),
        "Choose a backup location outside ThreadTerm data"
    );
    let staged = tempfile::tempdir()?;
    for name in [
        "browser-preferences.json",
        "settings-tool-runs.json",
        "agent-installs.json",
    ] {
        let source = root.join(name);
        match source.symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                std::fs::copy(source, staged.path().join(name))?;
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(staged)
}

/// A count from data.status; while it loads (or when the runtime leaves it out) a dash, never "null".
fn count_text(value: &Value) -> String {
    value.as_u64().map_or_else(|| "—".to_owned(), |count| count.to_string())
}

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
                        move |s, v, cx| {
                            let result = (|| -> anyhow::Result<()> {
                                use std::io::Write;
                                let mut file = tempfile::NamedTempFile::new_in(
                                    path.parent().unwrap_or(std::path::Path::new(".")),
                                )?;
                                file.write_all(&serde_json::to_vec_pretty(&v)?)?;
                                file.persist(&path)?;
                                Ok(())
                            })();
                            match result {
                                Ok(()) => s.saved_to(&path, cx),
                                Err(e) => s.issue = Some(raw_issue(e)),
                            }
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
        let status = self.resource("data.status").clone();
        let procs = self.resource("session.processes").clone();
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
                            button(format!("release-{id}"), tr(zh, "停止", "Stop"), p)
                                .when(!v["blocked"].is_null(), |d| d.opacity(0.45).cursor_default().tab_stop(false))
                                .when(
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
            crate::shell::menus::display_path(string(&status, "root")),
            p,
        ));
        let table_row = |name: String, size: String, count: String| {
            row()
                .border_b_1()
                .border_color(p.border)
                .py(px(4.))
                .child(div().flex_1().child(name))
                .child(div().w(px(145.)).text_right().child(size))
                .child(div().w(px(64.)).text_right().child(count))
        };
        inventory = inventory.child(
            table_row(
                tr(zh, "类别", "Category").into(),
                tr(zh, "大小", "Size").into(),
                tr(zh, "项目", "Items").into(),
            )
            .font_weight(FontWeight::SEMIBOLD),
        );
        for (cn, en, size, count) in [
            (
                "会话与项目数据库",
                "Session & project database",
                format!(
                    "{:.1} MB",
                    status["database"]["sizeBytes"].as_f64().unwrap_or(0.) / 1048576.
                ),
                count_text(&status["counts"]["sessions"]),
            ),
            (
                "已保存的草稿",
                "Saved drafts",
                tr(zh, "包含在数据库中", "Included in database").into(),
                count_text(&status["counts"]["drafts"]),
            ),
            (
                "主题和偏好",
                "Themes & preferences",
                tr(zh, "包含在数据库中", "Included in database").into(),
                self.resource("setting-count")
                    .as_u64()
                    .map_or_else(|| "—".into(), |n| n.to_string()),
            ),
            ("可重建缓存", "Rebuildable cache", "—".into(), "—".into()),
        ] {
            inventory = inventory.child(table_row(tr(zh, cn, en).into(), size, count))
        }
        let inventory = self.indexed_card("data-storage", inventory);
        let subscribe_bundle = !self.notes.contains_key("settings-bundle");
        let bundle = self
            .notes
            .entry("settings-bundle")
            .or_insert_with(|| {
                cx.new(|cx| gpui_kit::component::input::TextareaState::new(w, cx).auto_grow(3, 8))
            })
            .clone();
        if subscribe_bundle {
            self._subscriptions
                .push(cx.observe(&bundle, |_, _, cx| cx.notify()));
        }
        let text = bundle.read(cx).value().to_string();
        if self.draft["importBundle"]
            .as_str()
            .is_some_and(|old| old != text)
        {
            self.resources.remove("preview");
        }
        let mut import=card(p).child(labels(tr(zh,"设置导入与导出","Import & export settings"),tr(zh,"设置包包含主题、语言、通知、快捷键与终端兼容偏好；不包含会话、输出、密钥、配对设备或审计记录。","Settings bundles include themes, language, notifications, shortcuts and terminal compatibility. They exclude sessions, output, keys, paired devices and audit history."),p))
            .child(button("settings-export",tr(zh,"下载设置 JSON","Download settings JSON"),p).on_click(cx.listener(|s,_,_,cx|s.export_settings(cx))))
            .child(tr(zh,"粘贴设置 JSON 以导入","Paste settings JSON to import")).child(gpui_kit::component::input::Textarea::new(&bundle).accessibility_id("settings-bundle"))
            .child(button("import-preview",tr(zh,"验证并查看差异","Validate & preview differences"),p).on_click(cx.listener(|s,_,_,cx|{
                let bundle=s.notes["settings-bundle"].read(cx).value().to_string();s.run("settings.import.preview",json!({"bundle":bundle}),"preview",move|s,v,_|{
                    s.draft["importBundle"]=json!(bundle);s.draft["selected"]=json!({});for c in items(&v["changes"]){s.draft["selected"][string(c,"key")]=json!(true)}s.resources.insert("preview",v);
                },cx)
            })));
        let preview = self.resource("preview");
        if preview["valid"] == true {
            import = import.child(hint(
                if items(&preview["changes"]).next().is_none() {
                    tr(zh, "设置没有差异。", "There are no settings differences.")
                } else {
                    tr(zh, "选择要导入的栏目。", "Select the sections to import.")
                },
                p,
            ));
            for v in items(&preview["changes"]) {
                let k = string(v, "key").to_owned();
                let on = self.draft["selected"][&k] == true;
                let (label, detail) = if k == "appearanceTypography" {
                    (
                        tr(zh, "字体与字号", "Fonts and sizes").to_owned(),
                        super::typography::import_preview(&v["current"], &v["incoming"], zh),
                    )
                } else {
                    (k.clone(), format!("{} → {}", v["current"], v["incoming"]))
                };
                import = import.child(
                    row()
                        .child(labels(label.clone(), detail, p))
                        .child(toggle(format!("import-{k}"), label, on, p).on_click(
                            cx.listener(move |s, _, _, cx| {
                                s.draft["selected"][&k] = json!(!on);
                                cx.notify()
                            }),
                        )),
                )
            }
            if self.draft["selected"]
                .as_object()
                .is_some_and(|v| v.values().any(|on| *on == true))
            {
                import=import.child(button("import-apply",tr(zh,"应用所选栏目","Apply selected sections"),p).on_click(cx.listener(|s,_,_,cx|{
                let keys:Vec<_>=s.draft["selected"].as_object().into_iter().flatten().filter(|(_,on)|**on==true).map(|(k,_)|k).collect();if keys.is_empty(){return}
                s.run("settings.import.apply",json!({"bundle":s.draft["importBundle"],"expectedRevision":s.resource("preview")["currentRevision"],"selected":keys,"operationId":operation_id()}),"apply",|s,_,cx|{s.resources.remove("preview");s.store.update(cx,|s,cx|s.reload(false,cx));},cx)
            })));
            }
        } else if !preview.is_null() {
            import = import.child(hint(
                items(&preview["issues"])
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" · "),
                p,
            ))
        }
        if !preview.is_null() {
            import = import.child(
                button("import-cancel", tr(zh, "取消", "Cancel"), p).on_click(cx.listener(
                    |s, _, _, cx| {
                        s.resources.remove("preview");
                        s.draft["selected"] = json!({});
                        cx.notify()
                    },
                )),
            );
        }
        let import = self.indexed_card("settings-export", import);
        let backup = self.field("backup-path", "", w, cx);
        if let Some(path) = self.draft["newBackup"].take().as_str() {
            backup.update(cx, |v, cx| v.set_value(path.to_owned(), w, cx));
        }
        let backup_card = card(p)
            .child(labels(tr(zh, "备份与诊断", "Backup & diagnostics"), "", p))
            .child(
                button(
                    "backup-save",
                    tr(zh, "备份 ThreadTerm 数据", "Back up ThreadTerm data"),
                    p,
                )
                .on_click(cx.listener(move |_, _, _, cx| {
                    let path = cx.prompt_for_new_path(
                        std::path::Path::new("."),
                        Some("threadterm-v3-backup.sqlite3"),
                    );
                    cx.spawn(async move |this, cx| {
                        if let Ok(Ok(Some(path))) = path.await {
                            let _ = this.update(cx, |s, cx| {
                                let Some(root) = crate::browser::native_root() else {
                                    s.issue = Some(tr(zh, "找不到本机数据目录", "The native data folder is unavailable").into());
                                    cx.notify();
                                    return;
                                };
                                let staged = match backup_preferences(&root, &path) {
                                    Ok(staged) => staged,
                                    Err(error) => {
                                        s.issue = Some(raw_issue(error));
                                        cx.notify();
                                        return;
                                    }
                                };
                                s.run(
                                    "data.backup",
                                    json!({"targetPath":path,"desktopDataRoot":staged.path(),"operationId":operation_id()}),
                                    "backup",
                                    move |s, v, cx| { drop(staged); s.draft["newBackup"] = v["path"].clone(); s.saved_to(std::path::Path::new(string(&v, "path")), cx); s.load("data.status",cx); },
                                    cx,
                                )
                            });
                        }
                    })
                    .detach()
                })),
            )
            .child(button("diagnostics-export",tr(zh,"导出诊断","Export diagnostics"),p).on_click(cx.listener(|s,_,_,cx|{
                s.run("runtime.snapshot",json!({}),"diagnostics-snapshot",|s,snapshot,cx|{
                    let providers: Vec<_> = items(&snapshot["providers"]).map(|v| json!({"id":v["id"],"installed":v["installed"],"version":v["version"],"terminal":v["terminal"],"chat":v["chat"]})).collect();
                    let counts=json!({"projects":items(&snapshot["projects"]).count(),"sessions":items(&snapshot["sessions"]).count(),"providers":providers.len()});
                    s.run("runtime.health",json!({}),"diagnostics-health",move|s,health,cx| {
                        s.export_json("threadterm-v3-diagnostics.json",json!({"version":env!("CARGO_PKG_VERSION"),"platform":std::env::consts::OS,"runtime":health,"counts":counts,"providers":providers}),cx)
                    },cx)
                },cx)
            })))
            .child(tr(zh, "待校验的备份文件", "Backup file to verify"))
            .child(mac::inline_control(Input::new(&backup)).accessibility_id("backup-path"))
            .child(
                button("backup-verify", tr(zh, "校验备份", "Verify backup"), p).on_click(
                    cx.listener(|s, _, _, cx| {
                        s.run(
                            "data.backup.verify",
                            json!({"path":s.value("backup-path",cx)}),
                            "verify",
                            |s, v, cx| {
                                let zh = s.store.read(cx).zh();
                                let bytes = v["sizeBytes"].as_u64().unwrap_or_default();
                                s.status = Some(if zh { format!("备份完整，共 {bytes} 字节。") } else { format!("The backup is complete: {bytes} bytes.") });
                            },
                            cx,
                        )
                    }),
                ),
            );
        let backup_card = self.indexed_card("backup-diagnostics", backup_card);
        column()
            .child(agents)
            .child(inventory)
            .child(import)
            .child(backup_card)
    }
}

#[cfg(test)]
mod tests {
    use super::backup_preferences;

    #[test]
    fn backup_stages_only_portable_native_preferences() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("profile");
        std::fs::create_dir(&root).unwrap();
        for name in [
            "machines.json",
            "browser-recent.json",
            "browser-preferences.json",
        ] {
            std::fs::write(root.join(name), "{}").unwrap();
        }
        let staged = backup_preferences(&root, &temp.path().join("backup.sqlite3")).unwrap();
        assert_eq!(std::fs::read_dir(staged.path()).unwrap().count(), 1);
        assert!(staged.path().join("browser-preferences.json").is_file());
        assert!(backup_preferences(&root, &root.join("backup.sqlite3")).is_err());
    }
}
