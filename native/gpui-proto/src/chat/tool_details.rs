//! Expanded details inside the transcript's existing tool activity rows.
use super::*;
use crate::turns::tool_details::{
    OutputState, ToolFile, ToolImage, ToolKind, project_tool_details,
};

const PREVIEW_LINES: usize = 12;

fn output_preview(output: String, expanded: bool) -> (String, bool, ClipboardItem) {
    let lines: Vec<_> = output.lines().take(PREVIEW_LINES + 1).collect();
    let has_more = lines.len() > PREVIEW_LINES;
    let visible = if has_more && !expanded {
        lines[..PREVIEW_LINES].join("\n")
    } else {
        output.clone()
    };
    (visible, has_more, ClipboardItem::new_string(output))
}

fn project_path(path: &str, root: Option<&str>) -> Option<String> {
    // An absolute tool path can only refer to this checkpoint if it is under
    // the same project or worktree. The checkpoint supplies the spelling to open.
    let path = std::path::Path::new(path);
    let path = if path.is_absolute() {
        path.strip_prefix(root?).ok()?
    } else {
        path
    };
    let path = path.to_str()?;
    let path = path.replace('\\', "/");
    let path = path.strip_prefix("./").unwrap_or(&path);
    if path.is_empty()
        || path.starts_with('/')
        || path.contains(':')
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    Some(path.to_owned())
}

fn file_action(zh: bool, operation: &str) -> Option<&'static str> {
    match operation.to_ascii_lowercase().as_str() {
        "add" | "create" | "added" | "created" | "a" => Some(tr(zh, "新增", "Added")),
        "delete" | "remove" | "deleted" | "removed" | "d" => Some(tr(zh, "删除", "Deleted")),
        "modify" | "update" | "edit" | "modified" | "updated" | "m" => {
            Some(tr(zh, "修改", "Modified"))
        }
        "rename" | "move" | "renamed" | "moved" | "r" => Some(tr(zh, "重命名", "Renamed")),
        _ => None,
    }
}

fn region(
    id: String,
    body: String,
    tokens: mac::Tokens,
    typography: &mac::Typography,
    height: Pixels,
) -> Stateful<Div> {
    mac::group(tokens)
        .id(SharedString::from(id.clone()))
        .accessibility_id(id)
        .min_h(typography.code_size() * 1.55 + px(12.))
        .max_h(height)
        .w_full()
        .overflow_scroll()
        .p(px(6.))
        .child(super::code_text(
            div().whitespace_nowrap().child(body),
            typography,
        ))
}

impl ChatView {
    fn tool_toggle(
        &self,
        id: &str,
        label: &str,
        turn: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = id.to_owned();
        mac::style_button(
            div()
                .id(SharedString::from(key.clone()))
                .accessibility_id(key.clone())
                .role(Role::Button)
                .aria_label(label.to_owned())
                .aria_expanded(self.open_folds.contains(id))
                .track_focus(&self.control_focus(id, cx)),
            self.p.into(),
            mac::ButtonKind::Default,
        )
        .child(label.to_owned())
        .on_click(cx.listener(move |this, _, _, cx| {
            if !this.open_folds.remove(&key) {
                this.open_folds.insert(key.clone());
            }
            this.list.remeasure_items(turn..turn + 1);
            cx.notify();
        }))
    }

    fn render_tool_output(
        &self,
        id: &str,
        output: String,
        turn: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let zh = self.zh;
        let tokens: mac::Tokens = self.p.into();
        let typography = mac::Typography::current(cx);
        let disclosure = format!("{id}-output");
        let expanded = self.open_folds.contains(&disclosure);
        let (body, long, clipboard) = output_preview(output, expanded);
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(tokens.muted)
                            .child(tr(zh, "输出", "Output")),
                    )
                    .when(long, |row| {
                        row.child(self.tool_toggle(
                            &disclosure,
                            if expanded {
                                tr(zh, "收起输出", "Show less")
                            } else {
                                tr(zh, "显示全部输出", "Show all output")
                            },
                            turn,
                            cx,
                        ))
                    })
                    .child(
                        self.question_action(
                            format!("{id}-copy"),
                            tr(zh, "复制输出", "Copy output"),
                            mac::ButtonKind::Default,
                            true,
                            cx,
                        )
                        .on_click(move |_, _, cx| cx.write_to_clipboard(clipboard.clone())),
                    ),
            )
            .child(region(
                format!("{id}-output-body"),
                body,
                tokens,
                &typography,
                if expanded {
                    px(320.)
                } else {
                    typography.code_size() * (PREVIEW_LINES as f32 * 1.55) + px(14.)
                },
            ))
    }

    fn render_tool_file(
        &self,
        id: &str,
        file: ToolFile,
        turn: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let zh = self.zh;
        let tokens: mac::Tokens = self.p.into();
        let typography = mac::Typography::current(cx);
        let checkpoint = self.turns.get(turn).and_then(|turn| {
            let review = turn.review.as_ref()?;
            let entry = self.turn_changes.get(&turn.key)?;
            if entry.from != review.from || entry.to != review.to || self.on_review_turn.is_none() {
                return None;
            }
            let TurnChangesState::Ready(changes) = &entry.state else {
                return None;
            };
            let store = self.store.read(cx);
            let root = store.session(&self.session_id).and_then(|session| {
                session.worktree_path.as_deref().or_else(|| {
                    let project_id = session.project_id.as_ref()?;
                    store
                        .projects
                        .iter()
                        .find(|project| &project.id == project_id)
                        .map(|project| project.path.as_str())
                })
            });
            let target = project_path(&file.path, root)?;
            let path = changes
                .files
                .iter()
                .find(|file| project_path(&file.path, None).as_ref() == Some(&target))?;
            Some((review.clone(), path.path.clone()))
        });
        let patch_id = format!("{id}-patch");
        let patch_open = self.open_folds.contains(&patch_id);
        let path_label = file.path.clone();
        let summary = div()
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .when_some(
                file.operation
                    .as_deref()
                    .and_then(|operation| file_action(zh, operation)),
                |row, op| row.child(div().flex_none().text_color(tokens.muted).child(op)),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{id}-path")))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(file.path)
                    .tooltip(move |_, cx| mac::tip(path_label.clone(), tokens, cx)),
            )
            .when_some(file.additions, |row, count| {
                row.child(
                    div()
                        .flex_none()
                        .text_color(mac::ring_ink(self.p.dark, self.p.running))
                        .child(format!("+{count}")),
                )
            })
            .when_some(file.deletions, |row, count| {
                row.child(
                    div()
                        .flex_none()
                        .text_color(tokens.danger)
                        .child(format!("−{count}")),
                )
            });
        let has_patch = file.patch.as_ref().is_some_and(|patch| !patch.is_empty());
        let has_actions = has_patch || checkpoint.is_some();
        let actions = div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .when(has_patch, |row| {
                row.child(self.tool_toggle(
                    &patch_id,
                    tr(zh, "本次调用的补丁", "Patch from this call"),
                    turn,
                    cx,
                ))
            })
            .when_some(checkpoint, |row, (range, path)| {
                row.child(
                    self.question_action(
                        format!("{id}-diff"),
                        tr(zh, "查看本回合差异", "View this turn’s diff"),
                        mac::ButtonKind::Default,
                        true,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(open) = &this.on_review_turn {
                            open(range.clone(), Some(path.clone()), window, cx);
                        }
                    })),
                )
            });
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(summary)
            .when(has_actions, |column| column.child(actions))
            .when_some(file.patch.filter(|_| patch_open), |column, patch| {
                column.child(region(
                    format!("{patch_id}-body"),
                    patch,
                    tokens,
                    &typography,
                    px(260.),
                ))
            })
    }

    pub(super) fn render_tool_details(
        &mut self,
        step: &turns::Step,
        id: &str,
        turn: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (item, part) = step.tool_source.as_ref()?;
        let part = self
            .items
            .iter()
            .find(|record| &record.id == item)?
            .parts
            .get(*part)?;
        let mut details = project_tool_details(part);
        if details.kind != ToolKind::Command
            && !details.redacted
            && details.files.is_empty()
            && details.images.is_empty()
            && details.json.is_none()
            && details
                .arguments
                .as_ref()
                .is_none_or(|text| text.trim().is_empty())
            && details.output_state != OutputState::Present
        {
            return None;
        }
        let zh = self.zh;
        let tokens: mac::Tokens = self.p.into();
        let typography = mac::Typography::current(cx);
        let mut body = mac::group(tokens)
            .id(SharedString::from(format!("{id}-details")))
            .accessibility_id(format!("{id}-details"))
            .ml(px(24.))
            .p(px(12.))
            .gap(px(6.));
        let note = |message: String| {
            div().text_size(px(12.)).line_height(px(18.)).text_color(tokens.muted).child(message)
        };
        if details.redacted {
            let receipt = match details.output.as_deref() {
                Some("completed" | "allowed") => tr(zh, "已完成", "Completed"),
                Some("running" | "inProgress") => tr(zh, "正在处理", "In progress"),
                Some("failed") => tr(zh, "出错", "Failed"),
                Some("cancelled") => tr(zh, "已取消", "Cancelled"),
                Some("outcome_unknown") => tr(zh, "结果未知", "Outcome unknown"),
                _ => tr(zh, "不可用", "Unavailable"),
            };
            body = body.child(note(format!(
                "{} · {receipt}",
                tr(zh, "页面数据", "Page data")
            )));
        } else {
            if details.kind == ToolKind::Command {
                if let Some(command) = details.command.take().or_else(|| details.arguments.take()) {
                    body = body.child(region(
                        format!("{id}-command"),
                        command,
                        tokens,
                        &typography,
                        px(100.),
                    ));
                }
                if let Some(code) = details.exit_code.filter(|code| *code != 0) {
                    let failure = if zh {
                        format!("出错（退出码 {code}）")
                    } else {
                        format!("Failed (exit code {code})")
                    };
                    body = body.child(
                        div()
                            .text_size(px(12.))
                            .text_color(tokens.danger)
                            .child(failure),
                    );
                }
                match (details.output_state, details.output.take()) {
                    (OutputState::Present, Some(output)) => {
                        body = body.child(self.render_tool_output(id, output, turn, cx));
                    }
                    (OutputState::Waiting, _) => {
                        body = body.child(note(tr(zh, "等待输出", "Waiting for output").into()))
                    }
                    _ => body = body.child(note(tr(zh, "无输出", "No output").into())),
                }
            }
            if !details.files.is_empty() && details.kind == ToolKind::FileChange {
                body = body.children(details.files.into_iter().enumerate().map(|(index, file)| {
                    self.render_tool_file(&format!("{id}-file-{index}"), file, turn, cx)
                }));
            } else if details.kind != ToolKind::Command {
                if let Some(arguments) = details
                    .arguments
                    .filter(|arguments| !arguments.trim().is_empty())
                {
                    body = body
                        .child(note(tr(zh, "参数", "Arguments").into()))
                        .child(region(
                            format!("{id}-arguments"),
                            arguments,
                            tokens,
                            &typography,
                            px(140.),
                        ));
                }
                if details.json.is_none() {
                    if let Some(output) = details.output.filter(|output| !output.trim().is_empty())
                    {
                        body = body.child(self.render_tool_output(id, output, turn, cx));
                    }
                } else {
                    body = body.children(details.fields.into_iter().map(|(key, value)| {
                        code_text(div(), &typography)
                            .min_w_0()
                            .flex()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(px(180.))
                                    .truncate()
                                    .text_color(tokens.muted)
                                    .child(key),
                            )
                            .child(div().min_w_0().child(value))
                    }));
                    if let Some(json) = details.json {
                        let json_id = format!("{id}-json");
                        body = body
                            .child(div().flex().child(self.tool_toggle(
                                &json_id,
                                tr(zh, "JSON 详情", "JSON details"),
                                turn,
                                cx,
                            )))
                            .when(self.open_folds.contains(&json_id), |section| {
                                section.child(region(
                                    format!("{json_id}-body"),
                                    json,
                                    tokens,
                                    &typography,
                                    px(260.),
                                ))
                            });
                    }
                }
            }
        }
        body = body.children(
            details
                .images
                .into_iter()
                .enumerate()
                .map(|(index, image)| {
                    let reference = match image {
                        ToolImage::Inline(url) => ImageRef::Inline(url),
                        ToolImage::Stored(image) => ImageRef::Stored {
                            item_id: image.item_id,
                            part: image.part,
                            index: image.index,
                        },
                    };
                    let image = self.image(turn, &reference, true, cx);
                    match image {
                        Some(ImageSource::Render(image)) => {
                            let size = image.size(0);
                            let tokens: mac::Tokens = self.p.into();
                            mac::markdown_image(tokens)
                                .id(SharedString::from(format!("{id}-image-{index}")))
                                .accessibility_id(format!("{id}-image-{index}"))
                                .role(Role::Image)
                                .aria_label(tr(zh, "工具图片", "Tool image"))
                                .child(
                                    img(image)
                                        .w(px(size.width.0 as f32))
                                        .max_w_full()
                                        .h(px(size.height.0 as f32))
                                        .object_fit(ObjectFit::Contain),
                                )
                                .into_any_element()
                        }
                        _ => {
                            let pending = self.images_pending.contains(&(reference, true));
                            note(
                                if pending {
                                    tr(zh, "正在载入图片…", "Loading image…")
                                } else {
                                    tr(zh, "图片不可用", "Image unavailable")
                                }
                                .into(),
                            )
                            .into_any_element()
                        }
                    }
                }),
        );
        Some(body.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::{output_preview, project_path};

    #[test]
    fn copy_uses_the_complete_output_even_when_the_preview_is_collapsed() {
        let output = (1..=19).map(|n| format!("line {n}\n")).collect::<String>();
        let (preview, has_more, clipboard) = output_preview(output.clone(), false);
        assert!(has_more);
        assert_eq!(preview.lines().count(), 12);
        assert_eq!(clipboard.text().as_deref(), Some(output.as_str()));
        let (expanded, _, clipboard) = output_preview(output.clone(), true);
        assert_eq!(expanded, output);
        assert_eq!(clipboard.text().as_deref(), Some(output.as_str()));
    }

    #[test]
    fn checkpoint_links_only_match_verified_project_paths() {
        assert_eq!(
            project_path("./src\\same-file.rs", None).as_deref(),
            Some("src/same-file.rs")
        );
        assert_eq!(project_path("src/a/../same-file.rs", None), None);
        assert_eq!(
            project_path("D:\\different-project\\src\\same-file.rs", None),
            None
        );
        assert_ne!(
            project_path("src/Case.rs", None),
            project_path("src/case.rs", None)
        );
        let root = std::env::current_dir().unwrap();
        let inside = root.join("src/same-file.rs");
        let outside = root
            .with_file_name("other-project")
            .join("src/same-file.rs");
        assert_eq!(
            project_path(inside.to_str().unwrap(), root.to_str()).as_deref(),
            Some("src/same-file.rs")
        );
        assert_eq!(project_path(outside.to_str().unwrap(), root.to_str()), None);
    }
}
