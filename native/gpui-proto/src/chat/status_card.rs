use super::*;

fn text(value: Option<&Value>, fallback: &str) -> String {
    value.and_then(Value::as_str).filter(|value| !value.trim().is_empty()).unwrap_or(fallback).to_owned()
}

fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|value| value.is_finite())
}

fn rate_heading(rate: &Value, zh: bool) -> (String, Option<String>) {
    let name = rate.get("limitName").or_else(|| rate.get("limitId"));
    for value in [name, rate.get("limitId")].into_iter().flatten() {
        if let Some(id) = value.as_str().map(str::to_ascii_lowercase) {
            let display = crate::tiles::usage_provider_name(&id);
            if display != id {
                return (display.to_owned(), Some(id));
            }
        }
    }
    (text(name, if zh { "限制" } else { "Limit" }), None)
}

fn words(value: String, zh: bool) -> String {
    super::options::value_label(&value, zh).map_or(value, str::to_owned)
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

fn status_title(data: &Value, zh: bool) -> String {
    let provider = data
        .get("provider")
        .or_else(|| data.get("providerName"))
        .and_then(Value::as_str)
        .or_else(|| {
            data.get("model")
                .and_then(Value::as_str)
                .and_then(|model| model.split(['-', '_']).next())
        })
        .filter(|provider| !provider.trim().is_empty());
    match provider {
        Some(provider) => format!("{} {}", crate::tiles::usage_provider_name(provider), if zh { "会话状态" } else { "session status" }),
        None => if zh { "会话状态" } else { "Session status" }.to_owned(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ProviderRetryKind {
    Grok,
    Native,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ProviderRetry {
    kind: ProviderRetryKind,
    state: String,
    attempt: Option<u64>,
    max_retries: Option<u64>,
    message: Option<String>,
    next: Option<String>,
}

fn retry_text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn retry_next(value: Option<&Value>) -> Option<String> {
    retry_text(value).or_else(|| {
        value
            .and_then(Value::as_i64)
            .and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis)
            .map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    })
}

fn provider_retry(data: &Value) -> Option<ProviderRetry> {
    (data.get("kind").and_then(Value::as_str) == Some("providerRetry")).then(|| {
        let message = retry_text(data.get("message"));
        let next = retry_next(data.get("next"));
        ProviderRetry {
            kind: if message.is_some() || next.is_some() {
                ProviderRetryKind::Native
            } else {
                ProviderRetryKind::Grok
            },
            state: retry_text(data.get("state")).unwrap_or_else(|| "retrying".into()),
            attempt: data.get("attempt").and_then(Value::as_u64),
            max_retries: data.get("maxRetries").and_then(Value::as_u64),
            message,
            next,
        }
    })
}

impl ChatView {
    fn render_provider_retry(&self, retry: &ProviderRetry, typography: &mac::Typography) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let (icon_name, color) = match retry.state.as_str() {
            "failed" => ("circle-x", p.danger),
            "stopped" => ("circle-alert", p.muted),
            "complete" => ("circle-check", p.primary),
            _ => ("loader", p.warning),
        };
        let count = match &retry.kind {
            ProviderRetryKind::Grok => match (retry.attempt, retry.max_retries) {
                (Some(attempt), Some(max)) => format!(" ({attempt}/{max})"),
                _ => String::new(),
            },
            ProviderRetryKind::Native => retry
                .attempt
                .map(|attempt| format!(" ({} {attempt})", if zh { "尝试" } else { "Attempt" }))
                .unwrap_or_default(),
        };
        let title = match (&retry.kind, retry.state.as_str()) {
            (ProviderRetryKind::Grok, "failed") => if zh { "未能连接 Grok" } else { "Could not reach Grok" }.to_owned(),
            (ProviderRetryKind::Grok, "stopped") => if zh { "已停止连接重试" } else { "Connection retry stopped" }.to_owned(),
            (ProviderRetryKind::Grok, "complete") => if zh { "连接重试已结束" } else { "Connection retry finished" }.to_owned(),
            (ProviderRetryKind::Grok, _) => format!("{}{}", if zh { "连接遇到问题，正在重试" } else { "Connection interrupted · retrying" }, count),
            (ProviderRetryKind::Native, "failed") => if zh { "请求重试失败" } else { "Request retry failed" }.to_owned(),
            (ProviderRetryKind::Native, "stopped") => if zh { "请求重试已停止" } else { "Request retry stopped" }.to_owned(),
            (ProviderRetryKind::Native, "complete") => if zh { "请求重试已完成" } else { "Request retry finished" }.to_owned(),
            (ProviderRetryKind::Native, _) => format!("{}{}", if zh { "请求正在重试" } else { "Request retrying" }, count),
        };
        let body = match (&retry.kind, retry.state.as_str()) {
            (ProviderRetryKind::Grok, "retrying") => if zh {
                "Grok 正在重新尝试请求，可使用下方停止按钮结束本轮。"
            } else {
                "Grok is retrying the request. You can stop this turn using the Stop button below."
            }
            .to_owned(),
            (ProviderRetryKind::Grok, "failed") => if zh {
                "请检查网络及“设置 → 工具”中的 Grok 代理。修改代理后，新建会话使其生效。"
            } else {
                "Check your network and the Grok proxy in Settings → Tools, then start a new session to apply proxy changes."
            }
            .to_owned(),
            (ProviderRetryKind::Grok, _) => if zh { "会话内容已保留。" } else { "Your conversation has been kept." }.to_owned(),
            (ProviderRetryKind::Native, _) => retry.message.clone().unwrap_or_default(),
        };
        mac::alert(p.into())
            .id("provider-retry-status")
            .accessibility_id("provider-retry-status")
            .role(Role::Status)
            .aria_label(title.clone())
            .mt(px(14.))
            .w_full()
            .min_w_0()
            .flex()
            .items_start()
            .gap(px(12.))
            .child(mac::alert_icon(color, if icon_name == "loader" {
                crate::spinner("provider-retry-spin", icon(icon_name, 18., color))
            } else {
                icon(icon_name, 18., color).into_any_element()
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title))
                    .when(!body.is_empty(), |this| this.child(
                        secondary_text(div().min_w_0(), typography)
                            .text_color(p.muted)
                            .child(body),
                    ))
                    .when_some(retry.next.clone(), |this, next| {
                        this.child(div().text_size(px(12.)).text_color(p.muted).child(format!(
                            "{}: {next}",
                            if zh { "下次重试" } else { "Next retry" }
                        )))
                    }),
            )
            .into_any_element()
    }

    pub(super) fn render_status_card(&self, data: &Value, typography: &mac::Typography) -> AnyElement {
        if let Some(retry) = provider_retry(data) {
            return self.render_provider_retry(&retry, typography);
        }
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
            if self.zh { "API 密钥".into() } else { "API key".into() }
        } else {
            pretty(account.get("type"), unavailable)
        };
        let permission = [
            // Known values in words (standard §5); an unknown one stays as the provider wrote it.
            words(pretty(data.get("approvalPolicy"), unavailable), self.zh),
            words(pretty(data.get("sandbox"), unavailable), self.zh),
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
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(status_title(data, self.zh)))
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
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(11.))
                            // A link that leaves the app (standard §3): muted, underline on hover, 12 px external-link.
                            .text_color(p.muted)
                            .hover(move |link| link.text_color(p.text).underline())
                            .on_click(move |_, _, cx| cx.open_url(&url))
                            .child(if self.zh { "查看用量限制" } else { "View usage limits" })
                            .child(crate::icon("external-link", 12., p.muted)),
                    )
                },
            )
            .child(
                div().flex().flex_wrap().justify_between().gap(px(10.)).children(vec![
                    field(if self.zh { "模型" } else { "Model" }, text(data.get("model"), unavailable), false),
                    field(if self.zh { "推理程度" } else { "Reasoning" }, words(text(data.get("reasoningEffort"), unavailable), self.zh), false),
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
                let rate_id = text(rate.get("limitName").or_else(|| rate.get("limitId")), "limit");
                let (rate_name, provider) = rate_heading(rate, self.zh);
                let mut rate_row = div()
                    .id(SharedString::from(format!("limit-{rate_id}")))
                    .accessibility_id(format!("limit-{rate_id}"))
                    .role(Role::Group)
                    .aria_label(rate_name.clone())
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
                            .child(div().flex().items_center().gap(px(6.)).min_w_0()
                                .when_some(provider, |heading, provider| heading.child(crate::tile(&provider, 14., &p)))
                                .child(div().truncate().text_size(px(12.)).font_weight(FontWeight::BOLD).child(rate_name)))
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
            limits = limits.child(secondary_text(div(), typography).text_color(p.muted).child(if self.zh {
                "服务提供方返回账户快照前，用量限制不可用。"
            } else {
                "Usage limits are unavailable until the provider returns an account snapshot."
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
                    secondary_text(div().min_w_0(), typography)
                        .px(px(10.))
                        .py(px(8.))
                        .border_l_1()
                        .border_color(rgb(0xff453a))
                        .bg(rgb(0xff453a).opacity(0.07))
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
    use super::{ProviderRetry, ProviderRetryKind, plan_name, pretty, provider_retry, reset_text, status_title, window_label};
    use serde_json::json;
    #[test]
    fn matching_provider_limit_uses_display_name_and_tile_id() {
        assert_eq!(super::rate_heading(&json!({"limitId":"codex"}), true), ("Codex".into(), Some("codex".into())));
        assert_eq!(super::rate_heading(&json!({"limitName":"Codex"}), false), ("Codex".into(), Some("codex".into())));
        assert_eq!(super::rate_heading(&json!({"limitName":"Pro"}), true), ("Pro".into(), None));
        assert_eq!(super::rate_heading(&json!({}), true), ("限制".into(), None));
    }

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

    #[test]
    fn status_heading_uses_the_provider_when_the_payload_identifies_one() {
        assert_eq!(status_title(&json!({"provider":"Grok"}), false), "Grok session status");
        // Standard §5: the display name, never the CLI id.
        assert_eq!(status_title(&json!({"model":"claude-sonnet"}), true), "Claude 会话状态");
        assert_eq!(status_title(&json!({}), false), "Session status");
    }

    #[test]
    fn grok_retry_payload_is_recognized_without_a_codex_status_grid() {
        assert_eq!(
            provider_retry(&json!({
                "kind":"providerRetry", "state":"retrying", "attempt":2, "maxRetries":3, "errorType":"network"
            })),
            Some(ProviderRetry {
                kind: ProviderRetryKind::Grok,
                state: "retrying".into(),
                attempt: Some(2),
                max_retries: Some(3),
                message: None,
                next: None,
            })
        );
    }

    #[test]
    fn native_retry_payload_keeps_a_message_and_next_retry_time() {
        let retry = provider_retry(&json!({
            "kind":"providerRetry", "state":"retrying", "attempt":2,
            "message":"Rate limited", "next":1792000000000_i64
        }))
        .unwrap();
        assert_eq!(retry.kind, ProviderRetryKind::Native);
        assert_eq!(retry.message.as_deref(), Some("Rate limited"));
        assert_eq!(retry.next.as_deref(), Some("2026-10-14T17:46:40.000Z"));
    }

    #[test]
    fn ordinary_status_payload_is_not_misclassified_as_a_retry() {
        assert_eq!(provider_retry(&json!({"model":"gpt-6.1-sol"})), None);
    }
}
