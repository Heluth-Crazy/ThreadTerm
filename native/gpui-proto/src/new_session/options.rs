//! Provider-advertised choices kept by a new-session draft.

use gpui_kit::{AsyncApp, Entity};
use serde_json::{Value, json};

use crate::store::{Store, operation_id};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Category {
    Model,
    Thinking,
    Permission,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Choice {
    pub value: String,
    pub name: String,
}

impl Choice {
    pub(crate) fn localized_label(&self, zh: bool) -> String {
        if !zh {
            return self.name.clone();
        }
        match self.value.as_str() {
            "read-only" => "只读".into(),
            "workspace-write" => "工作区可写".into(),
            "danger-full-access" => "完全访问".into(),
            "low" => "低".into(),
            "medium" => "中".into(),
            "high" => "高".into(),
            _ => self.name.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OptionRow {
    pub id: String,
    pub name: String,
    pub category: Category,
    pub value: String,
    pub choices: Vec<Choice>,
}

impl OptionRow {
    #[cfg(test)]
    pub(crate) fn selected_label(&self) -> &str {
        self.choices
            .iter()
            .find(|choice| choice.value == self.value)
            .map(|choice| choice.name.as_str())
            .unwrap_or(self.value.as_str())
    }

    pub(crate) fn localized_name(&self, zh: bool) -> String {
        let copy = |en: &str, cn: &str| if zh { cn } else { en }.to_owned();
        let id = self.id.to_ascii_lowercase();
        match id.as_str() {
            "model" => copy("Model", "模型"),
            "sandbox" => copy("Sandbox", "沙箱"),
            _ if id.contains("think") || id.contains("effort") => copy("Effort", "强度"),
            "mode" => copy("Permission mode", "权限模式"),
            _ => self.name.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DraftOptions {
    rows: Vec<OptionRow>,
    selected: Vec<(String, String)>,
    load_state: String,
    error: Option<String>,
}

impl DraftOptions {
    /// Reads a catalogue from an existing same-provider chat. This is a read-only
    /// request and never claims or changes that session.
    pub(crate) async fn seed_from_provider(
        store: &Entity<Store>,
        provider: &str,
        cx: &mut AsyncApp,
    ) -> Self {
        let provider = provider.to_owned();
        let session_id = store.read_with(cx, |store, _| {
            store
                .sessions
                .iter()
                .filter(|session| session.mode == "chat" && session.provider == provider)
                .max_by(|left, right| left.updated_at.cmp(&right.updated_at))
                .map(|session| session.id.clone())
        });
        let Some(session_id) = session_id else {
            return Self::default();
        };
        let response = store
            .read_with(cx, |store, _| {
                store.request("chat.options", json!({"sessionId":session_id}))
            })
            .await;
        response.map_or_else(
            |_| Self::default(),
            |payload| Self::from_chat_options(&payload),
        )
    }

    pub(crate) fn from_chat_options(payload: &Value) -> Self {
        Self {
            rows: payload["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(parse_row)
                .collect(),
            selected: Vec::new(),
            load_state: payload["loadState"]
                .as_str()
                .unwrap_or("unknown")
                .to_owned(),
            error: payload["error"]["message"].as_str().map(str::to_owned),
        }
    }

    pub(crate) fn model(&self) -> Option<&OptionRow> {
        self.rows.iter().find(|row| row.category == Category::Model)
    }

    pub(crate) fn has_explicit_model(&self) -> bool {
        self.model().is_some_and(|model| {
            self.selected
                .iter()
                .any(|(option_id, _)| option_id == &model.id)
        })
    }

    pub(crate) fn thinking(&self) -> Option<&OptionRow> {
        self.rows
            .iter()
            .find(|row| row.category == Category::Thinking)
    }

    pub(crate) fn permission(&self) -> Option<&OptionRow> {
        self.rows
            .iter()
            .find(|row| {
                row.category == Category::Permission && row.id.eq_ignore_ascii_case("sandbox")
            })
            .or_else(|| {
                self.rows
                    .iter()
                    .find(|row| row.category == Category::Permission)
            })
    }

    pub(crate) fn select(&mut self, option_id: &str, value: &str) -> bool {
        let Some(row) = self.rows.iter_mut().find(|row| row.id == option_id) else {
            return false;
        };
        if !row.choices.iter().any(|choice| choice.value == value) {
            return false;
        }
        row.value = value.to_owned();
        self.selected
            .retain(|(selected_id, _)| selected_id != option_id);
        // A row reaches this method only after the user picked a value. Keep
        // that explicit choice even when it equals the seed session's value:
        // a fresh chat may have a different provider default.
        self.selected.push((option_id.to_owned(), value.to_owned()));
        true
    }

    /// Re-validates selections against the newly connected chat and writes only
    /// values the provider continues to advertise. The caller owns the lease.
    pub(crate) async fn apply_after_connect(
        &self,
        store: &Entity<Store>,
        session_id: &str,
        lease_epoch: i64,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        let state = store
            .read_with(cx, |store, _| {
                store.request("chat.options", json!({"sessionId":session_id}))
            })
            .await
            .map_err(|error| error.message)?;
        let mut live = Self::from_chat_options(&state);
        for (option_id, value) in self.selections() {
            if !live.select(option_id, value) {
                return Err(format!("option_not_available:{option_id}"));
            }
            let result = store
                .read_with(cx, |store, _| {
                    store.request(
                        "chat.option.set",
                        json!({
                            "sessionId":session_id,
                            "optionId":option_id,
                            "value":value,
                            "leaseEpoch":lease_epoch,
                            "operationId":operation_id(),
                        }),
                    )
                })
                .await
                .map_err(|error| error.message)?;
            live = Self::from_chat_options(&result);
        }
        Ok(())
    }

    /// Apply a model first because it can replace the effort catalogue.
    pub(crate) fn selections(&self) -> Vec<(&str, &str)> {
        let mut selected = self
            .selected
            .iter()
            .filter_map(|(id, value)| {
                let row = self
                    .rows
                    .iter()
                    .find(|row| row.id.as_str() == id.as_str())?;
                row.choices
                    .iter()
                    .any(|choice| choice.value == *value)
                    .then_some((row, value.as_str()))
            })
            .collect::<Vec<_>>();
        selected.sort_by_key(|(row, _)| match row.category {
            Category::Model => 0,
            Category::Thinking => 1,
            Category::Permission => 2,
            Category::Other => 3,
        });
        selected
            .into_iter()
            .map(|(row, value)| (row.id.as_str(), value))
            .collect()
    }

    pub(crate) fn unavailable_reason(&self, zh: bool) -> Option<String> {
        if self.model().is_some() || self.thinking().is_some() || self.permission().is_some() {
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

fn parse_row(value: &Value) -> Option<OptionRow> {
    let id = value["id"].as_str()?.trim();
    if id.is_empty() {
        return None;
    }
    let choices = value["choices"]
        .as_array()?
        .iter()
        .filter_map(|choice| {
            let value = choice["value"].as_str()?.to_owned();
            Some(Choice {
                name: choice["name"].as_str().unwrap_or(&value).to_owned(),
                value,
            })
        })
        .collect::<Vec<_>>();
    (!choices.is_empty()).then(|| {
        let name = value["name"].as_str().unwrap_or(id).to_owned();
        OptionRow {
            id: id.to_owned(),
            category: category(value, id, &name),
            value: value["value"].as_str().unwrap_or_default().to_owned(),
            name,
            choices,
        }
    })
}

fn category(value: &Value, id: &str, name: &str) -> Category {
    match value["category"].as_str() {
        Some("model") => Category::Model,
        Some("thinking") => Category::Thinking,
        Some("mode") => Category::Permission,
        _ => {
            let hint = format!("{id} {name}").to_ascii_lowercase();
            if hint.contains("think") || hint.contains("reason") || hint.contains("effort") {
                Category::Thinking
            } else if hint.contains("model") {
                Category::Model
            } else if hint.contains("mode")
                || hint.contains("permission")
                || hint.contains("sandbox")
                || hint.contains("approval")
            {
                Category::Permission
            } else {
                Category::Other
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Category, DraftOptions};
    use serde_json::json;

    #[test]
    fn stores_only_provider_advertised_choices() {
        let mut options = DraftOptions::from_chat_options(&json!({
            "loadState":"ready",
            "options":[
                {"id":"model","category":"model","value":"fast","choices":[{"value":"fast"},{"value":"careful"}]},
                {"id":"effort","category":"thinking","value":"low","choices":[{"value":"low"},{"value":"high"}]},
                {"id":"sandbox","category":"mode","value":"read-only","choices":[{"value":"read-only"},{"value":"workspace-write"}]}
            ]
        }));
        assert_eq!(options.model().unwrap().category, Category::Model);
        assert_eq!(options.model().unwrap().selected_label(), "fast");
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
        assert_eq!(options.thinking().unwrap().localized_name(true), "强度");
        assert_eq!(options.permission().unwrap().localized_name(true), "沙箱");
        assert_eq!(
            options.permission().unwrap().choices[0].localized_label(true),
            "只读"
        );
    }

    #[test]
    fn prefers_sandbox_over_approval_policy_for_permission_chip() {
        let options = DraftOptions::from_chat_options(&json!({"options":[
            {"id":"approvalPolicy","category":"mode","value":"ask","choices":[{"value":"ask"}]},
            {"id":"sandbox","category":"mode","value":"read-only","choices":[{"value":"read-only"}]}
        ]}));
        assert_eq!(options.permission().unwrap().id, "sandbox");
    }

    #[test]
    fn explains_when_the_runtime_has_no_catalogue() {
        let options = DraftOptions::from_chat_options(&json!({"loadState":"loading","options":[]}));
        assert_eq!(
            options.unavailable_reason(true).as_deref(),
            Some("正在读取此智能体的可用选项")
        );
    }
}
