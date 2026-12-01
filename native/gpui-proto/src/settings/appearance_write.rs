use super::*;
use serde_json::Map;
use std::collections::VecDeque;
use threadterm_client::{RequestError, protocol::Settings};

#[derive(Clone, Debug)]
struct Edit {
    path: Vec<String>,
    before: Option<Value>,
    after: Option<Value>,
}

type Completion = Box<dyn FnOnce(&mut Dialog, &mut Context<Dialog>)>;

struct Write {
    edits: Vec<Edit>,
    done: Option<Completion>,
    local_motion: bool,
}

#[derive(Default)]
pub(super) struct AppearanceWrites {
    pending: VecDeque<Write>,
    active: Vec<Edit>,
    active_local_motion: bool,
    conflict: Option<Write>,
}

fn snapshot(settings: &Settings) -> Value {
    let mut values = settings.extra.clone();
    for (key, value) in [
        ("theme", &settings.theme),
        ("appearanceAccent", &settings.appearance_accent),
        ("appearanceMotion", &settings.appearance_motion),
    ] {
        if let Some(value) = value {
            values.insert(key.into(), json!(value));
        }
    }
    Value::Object(values)
}

fn at<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(value, |value, key| value.get(key))
}

fn assign(value: &mut Value, path: &[String], next: Option<Value>) {
    let Some((key, tail)) = path.split_first() else {
        return;
    };
    if !value.is_object() {
        *value = json!({});
    }
    let map = value.as_object_mut().unwrap();
    if tail.is_empty() {
        match next {
            Some(next) => {
                map.insert(key.clone(), next);
            }
            None => {
                map.remove(key);
            }
        }
    } else {
        assign(
            map.entry(key.clone()).or_insert_with(|| json!({})),
            tail,
            next,
        );
    }
}

fn diff(path: Vec<String>, before: Option<&Value>, after: Option<&Value>, edits: &mut Vec<Edit>) {
    if before == after {
        return;
    }
    if path.first().is_some_and(|key| key == "customThemes")
        && let (Some(before), Some(after)) = (
            before.and_then(Value::as_object),
            after.and_then(Value::as_object),
        )
    {
        for key in before
            .keys()
            .chain(after.keys().filter(|key| !before.contains_key(*key)))
        {
            let mut child = path.clone();
            child.push(key.clone());
            diff(child, before.get(key), after.get(key), edits);
        }
        return;
    }
    edits.push(Edit {
        path,
        before: before.cloned(),
        after: after.cloned(),
    });
}

fn merge_patch(current: &Value, edits: &[Edit], keep_mine: bool) -> (Value, Vec<Edit>) {
    let mut merged = current.clone();
    let mut keys = Map::new();
    let mut conflicts = Vec::new();
    for edit in edits {
        let saved = at(current, &edit.path);
        if saved == edit.after.as_ref() {
            continue;
        }
        if !keep_mine && saved != edit.before.as_ref() {
            let mut edit = edit.clone();
            edit.before = saved.cloned();
            conflicts.push(edit);
            continue;
        }
        assign(&mut merged, &edit.path, edit.after.clone());
        let key = &edit.path[0];
        keys.insert(key.clone(), merged[key].clone());
    }
    (Value::Object(keys), conflicts)
}

impl Dialog {
    pub(super) fn appearance_preference_store(&self, cx: &App) -> Entity<Store> {
        self.computers
            .as_ref()
            .map(|hub| hub.read(cx).local_settings_store())
            .unwrap_or_else(|| self.store.clone())
    }

    fn appearance_target(&self, local_motion: bool, cx: &App) -> Entity<Store> {
        if local_motion {
            self.appearance_preference_store(cx)
        } else {
            self.store.clone()
        }
    }

    pub(super) fn appearance_write_pending(&self) -> bool {
        !self.appearance_writes.active.is_empty()
            || !self.appearance_writes.pending.is_empty()
            || self.appearance_writes.conflict.is_some()
    }

    pub(super) fn appearance_patch(&mut self, patch: Value, cx: &mut Context<Self>) {
        self.appearance_patch_then(patch, |_, _| {}, cx);
    }

    pub(super) fn appearance_patch_then(
        &mut self,
        patch: Value,
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let local_motion = patch.get("appearanceMotion").is_some() && self.store.read(cx).is_peer();
        let store = self.appearance_target(local_motion, cx);
        let saved = snapshot(&store.read(cx).settings);
        let mut wanted = saved.clone();
        let active = self
            .appearance_writes
            .active
            .iter()
            .filter(|_| self.appearance_writes.active_local_motion == local_motion);
        for edit in active.chain(
            self.appearance_writes
                .pending
                .iter()
                .filter(|write| write.local_motion == local_motion)
                .flat_map(|write| &write.edits),
        ) {
            assign(&mut wanted, &edit.path, edit.after.clone());
        }
        let mut edits = Vec::new();
        for (key, value) in patch.as_object().into_iter().flatten() {
            // A background gesture builds its layer from the previous preview. Compare it
            // with pending edits as well as the saved value so reversing a drag wins.
            if key == "customThemes"
                && self.draft["backgroundEditor"]["patch"] == patch
                && let Some(name) = patch["themeSelection"]
                    .as_str()
                    .and_then(|selection| selection.strip_prefix("custom:"))
                && wanted[key].get(name).is_some()
                && value.get(name).is_some()
            {
                diff(
                    vec![key.clone(), name.into(), "backgrounds".into()],
                    wanted[key][name].get("backgrounds"),
                    value[name].get("backgrounds"),
                    &mut edits,
                );
                continue;
            }
            let before = if key == "customThemes" {
                saved.get(key)
            } else {
                wanted.get(key)
            };
            diff(vec![key.clone()], before, Some(value), &mut edits);
        }
        for edit in &mut edits {
            edit.before = at(&wanted, &edit.path).cloned();
        }
        self.appearance_writes.pending.push_back(Write {
            edits,
            done: Some(Box::new(done)),
            local_motion,
        });
        self.start_appearance_write(cx);
    }

    fn start_appearance_write(&mut self, cx: &mut Context<Self>) {
        if !self.appearance_writes.active.is_empty() || self.appearance_writes.conflict.is_some() {
            return;
        }
        let Some(write) = self.appearance_writes.pending.pop_front() else {
            return;
        };
        self.issue = None;
        let current = self
            .appearance_target(write.local_motion, cx)
            .read(cx)
            .settings
            .clone();
        self.send_appearance_write(write, current, 1, cx);
    }

    fn send_appearance_write(
        &mut self,
        mut write: Write,
        current: Settings,
        retries: usize,
        cx: &mut Context<Self>,
    ) {
        let (patch, conflicts) = merge_patch(&snapshot(&current), &write.edits, false);
        if patch.as_object().is_some_and(Map::is_empty) {
            self.finish_appearance_write(write.done.take(), conflicts, write.local_motion, cx);
            return;
        }
        self.appearance_writes.active = write.edits.clone();
        self.appearance_writes.active_local_motion = write.local_motion;
        let store = self.appearance_target(write.local_motion, cx);
        let req = store.read(cx).update_settings(patch, current.revision);
        let refresh = store.read(cx).request("runtime.snapshot", json!({}));
        cx.spawn(async move |this, cx| {
            let result = req.await;
            let stale = result
                .as_ref()
                .err()
                .is_some_and(|error| error.message.contains("revision_conflict"));
            let fresh = if stale && retries > 0 {
                refresh.await.ok().and_then(|value| {
                    serde_json::from_value::<Settings>(value["settings"].clone()).ok()
                })
            } else {
                None
            };
            let confirmed = result
                .as_ref()
                .ok()
                .and_then(|value| serde_json::from_value::<Settings>(value.clone()).ok());
            if let Some(settings) = confirmed.or_else(|| fresh.clone()) {
                let _ = store.update(cx, |store, cx| {
                    if settings.revision >= store.settings.revision {
                        store.settings = settings;
                        cx.emit(StoreEvent::Changed);
                    }
                });
            }
            let _ = this.update(cx, |s, cx| {
                s.appearance_writes.active.clear();
                if let Some(settings) = fresh {
                    s.send_appearance_write(write, settings, retries - 1, cx);
                } else {
                    match result {
                        Ok(_) => {
                            s.finish_appearance_write(write.done, conflicts, write.local_motion, cx)
                        }
                        Err(error) => {
                            s.appearance_write_failed(error, cx);
                            s.start_appearance_write(cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn appearance_write_failed(&mut self, error: RequestError, cx: &mut Context<Self>) {
        let zh = self.store.read(cx).zh();
        self.issue = Some(if error.message.contains("invalid_settings_patch") {
            tr(
                zh,
                "运行时不支持这项设置，请更新 ThreadTerm。",
                "Update ThreadTerm to save this appearance setting.",
            )
            .into()
        } else {
            error.to_string()
        });
        self.draft["accentPreview"] = Value::Null;
        self.draft["backgroundEditor"] = Value::Null;
        self.update_appearance_preview(cx);
    }

    fn finish_appearance_write(
        &mut self,
        done: Option<Completion>,
        conflicts: Vec<Edit>,
        local_motion: bool,
        cx: &mut Context<Self>,
    ) {
        if conflicts.is_empty() {
            if let Some(done) = done {
                done(self, cx);
            }
            self.start_appearance_write(cx);
        } else {
            self.appearance_writes.conflict = Some(Write {
                edits: conflicts,
                done,
                local_motion,
            });
        }
        cx.notify();
    }

    pub(super) fn appearance_conflict(&mut self, zh: bool, cx: &mut Context<Self>) -> Option<Div> {
        self.appearance_writes.conflict.as_ref()?;
        Some(
            card(self.p)
                .child(tr(
                    zh,
                    "另一窗口修改了相同的设置。",
                    "Another window changed the same setting.",
                ))
                .child(
                    row()
                        .child(
                            mac::button(
                                "appearance-use-saved",
                                tr(zh, "使用已保存值", "Use saved value"),
                                self.p.into(),
                                mac::ButtonKind::Default,
                            )
                            .on_click(
                                cx.listener(|s, _, _, cx| s.resolve_appearance_conflict(false, cx)),
                            ),
                        )
                        .child(
                            mac::button(
                                "appearance-keep-mine",
                                tr(zh, "保留我的修改", "Keep my changes"),
                                self.p.into(),
                                mac::ButtonKind::Default,
                            )
                            .on_click(
                                cx.listener(|s, _, _, cx| s.resolve_appearance_conflict(true, cx)),
                            ),
                        ),
                ),
        )
    }

    fn resolve_appearance_conflict(&mut self, keep_mine: bool, cx: &mut Context<Self>) {
        let Some(mut write) = self.appearance_writes.conflict.take() else {
            return;
        };
        if keep_mine {
            let current = snapshot(
                &self
                    .appearance_target(write.local_motion, cx)
                    .read(cx)
                    .settings,
            );
            for edit in &mut write.edits {
                edit.before = at(&current, &edit.path).cloned();
            }
            self.appearance_writes.pending.push_front(write);
        } else {
            self.end_colors(cx);
            self.draft["accentPreview"] = Value::Null;
            self.draft["backgroundEditor"] = Value::Null;
            self.update_appearance_preview(cx);
        }
        self.start_appearance_write(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{diff, merge_patch};
    use serde_json::json;

    #[test]
    fn concurrent_theme_edits_preserve_other_roles_and_report_same_role_conflicts() {
        let base = json!({"customThemes":{"A":{"text":"old","border":"old"}}});
        let next = json!({"customThemes":{"A":{"text":"my text","border":"my border"}}});
        let saved = json!({"customThemes":{"A":{"text":"their text","border":"old"},"B":{}}});
        let mut edits = Vec::new();
        diff(
            vec!["customThemes".into()],
            base.get("customThemes"),
            next.get("customThemes"),
            &mut edits,
        );
        let (patch, conflicts) = merge_patch(&saved, &edits, false);
        assert_eq!(
            patch,
            json!({"customThemes":{"A":{"text":"their text","border":"my border"},"B":{}}})
        );
        assert_eq!(conflicts.len(), 1);
        assert_eq!(
            merge_patch(&patch, &conflicts, false).0["customThemes"]["A"]["text"],
            "my text"
        );
    }
}
