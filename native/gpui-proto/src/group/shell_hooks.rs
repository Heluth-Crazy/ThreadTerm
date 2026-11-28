use super::*;
use crate::group::{self, Form, FormTarget, Room};

impl Shell {
    pub fn group_form(
        &mut self,
        target: FormTarget,
        project: Option<String>,
        cwd: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shell = cx.weak_entity();
        let store = self.store.clone();
        let p = self.p;
        self.picker = None;
        self.group_overlay = Some(cx.new(|cx| Form::new(target, (project, cwd), store, shell, p, w, cx)).into());
        cx.notify();
    }

    pub fn start_group(&mut self, project: Option<String>, source: Option<String>, w: &mut Window, cx: &mut Context<Self>) {
        let seed = source.and_then(|id| self.sessions.iter().find(|s| s.id == id));
        let project = seed
            .and_then(|s| s.project_id.clone())
            .or(project)
            .or_else(|| self.active_project())
            .or_else(|| self.projects.first().map(|p| p.id.clone()));
        let cwd = seed
            .and_then(|s| s.worktree_path.clone())
            .or_else(|| {
                self.projects
                    .iter()
                    .find(|p| Some(&p.id) == project.as_ref())
                    .map(|p| p.path.clone())
            })
            .unwrap_or_default();
        let target = FormTarget::Create {
            source: seed.map(|s| (s.id.clone(), s.provider.clone())),
        };
        self.group_form(target, project, cwd, w, cx);
    }

    pub fn group_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.close_picker(cx);
        self.open_settings("agents", w, cx);
    }

    pub fn open_group(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        let key = group::tab_key(id);
        if !self.rooms.contains_key(&key) {
            let summary = self.store.read(cx).groups.iter().find(|g| g.id == id);
            let title = summary
                .map(|g| g.title.clone())
                .unwrap_or_else(|| if self.zh { "群聊".into() } else { "Group chat".into() });
            let store = self.store.clone();
            let shell = cx.weak_entity();
            let p = self.p;
            let room = cx.new(|cx| Room::new(id.into(), title, store, shell, p, w, cx));
            self.rooms.insert(key.clone(), room);
        }
        self.open_session(key, w, cx);
    }

    /// Opens a room and reveals an exact message returned by `group.read`.
    /// The room owns older-page continuation so this shell hook performs no
    /// duplicate reads and cannot navigate away while the target is loading.
    pub(crate) fn open_group_message(
        &mut self,
        group_id: String,
        message_id: String,
        query: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_group(&group_id, w, cx);
        let key = group::tab_key(&group_id);
        if let Some(room) = self.rooms.get(&key).cloned() {
            room.update(cx, |room, cx| {
                room.jump_to_message(&message_id, &query, cx);
            });
        }
    }

    pub(super) fn visible_room(&self, key: Option<&str>, cx: &mut App) {
        for (id, room) in &self.rooms {
            if room.read(cx).is_visible() != (Some(id.as_str()) == key) {
                room.update(cx, |room, cx| room.set_visible(Some(id.as_str()) == key, cx));
            }
        }
    }

    pub fn group_file(&mut self, tab: &str, path: String, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Session || self.active.as_deref() != Some(tab) {
            return;
        }
        if self.panel_view(cx) != Some(WbView::Files) {
            self.toggle_panel(WbView::Files, w, cx);
        }
        if let Some(panel) = self.wb() {
            panel.update(cx, |p, cx| p.open_file(path, None, cx));
        }
    }

    pub(super) fn group_scope(&self, cx: &App) -> Option<WbScope> {
        let id = self.active.as_ref()?.strip_prefix("group:")?;
        let summary = self
            .rooms
            .get(self.active.as_ref()?)?
            .read(cx)
            .summary()
            .or_else(|| self.groups.iter().find(|g| g.id == id))?;
        Some(WbScope {
            project_id: summary.project_id.clone()?,
            worktree_path: summary.worktree_path.clone(),
        })
    }

    pub(super) fn group_header_session(&self, cx: &App) -> Option<&threadterm_client::protocol::Session> {
        let key = self.active.as_ref()?;
        let group_id = key.strip_prefix("group:")?;
        let member_id = self
            .rooms
            .get(key)
            .and_then(|room| room.read(cx).summary().and_then(|summary| summary.members.first()).map(|member| member.session_id.clone()))
            .or_else(|| self.groups.iter().find(|group| group.id == group_id).and_then(|group| group.members.first()).map(|member| member.session_id.clone()))?;
        self.sessions.iter().find(|session| session.id == member_id)
    }

    pub(super) fn group_run_scope(&self) -> Option<(String, String)> {
        let id = self.active.as_deref()?.strip_prefix("group:")?;
        let group = self.groups.iter().find(|group| group.id == id)?;
        let project = group.project_id.clone()?;
        let cwd = group
            .worktree_path
            .clone()
            .or_else(|| self.projects.iter().find(|candidate| candidate.id == project).map(|candidate| candidate.path.clone()))?;
        Some((project, cwd))
    }
}
