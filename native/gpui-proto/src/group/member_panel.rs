//! Shared group-member presentation primitives.
//!
//! The creation draft and an existing room own their respective state and
//! callbacks. This module keeps their chips and member panels visually and
//! structurally identical without coupling either flow to the other.

use gpui_kit::base::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use threadterm_mac as mac;

use crate::chat::{UiOption, options};
use crate::{Palette, icon, tile};
use threadterm_client::protocol::{ProviderCapability, group::Prerequisites};

use super::model::tr;

pub(crate) fn chip(
    id: impl Into<ElementId>,
    provider: &str,
    handle: &str,
    state: &str,
    state_label: &str,
    summary: &str,
    selected: bool,
    p: Palette,
) -> Stateful<Div> {
    let state_color = match state {
        "working" | "queued" => p.running,
        "needs_user" => p.warning,
        "failed" => p.danger,
        _ => p.muted,
    };
    mac::edge_fill(
        line()
            .id(id)
            .px(px(7.))
            .gap(px(4.))
            .min_w_0()
            .h(px(mac::FIELD_HEIGHT))
            .bg(if selected { p.fill_selected } else { p.soft })
            .border_1()
            .border_color(if selected {
                p.primary.opacity(0.55)
            } else {
                p.soft
            })
            .role(Role::Button)
            .aria_label(
                [
                    format!("@{handle}"),
                    state_label.to_owned(),
                    summary.to_owned(),
                ]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" · "),
            )
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .focus_visible(move |style| style.border_color(p.primary))
            .hover(move |style| {
                style.bg(if selected {
                    p.fill_selected
                } else {
                    p.fill_hover
                })
            })
            .child(
                div()
                    .size(px(16.))
                    .relative()
                    .child(tile(provider, 16., &p))
                    .when(!state.is_empty(), |tile| {
                        tile.child(
                            div()
                                .absolute()
                                .right(px(-1.))
                                .bottom(px(-1.))
                                .size(px(6.))
                                .rounded_full()
                                .bg(state_color),
                        )
                    }),
            )
            .child(
                div()
                    .max_w(px(126.))
                    .flex_none()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("@{handle}")),
            ),
        mac::radius::FIELD,
        0.,
        mac::Edge::All,
    )
    .when(!summary.is_empty(), |chip| {
        chip.child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(12.))
                .text_color(p.muted)
                .child(summary.to_owned()),
        )
    })
}

pub(crate) fn member_summary(rows: &[UiOption], zh: bool) -> String {
    let groups = options::partition(rows);
    let model = groups
        .model
        .map(|index| options::chip_text(&rows[index], zh));
    let other = rows.iter().enumerate().filter_map(|(index, row)| {
        let default = row
            .recommended
            .as_deref()
            .or_else(|| {
                if row.id == "sandbox" && row.choices.iter().any(|(value, _)| value == "workspace-write") {
                    Some("workspace-write")
                } else {
                    row.choices.first().map(|(value, _)| value.as_str())
                }
            });
        (Some(index) != groups.model
            && !matches!(row.value.as_str(), "" | "default" | "off" | "false")
            && default != Some(row.value.as_str()))
        .then(|| options::chip_text(row, zh))
    });
    model
        .into_iter()
        .chain(other)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(crate) fn provider_rows<'a>(
    providers: &[ProviderCapability],
    checks: &Prerequisites,
    existing: impl IntoIterator<Item = &'a str>,
    zh: bool,
) -> Vec<AddProviderRow> {
    let existing = existing.into_iter().collect::<Vec<_>>();
    let mut rows = checks
        .providers
        .iter()
        .map(|check| {
            let capability = providers
                .iter()
                .find(|provider| provider.id == check.provider);
            let reason = match check.reason.as_deref() {
                Some("not_installed") => tr(zh, "Not installed", "未安装"),
                Some("signed_out") => tr(zh, "Signed out", "未登录"),
                Some("no_chat") => tr(zh, "Chat unavailable", "无法聊天"),
                Some("disabled") => tr(zh, "Disabled", "已停用"),
                _ if !check.usable => tr(zh, "Unavailable", "不可用"),
                _ => "",
            };
            let action = if check.usable {
                ""
            } else {
                match capability
                    .map(|capability| crate::new_session::availability(capability, zh).1)
                {
                    Some("install") => tr(zh, "Install", "安装"),
                    Some("signIn") => tr(zh, "Sign in", "登录"),
                    _ => tr(zh, "Settings", "设置"),
                }
            };
            AddProviderRow {
                id: check.provider.clone(),
                name: capability
                    .map(|provider| provider.name.clone())
                    .unwrap_or_else(|| {
                        crate::tiles::usage_provider_name(&check.provider).to_owned()
                    }),
                usable: check.usable,
                reason: [reason, action]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · "),
                duplicate: existing.iter().any(|provider| *provider == check.provider),
            }
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|row| !row.usable);
    rows
}

pub(crate) fn busy_note(handle: &str, zh: bool) -> String {
    format!(
        "@{handle} {}",
        tr(
            zh,
            "is replying. Change its model and permission after this reply finishes.",
            "正在回复。回复完再改模型和权限，改动从它下一次回复生效。",
        )
    )
}

pub(crate) fn mode_row(
    p: Palette,
    zh: bool,
    read_only: bool,
    editable: bool,
    action: impl Fn(bool, Button) -> Button,
) -> Div {
    let tokens: mac::Tokens = p.into();
    let segment = |id, label, mode| {
        action(
            mode,
            mac::segment(id, label, tokens, mode == read_only)
                .disabled(!editable)
                .tab_stop(editable)
                .flex_1(),
        )
    };
    line()
        .gap(px(8.))
        .child(
            div()
                .w(px(68.))
                .flex_none()
                .text_size(px(12.))
                .text_color(p.muted)
                .child(tr(zh, "Group mode", "群聊模式")),
        )
        .child(
            mac::segment_track(tokens)
                .flex_1()
                .min_w_0()
                .child(segment(
                    "group-mode-default",
                    tr(zh, "Normal", "普通"),
                    false,
                ))
                .child(segment(
                    "group-mode-read-only",
                    tr(zh, "Read-only", "只读"),
                    true,
                )),
        )
}

/// Renders the common popover body. Callers retain session-specific options,
/// mutation leases, and footer callbacks by supplying ready-made elements.
pub(crate) fn panel(
    p: Palette,
    zh: bool,
    provider: &str,
    provider_name: &str,
    handle: &Entity<InputState>,
    option_editor: AnyElement,
    busy_note: Option<&str>,
    footer: impl IntoElement,
) -> Stateful<Div> {
    let tokens: mac::Tokens = p.into();
    mac::edge_fill(mac::menu(tokens), mac::radius::POPOVER, 0., mac::Edge::All)
        .id("group-member-panel")
        .accessibility_id("group-member-panel")
        .role(Role::Dialog)
        .w(px(324.))
        .max_w_full()
        .gap(px(8.))
        .p(px(10.))
        .child(
            line()
                .gap(px(8.))
                .child(tile(provider, 22., &p))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(provider_name.to_owned()),
                )
                .child(
                    mac::edge_fill(line(), mac::radius::FIELD, 0., mac::Edge::All)
                        .w(px(112.))
                        .h(px(mac::FIELD_HEIGHT))
                        .px(px(6.))
                        .bg(p.soft)
                        .text_color(p.muted)
                        .child("@")
                        .child(
                            div().min_w_0().flex_1().child(
                                Input::new(handle)
                                    .appearance(false)
                                    .accessibility_id("group-member-handle")
                                    .aria_label(tr(zh, "Handle", "昵称")),
                            ),
                        ),
                ),
        )
        .when_some(busy_note, |menu, note| {
            menu.child(
                mac::edge_fill(line(), mac::radius::FIELD, 0., mac::Edge::All)
                    .gap(px(6.))
                    .p(px(7.))
                    .bg(p.warning.opacity(0.13))
                    .text_size(px(12.))
                    .child(icon("clock", 14., p.warning))
                    .child(div().flex_1().min_w_0().child(note.to_owned())),
            )
        })
        .child(option_editor)
        .child(
            div()
                .border_t_1()
                .border_color(p.border)
                .pt(px(6.))
                .child(footer),
        )
}

/// A provider row is intentionally data-only. Both creation and live rooms
/// attach their own state-changing click handler to the returned menu item.
#[derive(Clone)]
pub(crate) struct AddProviderRow {
    pub id: String,
    pub name: String,
    pub usable: bool,
    pub reason: String,
    pub duplicate: bool,
}

pub(crate) fn add_menu<F>(
    p: Palette,
    zh: bool,
    rows: impl IntoIterator<Item = AddProviderRow>,
    action: F,
) -> Stateful<Div>
where
    F: Fn(AddProviderRow, Button) -> Button,
{
    let tokens: mac::Tokens = p.into();
    let mut unavailable = false;
    mac::menu(tokens)
        .id("group-add-member-menu")
        .accessibility_id("group-add-member-menu")
        .role(Role::Menu)
        .w(px(280.))
        .max_w_full()
        .child(
            div()
                .px(px(8.))
                .pt(px(4.))
                .text_size(px(12.))
                .text_color(p.muted)
                .child(tr(zh, "Add member", "添加成员")),
        )
        .child(
            div()
                .id("group-add-provider-list")
                .max_h(px(234.))
                .overflow_y_scroll()
                .children(rows.into_iter().flat_map(|row| {
                    let mut items = Vec::new();
                    if !row.usable && !std::mem::replace(&mut unavailable, true) {
                        items.push(mac::separator(tokens).into_any_element());
                    }
                    let suffix = if row.usable && row.duplicate {
                        tr(zh, "Add another", "再加一个").to_owned()
                    } else {
                        row.reason.clone()
                    };
                    let label = [row.name.as_str(), &suffix]
                        .into_iter()
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ");
                    let id = SharedString::from(format!("group-add-{}", row.id));
                    let button = mac::menu_item(id.clone(), label, tokens, false, false)
                        .accessibility_id(id)
                        .tab_stop(true)
                        .line_height(px(17.))
                        .when(!row.usable, |entry| entry.opacity(0.65))
                        .child(tile(&row.id, 16., &p))
                        .child(div().min_w_0().flex_1().truncate().child(row.name.clone()))
                        .when(!suffix.is_empty(), |entry| {
                            entry.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .child(suffix),
                            )
                        });
                    items.push(action(row, button).into_any_element());
                    items
                })),
        )
}

fn line() -> Div {
    div().flex().items_center()
}

#[cfg(test)]
mod tests {
    use super::{member_summary, provider_rows};
    use crate::chat::UiOption;
    use serde_json::{from_value, json};

    #[test]
    fn available_providers_sort_first_and_show_action_for_unavailable_agents() {
        let providers = vec![
            from_value(json!({"id":"codex","name":"Codex","installed":true,"chat":true})).unwrap(),
            from_value(json!({"id":"gemini","name":"Gemini","installed":true,"chat":true,
                "auth":"unauthenticated","signIn":{"executable":"gemini","args":["login"]}}))
                .unwrap(),
        ];
        let checks = from_value(json!({
            "git":{"found":true},
            "providers":[
                {"provider":"gemini","usable":false,"reason":"signed_out","readOnly":"prompt","fix":{"kind":"sign_in","text":"Sign in"}},
                {"provider":"codex","usable":true,"readOnly":"prompt"}
            ]
        })).unwrap();
        let rows = provider_rows(&providers, &checks, ["codex"], true);
        assert_eq!(rows[0].name, "Codex");
        assert!(rows[0].usable && rows[0].duplicate);
        assert_eq!(rows[1].reason, "未登录 · 登录");
        assert!(!rows[1].usable);
    }

    #[test]
    fn summaries_include_model_and_nondefault_speed_and_effort() {
        let rows = UiOption::parse_rows(&json!({"options":[
            {"id":"model","category":"model","value":"sol","choices":[{"value":"sol","name":"GPT-6.2 Sol"}]},
            {"id":"effort","category":"thinking","value":"high","choices":[{"value":"low"},{"value":"high"}]},
            {"id":"speed","category":"speed","value":"ultrafast","choices":[{"value":"default"},{"value":"ultrafast"}]},
            {"id":"mode","category":"mode","value":"default","choices":[{"value":"default"}]}
        ]}));
        assert_eq!(member_summary(&rows, true), "GPT-6.2 Sol · 高 · 极速");
    }
}
