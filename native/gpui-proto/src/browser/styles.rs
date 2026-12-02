use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StyleEdit {
    pub(super) property: String,
    pub(super) before_computed: String,
    pub(super) after: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct StyleProperty {
    pub(super) name: String,
    pub(super) value: String,
}

pub(super) const EDITABLE: [&str; 6] = [
    "color",
    "background-color",
    "font-size",
    "font-weight",
    "border-radius",
    "display",
];
const WEIGHTS: [&str; 11] = [
    "normal", "bold", "100", "200", "300", "400", "500", "600", "700", "800", "900",
];
const DISPLAYS: [&str; 12] = [
    "block",
    "inline",
    "inline-block",
    "flow-root",
    "flex",
    "inline-flex",
    "grid",
    "inline-grid",
    "table",
    "list-item",
    "contents",
    "none",
];

pub(super) fn choices(property: &str) -> Option<&'static [&'static str]> {
    match property {
        "font-weight" => Some(&WEIGHTS),
        "display" => Some(&DISPLAYS),
        _ => None,
    }
}

pub(super) fn editable(property: &str) -> bool {
    EDITABLE.contains(&property)
}

fn bounded_number(text: &str, min: f64, max: f64) -> Option<f64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    text.parse::<f64>()
        .ok()
        .filter(|value| (min..=max).contains(value))
}

fn valid_color(value: &str) -> bool {
    if let Some(hex) = value.strip_prefix('#') {
        return matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    if matches!(
        value,
        "transparent"
            | "black"
            | "white"
            | "red"
            | "green"
            | "blue"
            | "orange"
            | "violet"
            | "gray"
            | "grey"
            | "yellow"
            | "purple"
            | "rebeccapurple"
    ) {
        return true;
    }
    let Some((function, args)) = value
        .strip_suffix(')')
        .and_then(|body| body.split_once('('))
    else {
        return false;
    };
    let channels: Vec<_> = args.split(',').map(str::trim).collect();
    match (function, channels.as_slice()) {
        ("rgb", [r, g, b]) => [r, g, b]
            .into_iter()
            .all(|channel| bounded_number(channel, 0., 255.).is_some()),
        ("rgba", [r, g, b, a]) => {
            [r, g, b]
                .into_iter()
                .all(|channel| bounded_number(channel, 0., 255.).is_some())
                && bounded_number(a, 0., 1.).is_some()
        }
        _ => false,
    }
}

pub(super) fn validated(property: &str, value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    if value.len() > 64 {
        return None;
    }
    if let Some(choices) = choices(property) {
        return choices.contains(&value.as_str()).then_some(value);
    }
    match property {
        "color" | "background-color" => valid_color(&value).then_some(value),
        "font-size" | "border-radius" => {
            let number = value.strip_suffix("px").unwrap_or(&value);
            let (min, max) = if property == "font-size" {
                (1., 256.)
            } else {
                (0., 512.)
            };
            bounded_number(number, min, max).map(|number| format!("{number}px"))
        }
        _ => None,
    }
}

pub(super) fn valid_computed(property: &StyleProperty) -> bool {
    !property.name.is_empty()
        && property.name.len() <= 80
        && property.value.len() <= 1024
        && property
            .name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Expected acknowledgments belong to the latest preview of each property in
/// the current annotation transaction.
#[derive(Default)]
pub(super) struct PreviewEdits {
    pending: HashMap<String, u64>,
    confirmed: Vec<StyleEdit>,
}

impl PreviewEdits {
    pub(super) fn is_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(super) fn expect(&mut self, property: &str, seq: u64) {
        self.pending.insert(property.to_owned(), seq);
    }

    pub(super) fn accept(&mut self, property: &str, seq: u64, result: Option<StyleEdit>) -> bool {
        if self.pending.get(property) != Some(&seq) {
            return false;
        }
        self.pending.remove(property);
        if let Some(edit) = result {
            if let Some(previous) = self
                .confirmed
                .iter_mut()
                .find(|item| item.property == property)
            {
                *previous = edit;
            } else {
                self.confirmed.push(edit);
            }
        }
        true
    }

    pub(super) fn edits(&self) -> &[StyleEdit] {
        &self.confirmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_only_supported_css_values() {
        assert_eq!(validated("font-size", " 32 "), Some("32px".into()));
        assert_eq!(validated("border-radius", "0px"), Some("0px".into()));
        assert_eq!(validated("display", "grid"), Some("grid".into()));
        assert_eq!(validated("font-weight", "700"), Some("700".into()));
        assert_eq!(
            validated("color", "rgb(10, 20, 30)"),
            Some("rgb(10, 20, 30)".into())
        );
        for (property, value) in [
            ("color", "var(--x)"),
            ("color", "rgba(0, 0, 0, 1.01)"),
            ("color", "red; display: none"),
            ("background-color", "url(about:blank)"),
            ("font-size", "NaN"),
            ("font-size", "33vw"),
            ("font-size", "0"),
            ("font-size", "257px"),
            ("border-radius", "-1"),
            ("display", "inherit"),
            ("font-weight", "750"),
            ("margin", "10px"),
        ] {
            assert_eq!(validated(property, value), None, "{property} {value}");
        }
    }

    #[test]
    fn acknowledgments_cannot_overwrite_newer_previews() {
        let mut edits = PreviewEdits::default();
        let edit = |after: &str| {
            Some(StyleEdit {
                property: "font-size".into(),
                before_computed: "14px".into(),
                after: after.into(),
            })
        };
        edits.expect("font-size", 1);
        edits.expect("font-size", 2);
        assert!(!edits.accept("font-size", 1, edit("16px")));
        assert!(edits.accept("font-size", 2, edit("18px")));
        assert!(!edits.accept("font-size", 1, edit("16px")));
        assert_eq!(edits.edits()[0].after, "18px");
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StyleResult {
    pub(super) txn_id: u64,
    pub(super) seq: u64,
    pub(super) property: String,
    pub(super) before: String,
    pub(super) after: String,
    pub(super) error: Option<String>,
}
