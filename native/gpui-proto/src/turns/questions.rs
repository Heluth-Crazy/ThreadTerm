//! Pure projection and payload construction for chat question cards.
//!
//! The stored approval is the authority.  This module accepts older records
//! defensively, but never invents a response from a display string.

use serde_json::{Map, Value, json};

#[derive(Clone, Debug, PartialEq)]
pub struct QuestionCard {
    pub form: QuestionForm,
    pub answerable: bool,
    pub can_dismiss: bool,
    pub blocking: bool,
    pub auto_resolution_ms: Option<u64>,
    pub unsupported_reason: Option<String>,
}

pub(super) fn unsupported_card(zh: bool, can_dismiss: bool) -> QuestionCard {
    let message = if zh {
        "此请求的格式暂不支持。"
    } else {
        "This request format is not supported."
    }
    .to_owned();
    QuestionCard {
        form: QuestionForm::Unsupported {
            message: message.clone(),
        },
        answerable: false,
        can_dismiss,
        blocking: true,
        auto_resolution_ms: None,
        unsupported_reason: Some(message),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum QuestionForm {
    Questions(Vec<Question>),
    Form {
        message: String,
        fields: Vec<FormField>,
    },
    Url {
        message: String,
        url: String,
    },
    /// Historical or malformed forms remain dismissible with their reason.
    Unsupported {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub id: String,
    pub header: String,
    pub question: String,
    /// Labels are protocol values for legacy `questions` cards.
    pub options: Vec<String>,
    pub multi: bool,
    pub allow_other: bool,
    pub secret: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormField {
    pub id: String,
    pub title: String,
    pub description: String,
    pub kind: FieldKind,
    pub options: Vec<FormOption>,
    pub required: bool,
    pub secret: bool,
    pub hidden: bool,
    pub default: Option<Value>,
    pub when: Vec<Condition>,
    pub custom: bool,
    pub min_length: Option<u64>,
    pub max_length: Option<u64>,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub min_items: Option<u64>,
    pub max_items: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    String,
    Number,
    Integer,
    Boolean,
    Enum,
    MultiEnum,
    External,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormOption {
    pub value: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Condition {
    pub key: String,
    pub op: ConditionOp,
    pub value: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConditionOp {
    Eq,
    Neq,
}

/// Kept in memory while an answer is unresolved.  It intentionally does not
/// implement `Debug`, so a secret response cannot reach diagnostic output.
pub struct PendingAnswer {
    pub response: Value,
    pub operation_id: String,
    pub uncertain: bool,
}

impl PendingAnswer {
    pub fn new(response: Value, operation_id: String) -> Self {
        Self {
            response,
            operation_id,
            uncertain: false,
        }
    }

    pub fn mark_uncertain(&mut self) {
        self.uncertain = true;
    }
}

fn string(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|value| !value.trim().is_empty())
}

fn bool_or(value: &Value, key: &str, default: bool) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn field_kind(value: &Value) -> FieldKind {
    match value.get("type").and_then(Value::as_str) {
        Some("string") => FieldKind::String,
        Some("number") => FieldKind::Number,
        Some("integer") => FieldKind::Integer,
        Some("boolean") => FieldKind::Boolean,
        Some("enum") => FieldKind::Enum,
        Some("multiEnum" | "multiselect") => FieldKind::MultiEnum,
        Some("external") => FieldKind::External,
        _ => FieldKind::Unknown,
    }
}

fn options(value: &Value) -> Vec<FormOption> {
    value
        .get("options")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let value = string(item, "value").or_else(|| string(item, "label"))?;
                    Some(FormOption {
                        label: string(item, "label").unwrap_or_else(|| value.clone()),
                        value,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn conditions(value: &Value) -> Option<Vec<Condition>> {
    let Some(items) = value.get("when") else {
        return Some(Vec::new());
    };
    items
        .as_array()?
        .iter()
        .map(|item| {
            let op = match item.get("op").and_then(Value::as_str)? {
                "eq" => ConditionOp::Eq,
                "neq" => ConditionOp::Neq,
                _ => return None,
            };
            let value = item.get("value")?;
            if !(value.is_string() || value.is_number() || value.is_boolean()) {
                return None;
            }
            Some(Condition {
                key: string(item, "key")?,
                op,
                value: value.clone(),
            })
        })
        .collect()
}

fn project_field(value: &Value) -> Option<FormField> {
    let id = string(value, "id")?;
    Some(FormField {
        title: string(value, "title").unwrap_or_else(|| id.clone()),
        description: string(value, "description").unwrap_or_default(),
        kind: field_kind(value),
        options: options(value),
        required: bool_or(value, "required", false),
        secret: bool_or(value, "secret", false),
        hidden: bool_or(value, "hidden", false),
        default: value.get("default").cloned(),
        when: conditions(value)?,
        custom: bool_or(value, "custom", false),
        min_length: value.get("minLength").and_then(Value::as_u64),
        max_length: value.get("maxLength").and_then(Value::as_u64),
        minimum: value.get("minimum").and_then(Value::as_f64),
        maximum: value.get("maximum").and_then(Value::as_f64),
        min_items: value.get("minItems").and_then(Value::as_u64),
        max_items: value.get("maxItems").and_then(Value::as_u64),
        id,
    })
}

/// Project the canonical interaction form, retaining enough information to
/// render and type a response without relying on request method names.
pub fn project(data: &Value, zh: bool) -> Option<QuestionCard> {
    let form = data.get("form")?;
    let kind = form.get("kind").and_then(Value::as_str)?;
    let unknown_policy = form.get("validation").is_some_and(|policy| {
        policy != &json!({"semantics":"opencode-v2","patternAndFormat":"native"})
    });
    let malformed_fields = form.get("fields").and_then(Value::as_array).map(Vec::len);
    let form = match kind {
        "questions" => {
            let questions = form
                .get("questions")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| {
                            let id = string(item, "id")?;
                            let question = string(item, "question")?;
                            let options: Vec<String> = item
                                .get("options")
                                .and_then(Value::as_array)
                                .map(|options| {
                                    options
                                        .iter()
                                        .filter_map(|option| string(option, "label"))
                                        .collect()
                                })
                                .unwrap_or_default();
                            Some(Question {
                                header: string(item, "header").unwrap_or_else(|| question.clone()),
                                multi: bool_or(item, "multiSelect", false),
                                allow_other: bool_or(item, "allowOther", options.is_empty()),
                                secret: bool_or(item, "secret", false),
                                id,
                                question,
                                options,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            QuestionForm::Questions(questions)
        }
        "form" => QuestionForm::Form {
            message: string(form, "message").unwrap_or_default(),
            fields: form
                .get("fields")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(project_field).collect())
                .unwrap_or_default(),
        },
        "url" => QuestionForm::Url {
            message: string(form, "message").unwrap_or_default(),
            url: string(form, "url").unwrap_or_default(),
        },
        _ => return Some(unsupported_card(zh, true)),
    };
    let duplicate_ids = match &form {
        QuestionForm::Questions(questions) => {
            let mut ids = std::collections::HashSet::new();
            questions.iter().any(|question| !ids.insert(&question.id))
        }
        QuestionForm::Form { fields, .. } => {
            let mut ids = std::collections::HashSet::new();
            fields.iter().any(|field| !ids.insert(&field.id))
        }
        QuestionForm::Url { .. } | QuestionForm::Unsupported { .. } => false,
    };
    let unsupported_reason = match &form {
        QuestionForm::Form { fields, .. }
            if unknown_policy || malformed_fields != Some(fields.len()) =>
        {
            Some(
                if zh {
                    "此表单的规则暂不支持。"
                } else {
                    "This form has rules that are not supported."
                }
                .to_owned(),
            )
        }
        QuestionForm::Questions(questions) if questions.is_empty() => Some(
            if zh {
                "此问题没有可填写的内容。"
            } else {
                "This question has no answer fields."
            }
            .to_owned(),
        ),
        QuestionForm::Form { fields, .. }
            if fields.iter().any(|field| field.kind == FieldKind::Unknown) =>
        {
            Some(
                if zh {
                    "此表单包含暂不支持的字段。"
                } else {
                    "This form has a field that is not supported."
                }
                .to_owned(),
            )
        }
        QuestionForm::Questions(questions)
            if questions
                .iter()
                .any(|question| question.options.is_empty() && !question.allow_other) =>
        {
            Some(
                if zh {
                    "此问题没有可填写的答案。"
                } else {
                    "This question has no answer that can be entered."
                }
                .to_owned(),
            )
        }
        QuestionForm::Url { url, .. } if web_url(url).is_none() => Some(
            if zh {
                "此链接无法打开。"
            } else {
                "This link cannot be opened."
            }
            .to_owned(),
        ),
        _ if duplicate_ids => Some(
            if zh {
                "此请求包含重复的字段。"
            } else {
                "This request has duplicate fields."
            }
            .to_owned(),
        ),
        _ => None,
    };
    let answerable = bool_or(data, "answerable", true) && unsupported_reason.is_none();
    Some(QuestionCard {
        form,
        answerable,
        can_dismiss: data
            .get("dismissible")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        blocking: bool_or(data, "isBlocking", true),
        auto_resolution_ms: data.get("autoResolutionMs").and_then(Value::as_u64),
        unsupported_reason,
    })
}

pub(crate) fn web_url(raw: &str) -> Option<url::Url> {
    if raw.chars().any(char::is_control) {
        return None;
    }
    let url = url::Url::parse(raw).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

fn matches(condition: &Condition, value: Option<&Value>) -> bool {
    let Some(value) = value else { return false };
    let equal = match value {
        Value::Array(values) => values.iter().any(|item| item == &condition.value),
        _ => value == &condition.value,
    };
    match condition.op {
        ConditionOp::Eq => equal,
        ConditionOp::Neq => !equal,
    }
}

/// Active fields follow declared order.  An inactive answer cannot activate a
/// later field, which prevents stale drafts from leaking through conditions.
pub fn active_fields<'a>(
    fields: &'a [FormField],
    values: &Map<String, Value>,
) -> Vec<&'a FormField> {
    let mut active = Vec::new();
    let mut effective = Map::new();
    for field in fields {
        if !field
            .when
            .iter()
            .all(|condition| matches(condition, effective.get(&condition.key)))
        {
            continue;
        }
        active.push(field);
        if let Some(value) = values.get(&field.id) {
            effective.insert(field.id.clone(), value.clone());
        }
    }
    active
}

/// Defaults are initialized once.  Secret defaults stay solely in the card
/// state, never in a durable chat draft or rendered summary.
pub fn initial_values(card: &QuestionCard) -> Map<String, Value> {
    let QuestionForm::Form { fields, .. } = &card.form else {
        return Map::new();
    };
    fields
        .iter()
        .filter_map(|field| {
            field
                .default
                .clone()
                .map(|value| (field.id.clone(), value))
                .or_else(|| {
                    (field.kind == FieldKind::Boolean && field.required)
                        .then(|| (field.id.clone(), Value::Bool(false)))
                })
        })
        .collect()
}

#[cfg(test)]
fn draft_values(card: &QuestionCard, values: &Map<String, Value>) -> Map<String, Value> {
    match &card.form {
        QuestionForm::Questions(questions) => questions
            .iter()
            .filter(|question| !question.secret)
            .filter_map(|question| {
                values
                    .get(&question.id)
                    .cloned()
                    .map(|value| (question.id.clone(), value))
            })
            .collect(),
        QuestionForm::Form { fields, .. } => fields
            .iter()
            .filter(|field| !field.secret)
            .filter_map(|field| {
                values
                    .get(&field.id)
                    .cloned()
                    .map(|value| (field.id.clone(), value))
            })
            .collect(),
        QuestionForm::Url { .. } | QuestionForm::Unsupported { .. } => Map::new(),
    }
}

fn field_accepts(field: &FormField, value: &Value) -> bool {
    let closed = !field.options.is_empty() && !field.custom;
    let listed = |value: &Value| {
        field
            .options
            .iter()
            .any(|option| value.as_str() == Some(&option.value))
    };
    let in_bounds = |value: f64, minimum: Option<f64>, maximum: Option<f64>| {
        minimum.is_none_or(|minimum| value >= minimum)
            && maximum.is_none_or(|maximum| value <= maximum)
    };
    match field.kind {
        FieldKind::String | FieldKind::Enum => value.as_str().is_some_and(|text| {
            (!field.required || !text.is_empty())
                && field
                    .min_length
                    .is_none_or(|minimum| text.encode_utf16().count() >= minimum as usize)
                && field
                    .max_length
                    .is_none_or(|maximum| text.encode_utf16().count() <= maximum as usize)
                && (!closed || listed(value))
        }),
        FieldKind::Number => value.as_f64().is_some_and(|number| {
            number.is_finite() && in_bounds(number, field.minimum, field.maximum)
        }),
        FieldKind::Integer => value.as_f64().is_some_and(|number| {
            number.is_finite()
                && number.fract() == 0.
                && in_bounds(number, field.minimum, field.maximum)
        }),
        FieldKind::Boolean => value.is_boolean(),
        FieldKind::External => value == &Value::Bool(true),
        FieldKind::MultiEnum => value.as_array().is_some_and(|values| {
            (!field.required || !values.is_empty())
                && field
                    .min_items
                    .is_none_or(|minimum| values.len() >= minimum as usize)
                && field
                    .max_items
                    .is_none_or(|maximum| values.len() <= maximum as usize)
                && values
                    .iter()
                    .all(|value| value.is_string() && (!closed || listed(value)))
        }),
        FieldKind::Unknown => false,
    }
}

/// Construct the precise protocol response.  `questions` always sends label
/// arrays.  Forms retain declared scalars and multi-enum arrays.
pub fn submit_response(card: &QuestionCard, values: &Map<String, Value>) -> Result<Value, String> {
    if !card.answerable {
        return Err("This question cannot be submitted.".into());
    }
    let mut answer = Map::new();
    match &card.form {
        QuestionForm::Questions(questions) => {
            for question in questions {
                let answers = values
                    .get(&question.id)
                    .and_then(Value::as_array)
                    .ok_or_else(|| format!("{} needs an answer", question.id))?;
                if answers.is_empty()
                    || (!question.multi && answers.len() > 1)
                    || answers.iter().any(|answer| {
                        !answer.is_string()
                            || answer
                                .as_str()
                                .is_none_or(|answer| answer.trim().is_empty())
                            || (!question.allow_other
                                && !question.options.iter().any(|option| option == answer))
                    })
                {
                    return Err(format!("{} has an invalid answer", question.id));
                }
                answer.insert(question.id.clone(), Value::Array(answers.clone()));
            }
        }
        QuestionForm::Form { fields, .. } => {
            let active = active_fields(fields, values);
            if values
                .keys()
                .any(|id| !active.iter().any(|field| field.id == *id))
            {
                return Err("The form contains an inactive or unknown field.".into());
            }
            for field in active {
                match values.get(&field.id) {
                    Some(value) if field_accepts(field, value) => {
                        answer.insert(field.id.clone(), value.clone());
                    }
                    Some(_) => return Err(format!("{} has the wrong value type", field.id)),
                    None if field.required => return Err(format!("{} needs an answer", field.id)),
                    None => {}
                }
            }
        }
        QuestionForm::Url { .. } => {}
        QuestionForm::Unsupported { message } => return Err(message.clone()),
    }
    Ok(json!({"action":"submit","values":answer}))
}

pub fn dismiss_response() -> Value {
    json!({"action":"dismiss"})
}

/// Mask summary at the native presentation boundary too.  The runtime also
/// masks persisted summaries, making old data safe when it is reopened.
pub fn summary(data: &Value, card: Option<&QuestionCard>) -> Option<String> {
    let raw = data.get("answerSummary")?;
    let secret_present = card.is_some_and(|card| match &card.form {
        QuestionForm::Questions(questions) => questions.iter().any(|question| question.secret),
        QuestionForm::Form { fields, .. } => fields.iter().any(|field| field.secret),
        QuestionForm::Url { .. } | QuestionForm::Unsupported { .. } => false,
    });
    // Legacy records may only have a single prose summary.  Once a card
    // declares any secret, retaining that unstructured text risks disclosure.
    if let Some(text) = raw.as_str() {
        return Some(if secret_present {
            "••••".to_owned()
        } else {
            text.to_owned()
        });
    }
    let values = raw.as_object()?;
    let field = |id: &str| {
        card.and_then(|card| match &card.form {
            QuestionForm::Questions(questions) => questions
                .iter()
                .find(|question| question.id == id)
                .map(|question| (question.secret, false)),
            QuestionForm::Form { fields, .. } => fields
                .iter()
                .find(|field| field.id == id)
                .map(|field| (field.secret, field.hidden)),
            QuestionForm::Url { .. } | QuestionForm::Unsupported { .. } => None,
        })
    };
    let rows: Vec<_> = values
        .iter()
        .filter_map(|(id, value)| match field(id) {
            Some((_, true)) => None,
            Some((true, false)) => Some("••••".to_owned()),
            _ => value.as_str().map(str::to_owned),
        })
        .collect();
    (!rows.is_empty()).then(|| rows.join(" · "))
}

#[cfg(test)]
fn mask_summary(card: &QuestionCard, raw: &Value) -> Option<String> {
    let wrapper = json!({"answerSummary":raw});
    summary(&wrapper, Some(card))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_free_text_other_and_secret_questions() {
        let card = project(
            &json!({"interaction":"question","form":{"kind":"questions","questions":[
                {"id":"pick","question":"Pick","options":[{"label":"A"}],"allowOther":true},
                {"id":"secret","question":"Key","options":[],"allowOther":true,"secret":true}
            ]}}),
            false,
        )
        .unwrap();
        let QuestionForm::Questions(questions) = &card.form else {
            panic!()
        };
        assert!(questions[0].allow_other);
        assert!(questions[1].secret);
        assert_eq!(questions[1].options, Vec::<String>::new());
        assert_eq!(
            submit_response(
                &card,
                &Map::from_iter([
                    (String::from("pick"), json!(["A"])),
                    (String::from("secret"), json!(["raw"]))
                ])
            )
            .unwrap(),
            json!({"action":"submit","values":{"pick":["A"],"secret":["raw"]}})
        );
    }

    #[test]
    fn form_preserves_types_defaults_conditions_and_hides_secrets_from_drafts() {
        let card = project(&json!({"form":{"kind":"form","message":"Details","fields":[
            {"id":"name","type":"string","default":"Ada","required":true},
            {"id":"count","type":"integer","required":true,"when":[{"key":"name","op":"eq","value":"Ada"}]},
            {"id":"enabled","type":"boolean","required":true},
            {"id":"mode","type":"enum","options":[{"value":"fast","label":"Fast"}],"required":true},
            {"id":"tags","type":"multiEnum","options":[{"value":"x"}],"required":true},
            {"id":"password","type":"string","secret":true}, {"id":"hidden","type":"string","hidden":true}
        ]}}), false).unwrap();
        let initial = initial_values(&card);
        assert_eq!(initial["name"], json!("Ada"));
        assert_eq!(initial["enabled"], json!(false));
        let values = Map::from_iter([
            (String::from("name"), json!("Ada")),
            (String::from("count"), json!(2)),
            (String::from("enabled"), json!(true)),
            (String::from("mode"), json!("fast")),
            (String::from("tags"), json!(["x"])),
            (String::from("password"), json!("secret")),
            (String::from("hidden"), json!("prompt only")),
        ]);
        assert_eq!(
            active_fields(
                match &card.form {
                    QuestionForm::Form { fields, .. } => fields,
                    _ => unreachable!(),
                },
                &values
            )
            .len(),
            7
        );
        assert!(!draft_values(&card, &values).contains_key("password"));
        assert_eq!(
            submit_response(&card, &values).unwrap()["values"]["count"],
            json!(2)
        );
        assert_eq!(
            submit_response(&card, &values).unwrap()["values"]["tags"],
            json!(["x"])
        );
    }

    #[test]
    fn url_is_answerable_without_values_and_unsupported_forms_explain_why() {
        let url = project(
            &json!({"form":{"kind":"url","message":"Visit","url":"https://example.test"}}),
            false,
        )
        .unwrap();
        assert_eq!(
            submit_response(&url, &Map::new()).unwrap(),
            json!({"action":"submit","values":{}})
        );
        let unsafe_url = project(
            &json!({"form":{"kind":"url","message":"Visit","url":"file:///tmp/qa"}}),
            false,
        )
        .unwrap();
        assert!(!unsafe_url.answerable && unsafe_url.can_dismiss);
        let unknown = project(
            &json!({"form":{"kind":"form","fields":[{"id":"date","type":"date"}]}}),
            false,
        )
        .unwrap();
        assert!(unknown.unsupported_reason.is_some());
    }

    #[test]
    fn reuses_operation_id_after_uncertain_submission_and_masks_secrets() {
        let mut pending = PendingAnswer::new(
            json!({"action":"submit","values":{"password":"secret"}}),
            "fixed-id".into(),
        );
        pending.mark_uncertain();
        assert!(pending.uncertain);
        assert_eq!(pending.operation_id, "fixed-id");
        let card = project(&json!({"form":{"kind":"form","fields":[{"id":"password","type":"string","secret":true},{"id":"name","type":"string"}]}}), false).unwrap();
        assert_eq!(
            mask_summary(&card, &json!({"password":"secret","name":"Ada"})),
            Some("•••• · Ada".into())
        );
        assert_eq!(
            pending.response,
            json!({"action":"submit","values":{"password":"secret"}})
        );
    }
}
