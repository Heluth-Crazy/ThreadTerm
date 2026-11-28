use futures::StreamExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::component::input::{Input, InputEvent, InputState};
use serde_json::{Value, json};
use threadterm_client::protocol::{ChatItem, InboxItem, Session};

use crate::palette::Palette;
use crate::shell::Shell;
use crate::store::{LeaseState, Store, StoreEvent, operation_id};
use crate::turns::Approval;
use crate::{icon, tile};

pub(crate) fn section(title: &str, p: Palette) -> Div {
    div()
        .flex_none()
        .mt(px(26.))
        .mb(px(8.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.faint)
        .child(SharedString::from(title.to_owned()))
}

pub(crate) fn row(p: Palette) -> Div {
    div()
        .flex_none()
        .min_h(px(48.))
        .px(px(14.))
        .py(px(8.))
        .flex()
        .items_center()
        .gap(px(12.))
        .border_b_1()
        .border_color(p.border)
}

pub(crate) fn labels(title: &str, detail: Option<&str>, p: Palette) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            div()
                .text_size(px(13.))
                .text_color(p.text)
                .child(SharedString::from(title.to_owned())),
        )
        .when_some(detail.map(str::to_owned), |this, detail| {
            this.child(
                div()
                    .text_size(px(11.5))
                    .text_color(p.muted)
                    .child(SharedString::from(detail)),
            )
        })
}

mod catalogue;
mod history;
mod inbox;

pub(crate) use catalogue::TerminalsPage;
pub(crate) use inbox::{
    InboxPage, InboxReceipts, SupervisionMonitor, inbox_label, page_snapshot, session_time,
    sync_supervision,
};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScopedVisibility {
    #[serde(flatten)]
    entry: threadterm_client::protocol::CatalogVisibility,
    project_id: Option<String>,
    worktree_path: Option<String>,
}

impl Store {
    pub(crate) fn current_terminal(&self, session: &Session) -> bool {
        session.code_review.is_none() && self.page_visibility(session) == "active"
    }

    /// The shared default predicate for 全部会话. Keep this separate from the
    /// count so the page, its sidebar badge and landing summary cannot drift.
    pub(crate) fn catalogue_session(&self, session: &Session) -> bool {
        session.code_review.is_none()
            && session.group.is_none()
            && !session.archived
            && self.page_visibility(session) == "active"
    }

    /// Group summaries do not carry their parent catalogue visibility. Resolve
    /// it from the same project/worktree scopes as member sessions so a room in
    /// an archived or removed branch cannot leak into the default count.
    pub(crate) fn group_page_visibility(
        &self,
        group: &threadterm_client::protocol::group::GroupSummary,
    ) -> &'static str {
        let visibility = |kind: &str, id: &str| {
            self.visibility
                .get(&(kind.to_owned(), id.to_owned()))
                .map(String::as_str)
        };
        let project = group.project_id.as_deref();
        let folder = group.worktree_path.as_deref().or_else(|| {
            self.projects
                .iter()
                .find(|candidate| Some(candidate.id.as_str()) == project)
                .map(|candidate| candidate.path.as_str())
        });
        let tree = project.zip(folder).and_then(|(project, path)| {
            self.worktree_visibility
                .get(&(project.to_owned(), crate::sidebar::canonical(path)))
                .map(String::as_str)
        });
        let scopes = [project.and_then(|id| visibility("project", id)), tree];
        if scopes.contains(&Some("removed")) {
            "removed"
        } else if scopes.contains(&Some("archived")) {
            "archived"
        } else {
            "active"
        }
    }

    pub(crate) fn catalogue_group(
        &self,
        group: &threadterm_client::protocol::group::GroupSummary,
    ) -> bool {
        self.group_page_visibility(group) == "active"
    }

    /// The default 全部会话 set. Sidebar, landing and the page use this same
    /// definition so their counts never imply a different list.
    pub(crate) fn catalogue_count(&self) -> usize {
        self.sessions
            .iter()
            .filter(|session| self.catalogue_session(session))
            .count()
            + self
                .groups
                .iter()
                .filter(|group| self.catalogue_group(group))
                .count()
    }

    pub(crate) fn apply_page_visibility(&mut self, rows: Vec<ScopedVisibility>) {
        self.visibility.clear();
        self.worktree_visibility.clear();
        for row in rows {
            let entry = row.entry;
            if entry.visibility == "active" {
                continue;
            }
            if entry.kind == "worktree"
                && let (Some(project), Some(path)) = (row.project_id, row.worktree_path)
            {
                self.worktree_visibility.insert(
                    (project, crate::sidebar::canonical(&path)),
                    entry.visibility.clone(),
                );
            }
            self.visibility
                .insert((entry.kind, entry.id), entry.visibility);
        }
    }

    /// The page catalogue follows visibleCatalogSnapshot, including the visibility of ancestors.
    pub(crate) fn page_visibility(&self, session: &Session) -> &'static str {
        let visibility = |kind: &str, id: &str| {
            self.visibility
                .get(&(kind.to_owned(), id.to_owned()))
                .map(String::as_str)
        };
        let project = session.project_id.as_deref();
        let folder = session.worktree_path.as_deref().or_else(|| {
            self.projects
                .iter()
                .find(|p| Some(p.id.as_str()) == project)
                .map(|p| p.path.as_str())
        });
        let tree = project.zip(folder).and_then(|(project, path)| {
            self.worktree_visibility
                .get(&(project.to_owned(), crate::sidebar::canonical(path)))
                .map(String::as_str)
        });
        let scopes = [
            visibility("session", &session.id),
            project.and_then(|id| visibility("project", id)),
            tree,
        ];
        if scopes.contains(&Some("removed")) {
            "removed"
        } else if session.archived || scopes.contains(&Some("archived")) {
            "archived"
        } else {
            "active"
        }
    }
}

#[cfg(test)]
mod catalogue_count_tests {
    use super::Store;
    use serde_json::json;
    use threadterm_client::protocol::{Session, group::GroupSummary};

    fn session(id: &str, archived: bool, group: serde_json::Value) -> Session {
        serde_json::from_value(json!({
            "id":id,
            "projectId":null,
            "worktreePath":null,
            "title":id,
            "provider":"codex",
            "mode":"chat",
            "status":"idle",
            "cols":null,
            "rows":null,
            "createdAt":"",
            "updatedAt":"",
            "archived":archived,
            "pinned":false,
            "bookmarked":false,
            "organizationRevision":0,
            "nativeId":null,
            "intent":null,
            "readOnly":false,
            "followed":false,
            "released":false,
            "sortOrder":null,
            "activity":null,
            "delegation":null,
            "group":group,
            "run":null,
            "codeReview":null,
            "terminalAgent":null
        }))
        .unwrap()
    }

    #[test]
    fn default_count_includes_rooms_once_and_excludes_member_sessions() {
        let ordinary = session("ordinary", false, serde_json::Value::Null);
        let member = session("member", false, json!({"id":"room","handle":"codex"}));
        let archived = session("archived", true, serde_json::Value::Null);
        let mut room: GroupSummary = serde_json::from_value(json!({
            "id":"room",
            "title":"Room",
            "projectId":null,
            "worktreePath":null,
            "updatedAt":"",
            "members":[{"sessionId":"member","provider":"codex","handle":"codex","state":"idle"}]
        }))
        .unwrap();
        let mut store = Store::fixture(Vec::new(), vec![ordinary, member, archived]);
        store.groups = vec![room.clone()];
        assert_eq!(store.catalogue_count(), 2);
        room.project_id = Some("project".into());
        store.groups = vec![room];
        store
            .visibility
            .insert(("project".into(), "project".into()), "archived".into());
        assert_eq!(store.catalogue_count(), 1);
    }
}
