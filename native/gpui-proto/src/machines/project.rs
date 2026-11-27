use super::*;
use gpui_kit::{component::input::Input, prelude::FluentBuilder as _};
use settings::button;

#[derive(serde::Deserialize, Default)]
struct DirectoryList {
    parent: Option<String>,
    entries: Vec<DirectoryEntry>,
}
#[derive(serde::Deserialize)]
struct DirectoryEntry {
    name: String,
    path: String,
    kind: String,
}

pub struct ProjectForm {
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    p: Palette,
    path: Entity<InputState>,
    directories: DirectoryList,
    busy: bool,
    error: Option<String>,
}
impl ProjectForm {
    pub fn new(
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        p: Palette,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut form = Self {
            store,
            shell,
            p,
            path: cx.new(|cx| InputState::new(w, cx).placeholder(r"D:\projects\example")),
            directories: DirectoryList::default(),
            busy: false,
            error: None,
        };
        form.browse(None, w, cx);
        form.path.update(cx, |input, cx| input.focus(w, cx));
        form
    }
    fn browse(&mut self, path: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        self.path.update(cx, |input, cx| {
            input.set_value(path.clone().unwrap_or_default(), window, cx)
        });
        let params = path.map_or_else(|| json!({}), |path| json!({"path":path}));
        let request = self.store.read(cx).request("filesystem.browse", params);
        cx.spawn(async move |this, cx| {
            let result = request
                .await
                .map_err(anyhow::Error::from)
                .and_then(|value| Ok(serde_json::from_value::<DirectoryList>(value)?));
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(list) => s.directories = list,
                    Err(error) => s.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn submit(&mut self, cx: &mut Context<Self>) {
        let path = self.path.read(cx).value().trim().to_string();
        if path.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        let req = self.store.read(cx).request(
            "project.add",
            json!({"path":path,"operationId":operation_id()}),
        );
        cx.spawn(async move |this, cx| {
            let result = req.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(_) => {
                        s.store.update(cx, |store, cx| store.reload_soon(cx));
                        let _ = s.shell.update(cx, |shell, cx| {
                            shell.project_form = None;
                            cx.notify();
                        });
                    }
                    Err(e) => s.error = Some(e.message),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
impl Render for ProjectForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let zh = self.store.read(cx).zh();
        let p = self.p;
        div()
            .id("host-project-form")
            .on_click(|_, _, cx| cx.stop_propagation())
            .w(px(390.))
            .rounded(px(10.))
            .bg(p.raised)
            .p(px(18.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().font_weight(FontWeight::BOLD).child(if zh {
                "添加项目"
            } else {
                "Add project"
            }))
            .child(if zh {
                "此电脑上的文件夹路径"
            } else {
                "Folder path on this computer"
            })
            .child(Input::new(&self.path))
            .child(
                div()
                    .id("host-directories")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .when(!self.path.read(cx).value().is_empty(), |list| {
                        let parent = self.directories.parent.clone();
                        list.child(
                            button("folder-up", if zh { "上一级" } else { "Up one level" }, p)
                                .on_click(
                                    cx.listener(move |s, _, w, cx| s.browse(parent.clone(), w, cx)),
                                ),
                        )
                    })
                    .children(
                        self.directories
                            .entries
                            .iter()
                            .filter(|d| d.kind == "directory")
                            .map(|d| {
                                let path = d.path.clone();
                                button(format!("browse-{path}"), d.name.clone(), p).on_click(
                                    cx.listener(move |s, _, w, cx| {
                                        s.browse(Some(path.clone()), w, cx)
                                    }),
                                )
                            }),
                    ),
            )
            .when_some(self.error.clone(), |r, e| r.child(e))
            .child(
                button("save-project", if zh { "添加" } else { "Add" }, p)
                    .on_click(cx.listener(|s, _, _, cx| s.submit(cx))),
            )
    }
}
pub fn project_overlay(form: Entity<ProjectForm>, cx: &mut Context<Shell>) -> impl IntoElement {
    div()
        .id("host-project-scrim")
        .occlude()
        .absolute()
        .inset_0()
        .bg(hsla(0., 0., 0., 0.35))
        .flex()
        .items_start()
        .justify_center()
        .pt(px(110.))
        .on_click(cx.listener(|s, _, _, cx| {
            s.project_form = None;
            cx.notify();
        }))
        .child(form)
}
