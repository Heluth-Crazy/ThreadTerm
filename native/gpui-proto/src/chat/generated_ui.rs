//! Strict, bounded renderer for model-authored `threadterm-ui` blocks.
//!
//! The parser deliberately uses a small schema instead of a general UI
//! description language. Keeping the representation data-only means a model
//! cannot attach a handler, URL, or arbitrary style to the native process.

use std::sync::Arc;

use gpui_kit::{
    base::{Progress, ProgressIndicator, ProgressTrack},
    prelude::FluentBuilder as _,
    *,
};
use serde_json::Value;
use threadterm_mac as mac;

use super::{body_text, secondary_text};
use crate::palette::Palette;

const MAX_SOURCE_BYTES: usize = 64 * 1024;
const MAX_COMPONENTS: usize = 256;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GeneratedUiSpec {
    pub components: Vec<UiComponent>,
    pub buttons: Vec<UiButton>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UiButton {
    pub label: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum UiText {
    String(String),
    Number(f64),
}

impl UiText {
    fn label(&self) -> String {
        match self {
            Self::String(value) => value.clone(),
            Self::Number(value) => {
                if value.fract() == 0. {
                    format!("{value:.0}")
                } else {
                    value.to_string()
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ChartPoint {
    label: String,
    value: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum UiComponent {
    Card {
        title: Option<String>,
        children: Vec<UiComponent>,
    },
    Stat {
        label: String,
        value: UiText,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<UiText>>,
    },
    List {
        items: Vec<String>,
    },
    Badge {
        text: String,
        tone: BadgeTone,
    },
    Progress {
        label: Option<String>,
        value: f64,
        max: f64,
    },
    Chart {
        kind: ChartKind,
        title: Option<String>,
        data: Vec<ChartPoint>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum BadgeTone {
    Neutral,
    Success,
    Warning,
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ChartKind {
    Bar,
    Line,
    Pie,
}

/// Port of `renderer/src/generatedUi.ts::parseGeneratedUi`.
pub(crate) fn parse_generated_ui(source: &str) -> Result<GeneratedUiSpec, String> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err("Invalid spec: maximum size is 64 KiB".into());
    }
    let value: Value = serde_json::from_str(source).map_err(|error| error.to_string())?;
    let root = object(&value).ok_or_else(invalid)?;
    require_keys(root, &["version", "components", "buttons"])?;
    if root.get("version") != Some(&Value::from(1)) {
        return Err(invalid());
    }
    let mut count = 0;
    let components = array(root.get("components"))?
        .iter()
        .map(|item| parse_component(item, 0, &mut count))
        .collect::<Result<Vec<_>, _>>()?;
    if components.len() > 100 {
        return Err(invalid());
    }
    let buttons = match root.get("buttons") {
        None => Vec::new(),
        Some(value) => array(Some(value))?
            .iter()
            .map(parse_button)
            .collect::<Result<Vec<_>, _>>()?,
    };
    if buttons.len() > 12 {
        return Err(invalid());
    }
    Ok(GeneratedUiSpec {
        components,
        buttons,
    })
}

fn parse_component(value: &Value, depth: usize, count: &mut usize) -> Result<UiComponent, String> {
    *count += 1;
    if depth > 6 || *count > MAX_COMPONENTS {
        return Err(invalid());
    }
    let item = object(value).ok_or_else(invalid)?;
    let kind = required_string(item, "type", 2_000)?;
    match kind {
        "card" => {
            require_keys(item, &["type", "title", "children"])?;
            let title = optional_string(item, "title", 2_000)?;
            let children = match item.get("children") {
                None => Vec::new(),
                Some(children) => {
                    let children = array(Some(children))?;
                    if children.len() > 100 {
                        return Err(invalid());
                    }
                    children
                        .iter()
                        .map(|child| parse_component(child, depth + 1, count))
                        .collect::<Result<_, _>>()?
                }
            };
            Ok(UiComponent::Card {
                title: title.map(str::to_owned),
                children,
            })
        }
        "stat" => {
            require_keys(item, &["type", "label", "value"])?;
            Ok(UiComponent::Stat {
                label: required_string(item, "label", 2_000)?.to_owned(),
                value: ui_text(item.get("value").ok_or_else(invalid)?)?,
            })
        }
        "table" => {
            require_keys(item, &["type", "columns", "rows"])?;
            let columns = array(item.get("columns"))?;
            if columns.is_empty() || columns.len() > 20 {
                return Err(invalid());
            }
            let columns = columns
                .iter()
                .map(|value| string(value, 2_000).map(str::to_owned).ok_or_else(invalid))
                .collect::<Result<Vec<_>, _>>()?;
            let rows = array(item.get("rows"))?;
            if rows.len() > 100 {
                return Err(invalid());
            }
            let rows = rows
                .iter()
                .map(|row| {
                    let row = array(Some(row))?;
                    if row.len() != columns.len() {
                        return Err(invalid());
                    }
                    row.iter().map(ui_text).collect::<Result<Vec<_>, _>>()
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(UiComponent::Table { columns, rows })
        }
        "list" => {
            require_keys(item, &["type", "items"])?;
            let items = array(item.get("items"))?;
            if items.len() > 100 {
                return Err(invalid());
            }
            Ok(UiComponent::List {
                items: items
                    .iter()
                    .map(|value| string(value, 2_000).map(str::to_owned).ok_or_else(invalid))
                    .collect::<Result<_, _>>()?,
            })
        }
        "badge" => {
            require_keys(item, &["type", "text", "tone"])?;
            let tone = match optional_string(item, "tone", 2_000)? {
                None | Some("neutral") => BadgeTone::Neutral,
                Some("success") => BadgeTone::Success,
                Some("warning") => BadgeTone::Warning,
                Some("danger") => BadgeTone::Danger,
                _ => return Err(invalid()),
            };
            Ok(UiComponent::Badge {
                text: required_string(item, "text", 2_000)?.to_owned(),
                tone,
            })
        }
        "progress" => {
            require_keys(item, &["type", "label", "value", "max"])?;
            let value = finite(item.get("value").ok_or_else(invalid)?)?;
            let max = item.get("max").map(finite).transpose()?.unwrap_or(100.);
            if value < 0. || max <= 0. || value > max {
                return Err(invalid());
            }
            Ok(UiComponent::Progress {
                label: optional_string(item, "label", 2_000)?.map(str::to_owned),
                value,
                max,
            })
        }
        "chart" => {
            require_keys(item, &["type", "kind", "title", "data"])?;
            let kind = match required_string(item, "kind", 2_000)? {
                "bar" => ChartKind::Bar,
                "line" => ChartKind::Line,
                "pie" => ChartKind::Pie,
                _ => return Err(invalid()),
            };
            let points = array(item.get("data"))?;
            if points.len() > 200 {
                return Err(invalid());
            }
            let data = points
                .iter()
                .map(|value| {
                    let point = object(value).ok_or_else(invalid)?;
                    require_keys(point, &["label", "value"])?;
                    let value = finite(point.get("value").ok_or_else(invalid)?)?;
                    if value < 0. {
                        return Err(invalid());
                    }
                    Ok(ChartPoint {
                        label: required_string(point, "label", 2_000)?.to_owned(),
                        value,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok(UiComponent::Chart {
                kind,
                title: optional_string(item, "title", 2_000)?.map(str::to_owned),
                data,
            })
        }
        _ => Err(invalid()),
    }
}

fn parse_button(value: &Value) -> Result<UiButton, String> {
    let button = object(value).ok_or_else(invalid)?;
    require_keys(button, &["label", "text"])?;
    let label = required_string(button, "label", 100)?;
    let text = required_string(button, "text", 4_000)?;
    if label.trim().is_empty() || text.trim().is_empty() {
        return Err(invalid());
    }
    Ok(UiButton {
        label: label.to_owned(),
        text: text.to_owned(),
    })
}

fn object(value: &Value) -> Option<&serde_json::Map<String, Value>> {
    value.as_object()
}
fn array(value: Option<&Value>) -> Result<&Vec<Value>, String> {
    value.and_then(Value::as_array).ok_or_else(invalid)
}
fn string(value: &Value, limit: usize) -> Option<&str> {
    value
        .as_str()
        .filter(|value| value.encode_utf16().count() <= limit)
}
fn finite(value: &Value) -> Result<f64, String> {
    let value = value
        .as_f64()
        .filter(|value| value.is_finite() && value.abs() <= 1e12)
        .ok_or_else(invalid)?;
    Ok(value)
}
fn ui_text(value: &Value) -> Result<UiText, String> {
    if let Some(value) = string(value, 2_000) {
        Ok(UiText::String(value.to_owned()))
    } else {
        Ok(UiText::Number(finite(value)?))
    }
}
fn required_string<'a>(
    object: &'a serde_json::Map<String, Value>,
    key: &str,
    limit: usize,
) -> Result<&'a str, String> {
    object
        .get(key)
        .and_then(|value| string(value, limit))
        .ok_or_else(invalid)
}
fn optional_string<'a>(
    object: &'a serde_json::Map<String, Value>,
    key: &str,
    limit: usize,
) -> Result<Option<&'a str>, String> {
    object
        .get(key)
        .map(|value| string(value, limit).ok_or_else(invalid))
        .transpose()
}
fn require_keys(object: &serde_json::Map<String, Value>, allowed: &[&str]) -> Result<(), String> {
    if object.keys().all(|key| allowed.contains(&key.as_str())) {
        Ok(())
    } else {
        Err(invalid())
    }
}
fn invalid() -> String {
    "Invalid spec: unsupported component, property or value".into()
}

pub(crate) type InsertText = Arc<dyn Fn(String, &mut Window, &mut App) + Send + Sync>;

/// Build a native, inert component tree. `on_insert` is the only permitted
/// action and is supplied by the owning chat session.
pub(crate) fn render_generated_ui(
    spec: &GeneratedUiSpec,
    p: Palette,
    zh: bool,
    typography: &mac::Typography,
    on_insert: Option<InsertText>,
) -> AnyElement {
    let tokens = p.into();
    mac::group(tokens)
        .p(px(12.))
        .gap(px(10.))
        .child(
            div().flex().flex_col().gap(px(9.)).children(
                spec.components
                    .iter()
                    .enumerate()
                    .map(|(index, component)| {
                        render_component(component, p, zh, typography, index)
                    }),
            ),
        )
        .when(!spec.buttons.is_empty(), |card| {
            card.child(div().flex().flex_wrap().gap(px(6.)).children(
                spec.buttons.iter().enumerate().map(|(index, button)| {
                    let text = button.text.clone();
                    let action = on_insert.clone();
                    mac::button(
                        ("generated-ui-insert", index),
                        button.label.clone(),
                        tokens,
                        mac::ButtonKind::Default,
                    )
                    .disabled(action.is_none())
                    .on_click(move |_, window, cx| {
                        if let Some(action) = &action {
                            action(text.clone(), window, cx);
                        }
                    })
                }),
            ))
        })
        .into_any_element()
}

fn render_component(
    component: &UiComponent,
    p: Palette,
    zh: bool,
    typography: &mac::Typography,
    index: usize,
) -> AnyElement {
    match component {
        UiComponent::Card { title, children } => {
            mac::group(p.into())
                .p(px(10.))
                .gap(px(8.))
                .when_some(title.clone(), |card, title| {
                    card.child(
                        body_text(div(), typography)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                })
                .child(div().flex().flex_col().gap(px(8.)).children(
                    children.iter().enumerate().map(|(child, component)| {
                        render_component(component, p, zh, typography, index * 257 + child)
                    }),
                ))
                .into_any_element()
        }
        UiComponent::Stat { label, value } => div()
            .flex()
            .items_end()
            .justify_between()
            .gap(px(12.))
            .child(
                secondary_text(div(), typography)
                    .text_color(p.muted)
                    .child(label.clone()),
            )
            .child(
                body_text(div(), typography)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(value.label()),
            )
            .into_any_element(),
        UiComponent::Table { columns, rows } => div()
            .id(("generated-ui-table", index))
            .overflow_x_scroll()
            .child(
                div()
                    .w_full()
                    .min_w(px(96. * columns.len() as f32))
                    .flex()
                    .flex_col()
                    .children(
                        std::iter::once(render_table_row(
                            columns.iter().cloned(),
                            p,
                            typography,
                            true,
                        ))
                        .chain(rows.iter().map(|row| {
                            render_table_row(row.iter().map(UiText::label), p, typography, false)
                        })),
                    ),
            )
            .into_any_element(),
        UiComponent::List { items } => div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(items.iter().map(|item| {
                body_text(div(), typography)
                    .flex()
                    .gap(px(7.))
                    .child("•")
                    .child(div().min_w_0().child(item.clone()))
            }))
            .into_any_element(),
        UiComponent::Badge { text, tone } => {
            let color = match tone {
                BadgeTone::Neutral => p.muted,
                BadgeTone::Success => p.primary,
                BadgeTone::Warning => p.warning,
                BadgeTone::Danger => p.danger,
            };
            let tokens: mac::Tokens = p.into();
            let fill = tokens.group_fill().blend(color.opacity(0.16));
            let label = text.clone();
            div()
                .id(("generated-ui-badge", index))
                .flex_none()
                .self_start()
                .max_w_full()
                .rounded_full()
                .px(px(8.))
                .py(px(3.))
                .text_size(px(11.))
                .line_height(px(16.))
                .bg(fill)
                .text_color(mac::label_ink(color, fill))
                .text_ellipsis()
                .tooltip(move |_, cx| mac::tip(label.clone(), tokens, cx))
                .child(text.clone())
                .into_any_element()
        }
        UiComponent::Progress { label, value, max } => {
            let fraction = (*value / *max).clamp(0., 1.);
            let percent = (fraction * 100.).round();
            let accessible_label = label.clone().unwrap_or_else(|| {
                if zh {
                    "进度".into()
                } else {
                    "Progress".into()
                }
            });
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(p.muted)
                        .when_some(label.clone(), |view, label| {
                            view.child(secondary_text(div().min_w_0(), typography).child(label))
                        })
                        .child(div().flex_none().child(format!("{percent:.0}%"))),
                )
                .child(
                    Progress::new(("generated-ui-progress", index))
                        .value(percent as f32)
                        .accessibility_label(accessible_label)
                        .h(px(7.))
                        .child(
                            ProgressTrack::new()
                                .h_full()
                                .rounded_full()
                                .bg(p.soft)
                                .child(
                                    ProgressIndicator::new()
                                        .h_full()
                                        .w(relative(fraction as f32))
                                        .rounded_full()
                                        .bg(p.primary),
                                ),
                        ),
                )
                .into_any_element()
        }
        UiComponent::Chart { kind, title, data } => {
            render_chart(*kind, title.as_deref(), data, p, zh, typography, index)
        }
    }
}

fn render_table_row(
    values: impl IntoIterator<Item = String>,
    p: Palette,
    typography: &mac::Typography,
    head: bool,
) -> AnyElement {
    div()
        .flex()
        .children(values.into_iter().map(|value| {
            body_text(div(), typography)
                .flex_1()
                .min_w_0()
                .px(px(7.))
                .py(px(5.))
                .border_b_1()
                .border_color(p.border)
                .font_weight(if head {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .child(value)
        }))
        .into_any_element()
}

fn render_chart(
    kind: ChartKind,
    title: Option<&str>,
    data: &[ChartPoint],
    p: Palette,
    zh: bool,
    typography: &mac::Typography,
    index: usize,
) -> AnyElement {
    let maximum = data
        .iter()
        .map(|point| point.value)
        .fold(0_f64, f64::max)
        .max(1.);
    let legend = div()
        .id(("chart-legend", index))
        .flex()
        .flex_wrap()
        .max_h(px(180.))
        .overflow_y_scroll()
        .gap(px(8.))
        .children(data.iter().enumerate().map(|(index, point)| {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(p.muted)
                .child(div().size(px(8.)).rounded_full().bg(chart_color(index, p)))
                .child(format!(
                    "{}: {}",
                    point.label,
                    UiText::Number(point.value).label()
                ))
        }));
    let empty = data.iter().all(|point| point.value == 0.);
    let graphic = if empty {
        body_text(div(), typography)
            .w_full()
            .aspect_ratio(600. / 260.)
            .flex()
            .items_center()
            .justify_center()
            .text_color(p.muted)
            .child(if zh { "暂无数据" } else { "No data" })
            .into_any_element()
    } else {
        let fallback = match kind {
            ChartKind::Bar if zh => "柱状图",
            ChartKind::Line if zh => "折线图",
            ChartKind::Pie if zh => "饼图",
            ChartKind::Bar => "Bar chart",
            ChartKind::Line => "Line chart",
            ChartKind::Pie => "Pie chart",
        };
        chart_canvas(kind, data, maximum, p, title.unwrap_or(fallback), index)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(7.))
        .child(graphic)
        .when_some(title.map(str::to_owned), |view, title| {
            view.child(
                secondary_text(div(), typography)
                    .text_color(p.muted)
                    .child(title),
            )
        })
        .child(legend)
        .into_any_element()
}

fn chart_color(index: usize, p: Palette) -> Hsla {
    [p.primary, p.warning, p.muted, p.danger][index % 4]
}

fn chart_canvas(
    kind: ChartKind,
    data: &[ChartPoint],
    maximum: f64,
    p: Palette,
    label: &str,
    index: usize,
) -> AnyElement {
    let points = data
        .iter()
        .enumerate()
        .map(|(i, point)| (i, point.value / maximum))
        .collect::<Vec<_>>();
    // Normalize before summing so large, finite inputs stay finite as a pie.
    let peak = data.iter().map(|point| point.value).fold(0_f64, f64::max);
    let weights = data
        .iter()
        .map(|point| point.value / peak)
        .collect::<Vec<_>>();
    let point_count = points.len();
    let drawing = canvas(
        move |_, _, _| (points, weights),
        move |bounds, (points, weights), window, _| match kind {
            ChartKind::Bar => {
                let count = points.len().max(1) as f32;
                let x = bounds.left() + bounds.size.width * (24. / 600.);
                let width = f32::from(bounds.size.width) * (552. / 600.) / count;
                let baseline = bounds.top() + bounds.size.height * (224. / 260.);
                for (index, (_, value)) in points.iter().enumerate() {
                    let left = x + px(width * index as f32);
                    let right = left + px((width - 4.).max(1.));
                    let top = baseline - bounds.size.height * (200. / 260.) * *value as f32;
                    let mut path = PathBuilder::fill();
                    path.move_to(point(left, baseline));
                    path.line_to(point(left, top));
                    path.line_to(point(right, top));
                    path.line_to(point(right, baseline));
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, chart_color(index, p));
                    }
                }
            }
            ChartKind::Line => {
                let point_position = |index: usize, value: f64| {
                    point(
                        bounds.left()
                            + bounds.size.width
                                * ((24. + 552. * index as f32 / (point_count.max(2) - 1) as f32)
                                    / 600.),
                        bounds.top() + bounds.size.height * ((224. - 200. * value as f32) / 260.),
                    )
                };
                let mut path = PathBuilder::stroke(px(2.));
                for (index, (_, value)) in points.iter().enumerate() {
                    if index == 0 {
                        path.move_to(point_position(index, *value));
                    } else {
                        path.line_to(point_position(index, *value));
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, p.primary);
                }
                for (index, (_, value)) in points.iter().enumerate() {
                    let Point { x, y } = point_position(index, *value);
                    let mut marker = PathBuilder::fill();
                    marker.move_to(point(x - px(3.), y - px(3.)));
                    marker.line_to(point(x + px(3.), y - px(3.)));
                    marker.line_to(point(x + px(3.), y + px(3.)));
                    marker.line_to(point(x - px(3.), y + px(3.)));
                    marker.close();
                    if let Ok(marker) = marker.build() {
                        window.paint_path(marker, p.primary);
                    }
                }
            }
            ChartKind::Pie => {
                let center = point(
                    bounds.left() + bounds.size.width / 2.,
                    bounds.top() + bounds.size.height / 2.,
                );
                let radius = f32::from(bounds.size.height.min(bounds.size.width)) * (112. / 260.);
                let mut angle = -std::f32::consts::FRAC_PI_2;
                let total = weights.iter().sum::<f64>();
                for (index, value) in weights.iter().enumerate() {
                    if *value == 0. {
                        continue;
                    }
                    let next = angle + (*value / total) as f32 * std::f32::consts::TAU;
                    let mut path = PathBuilder::fill();
                    path.move_to(center);
                    path.line_to(point(
                        center.x + px(radius * angle.cos()),
                        center.y + px(radius * angle.sin()),
                    ));
                    let end_point = |angle: f32| {
                        point(
                            center.x + px(radius * angle.cos()),
                            center.y + px(radius * angle.sin()),
                        )
                    };
                    // SVG arcs with identical start and end points do not form a
                    // full circle. Split a 100% slice into two arcs so a one-point
                    // pie chart still has visible content.
                    if next - angle >= std::f32::consts::TAU - 0.001 {
                        let halfway = angle + std::f32::consts::PI;
                        path.arc_to(
                            point(px(radius), px(radius)),
                            px(0.),
                            false,
                            true,
                            end_point(halfway),
                        );
                        path.arc_to(
                            point(px(radius), px(radius)),
                            px(0.),
                            false,
                            true,
                            end_point(next),
                        );
                    } else {
                        path.arc_to(
                            point(px(radius), px(radius)),
                            px(0.),
                            next - angle > std::f32::consts::PI,
                            true,
                            end_point(next),
                        );
                    }
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, chart_color(index, p));
                    }
                    angle = next;
                }
            }
        },
    )
    .absolute()
    .inset_0();
    div()
        .id(("generated-ui-chart", index))
        .relative()
        .role(Role::Image)
        .aria_label(label.to_owned())
        .w_full()
        .aspect_ratio(600. / 260.)
        .child(drawing)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{BadgeTone, UiComponent, parse_generated_ui};

    fn valid() -> String {
        r#"{"version":1,"components":[{"type":"card","title":"Card","children":[{"type":"stat","label":"Nested","value":1}]},{"type":"stat","label":"Count","value":"3"},{"type":"table","columns":["Name"],"rows":[["中文"]]},{"type":"list","items":["One"]},{"type":"badge","text":"Done","tone":"success"},{"type":"progress","label":"Complete","value":50},{"type":"chart","kind":"bar","data":[{"label":"Value","value":3}]},{"type":"chart","kind":"line","data":[{"label":"Value","value":3}]},{"type":"chart","kind":"pie","data":[{"label":"Value","value":3}]}],"buttons":[{"label":"Quote","text":"<script>text only</script>"}]}"#.into()
    }

    #[test]
    fn every_component_and_button_validates() {
        assert!(parse_generated_ui(&valid()).is_ok());
    }
    #[test]
    fn invalid_types_properties_depth_and_dimensions_fail_closed() {
        for component in [
            r#"{"type":"script","src":"https://invalid.example"}"#,
            r#"{"type":"card","onClick":"evil()"}"#,
            r#"{"type":"progress","value":-1}"#,
            r#"{"type":"table","columns":["a"],"rows":[[1,2]]}"#,
            r#"{"type":"chart","kind":"pie","data":[{"label":"a","value":-1}]}"#,
        ] {
            assert!(
                parse_generated_ui(&format!(r#"{{"version":1,"components":[{component}]}}"#))
                    .is_err()
            );
        }
        let mut nested = r#"{"type":"stat","label":"a","value":1}"#.to_owned();
        for _ in 0..20 {
            nested = format!(r#"{{"type":"card","children":[{nested}]}}"#);
        }
        assert!(
            parse_generated_ui(&format!(r#"{{"version":1,"components":[{nested}]}}"#)).is_err()
        );
        assert!(parse_generated_ui(&"x".repeat(65_537)).is_err());
    }

    #[test]
    fn optional_defaults_and_json_null_follow_the_desktop_schema() {
        let parsed = parse_generated_ui(
            r#"{"version":1,"components":[{"type":"badge","text":"Ready"},{"type":"progress","value":50}]}"#,
        )
        .unwrap();
        assert!(matches!(
            parsed.components[0],
            UiComponent::Badge {
                tone: BadgeTone::Neutral,
                ..
            }
        ));
        assert!(matches!(parsed.components[1], UiComponent::Progress { max, .. } if max == 100.));
        for source in [
            r#"{"version":1,"components":null}"#,
            r#"{"version":1,"components":[{"type":"badge","text":"Ready","tone":null}]}"#,
            r#"{"version":1,"components":[{"type":"progress","value":10,"max":null}]}"#,
            r#"{"version":1,"components":[],"buttons":null}"#,
        ] {
            assert!(parse_generated_ui(source).is_err());
        }
    }

    #[test]
    fn malformed_inputs_never_panic() {
        let mut seed = 123_u32;
        for _ in 0..1_000 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let source = format!(
                "{}{{\"{}\":{seed}}}",
                char::from_u32(seed % 127).unwrap_or('\0'),
                seed
            );
            assert!(std::panic::catch_unwind(|| parse_generated_ui(&source)).is_ok());
        }
    }
}
