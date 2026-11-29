//! A watcher never acquires a session. Filter before taking the snapshot, then use its
//! epoch/revision to fence events queued during reconciliation.
use super::*;
use crate::sidebar::ProjectRow;
use anyhow::bail;
use futures::{StreamExt as _, stream::FusedStream as _};
use serde::de::DeserializeOwned;
use std::rc::Rc;
use threadterm_client::{
    Incoming,
    protocol::{CatalogVisibility, InboxItem, Project, RuntimeEvent, Session, Snapshot, Worktree},
};

fn parse<T: DeserializeOwned>(value: &Value) -> Result<T> {
    Ok(serde_json::from_value(value.clone())?)
}
fn project(p: Project) -> ProjectRow {
    ProjectRow {
        id: p.id,
        name: p.name,
        path: p.path,
        git: false,
        pinned: false,
    }
}
fn apply_tree(store: &mut Store, tree: &Value) -> Result<()> {
    if let Some(rows) = tree.get("projects") {
        store.projects = parse::<Vec<Project>>(rows)?
            .into_iter()
            .map(project)
            .collect();
    }
    if let Some(rows) = tree.get("sessions") {
        store.sessions = parse(rows)?;
    }
    if let Some(s) = tree.get("session").filter(|v| !v.is_null()) {
        let s: Session = parse(s)?;
        store.sessions.retain(|old| old.id != s.id);
        store.sessions.push(s);
    }
    if let Some(rows) = tree["worktrees"].as_array() {
        store.trees.clear();
        for row in rows {
            let id = row["projectId"]
                .as_str()
                .context("Missing worktree project")?;
            store.trees.entry(id.into()).or_default().push(parse(row)?);
        }
    }
    if let Some(rows) = tree.get("visibility") {
        store.visibility = parse::<Vec<CatalogVisibility>>(rows)?
            .into_iter()
            .filter(|r| r.visibility != "active")
            .map(|r| ((r.kind, r.id), r.visibility))
            .collect();
    }
    if let Some(rows) = tree.get("inbox") {
        store.inbox_items = parse(rows)?;
    }
    Ok(())
}
fn delta(store: &mut Store, event: &RuntimeEvent) -> Result<()> {
    let data = &event.data;
    apply_tree(store, &data["tree"])?;
    if data["tree"].get("session").is_some_and(Value::is_null)
        && let Some(id) = data["sessionId"].as_str()
    {
        store.sessions.retain(|s| s.id != id);
    }
    match event.event.as_str() {
        "session.status" | "session.activity" => {
            if let Some(s) = store
                .sessions
                .iter_mut()
                .find(|s| Some(s.id.as_str()) == data["sessionId"].as_str())
            {
                if let Some(status) = data["status"].as_str() {
                    s.status = status.into();
                }
                if let Some(activity) = data.get("activity") {
                    s.activity = parse(activity)?;
                }
            }
        }
        "inbox.created" => {
            let item: InboxItem = parse(data)?;
            store.inbox_items.retain(|i| i.id != item.id);
            store.inbox_items.push(item);
        }
        _ => {}
    }
    Ok(())
}
pub(crate) async fn follow(
    client: &Client,
    events: &mut futures::channel::mpsc::UnboundedReceiver<Incoming>,
    store: &WeakEntity<Store>,
    cx: &mut AsyncApp,
) -> Result<()> {
    loop {
        let filter = client
            .request("runtime.events.filter", json!({"preset":"tree"}))
            .await?;
        ensure!(
            filter["preset"] == "tree",
            "Computer refused the sidebar event filter"
        );
        let snapshot: Snapshot = client.call("runtime.snapshot", json!({})).await?;
        let mut worktrees = HashMap::new();
        for p in &snapshot.projects {
            if let Ok(rows) = client
                .call::<Vec<Worktree>>("worktree.list", json!({"projectId":p.id}))
                .await
            {
                worktrees.insert(p.id.clone(), rows);
            }
        }
        let (epoch, mut seq) = (snapshot.epoch.clone(), snapshot.revision);
        store.update(cx, |s, cx| {
            apply_tree(s, &filter["tree"])?;
            s.projects = snapshot.projects.into_iter().map(project).collect();
            s.sessions = snapshot.sessions;
            s.inbox_items = snapshot.inbox;
            s.trees.extend(worktrees);
            s.loaded = true;
            s.link = Link::Connected;
            cx.notify();
            Ok::<_, anyhow::Error>(())
        })??;
        while let Some(frame) = events.next().await {
            let e = match frame {
                Incoming::Closed(reason) => bail!("{reason}"),
                Incoming::Event(e) => e,
            };
            if e.epoch != epoch || e.event == "runtime.degraded" {
                break;
            }
            // A handoff is addressed to this peer, not a tree delta. Its sequence
            // is zero, therefore it must be handled before the snapshot fence.
            if e.event == "session.handoffRequested" {
                let Some(request_id) = e.data["requestId"].as_str() else {
                    continue;
                };
                if client
                    .request(
                        "session.handoffAck",
                        serde_json::json!({
                            "requestId": request_id,
                            "state": "delivered"
                        }),
                    )
                    .await
                    .is_err()
                {
                    continue;
                }
                store.update(cx, |_, cx| {
                    cx.emit(StoreEvent::Runtime(Rc::new(e.clone())));
                    cx.notify();
                })?;
                continue;
            }
            if e.seq <= seq {
                continue;
            }
            seq = e.seq;
            if e.event == "runtime.cursor" {
                continue;
            }
            let projects = store.update(cx, |s, cx| {
                delta(s, &e)?;
                cx.notify();
                Ok::<_, anyhow::Error>(
                    if e.event == "state.changed"
                        && (e.data["tree"]["projects"].is_array() || e.data["kind"] == "git")
                    {
                        e.data["projectId"]
                            .as_str()
                            .map(|id| vec![id.to_owned()])
                            .unwrap_or_else(|| s.projects.iter().map(|p| p.id.clone()).collect())
                    } else {
                        vec![]
                    },
                )
            })??;
            for id in projects {
                if let Ok(list) = client
                    .call::<Vec<Worktree>>("worktree.list", json!({"projectId":id}))
                    .await
                {
                    store.update(cx, |s, cx| {
                        s.trees.insert(id, list);
                        cx.notify();
                    })?;
                }
            }
        }
        if events.is_terminated() {
            bail!("Computer disconnected");
        }
    }
}
