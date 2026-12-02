//! The desktop-equivalent Workbench landing page.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::new_session::{DraftModeChanged, DraftScope, NewSession, read_last_draft_scope, resolve_draft_scope};
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::store::Store;
use crate::tile;


#[path = "workbench_landing/summary.rs"]
mod summary;

pub struct WorkbenchLanding {
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    pub p: Palette,
    pub(super) draft: Entity<NewSession>,
}

impl WorkbenchLanding {
    pub fn new(
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        p: Palette,
        draft: Entity<NewSession>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&draft, |_, _, _: &DraftModeChanged, cx| cx.notify()).detach();
        Self {
            store,
            shell,
            p,
            draft,
        }
    }
}

impl Render for WorkbenchLanding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let store = self.store.read(cx);
        let zh = store.zh();
        let group = self.draft.read(cx).group_mode();
        let content = if store.loaded && store.projects.is_empty() && store.sessions.is_empty() && !group {
            let shell = self.shell.clone();
            let title = if zh {
                "选择项目目录"
            } else {
                "Choose project directory"
            };
            div().my_auto().max_w_full().flex().flex_col().items_center().gap(px(12.))
                .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD)
                    .child(if zh { "欢迎使用 ThreadTerm" } else { "Welcome to ThreadTerm" }))
                .child(div().text_size(px(13.)).text_color(p.muted)
                    .child(if zh { "选择一个本地目录以开始。选择目录不会运行命令。" }
                        else { "Choose a local directory to get started. Choosing a directory runs no commands." }))
                .child(threadterm_mac::button("welcome-choose-project", title, p.into(), threadterm_mac::ButtonKind::Primary)
                    .accessibility_id("welcome-choose-project").on_click(move |_, window, cx| {
                        let _ = shell.update(cx, |s, cx| s.add_project(window, cx));
                    }))
        } else {
            div()
                .w(px(680.))
                .max_w_full()
                .flex_none()
                .when(group, |col| col.pt(px(56.)))
                .when(!group, |col| col.my_auto().pt(px(32.))
                    .pb(px(32. + f32::from(window.viewport_size().height) * 0.08)))
                .flex()
                .flex_col()
                .child(self.draft.clone())
                .when(!group, |content| content.child(self.session_summary(cx)))
        };
        div()
            .id("workbench-landing")
            .accessibility_id("workbench-landing")
            .role(Role::Group)
            .aria_label(if zh { "工作台" } else { "Workbench" })
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .px(px(24.))
            .bg(p.bg)
            .child(content)
    }
}

fn recent_row(
    session: threadterm_client::protocol::Session,
    projects: &[crate::sidebar::ProjectRow],
    shell: WeakEntity<Shell>,
    p: Palette,
    zh: bool,
) -> Stateful<Div> {
    let id = session.id.clone();
    let project = session
        .project_id
        .as_ref()
        .and_then(|id| projects.iter().find(|project| &project.id == id))
        .map(|project| project.name.clone())
        .unwrap_or_else(|| {
            if zh {
                "未归属".into()
            } else {
                "Unattributed".into()
            }
        });
    let (label, color) = status(&session, p, zh);
    div()
        .id(SharedString::from(format!("landing-recent-{}", session.id)))
        .accessibility_id(format!("landing-recent-{}", session.id))
        .role(Role::Button)
        .aria_label(session.title.clone())
        .tab_stop(true)
        .h(px(32.))
        .flex_none()
        .px(px(8.))
        .rounded(px(6.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .hover(move |style| style.bg(p.fill_hover))
        .on_click(move |_, window, cx| {
            let _ = shell.update(cx, |shell, cx| shell.open_session(id.clone(), window, cx));
        })
        .child(tile(
            if session.mode == "terminal" {
                session.terminal_agent.as_deref().unwrap_or("shell")
            } else {
                &session.provider
            },
            16.,
            &p,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .child(session.title),
        )
        .child(div().text_size(px(12.)).text_color(p.faint).child(format!(
            "{project} · {}",
            crate::pages::session_time(&session.updated_at, zh)
        )))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(12.))
                .text_color(color)
                .child(div().size(px(6.)).rounded_full().bg(color))
                .child(label),
        )
}

fn status(
    session: &threadterm_client::protocol::Session,
    p: Palette,
    zh: bool,
) -> (&'static str, Hsla) {
    if session.read_only {
        return (if zh { "只读" } else { "Read-only" }, p.muted);
    }
    match session.status.as_str() {
        "starting" => (if zh { "正在启动" } else { "Starting" }, p.running),
        "running" => (if zh { "运行中" } else { "Running" }, p.running),
        "idle" => (if zh { "空闲" } else { "Idle" }, p.running),
        "waiting" => (if zh { "等待中" } else { "Waiting" }, p.warning),
        "error" => (if zh { "错误" } else { "Error" }, p.danger),
        "interrupted" => (if zh { "已中断" } else { "Interrupted" }, p.warning),
        _ => (if zh { "已退出" } else { "Exited" }, p.muted),
    }
}

fn read_recents(root: &std::path::Path) -> Vec<String> {
    std::fs::read(root.join("recent-sessions.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
        .unwrap_or_default()
        .into_iter()
        .take(12)
        .collect()
}

pub(super) fn recent_sessions(store: &Entity<Store>, fixture: bool, cx: &App) -> Vec<String> {
    if fixture {
        return Vec::new();
    }
    store
        .read(cx)
        .browser_profile_root()
        .as_deref()
        .map(read_recents)
        .unwrap_or_default()
}

fn touch_recent(recent: &mut Vec<String>, id: &str) {
    recent.retain(|old| old != id);
    recent.insert(0, id.into());
    recent.truncate(8);
}

fn save_recent(root: &std::path::Path, id: &str) -> anyhow::Result<Vec<String>> {
    use std::io::Write;
    std::fs::create_dir_all(root)?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("recent-sessions.lock"))?;
    lock.lock()?;
    let mut recent = read_recents(root);
    touch_recent(&mut recent, id);
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(file.as_file_mut(), &recent)?;
    file.flush()?;
    file.persist(root.join("recent-sessions.json"))?;
    Ok(recent)
}

impl Shell {
    pub(crate) fn register_draft_remedy(
        &mut self,
        terminal_id: String,
        form: Entity<NewSession>,
        cx: &mut Context<Self>,
    ) {
        let embedded = self.picker.is_none();
        self.draft_remedy = Some((terminal_id.clone(), form, embedded));
        self.picker = None;
        self.created(terminal_id, cx);
    }

    pub(crate) fn check_draft_remedy(&mut self, cx: &mut Context<Self>) {
        let Some((terminal_id, form, embedded)) = self.draft_remedy.clone() else {
            return;
        };
        let finished = self
            .store
            .read(cx)
            .session(&terminal_id)
            .is_none_or(|session| {
                session.exit_code.is_some()
                    || matches!(session.status.as_str(), "error" | "interrupted")
            });
        if !finished {
            return;
        }
        // A return only belongs to the terminal that was opened for the remedy.
        if self.page != Page::Session
            || self.catalogue_scope.is_some()
            || self.active.as_deref() != Some(terminal_id.as_str())
        {
            return;
        }
        if self.covered() {
            return;
        }
        self.draft_remedy = None;
        self.return_to_draft(form, embedded, cx);
    }

    fn return_to_draft(
        &mut self,
        form: Entity<NewSession>,
        embedded: bool,
        cx: &mut Context<Self>,
    ) {
        form.update(cx, |form, cx| { form.resume_draft(cx); form.refresh_providers(cx); });
        if embedded {
            self.page = Page::Landing;
            self.catalogue_scope = None;
        } else {
            self.picker = Some(form);
        }
        cx.notify();
    }

    pub(crate) fn finish_draft_remedy(
        &mut self,
        terminal_id: &str,
        was_active: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((id, form, embedded)) = self.draft_remedy.clone() else {
            return;
        };
        if id != terminal_id {
            return;
        }
        self.draft_remedy = None;
        if was_active {
            self.return_to_draft(form, embedded, cx);
        }
    }

    pub(crate) fn open_draft_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.picker.take();
        self.open_settings("agents", window, cx);
        self.picker = draft;
    }

    /// Opens the one draft surface used by sidebar, tabs, landing and palette.
    /// An explicit scope wins, followed by the persisted last successful location.
    pub(crate) fn prepare_new_draft(
        &mut self,
        scope: DraftScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.draft_visit += 1;
        let current_machine = self
            .machine
            .as_ref()
            .map(|machine| machine.id.as_str())
            .unwrap_or("local");
        if let Some(target) = scope
            .machine
            .as_deref()
            .filter(|target| *target != current_machine)
        {
            if let Some(hub) = self.computers.clone() {
                if let Err(error) = hub.update(cx, |hub, cx| {
                    hub.open(target, crate::machines::Action::Draft(scope.clone(), String::new()), cx)
                }) {
                    self.show_issue(error.to_string(), cx);
                }
            } else {
                self.show_issue(if self.zh {
                    "无法打开所选的电脑".into()
                } else {
                    "The selected computer is unavailable".into()
                }, cx);
            }
            return;
        }
        let store = self.store.read(cx);
        let saved_file = read_last_draft_scope(store.browser_profile_root().as_deref());
        let active_agent = self
            .active
            .as_ref()
            .and_then(|id| self.sessions.iter().find(|session| &session.id == id))
            .map(|session| {
                if session.mode == "terminal" {
                    session
                        .terminal_agent
                        .clone()
                        .unwrap_or_else(|| "shell".into())
                } else {
                    session.provider.clone()
                }
            });
        let location = self.panel_scope(cx);
        let current = (location.is_some() || active_agent.is_some()).then(|| DraftScope {
            project_id: location.as_ref().map(|s| s.project_id.clone()),
            worktree_path: location.and_then(|s| s.worktree_path),
            agent: active_agent,
            ..Default::default()
        });
        let mut resolved = resolve_draft_scope(scope, current, saved_file);
        if let Some(project_id) = &resolved.project_id {
            if !store
                .projects
                .iter()
                .any(|project| &project.id == project_id)
            {
                resolved.project_id = None;
                resolved.worktree_path = None;
            }
        }
        self.landing_new_session(
            resolved.project_id,
            resolved.worktree_path,
            resolved.agent,
            String::new(),
            window,
            cx,
        );
    }

    pub(crate) fn open_group_draft(
        &mut self,
        project: Option<String>,
        path: Option<String>,
        seed: Option<threadterm_client::protocol::Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        self.prepare_new_draft(
            DraftScope {
                project_id: project,
                worktree_path: path,
                agent: Some("group".into()),
                ..Default::default()
            },
            window,
            cx,
        );
        let Some(draft) = self.picker.take() else { return };
        draft.update(cx, |form, _| {
            form.attach_group_source(seed);
            form.set_embedded();
        });
        let (store, shell, p) = (self.store.clone(), cx.weak_entity(), self.p);
        self.landing = Some(cx.new(|cx| WorkbenchLanding::new(store, shell, p, draft, window, cx)));
        self.show_page(Page::Landing, window, cx);
    }

    pub(crate) fn created_group_if_draft(
        &mut self,
        form: EntityId,
        visit: Option<u64>,
        id: String,
        notice: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let visible = self.visible_draft(cx).map(|draft| (draft.entity_id(), Some(self.draft_visit)));
        if crate::new_session::should_open_created(visible, (form, visit)) {
            if self.picker.is_none() {
                self.landing = None;
            }
            if let Some(notice) = notice {
                self.created_notices.push((id.clone(), Some(notice)));
            }
            self.created(id, cx);
        } else {
            self.created_notices.push((id, notice));
            cx.notify();
        }
    }

    pub(crate) fn provider_remedy_form(
        &mut self,
        project: Option<String>,
        cwd: Option<String>,
        draft: String,
        provider: &threadterm_client::protocol::ProviderCapability,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<NewSession>> {
        if crate::new_session::availability(provider, self.zh).1 == "settings" {
            self.open_settings("agents", window, cx);
            return None;
        }
        self.landing_new_session(project, cwd, Some(provider.id.clone()), draft, window, cx);
        self.picker.clone()
    }

    pub(crate) fn catalog_sidebar_width(&self) -> f32 {
        if self.fullscreen {
            0.
        } else if self.sidebar_is_rail() {
            52.
        } else {
            244.
        }
    }

    pub(crate) fn sidebar_hidden(&self) -> bool {
        self.fullscreen
    }

    // ux-w2 · carry the active folder into the tab-bar draft.
    pub(super) fn new_session_in_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scope = self
            .catalogue_scope
            .clone()
            .or_else(|| self.panel_scope(cx));
        self.open_new_draft(
            DraftScope {
                project_id: scope.as_ref().map(|scope| scope.project_id.clone()),
                worktree_path: scope.and_then(|scope| scope.worktree_path),
                ..Default::default()
            },
            window,
            cx,
        );
    }

    pub(super) fn remember_session(&mut self, id: &str, cx: &App) {
        if self.store.read(cx).session(id).is_none()
            && !id
                .strip_prefix("group:")
                .is_some_and(|group| self.groups.iter().any(|g| g.id == group))
        {
            return;
        }
        if !self.fixture
            && let Some(root) = self.store.read(cx).browser_profile_root()
            && let Ok(updated) = save_recent(&root, id)
        {
            self.recent_sessions = updated;
        } else {
            touch_recent(&mut self.recent_sessions, id);
        }
    }

    pub(super) fn landing_header(&self, _: &mut Context<Self>) -> Div {
        let p = self.p;
        div()
            .h(px(46.))
            .flex_none()
            .flex()
            .items_center()
            .pl(px(14.))
            .bg(p.bg)
            .border_b_1()
            .border_color(p.border)
            .pr(px(138.))
            .window_control_area(WindowControlArea::Drag)
            .child(
                div()
                    .flex_1()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if self.zh { "工作台" } else { "Workbench" }),
            )
    }

    // parity-p4: creation defaults from the Workbench, with an unsent draft.
    pub(crate) fn landing_new_session(
        &mut self,
        project: Option<String>,
        cwd: Option<String>,
        provider: Option<String>,
        draft: String,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (store, shell) = (self.store.clone(), cx.weak_entity());
        self.picker = Some(cx.new(|_| {
            NewSession::landing(
                store,
                shell,
                self.p,
                self.zh,
                project,
                cwd,
                provider,
                Some(draft),
            )
        }));
        cx.notify();
    }

    // parity-p4: a completed request belongs to the exact form that submitted it.
    pub(crate) fn visible_draft(&self, cx: &App) -> Option<Entity<NewSession>> {
        // ux-w3
        if self.settings_dialog.is_some()
            || self.session_picker.is_some()
            || self.command.is_some()
            || self.project_form.is_some()
        {
            return None;
        }
        self.picker.clone().or_else(|| {
            (self.page == Page::Landing && self.catalogue_scope.is_none())
                .then(|| self.landing.as_ref().map(|l| l.read(cx).draft.clone()))
                .flatten()
        })
    }

    pub(crate) fn created_if_picker(
        &mut self,
        form: EntityId,
        visit: Option<u64>,
        id: String,
        cx: &mut Context<Self>,
    ) {
        if crate::new_session::should_open_created(
            self.visible_draft(cx)
                .map(|draft| (draft.entity_id(), Some(self.draft_visit))),
            (form, visit),
        ) {
            if self.picker.is_none() {
                self.landing = None;
            }
            self.created(id, cx);
        } else {
            self.created_notices.push((id, None));
            cx.notify();
        }
    }

    /// Keeps the landing's empty project state on the same creation flow as the sidebar.
    pub(crate) fn landing_add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shell = cx.weak_entity();
        self.project_form = Some(cx.new(|cx| {
            crate::machines::ProjectForm::new(self.store.clone(), shell, self.p, window, cx)
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod recent_tests {
    use super::{read_recents, save_recent};
    #[test]
    fn recent_files_merge_windows_without_duplicating_session_ids() {
        let root = tempfile::tempdir().unwrap();
        for n in 0..10 {
            save_recent(root.path(), &n.to_string()).unwrap();
        }
        save_recent(root.path(), "6").unwrap();
        assert_eq!(
            read_recents(root.path()),
            ["6", "9", "8", "7", "5", "4", "3", "2"]
        );
    }
}
