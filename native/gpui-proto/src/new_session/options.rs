//! Provider-advertised choices retained by a new-session draft.
//!
//! The draft shares the composer's parsed `UiOption` rows. A provider changes
//! its catalogue only after connecting a fresh chat, so this state keeps the
//! user's explicit pre-session choices separately from that catalogue.

use gpui_kit::{AsyncApp, Entity};
use serde_json::{Value, json};
use threadterm_client::RequestError;

use crate::chat::{UiOption, options};
use crate::store::{Store, operation_id};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DraftOptions {
    rows: Vec<UiOption>,
    selected: Vec<(String, String)>,
    load_state: String,
    error: Option<String>,
}

impl DraftOptions {
    pub(crate) fn begin_refresh(&mut self) {
        self.rows.clear();
        self.load_state = "loading".into();
        self.error = None;
    }

    /// While moving choices to another agent, wait for its catalogue before creating the chat.
    /// A first-use draft without overrides can start immediately, even without a seed catalogue.
    pub(crate) fn reconciling_choices(&self) -> bool {
        self.rows.is_empty() && !self.selected.is_empty()
    }

    /// Reads a catalogue from an existing same-provider chat. This is a read-only
    /// request and never claims or changes that session.
    pub(crate) async fn seed_from_provider(
        store: &Entity<Store>,
        provider: &str,
        cx: &mut AsyncApp,
    ) -> Self {
        let provider = provider.to_owned();
        let session_ids = store.read_with(cx, |store, _| {
            let mut sessions = store
                .sessions
                .iter()
                .filter(|session| session.mode == "chat" && session.provider == provider)
                .map(|session| (session.updated_at.clone(), session.id.clone()))
                .collect::<Vec<_>>();
            sessions.sort_by(|left, right| right.0.cmp(&left.0));
            sessions.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
        });
        if session_ids.is_empty() {
            return Self::default();
        }
        let mut newest = None;
        for session_id in session_ids {
            let response = store
                .read_with(cx, |store, _| {
                    store.request("chat.options", json!({"sessionId":session_id}))
                })
                .await;
            let Ok(payload) = response else { continue };
            let candidate = Self::from_chat_options(&payload);
            if newest.is_none() {
                newest = Some(candidate.clone());
            }
            if !candidate.rows.is_empty() {
                return candidate;
            }
        }
        newest.unwrap_or_default()
    }

    pub(crate) fn from_chat_options(payload: &Value) -> Self {
        Self {
            rows: UiOption::parse_rows(payload),
            selected: Vec::new(),
            load_state: payload["loadState"]
                .as_str()
                .unwrap_or("unknown")
                .to_owned(),
            error: payload["error"]["message"].as_str().map(str::to_owned),
        }
    }

    pub(crate) fn retaining_compatible(mut self, previous: &Self) -> Self {
        for (option_id, value) in &previous.selected {
            let _ = self.select(option_id, value);
        }
        self
    }

    pub(crate) fn rows(&self) -> &[UiOption] {
        &self.rows
    }

    pub(crate) fn model(&self) -> Option<&UiOption> {
        self.rows
            .iter()
            .find(|row| options::category(row) == "model")
    }

    pub(crate) fn has_explicit_model(&self) -> bool {
        self.model().is_some_and(|model| {
            self.selected
                .iter()
                .any(|(option_id, _)| option_id == &model.id)
        })
    }

    /// Align the trigger with the model that initialization will apply from
    /// saved settings. This intentionally does not mark the value explicit:
    /// `initialize_chat` remains responsible for applying the preference to
    /// the new chat only after the provider advertises it there.
    pub(crate) fn show_preferred_model(&mut self, preferred: &str) {
        if let Some(model) = self
            .rows
            .iter_mut()
            .find(|row| options::category(row) == "model")
            && model.choices.iter().any(|(value, _)| value == preferred)
        {
            model.value = preferred.to_owned();
        }
    }

    pub(crate) fn select(&mut self, option_id: &str, value: &str) -> bool {
        let Some(row) = self.rows.iter_mut().find(|row| row.id == option_id) else {
            return false;
        };
        if !row.choices.iter().any(|(choice, _)| choice == value) {
            return false;
        }
        row.value = value.to_owned();
        self.selected
            .retain(|(selected_id, _)| selected_id != option_id);
        // A row reaches this method only after the user picked a value. Keep
        // that explicit choice even when it equals a seed chat's value.
        self.selected.push((option_id.to_owned(), value.to_owned()));
        true
    }

    /// Re-validates selections against the newly connected chat and writes only
    /// values the provider continues to advertise. The caller owns the lease.
    pub(crate) async fn apply_after_connect<F>(
        &self,
        session_id: &str,
        lease_epoch: i64,
        mut request: impl FnMut(&str, Value) -> F,
    ) -> Result<(), String>
    where
        F: std::future::Future<Output = Result<Value, RequestError>>,
    {
        let mut live = request("chat.options", json!({"sessionId": session_id}))
            .await
            .map_err(|e| e.message)?;
        for (id, value) in self.selections() {
            let offered = UiOption::parse_rows(&live)
                .iter()
                .any(|row| row.id == id && row.choices.iter().any(|(choice, _)| choice == value));
            if !offered {
                return Err(format!("option_not_available:{id}"));
            }
            live = request(
                "chat.option.set",
                json!({
                    "sessionId": session_id, "optionId": id, "value": value,
                    "leaseEpoch": lease_epoch, "operationId": operation_id(),
                }),
            )
            .await
            .map_err(|e| e.message)?;
            if let Some(error) = live.pointer("/error/message").and_then(Value::as_str) {
                return Err(error.to_owned());
            }
        }
        Ok(())
    }

    /// Apply a model first because it can replace the effort catalogue.
    pub(crate) fn selections(&self) -> Vec<(&str, &str)> {
        let mut selected = self
            .selected
            .iter()
            .filter_map(|(id, value)| {
                let row = self.rows.iter().find(|row| row.id == *id)?;
                row.choices
                    .iter()
                    .any(|(choice, _)| choice == value)
                    .then_some((row, value.as_str()))
            })
            .collect::<Vec<_>>();
        selected.sort_by_key(|(row, _)| {
            if options::category(row) == "model" {
                0
            } else if options::category(row) == "thinking" {
                1
            } else if options::is_permission(row) {
                2
            } else {
                3
            }
        });
        selected
            .into_iter()
            .map(|(row, value)| (row.id.as_str(), value))
            .collect()
    }

    pub(crate) fn unavailable_reason(&self, zh: bool) -> Option<String> {
        if !self.rows.is_empty() {
            return None;
        }
        match self.load_state.as_str() {
            "loading" => Some(
                if zh {
                    "正在读取此智能体的可用选项"
                } else {
                    "Reading this agent's available options"
                }
                .into(),
            ),
            "error" => self.error.clone().or_else(|| {
                Some(
                    if zh {
                        "无法读取此智能体的可用选项"
                    } else {
                        "Unable to read this agent's available options"
                    }
                    .into(),
                )
            }),
            _ => Some(
                if zh {
                    "此智能体当前没有提供可调整的模型、强度或权限"
                } else {
                    "This agent does not currently expose model, effort, or permission choices"
                }
                .into(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DraftOptions;
    use crate::chat::options;
    use serde_json::json;

    #[test]
    fn stores_only_provider_advertised_choices() {
        let mut options = DraftOptions::from_chat_options(&json!({"loadState":"ready","options":[
            {"id":"model","category":"model","value":"fast","choices":[{"value":"fast"},{"value":"careful"}]},
            {"id":"effort","category":"thinking","value":"low","choices":[{"value":"low"},{"value":"high"}]},
            {"id":"sandbox","category":"mode","value":"read-only","choices":[{"value":"read-only"},{"value":"workspace-write"}]}
        ]}));
        assert_eq!(options::category(options.model().unwrap()), "model");
        assert_eq!(options::chip_text(options.model().unwrap(), false), "fast");
        assert!(options.selections().is_empty());
        assert!(options.select("model", "careful"));
        assert!(!options.select("model", "invented"));
        assert_eq!(options.selections(), [("model", "careful")]);
    }

    #[test]
    fn localizes_effort_and_actual_sandbox_controls() {
        let options = DraftOptions::from_chat_options(&json!({"options":[
            {"id":"modelReasoningEffort","category":"other","value":"low","choices":[{"value":"low"}]},
            {"id":"sandbox","category":"mode","value":"read-only","choices":[{"value":"read-only"}]}
        ]}));
        let rows = options.rows();
        let effort = &rows[options::partition(rows).thinking.unwrap()];
        let sandbox = rows.iter().find(|row| options::is_permission(row)).unwrap();
        assert_eq!(options::title(effort, true), "推理强度");
        assert_eq!(options::title(sandbox, true), "沙箱");
        assert_eq!(options::chip_text(sandbox, true), "只读");
    }

    #[test]
    fn prefers_sandbox_over_approval_policy_for_permission_chip() {
        let options = DraftOptions::from_chat_options(&json!({"options":[
            {"id":"approvalPolicy","category":"mode","value":"ask","choices":[{"value":"ask"}]},
            {"id":"sandbox","category":"mode","value":"danger-full-access","choices":[{"value":"danger-full-access"}]}
        ]}));
        let shield = options
            .rows()
            .iter()
            .filter(|row| options::relaxed_permission(row))
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(shield, ["sandbox"]);
    }

    #[test]
    fn explains_when_the_runtime_has_no_catalogue() {
        let options = DraftOptions::from_chat_options(&json!({"loadState":"loading","options":[]}));
        assert_eq!(
            options.unavailable_reason(true).as_deref(),
            Some("正在读取此智能体的可用选项")
        );
    }

    #[test]
    fn switching_agents_keeps_compatible_choices_and_drops_retired_ones() {
        let mut old = DraftOptions::from_chat_options(&json!({"options":[
            {"id":"model","category":"model","value":"fast","choices":[{"value":"fast"},{"value":"careful"}]},
            {"id":"effort","category":"thinking","value":"low","choices":[{"value":"low"},{"value":"high"}]},
            {"id":"sandbox","category":"mode","value":"read-only","choices":[{"value":"read-only"},{"value":"workspace-write"}]}
        ]}));
        assert!(old.select("model", "careful"));
        assert!(old.select("effort", "high"));
        assert!(old.select("sandbox", "workspace-write"));
        old.begin_refresh();
        old.begin_refresh(); // A second switch can arrive before the first read completes.
        assert!(old.rows().is_empty());
        assert!(old.reconciling_choices());
        let refreshed = DraftOptions::from_chat_options(&json!({"options":[
            {"id":"model","category":"model","value":"fast","choices":[{"value":"fast"},{"value":"careful"}]},
            {"id":"effort","category":"thinking","value":"low","choices":[{"value":"low"}]},
            {"id":"sandbox","category":"mode","value":"read-only","choices":[{"value":"read-only"},{"value":"workspace-write"}]}
        ]})).retaining_compatible(&old);
        assert_eq!(
            refreshed.selections(),
            [("model", "careful"), ("sandbox", "workspace-write")]
        );
        let rows = refreshed.rows();
        assert_eq!(
            rows[options::partition(rows).thinking.unwrap()].value,
            "low"
        );
    }

    #[test]
    fn chosen_model_effort_and_permission_reach_the_creation_order() {
        let mut options = DraftOptions::from_chat_options(&json!({"options":[
            {"id":"model","category":"model","value":"fast","choices":[{"value":"fast"},{"value":"careful"}]},
            {"id":"effort","category":"thinking","value":"low","choices":[{"value":"low"},{"value":"high"}]},
            {"id":"sandbox","category":"mode","value":"read-only","choices":[{"value":"read-only"},{"value":"workspace-write"}]}
        ]}));
        assert!(options.select("sandbox", "workspace-write"));
        assert!(options.select("effort", "high"));
        assert!(options.select("model", "careful"));
        let mut writes = Vec::new();
        let mut live = json!({"options":[
            {"id":"model","choices":[{"value":"careful"}]},
            {"id":"effort","choices":[{"value":"low"}]},
            {"id":"sandbox","choices":[{"value":"workspace-write"}]}
        ]});
        let applied = futures::executor::block_on(options.apply_after_connect(
            "fresh-chat",
            7,
            |method, params| {
                assert_eq!(params["sessionId"], "fresh-chat");
                match method {
                    "chat.options" => assert!(writes.is_empty()),
                    "chat.option.set" => {
                        assert_eq!(params["leaseEpoch"], 7);
                        assert!(!params["operationId"].as_str().unwrap().is_empty());
                        if params["optionId"] == "model" {
                            live["options"][1]["choices"] = json!([{"value":"high"}]);
                        }
                        writes.push((
                            params["optionId"].as_str().unwrap().to_owned(),
                            params["value"].as_str().unwrap().to_owned(),
                        ));
                    }
                    _ => panic!("unexpected creation request {method}"),
                }
                std::future::ready(Ok(live.clone()))
            },
        ));
        assert_eq!(applied, Ok(()));
        assert_eq!(
            writes,
            [
                ("model".into(), "careful".into()),
                ("effort".into(), "high".into()),
                ("sandbox".into(), "workspace-write".into())
            ]
        );
    }

    #[test]
    fn saved_model_updates_the_trigger_without_becoming_a_draft_selection() {
        let mut options = DraftOptions::from_chat_options(&json!({"options":[
            {"id":"model","category":"model","value":"fast","choices":[{"value":"fast"},{"value":"careful"}]}
        ]}));
        options.show_preferred_model("careful");
        assert_eq!(options.model().unwrap().value, "careful");
        assert!(!options.has_explicit_model());
        assert!(options.selections().is_empty());
    }

    #[test]
    fn option_application_uses_the_live_session_receipt_and_surfaces_embedded_errors() {
        let live = json!({"options":[{"id":"sandbox","choices":[{"value":"read-only"}]}]});
        let mut options = DraftOptions::from_chat_options(&live);
        assert!(options.select("sandbox", "read-only"));
        let mut calls = Vec::new();
        let result = futures::executor::block_on(options.apply_after_connect(
            "new-session",
            9,
            |method, _| {
                calls.push(method.to_owned());
                std::future::ready(Ok(if method == "chat.options" {
                    live.clone()
                } else {
                    json!({"error":{"message":"permission denied"}})
                }))
            },
        ));
        assert_eq!(calls, ["chat.options", "chat.option.set"]);
        assert_eq!(result, Err("permission denied".into()));
    }
}
