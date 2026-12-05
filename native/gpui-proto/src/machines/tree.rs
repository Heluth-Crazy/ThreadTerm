use super::*;
use crate::{
    icon,
    sidebar::{self, ProjectRow},
    tile,
    widgets_status::{StatusWord, status_word},
};
use gpui_kit::prelude::FluentBuilder as _;
use settings::{button, state};
use threadterm_client::protocol::{Session, Worktree};

fn badge(n: usize) -> Div {
    div()
        .px(px(5.))
        .rounded_full()
        .text_size(px(11.))
        .bg(gpui_kit::Hsla::from(rgb(0xffad32)).opacity(0.15))
        .text_color(rgb(0xffad32))
        .child(n.to_string())
}
fn tap(id: String, p: Palette) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .min_h(px(26.))
        .gap(px(6.))
        .rounded(px(5.))
        .cursor_pointer()
        .hover(move |s| s.bg(p.fill_hover))
}
fn toggle(set: &mut HashSet<String>, key: &str) {
    if !set.remove(key) {
        set.insert(key.to_owned());
    }
}
#[derive(Clone, Copy)]
enum Fold {
    Project,
    Branch,
    More,
}
struct Branch<'a> {
    tree: &'a Worktree,
    members: Vec<&'a Session>,
}
fn branches<'a>(
    project: &ProjectRow,
    trees: &'a [Worktree],
    sessions: &[&'a Session],
) -> (Vec<Branch<'a>>, Vec<&'a Session>) {
    let mut rows: Vec<Branch> = vec![];
    for tree in trees {
        let key = sidebar::canonical(&tree.path);
        if let Some(row) = rows
            .iter_mut()
            .find(|r| sidebar::canonical(&r.tree.path) == key)
        {
            if row.tree.missing && !tree.missing {
                row.tree = tree;
            }
        } else {
            rows.push(Branch {
                tree,
                members: vec![],
            });
        }
    }
    let mut loose = vec![];
    for &session in sessions {
        let path = sidebar::canonical(session.worktree_path.as_deref().unwrap_or(&project.path));
        if let Some(row) = rows
            .iter_mut()
            .find(|b| sidebar::canonical(&b.tree.path) == path)
        {
            row.members.push(session);
        } else {
            loose.push(session);
        }
    }
    let newest = |b: &Branch| {
        b.members
            .iter()
            .map(|s| s.created_at.as_str())
            .max()
            .unwrap_or("")
            .to_owned()
    };
    rows.sort_by(|a, b| {
        b.tree
            .is_main
            .cmp(&a.tree.is_main)
            .then_with(|| newest(b).cmp(&newest(a)))
            .then_with(|| a.tree.branch.cmp(&b.tree.branch))
    });
    (rows, loose)
}
fn visible_sessions(store: &Store) -> Vec<&Session> {
    let visible = |kind: &str, id: &str| !store.visibility.contains_key(&(kind.into(), id.into()));
    let projects: HashSet<_> = store
        .projects
        .iter()
        .filter(|p| visible("project", &p.id))
        .map(|p| p.id.as_str())
        .collect();
    store
        .sessions
        .iter()
        .filter(|s| {
            !s.archived
                && visible("session", &s.id)
                && s.project_id
                    .as_deref()
                    .is_none_or(|id| projects.contains(id))
                && !store.trees.values().flatten().any(|w| {
                    Some(&w.path) == s.worktree_path.as_ref() && !visible("worktree", &w.id)
                })
        })
        .collect()
}
struct RemoteRows<'a> {
    hub: Entity<Computers>,
    id: &'a str,
    store: &'a Store,
    folds: &'a Folds,
    p: Palette,
    zh: bool,
    out: Vec<AnyElement>,
}
impl RemoteRows<'_> {
    fn action(&self, key: &str, action: Action, glyph: &str) -> Stateful<Div> {
        let hub = self.hub.clone();
        let id = self.id.to_owned();
        tap(format!("{id}-{key}"), self.p)
            .px(px(4.))
            .child(icon(glyph, 13., self.p.muted))
            .on_click(move |_, _, cx| hub.update(cx, |s, cx| s.show(&id, action.clone(), cx)))
    }
    fn fold(&self, kind: Fold, key: String, name: String, glyph: &str) -> Stateful<Div> {
        let hub = self.hub.clone();
        let id = self.id.to_owned();
        let tag = if glyph.is_empty() { "more" } else { glyph };
        tap(format!("{id}-{tag}-{key}"), self.p)
            .flex_1()
            .min_w_0()
            .when(!glyph.is_empty(), |row| row.child(icon(glyph, 14., self.p.muted)))
            .child(div().truncate().child(name))
            .on_click(move |_, _, cx| {
                hub.update(cx, |s, cx| {
                    let folds = if id == "local" {
                        Some(&mut s.local_folds)
                    } else {
                        s.watches.get_mut(&id).map(|w| &mut w.folds)
                    };
                    if let Some(f) = folds {
                        toggle(
                            match kind {
                                Fold::Project => &mut f.projects,
                                Fold::Branch => &mut f.branches,
                                Fold::More => &mut f.more,
                            },
                            &key,
                        );
                        cx.notify();
                    }
                })
            })
    }
    fn needs(&self, s: &Session) -> usize {
        let inbox = self.store
            .inbox_items
            .iter()
            .filter(|item| item.session_id == s.id && self.store.needs_attention(item))
            .map(|item| item.id.as_str())
            .collect::<HashSet<_>>()
            .len();
        let acceptance = s.delegation.as_ref().is_some_and(|delegate| {
            delegate.state == "completed"
                && self.store.sessions.iter().any(|parent| {
                    parent.id == delegate.parent_session_id
                        && parent.mode == "chat"
                        && parent.delegation.is_none()
                })
                && !self.store.inbox_receipts.accepted_delegations.contains(&delegate.id)
        });
        (inbox + usize::from(acceptance)).max(usize::from(matches!(
            sidebar::activity_state(s),
            "awaiting_input" | "awaiting_approval"
        )))
    }
    fn status(&self, session: &Session) -> Option<StatusWord> {
        StatusWord::for_session(session, self.store)
    }
    fn sessions(&mut self, scope: String, mut members: Vec<&Session>) {
        sidebar::order_sessions(&mut members);
        let ids: HashSet<_> = members.iter().map(|s| s.id.as_str()).collect();
        let roots: Vec<_> = members
            .iter()
            .copied()
            .filter(|s| {
                s.delegation
                    .as_ref()
                    .is_none_or(|d| !ids.contains(d.parent_session_id.as_str()))
            })
            .collect();
        let open = self.folds.more.contains(&scope);
        let mut quiet = 0;
        for s in roots {
            let kids: Vec<_> = members
                .iter()
                .copied()
                .filter(|k| {
                    k.delegation
                        .as_ref()
                        .is_some_and(|d| d.parent_session_id == s.id)
                })
                .collect();
            if self.needs(s) == 0
                && sidebar::attention(s) != "running"
                && !kids
                    .iter()
                    .any(|k| self.needs(k) > 0 || sidebar::attention(k) == "running")
            {
                quiet += 1;
                if quiet > 3 && !open {
                    continue;
                }
            }
            self.session(s, false);
            let key = format!("delegate:{}", s.id);
            let expanded = self.folds.more.contains(&key);
            let (finished, active): (Vec<_>, Vec<_>) = kids.into_iter().partition(|kid| {
                self.needs(kid) == 0
                    && kid.delegation.as_ref().is_some_and(|d| {
                        matches!(
                            d.state.as_str(),
                            "completed" | "failed" | "cancelled" | "interrupted"
                        )
                    })
            });
            for kid in active {
                self.session(kid, true);
            }
            let ended = finished.len();
            if ended > 0 {
                self.out.push(
                    div()
                        .pl(px(52.))
                        .child(self.fold(
                            Fold::More,
                            key,
                            if self.zh {
                                format!("{ended} 个已结束")
                            } else {
                                format!("{ended} finished")
                            },
                            "",
                        ))
                        .into_any_element(),
                );
                if expanded {
                    for kid in finished {
                        self.session(kid, true);
                    }
                }
            }
        }
        if quiet > 3 {
            let n = quiet - 3;
            let name = match (self.zh, open) {
                (true, true) => "收起较早的会话".into(),
                (false, true) => "Hide older sessions".into(),
                (true, false) => format!("更早的 {n} 个会话"),
                _ => format!("{n} older sessions"),
            };
            self.out.push(
                div()
                    .pl(px(36.))
                    .child(self.fold(Fold::More, scope, name, ""))
                    .into_any_element(),
            );
        }
    }
    fn summary(&self, members: &[&Session]) -> Div {
        let needs: usize = members.iter().map(|s| self.needs(s)).sum();
        if needs > 0 {
            return badge(needs);
        }
        if members.iter().any(|s| sidebar::attention(s) == "running") {
            return div().size(px(7.)).rounded_full().bg(self.p.running);
        }
        div()
            .text_size(px(11.))
            .text_color(self.p.muted)
            .child(members.len().to_string())
    }
    fn session(&mut self, s: &Session, nested: bool) {
        let hub = self.hub.clone();
        let id = self.id.to_owned();
        let sid = s.id.clone();
        let status = self.status(s);
        self.out.push(
            tap(format!("{id}-session-{sid}"), self.p)
                .pl(px(if nested { 52. } else { 36. }))
                .pr(px(10.))
                .child(
                    threadterm_mac::status_ring(
                        SharedString::from(format!("{id}-ring-{sid}")),
                        tile(&s.provider, 16., &self.p),
                        16.,
                        (status.is_none() && sidebar::executing(s))
                            .then(|| threadterm_mac::ring_ink(self.p.dark, self.p.running)),
                    )
                    .m(px(-3.)),
                )
                .child(div().flex_1().truncate().child(s.title.clone()))
                .when_some(status, |row, status| row.child(status_word(status, self.zh, self.p)))
                .on_click(move |_, _, cx| {
                    hub.update(cx, |h, cx| h.show(&id, Action::Session(sid.clone()), cx))
                })
                .into_any_element(),
        );
    }
    fn build(mut self) -> Vec<AnyElement> {
        let store = self.store;
        let visible =
            |kind: &str, id: &str| !store.visibility.contains_key(&(kind.into(), id.into()));
        let all = visible_sessions(store);
        for p in store.projects.iter().filter(|p| visible("project", &p.id)) {
            let members: Vec<_> = all
                .iter()
                .copied()
                .filter(|s| s.project_id.as_ref() == Some(&p.id))
                .collect();
            let closed = self.folds.projects.contains(&p.id);
            let new = Action::New(Some(p.id.clone()), Some(p.path.clone()));
            self.out.push(
                div()
                    .pl(px(15.))
                    .pr(px(6.))
                    .flex()
                    .items_center()
                    .child(self.fold(
                        Fold::Project,
                        p.id.clone(),
                        p.name.clone(),
                        if closed { "folder" } else { "folder-open" },
                    ))
                    .when(closed && !members.is_empty(), |r| {
                        r.child(self.summary(&members))
                    })
                    .child(self.action(&format!("add-{}", p.id), new, "plus"))
                    .into_any_element(),
            );
            if closed {
                continue;
            }
            let trees: Vec<_> = store
                .trees
                .get(&p.id)
                .into_iter()
                .flatten()
                .filter(|w| visible("worktree", &w.id))
                .cloned()
                .collect();
            let (branches, loose) = branches(p, &trees, &members);
            for b in branches {
                let path = b.tree.path.clone();
                let name = b.tree.branch.clone().unwrap_or_else(|| path.clone());
                let key = format!("{}|{}", p.id, sidebar::canonical(&path));
                let shut = self.folds.branches.contains(&key);
                self.out.push(
                    div()
                        .pl(px(26.))
                        .flex()
                        .items_center()
                        .child(self.fold(Fold::Branch, key.clone(), name, "git-branch"))
                        .when(shut && !b.members.is_empty(), |r| {
                            r.child(self.summary(&b.members))
                        })
                        .child(self.action(
                            &format!("new-{key}"),
                            Action::New(Some(p.id.clone()), Some(path)),
                            "plus",
                        ))
                        .into_any_element(),
                );
                if !shut {
                    self.sessions(key, b.members);
                }
            }
            self.sessions(format!("loose-{}", p.id), loose);
        }
        self.sessions(
            "orphans".into(),
            all.into_iter().filter(|s| s.project_id.is_none()).collect(),
        );
        self.out
    }
}

pub fn rows(
    hub: &Entity<Computers>,
    current: &str,
    local: Vec<AnyElement>,
    cx: &mut Context<Shell>,
) -> Vec<AnyElement> {
    let h = hub.read(cx);
    if !h.enabled || h.entries().is_empty() {
        return local;
    }
    let p = h.p;
    let zh = h.store.read(cx).zh();
    let mut own_tree = Some(local);
    let mut out = Vec::new();
    let local = std::iter::once((
        "local",
        if zh { "这台电脑" } else { "This PC" },
        p.muted,
        &h.store,
        &h.local_folds,
    ));
    let peers = h.entries().iter().filter_map(|m| {
        h.watches
            .get(&m.id)
            .map(|w| (m.id.as_str(), m.name.as_str(), m.tint(), &w.store, &w.folds))
    });
    for (id, name, color, source, folds) in local.chain(peers) {
        let store = source.read(cx);
        let online = store.link == Link::Connected;
        let own = current == id;
        let id = id.to_owned();
        let r = RemoteRows {
            hub: hub.clone(),
            id: &id,
            store,
            folds,
            p,
            zh,
            out: vec![],
        };
        let count: usize = visible_sessions(store)
            .into_iter()
            .map(|s| r.needs(s))
            .sum();
        let target = hub.clone();
        let fold = id.clone();
        let show = hub.clone();
        let open = id.clone();
        let menu = hub.clone();
        let toggle = id.clone();
        out.push(
            div()
                .flex()
                .items_center()
                .px(px(6.))
                .gap(px(3.))
                .mt(px(4.))
                .when(online, |row| {
                    row.child(
                        tap(format!("disclose-{id}"), p)
                            .child(icon(
                                if folds.closed {
                                    "chevron-right"
                                } else {
                                    "chevron-down"
                                },
                                12.,
                                p.muted,
                            ))
                            .on_click(move |_, _, cx| {
                                target.update(cx, |h, cx| {
                                    if fold == "local" {
                                        h.local_folds.closed = !h.local_folds.closed;
                                    } else if let Some(w) = h.watches.get_mut(&fold) {
                                        w.folds.closed = !w.folds.closed;
                                    }
                                    cx.notify();
                                })
                            }),
                    )
                })
                .child(
                    tap(format!("machine-{id}"), p)
                        .flex_1()
                        .min_w_0()
                        .when(own, |r| r.bg(p.soft))
                        .child(div().size(px(8.)).rounded_full().bg(color))
                        .child(div().flex_1().truncate().child(name.to_owned()))
                        .when(!online, |r| {
                            r.child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(p.muted)
                                    .child(state(&store.link, zh)),
                            )
                        })
                        .when(online && count > 0, |r| r.child(badge(count)))
                        .on_click(move |_, _, cx| {
                            show.update(cx, |h, cx| h.show(&open, Action::Open, cx))
                        }),
                )
                .when(online && !own, |r| {
                    r.child(tap(format!("more-{id}"), p).px(px(5.)).child("⋯").on_click(
                        move |_, _, cx| {
                            menu.update(cx, |h, cx| {
                                h.menu = if h.menu.as_ref() == Some(&toggle) {
                                    None
                                } else {
                                    Some(toggle.clone())
                                };
                                cx.notify();
                            })
                        },
                    ))
                })
                .into_any_element(),
        );
        if online && !own && h.menu.as_ref() == Some(&id) {
            for (k, label, action) in [
                (
                    "new",
                    if zh { "新建终端" } else { "New terminal" },
                    Action::New(None, None),
                ),
                (
                    "project",
                    if zh { "添加项目" } else { "Add project" },
                    Action::AddProject,
                ),
            ] {
                let hub = hub.clone();
                let id = id.clone();
                out.push(
                    button(format!("{k}-{id}"), label, p)
                        .on_click(move |_, _, cx| {
                            hub.update(cx, |h, cx| {
                                h.menu = None;
                                h.show(&id, action.clone(), cx);
                            })
                        })
                        .into_any_element(),
                );
            }
        }
        if online && !folds.closed {
            if own {
                out.extend(own_tree.take().unwrap_or_default());
            } else {
                out.extend(r.build());
            }
        }
    }
    let owner = h.owner.clone();
    let handle = h.window;
    out.push(
        button(
            "add-computer",
            if zh {
                "＋ 添加电脑"
            } else {
                "+ Add a computer"
            },
            p,
        )
        .on_click(move |_, _, cx| {
            let owner = owner.clone();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, w, cx| {
                    w.activate_window();
                    let _ = owner.update(cx, |s, cx| s.open_settings("computers", w, cx));
                });
            });
        })
        .into_any_element(),
    );
    out
}
#[cfg(test)]
mod tests {
    use super::{ProjectRow, Session, Worktree, branches};
    use serde_json::{Value, json};
    #[test]
    fn plain_directories_keep_sessions_and_main_branch_is_first() {
        let p = ProjectRow {
            id: "p".into(),
            name: "p".into(),
            path: "D:/repo".into(),
            git: true,
            pinned: false,
        };
        let fx: Value = serde_json::from_str(include_str!("../../reference/fixture.json")).unwrap();
        let mut s: Session = serde_json::from_value(fx["sessions"][0].clone()).unwrap();
        s.worktree_path = Some("D:/other".into());
        assert_eq!(branches(&p, &[], &[&s]).1.len(), 1);
        let trees:Vec<Worktree>=serde_json::from_value(json!([{"id":"2","path":"D:/other","branch":"a","isMain":false},{"id":"1","path":"D:/repo","branch":"z","isMain":true}])).unwrap();
        let (rows, loose) = branches(&p, &trees, &[&s]);
        assert!(rows[0].tree.is_main);
        assert_eq!(rows[1].members[0].id, s.id);
        assert!(loose.is_empty());
    }
}
