//! Desktop-style project scope menu for the catalogue header ellipsis.
//!
//! This stays view-local: scope filtering and folding must not change a
//! session's workbench/run scope. The caller supplies the relative/deferred
//! anchor and owns Escape handling; this component owns its click-outside close.

use super::*;
use crate::icon;
use serde_json::json;
use threadterm_mac as mac;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CatalogueFold {
    Collapse,
    Current,
    Expand,
}

impl Shell {
    /// A 280px catalogue scope popover. Render it inside the relative scope
    /// button anchor, wrapped in `deferred`, while `scope_open` is true.
    pub(super) fn catalogue_scope_menu(
        &self,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let active_projects: Vec<_> = self
            .projects
            .iter()
            .filter(|project| {
                self.visibility
                    .get(&(String::from("project"), project.id.clone()))
                    .is_none_or(|state| state == "active")
            })
            .cloned()
            .collect();
        let archived_projects: Vec<_> = self
            .projects
            .iter()
            .filter(|project| {
                self.visibility
                    .get(&(String::from("project"), project.id.clone()))
                    .is_some_and(|state| state == "archived")
            })
            .cloned()
            .collect();
        let selected = self.catalogue_state.scope_project.clone();
        let all_projects = match (selected.is_some(), zh) {
            (true, true) => "显示全部项目",
            (true, false) => "Show all projects",
            (false, true) => "全部项目",
            (false, false) => "All projects",
        };
        let auto_settle_days = self
            .store
            .read(cx)
            .settings
            .extra
            .get("sessions.autoSettleDays")
            .and_then(serde_json::Value::as_i64)
            .filter(|days| [0, 3, 7, 14, 30].contains(days))
            .unwrap_or(7);

        let row = move |id: SharedString, label: String, selected: bool| {
            mac::menu_item(id.clone(), label.clone(), p.into(), selected, false)
                .accessibility_id(id)
                .aria_label(label.clone())
        };
        let divider = || mac::separator(p.into());

        let at = self
            .catalogue_state
            .scope_anchor
            .get()
            .map(|bounds| point(bounds.left(), bounds.bottom() + px(2.)))
            .unwrap_or(point(px(10.), px(160.)));
        deferred(
            anchored()
                .position(at)
                .snap_to_window_with_margin(px(8.))
                .child(
                    mac::menu(p.into())
                        .id("catalog-scope-menu")
                        .accessibility_id("catalog-scope-menu")
                        .role(Role::Menu)
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.catalogue_state.scope_open = false;
                            cx.notify();
                        }))
                        .w(px(280.))
                        .max_h(px(400.).min(viewport.height - px(16.)))
                        .max_w(viewport.width - px(16.))
                        .overflow_y_scroll()
                        .child(
                            row(
                                "catalog-add-project".into(),
                                if zh { "添加项目" } else { "Add project" }.into(),
                                false,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.catalogue_state.scope_open = false;
                                this.add_project(window, cx);
                            }))
                            .child(icon("plus", 14., p.muted))
                            .child(if zh {
                                "添加项目…"
                            } else {
                                "Add project…"
                            }),
                        )
                        .child(divider())
                        .child(
                            row(
                                "catalog-scope-all".into(),
                                all_projects.into(),
                                selected.is_none(),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_catalogue_scope_project(None, cx);
                            }))
                            .child(
                                icon("folder", 14., p.muted)
                                    .when(zh, |icon| icon.relative().top(px(-1.))),
                            )
                            .child(all_projects),
                        )
                        .children(active_projects.iter().map(|project| {
                            let project_id = project.id.clone();
                            let project_name = project.name.clone();
                            let is_selected = selected.as_deref() == Some(project_id.as_str());
                            row(
                                SharedString::from(format!("catalog-scope-{project_id}")),
                                project_name.clone(),
                                is_selected,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_catalogue_scope_project(Some(project_id.clone()), cx);
                            }))
                            .child(icon("folder", 14., p.muted))
                            .child(div().min_w_0().truncate().child(project_name))
                        }))
                        .when(
                            self.catalogue_state.mode
                                == super::sidebar_modes::SidebarMode::Worktree,
                            |menu| {
                                menu.child(divider())
                                    .child(
                                        div()
                                            .px(px(8.))
                                            .py(px(3.))
                                            .text_size(px(11.))
                                            .text_color(p.muted)
                                            .child(if zh {
                                                "目录显示"
                                            } else {
                                                "Catalogue display"
                                            }),
                                    )
                                    .child(
                                        row(
                                            "catalog-fold-collapse".into(),
                                            if zh { "全部收起" } else { "Collapse all" }.into(),
                                            false,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.apply_catalogue_fold(CatalogueFold::Collapse, cx);
                                        }))
                                        .child(icon("chevron-right", 14., p.muted))
                                        .child(if zh {
                                            "全部收起"
                                        } else {
                                            "Collapse all"
                                        }),
                                    )
                                    .child(
                                        row(
                                            "catalog-fold-current".into(),
                                            if zh {
                                                "只展开当前"
                                            } else {
                                                "Expand current only"
                                            }
                                            .into(),
                                            false,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.apply_catalogue_fold(CatalogueFold::Current, cx);
                                        }))
                                        .child(icon("target", 14., p.muted))
                                        .child(if zh {
                                            "只展开当前"
                                        } else {
                                            "Expand current only"
                                        }),
                                    )
                                    .child(
                                        row(
                                            "catalog-fold-expand".into(),
                                            if zh { "全部展开" } else { "Expand all" }.into(),
                                            false,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.apply_catalogue_fold(CatalogueFold::Expand, cx);
                                        }))
                                        .child(icon("chevron-down", 14., p.muted))
                                        .child(if zh {
                                            "全部展开"
                                        } else {
                                            "Expand all"
                                        }),
                                    )
                            },
                        )
                        .child(divider())
                        .child(
                            div()
                                .px(px(8.))
                                .py(px(3.))
                                .text_size(px(11.))
                                .text_color(p.muted)
                                .child(if zh {
                                    "自动归档"
                                } else {
                                    "Archive automatically"
                                }),
                        )
                        .children([3_i64, 7, 14, 30, 0].into_iter().map(|days| {
                            let label = if days == 0 {
                                if zh { "从不".into() } else { "Never".into() }
                            } else if zh {
                                format!("{days} 天没动静")
                            } else {
                                format!("After {days} quiet days")
                            };
                            row(
                                SharedString::from(format!("catalog-auto-settle-{days}")),
                                label.clone(),
                                auto_settle_days == days,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_auto_settle_days(days, cx)
                            }))
                            .child(icon("clock", 14., p.muted))
                            .child(label)
                        }))
                        .when(!archived_projects.is_empty(), |element| {
                            element
                                .child(divider())
                                .child(
                                    div()
                                        .px(px(8.))
                                        .py(px(3.))
                                        .text_size(px(11.))
                                        .text_color(p.muted)
                                        .child(if zh {
                                            "已归档项目"
                                        } else {
                                            "Archived projects"
                                        }),
                                )
                                .children(archived_projects.into_iter().map(|project| {
                                    let project_id = project.id.clone();
                                    let name = project.name.clone();
                                    row(
                                        SharedString::from(format!(
                                            "catalog-restore-project-{project_id}"
                                        )),
                                        name.clone(),
                                        false,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.catalogue_state.scope_open = false;
                                        this.set_visibility(
                                            "project",
                                            vec![project_id.clone()],
                                            "active",
                                            cx,
                                        );
                                        cx.notify();
                                    }))
                                    .child(icon("archive-restore", 14., p.muted))
                                    .child(div().min_w_0().truncate().child(name))
                                    .child(div().flex_1())
                                    .child(
                                        div().text_color(p.muted).child(if zh {
                                            "恢复"
                                        } else {
                                            "Restore"
                                        }),
                                    )
                                }))
                        }),
                ),
        )
        .into_any_element()
    }

    fn apply_catalogue_fold(&mut self, mode: CatalogueFold, cx: &mut Context<Self>) {
        self.closed_projects.clear();
        self.closed_branches.clear();
        if mode != CatalogueFold::Expand {
            self.closed_projects
                .extend(self.projects.iter().map(|project| project.id.clone()));
            self.closed_branches.extend(
                self.trees
                    .values()
                    .flatten()
                    .map(|tree| sidebar::canonical(&tree.path)),
            );
        }
        if mode == CatalogueFold::Current {
            let session = self
                .active
                .as_ref()
                .and_then(|id| self.sessions.iter().find(|session| session.id == *id));
            let project_id = session
                .and_then(|session| session.project_id.as_ref())
                .or(self.catalogue_state.scope_project.as_ref());
            if let Some(project) = self
                .projects
                .iter()
                .find(|project| Some(&project.id) == project_id)
            {
                self.closed_projects.remove(&project.id);
                let path = session
                    .and_then(|session| session.worktree_path.as_deref())
                    .unwrap_or(&project.path);
                self.closed_branches.remove(&sidebar::canonical(path));
            }
        }
        for delegation in self
            .sessions
            .iter()
            .filter_map(|session| session.delegation.as_ref())
        {
            let key = format!("delegate:{}", delegation.parent_session_id);
            if mode == CatalogueFold::Expand {
                self.open_folds.insert(key);
            } else {
                self.open_folds.remove(&key);
            }
        }
        self.catalogue_state.scope_open = false;
        self.catalogue_state.tree_scroll.scroll_to_item(0);
        self.persist_all_catalogue_folds();
        cx.notify();
    }

    /// Persists the desktop-compatible preference. The runtime currently stores
    /// this value, but does not expose a desktop-equivalent background scheduler;
    /// choosing a value must therefore not promise automatic processing.
    fn set_auto_settle_days(&mut self, days: i64, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let revision = store.read(cx).settings.revision;
        let request = store
            .read(cx)
            .update_settings(json!({"sessions.autoSettleDays": days}), revision);
        self.catalogue_state.scope_open = false;
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.show_issue(error.message, cx);
                    return;
                }
                store.update(cx, |store, cx| store.reload_soon(cx));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
