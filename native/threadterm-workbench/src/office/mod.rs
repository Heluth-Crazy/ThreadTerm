//! Read-only file projections. The runtime resolves the workspace scope or the registered
//! external ID. Only the returned Office data reaches a viewer.
mod document;
mod sheet;
mod sheet_window;
mod word;
mod word_parts;
mod word_view;

use crate::{Detail, Language, Target, Workbench, WorkbenchTheme};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::{Value, json};
use std::time::Duration;
use threadterm_client::Client;
use threadterm_mac as mac;

const HIDDEN_RELEASE: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Word,
    Sheet,
}

impl Kind {
    fn from_path(path: &str) -> Option<Self> {
        let name = path.rsplit(['/', '\\']).next()?;
        let (stem, ext) = name.rsplit_once('.')?;
        if stem.is_empty() {
            return None;
        }
        match ext.to_ascii_lowercase().as_str() {
            "docx" | "docm" => Some(Self::Word),
            "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" => Some(Self::Sheet),
            _ => None,
        }
    }
}

struct Source {
    kind: Kind,
    method: &'static str,
    params: Value,
}

impl Source {
    fn for_target(target: &Target, scope: &crate::Scope) -> Option<Self> {
        let kind = Kind::from_path(target.path())?;
        let (method, params) = match target {
            Target::File(path) => (
                match kind {
                    Kind::Word => "filesystem.document.read",
                    Kind::Sheet => "filesystem.sheet.open",
                },
                scope.params(json!({"path": path})),
            ),
            Target::External { id, .. } => (
                match kind {
                    Kind::Word => "filesystem.external.document.read",
                    Kind::Sheet => "filesystem.external.sheet.open",
                },
                json!({"id": id}),
            ),
            _ => return None,
        };
        Some(Self {
            kind,
            method,
            params,
        })
    }
}

impl Workbench {
    pub(super) fn open_office_preview(&mut self, cx: &mut Context<Self>) -> bool {
        if matches!(self.detail, Detail::Office(_)) {
            // Refresh events for the same file must preserve the reader, tabs and scrolling.
            // A navigation, scope change or reconnection already invalidates the detail.
            return true;
        }
        let Some(source) = self
            .target
            .as_ref()
            .and_then(|t| Source::for_target(t, &self.scope))
        else {
            return false;
        };
        self.detail = Detail::Office(cx.new(|_| Preview {
            client: self.client.clone(),
            source,
            reader: None,
            release_timer: None,
            mounts: 0,
            theme: self.theme.clone(),
            lang: self.lang,
        }));
        cx.notify();
        true
    }
}

pub(super) struct Preview {
    client: Client,
    source: Source,
    reader: Option<Reader>,
    release_timer: Option<Task<()>>,
    mounts: usize,
    theme: WorkbenchTheme,
    lang: Language,
}

enum Reader {
    LoadingWord { _task: Task<()> },
    Word(std::sync::Arc<word::WordDocument>),
    FailedWord { error: String, details: bool },
    Sheet(Entity<sheet::SheetPreview>),
}

impl Preview {
    pub(super) fn view(
        entity: &Entity<Self>,
        theme: &WorkbenchTheme,
        lang: Language,
        cx: &mut App,
    ) -> AnyElement {
        entity.update(cx, |this, _| {
            this.theme = theme.clone();
            this.lang = lang;
        });
        entity.clone().into_any_element()
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let method = self.source.method;
        let params = self.source.params.clone();
        self.reader = Some(match self.source.kind {
            Kind::Sheet => {
                let entity = cx.new(|cx| sheet::SheetPreview::new(client, method, params, cx));
                Reader::Sheet(entity)
            }
            Kind::Word => {
                let read = cx.background_spawn(async move {
                    let bytes = document::read(client, method, params).await?;
                    word::parse_docx(bytes)
                });
                let task = cx.spawn(async move |weak, cx| {
                    let result = read.await;
                    let _ = weak.update(cx, |this, cx| {
                        this.reader = Some(match result {
                            Ok(doc) => Reader::Word(std::sync::Arc::new(doc)),
                            Err(error) => Reader::FailedWord {
                                error: error.to_string(),
                                details: false,
                            },
                        });
                        cx.notify();
                    });
                });
                Reader::LoadingWord { _task: task }
            }
        });
    }
}

fn failure_panel<T: 'static>(
    error: &str,
    details: bool,
    theme: &WorkbenchTheme,
    lang: Language,
    cx: &Context<T>,
    reload: fn(&mut T, &mut Context<T>),
    toggle_details: fn(&mut T, &mut Context<T>),
) -> AnyElement {
    let tokens = theme.into();
    div()
        .id("office-error")
        .size_full()
        .overflow_y_scroll()
        .p(px(12.))
        .child(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(8.))
                .child(
                    div()
                        .id("office-error-summary")
                        .role(Role::Status)
                        .child(error_text(error, lang)),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .child(
                            mac::button(
                                "office-reload",
                                tr(lang, "Reload", "重新加载"),
                                tokens,
                                mac::ButtonKind::Default,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    reload(this, cx);
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            mac::button(
                                "office-error-details",
                                tr(lang, "Details", "详情"),
                                tokens,
                                mac::ButtonKind::Ghost,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    toggle_details(this, cx);
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .when(details, |stack| {
                    stack.child(div().text_color(theme.muted).child(error.to_owned()))
                }),
        )
        .into_any_element()
}
impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The shell can hide an entire session or panel while keeping its Workbench alive.
        // Track actual mounts here so every projection shares the same hidden-reader lifetime.
        self.release_timer = None;
        let owner = cx.weak_entity();
        window.use_keyed_state("office-mount", cx, |_, mount: &mut Context<()>| {
            self.mounts += 1;
            mount
                .on_release(move |_, app| {
                    let _ = owner.update(app, |this, cx| {
                        this.mounts -= 1;
                        if this.mounts == 0 {
                            this.release_timer = Some(cx.spawn(async move |weak, cx| {
                                cx.background_executor().timer(HIDDEN_RELEASE).await;
                                let _ = weak.update(cx, |this, _| this.reader = None);
                            }));
                        }
                    });
                })
                .detach();
        });
        if self.reader.is_none() {
            self.start(cx);
        }
        match self.reader.as_ref().unwrap() {
            Reader::LoadingWord { .. } => div()
                .id("office-document-loading")
                .role(Role::Status)
                .p(px(12.))
                .text_color(self.theme.muted)
                .child(tr(self.lang, "Loading document…", "正在加载文档…"))
                .into_any_element(),
            Reader::Word(doc) => word_view::render_document(doc, &self.theme, self.lang),
            Reader::FailedWord { error, details } => failure_panel(
                error,
                *details,
                &self.theme,
                self.lang,
                cx,
                Self::start,
                |this, _| {
                    if let Some(Reader::FailedWord { details, .. }) = &mut this.reader {
                        *details = !*details;
                    }
                },
            ),
            Reader::Sheet(entity) => sheet::SheetPreview::view(entity, &self.theme, self.lang, cx),
        }
    }
}

fn tr(lang: Language, en: &'static str, zh: &'static str) -> &'static str {
    if lang == Language::Chinese { zh } else { en }
}

fn error_text(error: &str, lang: Language) -> &'static str {
    let (en, zh) = if error.contains("file_too_large") {
        (
            "Too large to preview (over 100 MiB).",
            "文件过大，无法预览（超过 100 MiB）。",
        )
    } else if error.contains("document_protected") {
        ("This file is password-protected.", "此文件受密码保护。")
    } else if error.contains("unsupported_document") {
        (
            "Cannot read this file. It may be damaged.",
            "无法读取此文件，它可能已损坏。",
        )
    } else if error.contains("file_changed") {
        (
            "The file changed. Reload the preview.",
            "文件已更改，请重新加载。",
        )
    } else if error.contains("sheet_too_complex")
        || error.contains("sheet_out_of_memory")
        || error.contains("document_too_complex")
    {
        (
            "This file is too complex to preview.",
            "文件内容过于复杂，无法预览。",
        )
    } else if error.contains("sheet_worker_failed") || error.contains("sheet_not_found") {
        (
            "The workbook preview stopped. Reload it.",
            "工作簿预览已停止，请重新加载。",
        )
    } else if error.contains("file_not_found") || error.contains("external_file_unknown") {
        (
            "The file could not be found. Open it again from Files.",
            "找不到此文件。请从文件列表重新打开。",
        )
    } else if error.contains("unknown_method") || error.contains("Unsupported runtime method") {
        (
            "Update ThreadTerm on the computer hosting this file.",
            "请在此文件所在的电脑上更新 ThreadTerm。",
        )
    } else {
        (
            "Could not load the preview. Check the file and reload.",
            "无法加载预览。请检查文件并重新加载。",
        )
    };
    tr(lang, en, zh)
}

#[cfg(test)]
mod tests {
    use super::{Kind, Source, Target};
    use serde_json::json;

    #[test]
    fn only_route_main_supported_extensions() {
        for name in ["a.XLSX", "a.xlSm", "a.xlsb", "a.xls", "a.ODS"] {
            assert_eq!(Kind::from_path(name), Some(Kind::Sheet));
        }
        for name in ["dir/a.DoCx", r"C:\dir\a.docm"] {
            assert_eq!(Kind::from_path(name), Some(Kind::Word));
        }
        for name in [
            "a.doc",
            "a.pdf",
            ".docx",
            "xlsx",
            "a.docx.txt",
            "a.xlsx/noext",
            r"a.docx\noext",
        ] {
            assert_eq!(Kind::from_path(name), None);
        }
    }

    #[test]
    fn document_routes_preserve_scope_and_registration() {
        let scope = crate::Scope {
            project_id: "p".into(),
            worktree_path: Some("root".into()),
        };
        for (path, workspace, external) in [
            (
                "report.docx",
                "filesystem.document.read",
                "filesystem.external.document.read",
            ),
            (
                "table.xlsx",
                "filesystem.sheet.open",
                "filesystem.external.sheet.open",
            ),
        ] {
            let source = Source::for_target(&Target::File(path.into()), &scope).unwrap();
            assert_eq!(source.method, workspace);
            assert_eq!(
                source.params,
                json!({"projectId":"p","worktreePath":"root","path":path})
            );
            let source = Source::for_target(
                &Target::External {
                    id: "registered".into(),
                    path: path.into(),
                },
                &scope,
            )
            .unwrap();
            assert_eq!(source.method, external);
            assert_eq!(source.params, json!({"id":"registered"}));
            assert!(Source::for_target(&Target::Git(path.into(), false), &scope).is_none());
        }
    }
}
