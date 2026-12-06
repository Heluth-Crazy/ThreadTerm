//! Runtime model and session option labels for the composer menu.

use super::UiOption;

/// Known provider values, as `VALUE_LABELS`.
const VALUE_LABELS: &[(&str, &str, &str)] = &[
    ("default", "Default", "默认"),
    ("plan", "Plan", "规划"),
    ("onrequest", "Ask as needed", "按需询问"),
    ("never", "Never ask", "从不询问"),
    ("onfailure", "On failure", "失败时询问"),
    ("untrusted", "Untrusted", "不受信任的"),
    ("readonly", "Read only", "只读"),
    ("workspacewrite", "Workspace write", "工作区可写"),
    ("dangerfullaccess", "Full access", "完全访问"),
    ("auto", "Auto", "自动"),
    ("yolo", "Full access", "完全访问"),
    ("acceptedits", "Accept edits", "接受编辑"),
    ("dontask", "Don't ask", "不问"),
    ("bypasspermissions", "Bypass", "跳过权限"),
    ("off", "Off", "关"),
    ("none", "Off", "关"),
    ("minimal", "Minimal", "最低"),
    ("low", "Low", "低"),
    ("on", "On", "开"),
    ("medium", "Medium", "中"),
    ("high", "High", "高"),
    ("xhigh", "Extra high", "超高"),
    ("max", "Max", "最高"),
    ("ultra", "Ultra", "极高"),
    ("detailed", "Detailed", "详细"),
    ("concise", "Concise", "简洁"),
    ("user", "User", "用户"),
    ("autoreview", "Auto review", "自动审查"),
    ("guardiansubagent", "Guardian subagent", "守护子代理"),
    ("all", "All", "全部"),
    ("oneatatime", "One at a time", "逐个处理"),
];

/// A known provider value in words (`approvalPolicy`, `sandbox`, effort …), for read-only surfaces such as /status.
pub(crate) fn value_label(value: &str, zh: bool) -> Option<&'static str> {
    let key = normalize(value);
    VALUE_LABELS.iter().find(|(known, _, _)| *known == key).map(|(_, en, cn)| if zh { *cn } else { *en })
}

fn normalize(value: &str) -> String {
    value.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

fn boolean_on(value: &str) -> bool {
    value == "true" || value.eq_ignore_ascii_case("on")
}

/// `optionCategory`: the runtime's category, else the legacy guess from the id and name.
pub fn category(option: &UiOption) -> &str {
    let (id, name) = (option.id.to_lowercase(), option.name.to_lowercase());
    // Some providers describe these as `other` despite the stable option IDs.
    // Prefer the semantic ID so the composer keeps model and effort together.
    if matches!(
        id.as_str(),
        "variant"
            | "collaboration"
            | "agent"
            | "steering"
            | "follow-up"
            | "auto-compaction"
            | "auto-retry"
    ) {
        "other"
    } else if id.contains("think")
        || id.contains("reason")
        || id.contains("effort")
        || name.contains("think")
        || name.contains("reason")
    {
        "thinking"
    } else if id.contains("model") || name.contains("model") {
        "model"
    } else if !option.category.is_empty() {
        &option.category
    } else if id.contains("mode") || name.contains("mode") {
        "mode"
    } else {
        "other"
    }
}

pub fn is_permission(option: &UiOption) -> bool {
    let id = option.id.to_ascii_lowercase();
    !is_fast(option) && (id == "reviewer"
        || category(option) == "mode"
        || ["sandbox", "permission", "approval"]
            .iter()
            .any(|key| id.contains(key)))
}

pub(crate) fn relaxed_permission(option: &UiOption) -> bool {
    is_permission(option) && matches!(
        normalize(&option.value).as_str(),
        "dangerfullaccess" | "bypasspermissions" | "yolo" | "dontask" | "never" | "acceptedits"
    )
}

/// Fast mode is deliberately kept in the model menu footer. Providers use a
/// few spellings, so match both the stable id and the displayed title.
pub fn is_fast(option: &UiOption) -> bool {
    let id = normalize(&option.id);
    matches!(id.as_str(), "fast" | "speed" | "servicetier") || id.ends_with("fastmode")
        || option.category.eq_ignore_ascii_case("speed")
        || option.name.eq_ignore_ascii_case("fast mode")
}

/// `isBooleanOption`: the two-value `true`/`false` contract (or legacy On/Off rows).
pub fn is_boolean(option: &UiOption) -> bool {
    option.kind == "boolean"
        || (option.choices.len() == 2
            && option.choices.iter().all(|(value, _)| matches!(value.to_lowercase().as_str(), "true" | "false" | "on" | "off")))
}

/// `optionTitle`.
pub fn title(option: &UiOption, zh: bool) -> String {
    let copy = |en: &str, cn: &str| if zh { cn.to_owned() } else { en.to_owned() };
    let id = option.id.to_lowercase();
    match id.as_str() {
        "model" => copy("Model", "模型"),
        "speed" => copy("Speed", "速度"),
        _ if category(option) == "thinking" => copy("Reasoning effort", "推理强度"),
        "variant" => copy("Model variant", "模型变体"),
        "agent" => copy("Role", "角色"),
        "collaboration" => copy("Collaboration", "协作模式"),
        "approvalpolicy" => copy("Approval policy", "审批策略"),
        "mode" if option.name.eq_ignore_ascii_case("approval policy") => copy("Approval policy", "审批策略"),
        "sandbox" => copy("Sandbox", "沙箱"),
        "mode" => copy("Permission mode", "权限模式"),
        _ if is_fast(option) => copy("Fast mode", "快速模式"),
        "reviewer" => copy("Approval reviewer", "审批审查者"),
        "auto-compaction" => copy("Auto-compaction", "自动压缩"),
        "auto-retry" => copy("Auto-retry", "自动重试"),
        "steering" => copy("Steering mode", "引导模式"),
        "follow-up" => copy("Follow-up mode", "追问模式"),
        _ => option.name.clone(),
    }
}

/// `choiceText`: a choice's display text.
pub fn choice_text(option: &UiOption, value: &str, name: &str, zh: bool) -> String {
    let fallback = || if name.is_empty() { value.to_owned() } else { name.to_owned() };
    if category(option) == "model" {
        return fallback();
    }
    if is_boolean(option) {
        return if boolean_on(value) { if zh { "开" } else { "On" } } else if zh { "关" } else { "Off" }.to_owned();
    }
    if option.id.eq_ignore_ascii_case("speed") {
        return match value {
            "default" => super::model_menu::tr(zh, "标准", "Standard").into(),
            "priority" => super::model_menu::tr(zh, "快速", "Fast").into(),
            "ultrafast" => super::model_menu::tr(zh, "极速", "Ultrafast").into(),
            _ => fallback(),
        };
    }
    let key = normalize(value);
    match VALUE_LABELS.iter().find(|(k, _, _)| *k == key) {
        Some((_, en, cn)) => if zh { cn } else { en }.to_string(),
        None => fallback(),
    }
}

/// `chipValueText`: the current value as a short chip label.
pub fn chip_text(option: &UiOption, zh: bool) -> String {
    match option.choices.iter().find(|(value, _)| *value == option.value) {
        Some((value, name)) => choice_text(option, value, name, zh),
        None if category(option) == "model" && !option.value.is_empty() => {
            format!("{}{}", option.value, if zh { "（不再列出）" } else { " (no longer listed)" })
        }
        None => option.value.clone(),
    }
}

/// The thinking chip drops a provider's redundant "thinking" prefix.
pub fn thinking_text(option: &UiOption, zh: bool) -> String {
    let text = chip_text(option, zh);
    let trimmed = if text.get(..9).is_some_and(|prefix| prefix.eq_ignore_ascii_case("thinking ")) { text[9..].trim_start().to_owned() } else { text };
    if trimmed.is_empty() { option.value.clone() } else { trimmed }
}

/// `partitionOptions`: indexes of the model, thinking and mode options, then the rest in runtime order.
pub struct Groups {
    pub model: Option<usize>,
    pub thinking: Option<usize>,
    pub mode: Option<usize>,
    pub extras: Vec<usize>,
}

pub fn partition(options: &[UiOption]) -> Groups {
    let find = |cat: &str, skip: &[Option<usize>]| options.iter().enumerate().position(|(at, o)| !skip.contains(&Some(at)) && category(o) == cat);
    let model = find("model", &[]);
    let thinking = find("thinking", &[model]);
    let mode = find("mode", &[model, thinking]);
    let extras = (0..options.len()).filter(|at| ![model, thinking, mode].contains(&Some(*at)) && !options[*at].choices.is_empty()).collect();
    Groups { model, thinking, mode, extras }
}

#[cfg(test)]
mod tests {
    use super::super::UiOption;
    use super::{category, chip_text, is_boolean, is_fast, partition, thinking_text, title};

    fn option(id: &str, name: &str, value: &str, choices: &[(&str, &str)]) -> UiOption {
        UiOption {
            id: id.into(),
            name: name.into(),
            value: value.into(),
            category: String::new(),
            kind: String::new(),
            recommended: None,
            choices: choices.iter().map(|(v, n)| (v.to_string(), n.to_string())).collect(),
            choice_descriptions: Default::default(),
            choice_groups: Default::default(),
            model_options: Default::default(),
        }
    }

    #[test]
    fn pi_options_read_with_titles_and_localized_values() {
        let options = vec![
            option("thinking", "Thinking", "off", &[("off", "off"), ("high", "high")]),
            option("auto-compaction", "Auto-compaction", "true", &[("true", "On"), ("false", "Off")]),
            option("steering", "Steering mode", "one-at-a-time", &[("one-at-a-time", "One at a time"), ("all", "All")]),
            option("model", "Model", "deepseek-v4-pro", &[("deepseek-v4-pro", "DeepSeek V4 Pro")]),
        ];
        // Legacy Pi catalogues also expose steering under More options.
        let groups = partition(&options);
        assert_eq!(
            (groups.model, groups.thinking, groups.mode),
            (Some(3), Some(0), None)
        );
        assert_eq!(groups.extras, [1, 2]);
        let mut categorized = options.clone();
        categorized[2].category = "other".into();
        let groups = partition(&categorized);
        assert_eq!((groups.mode, groups.extras.as_slice()), (None, [1, 2].as_slice()));
        assert!(is_boolean(&options[1]));
        assert_eq!(title(&options[1], true), "自动压缩");
        assert_eq!(chip_text(&options[1], true), "开");
        assert_eq!(chip_text(&options[2], true), "逐个处理");
        assert_eq!(title(&options[2], true), "引导模式");
        assert_eq!(chip_text(&options[3], false), "DeepSeek V4 Pro");
        assert_eq!(thinking_text(&options[0], true), "关");
    }

    #[test]
    fn an_unlisted_model_says_so() {
        let model = option("model", "Model", "old-model", &[("new-model", "New")]);
        assert_eq!(chip_text(&model, false), "old-model (no longer listed)");
    }

    #[test]
    fn runtime_other_reasoning_effort_still_groups_with_model() {
        let mut effort = option("reasoning_effort", "Effort", "high", &[("low", "Low"), ("high", "High")]);
        effort.category = "other".into();
        assert_eq!(category(&effort), "thinking");
    }

    #[test]
    fn fast_mode_stays_in_the_model_menu_footer() {
        assert!(is_fast(&option(
            "fast",
            "Fast mode",
            "off",
            &[("off", "Off"), ("on", "On")]
        )));
        assert!(is_fast(&option(
            "serviceFastMode",
            "Service tier",
            "off",
            &[("off", "Off")]
        )));
        assert!(!is_fast(&option(
            "auto-retry",
            "Auto-retry",
            "off",
            &[("off", "Off")]
        )));
    }

    #[test]
    fn speed_uses_the_codex_localized_tier_labels() {
        let speed = option(
            "speed",
            "Speed",
            "ultrafast",
            &[("default", "Standard"), ("priority", "Fast"), ("ultrafast", "Ultrafast")],
        );
        assert!(is_fast(&speed));
        assert_eq!(title(&speed, true), "速度");
        assert_eq!(chip_text(&speed, true), "极速");
    }
}
