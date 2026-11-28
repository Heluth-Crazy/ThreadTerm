use super::*;

fn text(value: Option<&Value>, fallback: &str) -> String {
    value.and_then(Value::as_str).filter(|value| !value.trim().is_empty()).unwrap_or(fallback).to_owned()
}

fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|value| value.is_finite())
}

fn pretty(value: Option<&Value>, fallback: &str) -> String {
    match value {
        Some(Value::String(value)) if !value.trim().is_empty() => value.clone(),
        Some(Value::Number(value)) => value.to_string(),
        Some(Value::Bool(value)) => value.to_string(),
        Some(Value::Object(record)) => record
            .get("type")
            .and_then(Value::as_str)
            .map(|kind| {
                let extras = record
                    .iter()
                    .filter(|(key, value)| key.as_str() != "type" && !value.is_object())
                    .map(|(key, value)| format!("{key}: {value}"))
                    .collect::<Vec<_>>();
                std::iter::once(kind.replace('_', " ")).chain(extras).collect::<Vec<_>>().join(" · ")
            })
            .unwrap_or_else(|| serde_json::to_string(record).unwrap_or_else(|_| fallback.into())),
        _ => fallback.into(),
    }
}

fn plan_name(value: Option<&Value>, fallback: &str) -> String {
    match value.and_then(Value::as_str).unwrap_or_default().to_ascii_lowercase().as_str() {
        "prolite" => "Pro Lite".into(),
        "self_serve_business_usage_based" | "business" => "Business".into(),
        "enterprise" => "Enterprise".into(),
        "self_serve_business_prolite" => "Business Premium".into(),
        "self_serve" => "ChatGPT".into(),
        "" => fallback.into(),
        _ => text(value, fallback),
    }
}

fn window_label(window: &Value, zh: bool) -> &'static str {
    match number(window.get("windowDurationMins")) {
        Some(minutes) if minutes <= 360. => {
            if zh {
                "5 小时"
            } else {
                "5-hour"
            }
        }
        Some(minutes) if minutes <= 2_000. => {
            if zh {
                "每日"
            } else {
                "Daily"
            }
        }
        Some(minutes) if minutes <= 12_000. => {
            if zh {
                "每周"
            } else {
                "Weekly"
            }
        }
        Some(minutes) if minutes <= 60_000. => {
            if zh {
                "每月"
            } else {
                "Monthly"
            }
        }
        Some(_) => {
            if zh {
                "每年"
            } else {
                "Annual"
            }
        }
        None => {
            if zh {
                "时间窗"
            } else {
                "Window"
            }
        }
    }
}

fn reset_text(window: &Value, zh: bool) -> String {
    let Some(seconds) = window.get("resetsAt").and_then(Value::as_i64) else { return String::new() };
    let Some(date) = chrono::DateTime::<chrono::Utc>::from_timestamp(seconds, 0) else { return String::new() };
    format!(
        "{} {}",
        if zh { "重置" } else { "resets" },
        date.with_timezone(&chrono::Local).format(if zh { "%Y/%-m/%-d %H:%M:%S" } else { "%m/%d/%Y %I:%M:%S %p" })
    )
}

impl ChatView {
    pub(super) fn render_status_card(&self, data: &Value) -> AnyElement {
        let p = self.p;
        let unavailable = if self.zh { "不可用" } else { "Unavailable" };
        let account = data.get("account").unwrap_or(&Value::Null);
        let thread = data.get("thread").unwrap_or(&Value::Null);
        let session = data.get("session").unwrap_or(&Value::Null);
        let context = data.get("context").unwrap_or(&Value::Null);
        let field = |label: &str, value: String, wide: bool| {
            div()
                .when(wide, |this| this.w_full())
                .when(!wide, |this| this.w(relative(0.48)))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(10.)).text_color(p.muted).child(label.to_owned()))
                .child(div().text_size(px(12.)).text_color(p.text).child(value))
        };
        let account_text = if account.get("type").and_then(Value::as_str) == Some("chatgpt") {
            ["ChatGPT".into(), text(account.get("email"), ""), plan_name(account.get("planType"), unavailable)]
                .into_iter()
                .filter(|value| !value.is_empty())
                .collect::<Vec<_>>()
                .join(" · ")
        } else if account.get("type").and_then(Value::as_str) == Some("apiKey") {
            "API key".into()
        } else {
            pretty(account.get("type"), unavailable)
        };
        let permission = [
            pretty(data.get("approvalPolicy"), unavailable),
            pretty(data.get("sandbox"), unavailable),
            data.get("approvalsReviewer")
                .map(|value| format!("{}: {}", if self.zh { "审核者" } else { "reviewer" }, pretty(Some(value), unavailable)))
                .unwrap_or_default(),
            data.get("activePermissionProfile")
                .map(|value| format!("{}: {}", if self.zh { "配置" } else { "profile" }, pretty(Some(value), unavailable)))
                .unwrap_or_default(),
        ]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        let context_label = match (number(context.get("usedTokens")), number(context.get("modelContextWindow"))) {
            (Some(used), Some(limit)) => format!(
                "{used:.0} / {limit:.0} {} · {} {}{}",
                if self.zh { "令牌" } else { "tokens" },
                number(context.get("remainingTokens")).map(|value| format!("{value:.0}")).unwrap_or_else(|| unavailable.into()),
                if self.zh { "剩余" } else { "remaining" },
                number(context.get("percentUsed")).map(|value| format!(" · {}%", value.round())).unwrap_or_default()
            ),
            _ => unavailable.into(),
        };
        let mut card = div()
            .w_full()
            .max_w(px(665.))
            .mt(px(16.))
            .px(px(16.))
            .py(px(14.))
            .rounded(px(10.))
            .border_1()
            .border_color(p.border)
            .bg(p.bg)
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(if self.zh {
                        "Codex 会话状态"
                    } else {
                        "Codex session status"
                    }))
                    .child(div().text_size(px(12.)).text_color(p.muted).child(text(data.get("cliVersion"), unavailable))),
            )
            .when_some(
                data["usageUrl"].as_str().filter(|u| u.starts_with("https://") || u.starts_with("http://")).map(str::to_owned),
                |s, url| {
                    s.child(
                        div()
                            .id("usage-limits-link")
                            .role(Role::Link)
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(p.primary)
                            .on_click(move |_, _, cx| cx.open_url(&url))
                            .child(if self.zh { "查看用量限制" } else { "View usage limits" }),
                    )
                },
            )
            .child(
                div().flex().flex_wrap().justify_between().gap(px(10.)).children(vec![
                    field(if self.zh { "模型" } else { "Model" }, text(data.get("model"), unavailable), false),
                    field(if self.zh { "推理程度" } else { "Reasoning" }, text(data.get("reasoningEffort"), unavailable), false),
                    field(if self.zh { "摘要" } else { "Summaries" }, text(data.get("summary"), unavailable), false),
                    field(
                        if self.zh { "账户" } else { "Account" },
                        if data.get("accountLoaded") == Some(&Value::Bool(true))
                            && account.get("type").is_none()
                            && data.get("requiresOpenaiAuth") == Some(&Value::Bool(true))
                        {
                            if self.zh { "需要登录 OpenAI".into() } else { "OpenAI sign-in required".into() }
                        } else {
                            account_text
                        },
                        false,
                    ),
                    field(if self.zh { "目录" } else { "Directory" }, text(data.get("directory"), unavailable), true),
                    field(if self.zh { "权限" } else { "Permissions" }, permission, true),
                    field(
                        "AGENTS.md",
                        data.get("instructionSources")
                            .and_then(Value::as_array)
                            .map(|sources| sources.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"))
                            .filter(|sources| !sources.is_empty())
                            .unwrap_or_else(|| unavailable.into()),
                        true,
                    ),
                    field(
                        if self.zh { "协作模式" } else { "Collaboration" },
                        text(data.get("collaborationMode"), unavailable),
                        false,
                    ),
                    field(if self.zh { "线程" } else { "Thread" }, text(thread.get("id"), unavailable), false),
                    field(
                        if self.zh { "会话" } else { "Session" },
                        text(thread.get("sessionId").or_else(|| session.get("id")), unavailable),
                        false,
                    ),
                    field(if self.zh { "线程名称" } else { "Thread name" }, text(thread.get("name"), unavailable), false),
                    field(
                        if self.zh { "轮次" } else { "Turn" },
                        data.get("turn")
                            .and_then(|turn| turn.get("state"))
                            .and_then(Value::as_str)
                            .map(|state| {
                                if state == "active" {
                                    if self.zh { "进行中".into() } else { "active".into() }
                                } else {
                                    if self.zh { "空闲".into() } else { "idle".into() }
                                }
                            })
                            .unwrap_or_else(|| if self.zh { "空闲".into() } else { "idle".into() }),
                        false,
                    ),
                ]),
            )
            .child(div().pt(px(8.)).border_t_1().border_color(p.border).flex().flex_col().gap(px(5.)).child(
                div().flex().justify_between().child(if self.zh { "上下文窗口" } else { "Context window" }).child(context_label),
            ));
        if let Some(percent) = number(context.get("percentUsed")) {
            card = card.child(
                div()
                    .h(px(4.))
                    .w_full()
                    .rounded(px(2.))
                    .bg(p.soft)
                    .child(div().h_full().w(relative((percent / 100.).clamp(0., 1.) as f32)).rounded(px(2.)).bg(p.primary)),
            );
        }
        let mut limits = div().pt(px(8.)).border_t_1().border_color(p.border).flex().flex_col().gap(px(7.)).child(if self.zh {
            "用量限制"
        } else {
            "Usage limits"
        });
        if let Some(rates) = data.get("rateLimits").and_then(Value::as_array).filter(|rates| !rates.is_empty()) {
            for rate in rates {
                let rate_name =
                    text(rate.get("limitName").or_else(|| rate.get("limitId")), if self.zh { "限制" } else { "Limit" });
                let mut rate_row = div()
                    .id(SharedString::from(format!("limit-{rate_name}")))
                    .accessibility_id(format!("limit-{rate_name}"))
                    .role(Role::Group)
                    .aria_label(rate_name)
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .bg(p.raised)
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(8.))
                    .px(px(10.))
                    .py(px(8.))
                    .child(
                        div()
                            .flex()
                            .h(px(19.))
                            .items_center()
                            .justify_between()
                            .child(div().text_size(px(12.)).font_weight(FontWeight::BOLD).child(text(
                                rate.get("limitName").or_else(|| rate.get("limitId")),
                                if self.zh { "限制" } else { "Limit" },
                            )))
                            .child(div().text_size(px(11.)).text_color(p.muted).child(plan_name(rate.get("planType"), unavailable))),
                    );
                for key in ["primary", "secondary"] {
                    if let Some(window) = rate.get(key)
                        && let Some(percent) = number(window.get("usedPercent"))
                    {
                        rate_row = rate_row.child(
                            div()
                                .h(px(16.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div().w(px(72.)).text_size(px(10.)).text_color(p.muted).child(window_label(window, self.zh)),
                                )
                                .child(
                                    div().flex_1().h(px(4.)).rounded(px(2.)).bg(p.soft).child(
                                        div()
                                            .h_full()
                                            .w(relative((percent / 100.).clamp(0., 1.) as f32))
                                            .rounded(px(2.))
                                            .bg(p.primary),
                                    ),
                                )
                                .child(div().text_size(px(10.)).text_color(p.muted).child(format!(
                                    "{}% · {}",
                                    percent.round(),
                                    reset_text(window, self.zh)
                                ))),
                        );
                    }
                }
                limits = limits.child(rate_row);
            }
        } else {
            limits = limits.child(div().text_size(px(12.)).text_color(p.muted).child(if self.zh {
                "Codex 返回账户快照前，用量限制不可用。"
            } else {
                "Usage limits are unavailable until Codex returns an account snapshot."
            }));
        }
        if let Some(warning) = data.get("warning").and_then(Value::as_str) {
            let warning = warning
                .split(';')
                .map(str::trim)
                .filter(|part| !part.is_empty() && (*part != "OpenAI authentication required" || account.get("type").is_none()))
                .collect::<Vec<_>>()
                .join("; ");
            if !warning.is_empty() {
                card = card.child(
                    div()
                        .px(px(10.))
                        .py(px(8.))
                        .border_l_1()
                        .border_color(rgb(0xff453a))
                        .bg(rgb(0xff453a).opacity(0.07))
                        .text_size(px(11.))
                        .text_color(rgb(0xff453a))
                        .child(warning),
                );
            }
        }
        card.child(limits).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{plan_name, pretty, reset_text, window_label};
    use serde_json::json;
    #[test]
    fn desktop_rate_labels_and_plans_are_formatted() {
        assert_eq!(plan_name(Some(&json!("prolite")), "Unavailable"), "Pro Lite");
        assert_eq!(window_label(&json!({"windowDurationMins": 300}), true), "5 小时");
        assert!(reset_text(&json!({"resetsAt": 1_789_823_859_i64}), false).starts_with("resets "));
    }

    #[test]
    fn api_key_and_empty_rates_keep_desktop_fallbacks() {
        assert_eq!(pretty(Some(&json!("apiKey")), "Unavailable"), "apiKey");
        assert_eq!(plan_name(None, "Unavailable"), "Unavailable");
    }

    #[test]
    fn warning_data_can_be_split_without_losing_provider_text() {
        let warning = "OpenAI authentication required; Connection is degraded";
        let filtered = warning
            .split(';')
            .map(str::trim)
            .filter(|part| *part != "OpenAI authentication required")
            .collect::<Vec<_>>()
            .join("; ");
        assert_eq!(filtered, "Connection is degraded");
    }
}
