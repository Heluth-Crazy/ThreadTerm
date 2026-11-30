//! Native usage ledger page. The runtime remains the source of truth: this view
//! requests compact aggregates and a bounded request page, never local history.

use chrono::{Datelike, Duration, Local, NaiveDate, Utc};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::{collections::HashMap, rc::Rc};

use crate::palette::Palette;
use crate::shell::Shell;
use crate::store::{Store, StoreEvent, operation_id};
use crate::{icon, tile};
use threadterm_mac as mac;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    All,
    ThreadTerm,
    Outside,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Requests,
    Agents,
    Models,
    Sessions,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Metric {
    Tokens,
    Requests,
    Cost,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Picker {
    Agent,
    Model,
}

fn localized(zh: bool, chinese: &'static str, english: &'static str) -> &'static str {
    if zh { chinese } else { english }
}

fn range_label(range: &str, zh: bool) -> &'static str {
    match range {
        "today" => localized(zh, "今天", "Today"),
        "7d" => localized(zh, "近 7 天", "Last 7 days"),
        "90d" => localized(zh, "近 90 天", "Last 90 days"),
        "year" => localized(zh, "今年", "This year"),
        "custom" => localized(zh, "自定义", "Custom"),
        _ => localized(zh, "近 30 天", "Last 30 days"),
    }
}

fn inclusive_days(from: NaiveDate, through: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    if from > through {
        return None;
    }
    Some((from, through.succ_opt()?))
}

fn source_state(source: &Value, zh: bool) -> &'static str {
    if source["historyReadEnabled"] == false {
        return localized(zh, "未读取外部历史", "Outside history off");
    }
    match source["status"].as_str() {
        Some("ready") => localized(zh, "已找到", "Found"),
        Some("partial") => localized(zh, "部分记录未读取", "Some records could not be read"),
        Some("not_installed") => localized(zh, "未找到", "Not found"),
        Some("cancelled") => localized(zh, "同步已取消", "Sync cancelled"),
        Some("failed") => localized(zh, "读取失败", "Read failed"),
        _ => localized(zh, "尚未同步", "Awaiting sync"),
    }
}

fn heatmap_calendar(
    first: NaiveDate,
    last: NaiveDate,
    monday: bool,
) -> (NaiveDate, Vec<(usize, NaiveDate)>) {
    let offset = if monday {
        first.weekday().num_days_from_monday()
    } else {
        first.weekday().num_days_from_sunday()
    };
    let start = first - Duration::days(i64::from(offset));
    let mut labels: Vec<(usize, NaiveDate)> = Vec::new();
    let mut current = first;
    while current <= last {
        let column = (current - start).num_days() as usize / 7;
        if labels
            .last()
            .is_none_or(|(_, prior)| prior.month() != current.month())
        {
            labels.push((column, current));
        }
        current += Duration::days(1);
    }
    if labels
        .get(1)
        .and_then(|(_, next_month)| next_month.pred_opt())
        .is_some_and(|last_day| (last_day - start).num_days() / 7 + 1 <= 2)
    {
        labels.remove(0);
    }
    (start, labels)
}

fn heatmap_value(point: &Value, metric: Metric) -> Option<f64> {
    match metric {
        Metric::Tokens => point["tokens"]["total"].as_i64().map(|n| n as f64),
        Metric::Requests => point["requests"].as_i64().map(|n| n as f64),
        Metric::Cost => cost(&point["cost"]),
    }
}

fn cost(value: &Value) -> Option<f64> {
    value["apiEquivalentUsd"]
        .as_f64()
        .or_else(|| value["reportedUsd"].as_f64())
}

fn money(value: Option<f64>) -> String {
    value.map_or_else(|| "—".into(), |value| format!("${value:.2}"))
}

fn request_money(value: Option<f64>) -> String {
    match value {
        Some(value) if value > 0. && value < 0.0001 => "<$0.0001".into(),
        Some(value) => format!("${value:.4}"),
        None => "—".into(),
    }
}

fn percentage(value: &Value) -> String {
    value
        .as_f64()
        .map_or_else(|| "—".into(), |value| format!("{:.1}%", value * 100.))
}

fn speed(value: &Value) -> String {
    value["tokensPerSecond"]
        .as_f64()
        .map_or_else(|| "—".into(), |value| format!("{value:.0} tok/s"))
}

fn number_cell(value: String, width: f32) -> Div {
    div()
        .w(px(width))
        .flex_none()
        .font_family(crate::MONO_FONT)
        .text_align(TextAlign::Right)
        .child(value)
}

fn display_time(value: &Value) -> String {
    value
        .as_str()
        .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map_or_else(
            || "—".into(),
            |value| {
                value
                    .with_timezone(&Local)
                    .format("%m/%d %H:%M:%S")
                    .to_string()
            },
        )
}

fn quota_text(quota: &Value, zh: bool) -> Option<String> {
    let limits = quota["limits"].as_array()?;
    let window = limits
        .iter()
        .find_map(|limit| limit.get("primary").filter(|value| value.is_object()));
    let (used, minutes, reset, period) = match window {
        Some(window) => (
            window["usedPercent"].as_f64()?,
            window["windowDurationMins"]
                .as_i64()
                .or_else(|| window["windowMinutes"].as_i64()),
            window["resetsAt"]
                .as_i64()
                .or_else(|| window["resetAt"].as_i64()),
            None,
        ),
        None => {
            let first = limits
                .iter()
                .find(|limit| {
                    limit["label"]
                        .as_str()
                        .is_some_and(|label| label.starts_with("5h"))
                })
                .or_else(|| limits.first())?;
            let reset = first["resetAt"]
                .as_str()
                .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok())
                .map(|time| time.timestamp());
            let duration = first["label"]
                .as_str()
                .and_then(|label| label.strip_suffix("h limit"))
                .and_then(|hours| hours.parse::<i64>().ok())
                .and_then(|hours| hours.checked_mul(60));
            let period = match first["label"].as_str() {
                Some("Daily limit") => Some(localized(zh, "单日", "Daily")),
                Some("Weekly limit") => Some(localized(zh, "每周", "Weekly")),
                Some("Monthly limit") => Some(localized(zh, "每月", "Monthly")),
                _ => None,
            };
            (first["percent"].as_f64()?, duration, reset, period)
        }
    };
    let remaining = (100. - used).clamp(0., 100.);
    let mut result = match minutes {
        Some(minutes) if minutes >= 60 && minutes % 60 == 0 => {
            let hours = minutes / 60;
            if zh {
                format!("{hours} 小时剩余 {remaining:.0}%")
            } else {
                format!("{hours} h · {remaining:.0}% left")
            }
        }
        _ if period.is_some() => {
            let period = period.unwrap_or_default();
            if zh {
                format!("{period}剩余 {remaining:.0}%")
            } else {
                format!("{period} · {remaining:.0}% left")
            }
        }
        _ => {
            if zh {
                format!("剩余 {remaining:.0}%")
            } else {
                format!("{remaining:.0}% left")
            }
        }
    };
    if let Some(seconds) = reset
        .map(|time| time.saturating_sub(Utc::now().timestamp()))
        .filter(|seconds| *seconds > 0)
    {
        let countdown = format!("{}:{:02}", seconds / 3600, seconds / 60 % 60);
        if zh {
            result.push_str(&format!(" · {countdown} 后重置"));
        } else {
            result.push_str(&format!(" · resets in {countdown}"));
        }
    }
    Some(result)
}

pub struct UsagePage {
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    pub p: Palette,
    focus: FocusHandle,
    scroll: ScrollHandle,
    scope: Scope,
    range: &'static str,
    custom_from: Entity<InputState>,
    custom_to: Entity<InputState>,
    custom_range: Option<(NaiveDate, NaiveDate)>,
    tab: Tab,
    provider: Option<String>,
    model: Option<String>,
    project_id: Option<String>,
    summary: Value,
    ledger_settings: Value,
    breakdowns: HashMap<String, Value>,
    series: Value,
    heatmap: Value,
    sources: Value,
    requests: Value,
    request_cursors: Vec<String>,
    request_loading: bool,
    request_detail: Option<Value>,
    quotas: Value,
    loading: bool,
    refreshing: bool,
    scan_id: Option<String>,
    scan_notice: Option<Value>,
    sources_open: bool,
    selected_source: Option<String>,
    generation: u64,
    custom_error: Option<String>,
    heat_metric: Metric,
    more_metrics: bool,
    trend_stack: &'static str,
    trend_weekly: bool,
    picker: Option<Picker>,
    range_open: bool,
    picker_items: Value,
    table_scroll: ScrollHandle,
    issue: Option<String>,
    show_issue: bool,
    _subscriptions: Vec<Subscription>,
}

impl UsagePage {
    pub fn new(
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        p: Palette,
        project_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let custom_from = cx.new(|cx| {
            let mut field = InputState::new(window, cx);
            field.set_value(
                (Local::now().date_naive() - Duration::days(29))
                    .format("%F")
                    .to_string(),
                window,
                cx,
            );
            field
        });
        let custom_to = cx.new(|cx| {
            let mut field = InputState::new(window, cx);
            field.set_value(
                Local::now().date_naive().format("%F").to_string(),
                window,
                cx,
            );
            field
        });
        let subscriptions = vec![cx.subscribe(&store, |page, _, event: &StoreEvent, cx| {
            if let StoreEvent::Runtime(event) = event {
                if event.event != "usage.ledger.progress" {
                    return;
                }
                let scan_id = event.data["scanId"].as_str().map(str::to_owned);
                if page.scan_id.is_some() && scan_id.is_some() && page.scan_id != scan_id {
                    return;
                }
                let state = event.data["state"].as_str().unwrap_or("running");
                page.refreshing = state == "running";
                if page.refreshing {
                    if scan_id.is_some() {
                        page.scan_id = scan_id;
                    }
                } else {
                    page.scan_id = None;
                }
                page.scan_notice = Some(event.data.clone());
                if state != "running" {
                    page.load(cx);
                }
                cx.notify();
            }
        })];
        let mut page = Self {
            store,
            shell,
            p,
            focus,
            scroll: ScrollHandle::new(),
            scope: Scope::All,
            range: "30d",
            custom_from,
            custom_to,
            custom_range: None,
            tab: Tab::Requests,
            provider: None,
            model: None,
            project_id,
            summary: Value::Null,
            ledger_settings: Value::Null,
            breakdowns: HashMap::new(),
            series: Value::Null,
            heatmap: Value::Null,
            sources: Value::Null,
            requests: Value::Null,
            request_cursors: Vec::new(),
            request_loading: false,
            request_detail: None,
            quotas: Value::Null,
            loading: true,
            refreshing: false,
            scan_id: None,
            scan_notice: None,
            sources_open: false,
            selected_source: None,
            generation: 0,
            custom_error: None,
            heat_metric: Metric::Tokens,
            more_metrics: false,
            trend_stack: "provider",
            trend_weekly: false,
            picker: None,
            range_open: false,
            picker_items: Value::Null,
            table_scroll: ScrollHandle::new(),
            issue: None,
            show_issue: false,
            _subscriptions: subscriptions,
        };
        page.load(cx);
        page
    }

    fn labels(&self, cx: &App) -> (bool, bool) {
        (
            self.store.read(cx).settings.language.as_deref() != Some("en"),
            self.ledger_settings["value"]["includeOutside"]
                .as_bool()
                .unwrap_or(true),
        )
    }
    fn filters(&self, outside: bool, _cx: &App) -> Value {
        let today = Local::now().date_naive();
        let (from, to) = match self.range {
            "today" => (today, today + Duration::days(1)),
            "7d" => (today - Duration::days(6), today + Duration::days(1)),
            "90d" => (today - Duration::days(89), today + Duration::days(1)),
            "year" => (
                today
                    .with_month(1)
                    .unwrap_or(today)
                    .with_day(1)
                    .unwrap_or(today),
                today + Duration::days(1),
            ),
            "custom" => self
                .custom_range
                .unwrap_or((today - Duration::days(29), today + Duration::days(1))),
            _ => (today - Duration::days(29), today + Duration::days(1)),
        };
        let scope = match self.effective_scope(outside) {
            Scope::All => "all",
            Scope::ThreadTerm => "threadterm",
            Scope::Outside => "outside",
        };
        json!({"from":from.format("%F").to_string(),"to":to.format("%F").to_string(),"scope":scope,"includeOutside":outside,"provider":self.provider,"model":self.model,"projectId":self.project_id})
    }
    fn effective_scope(&self, outside: bool) -> Scope {
        if outside {
            self.scope
        } else {
            Scope::ThreadTerm
        }
    }
    fn request(
        &mut self,
        method: &'static str,
        params: Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Value, &mut Context<Self>) + 'static,
    ) {
        let request = self.store.read(cx).request(method, params);
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |page, cx| {
                if page.generation != generation {
                    return;
                }
                match result {
                    Ok(value) => done(page, value, cx),
                    Err(error) => {
                        page.issue = Some(error.to_string());
                        if method == "usage.ledger.summary" {
                            page.loading = false;
                        }
                        if method == "usage.ledger.requests" {
                            page.request_loading = false;
                        }
                        if method == "usage.ledger.refresh" {
                            page.refreshing = false;
                        }
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }
    fn load(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.loading = true;
        self.issue = None;
        self.request_cursors.clear();
        self.request_detail = None;
        self.requests = Value::Null;
        self.breakdowns.clear();
        self.picker = None;
        self.range_open = false;
        let (_, outside) = self.labels(cx);
        let filters = self.filters(outside, cx);
        self.request(
            "usage.ledger.summary",
            json!({"filters":filters}),
            cx,
            |p, v, _| {
                p.summary = v;
                p.loading = false;
            },
        );
        self.request("usage.ledger.settings", json!({}), cx, |p, v, cx| {
            let (zh, outside) = p.labels(cx);
            let week = p.week_start(zh);
            p.ledger_settings = v;
            if outside != p.labels(cx).1 {
                p.load(cx);
            } else if p.trend_weekly && week != p.week_start(zh) {
                p.load_trend(cx);
            }
        });
        self.load_trend(cx);
        let today = Local::now().date_naive();
        let heat_filters = json!({
            "from": (today - Duration::days(364)).format("%F").to_string(),
            "to": (today + Duration::days(1)).format("%F").to_string(),
            "scope": filters["scope"].clone(),
            "includeOutside": filters["includeOutside"].clone(),
            "provider": filters["provider"].clone(),
            "model": filters["model"].clone(),
            "projectId": filters["projectId"].clone(),
        });
        self.request(
            "usage.ledger.series",
            json!({"filters":heat_filters,"granularity":"day","stack":"tokens"}),
            cx,
            |p, v, _| p.heatmap = v,
        );
        self.request("usage.ledger.sources", json!({}), cx, |page, value, _| {
            if value["scan"]["state"] == "running" {
                page.refreshing = true;
                page.scan_id = value["scan"]["scanId"].as_str().map(str::to_owned);
            }
            page.sources = value;
        });
        self.load_active_table(filters, cx);
        cx.notify();
    }
    fn load_trend(&mut self, cx: &mut Context<Self>) {
        let (zh, outside) = self.labels(cx);
        let filters = self.filters(outside, cx);
        let granularity = if self.trend_weekly { "week" } else { "day" };
        let week = self.week_start(zh);
        self.request(
            "usage.ledger.series",
            json!({"filters":filters,"granularity":granularity,"stack":self.trend_stack,"weekStart":week}),
            cx,
            move |page, value, _| {
                if page.trend_stack == value["stack"].as_str().unwrap_or_default()
                    && (if page.trend_weekly { "week" } else { "day" }) == granularity {
                    page.series = value;
                }
            },
        );
    }

    fn week_start(&self, zh: bool) -> &'static str {
        match self.ledger_settings["value"]["weekStart"].as_str() {
            Some("monday") => "monday",
            Some("sunday") => "sunday",
            _ => {
                if zh {
                    "monday"
                } else {
                    "sunday"
                }
            }
        }
    }

    fn open_picker(&mut self, picker: Picker, cx: &mut Context<Self>) {
        if self.picker == Some(picker) {
            self.picker = None;
            cx.notify();
            return;
        }
        self.picker = Some(picker);
        self.picker_items = Value::Null;
        let (_, outside) = self.labels(cx);
        let mut filters = self.filters(outside, cx);
        let dimension = match picker {
            Picker::Agent => "provider",
            Picker::Model => "model",
        };
        filters[dimension] = Value::Null;
        self.request(
            "usage.ledger.breakdown",
            json!({"filters":filters,"dimension":dimension}),
            cx,
            move |page, response, _| {
                if page.picker == Some(picker) {
                    page.picker_items = response["items"].clone();
                }
            },
        );
        cx.notify();
    }

    fn apply_picker(&mut self, picker: Picker, value: Option<String>, cx: &mut Context<Self>) {
        match picker {
            Picker::Agent => self.provider = value,
            Picker::Model => self.model = value,
        }
        self.picker = None;
        self.load(cx);
    }
    /// The aggregate cards are always cheap. A request log or one breakdown is
    /// fetched only for the visible tab, avoiding four large table reads after
    /// every filter change.
    fn load_active_table(&mut self, filters: Value, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Requests => {
                let mut params = json!({"filters":filters,"limit":50});
                if let Some(cursor) = self.request_cursors.last() {
                    params["cursor"] = json!(cursor);
                }
                self.request_loading = true;
                self.request("usage.ledger.requests", params, cx, |page, value, _| {
                    page.request_loading = false;
                    page.requests = value;
                });
            }
            Tab::Agents => {
                self.request(
                    "usage.ledger.breakdown",
                    json!({"filters":filters,"dimension":"provider"}),
                    cx,
                    |page, value, _| {
                        page.breakdowns.insert("provider".into(), value);
                    },
                );
                self.request("usage.ledger.quotas", json!({}), cx, |page, value, _| {
                    page.quotas = value
                });
            }
            Tab::Models => self.request(
                "usage.ledger.breakdown",
                json!({"filters":filters,"dimension":"model"}),
                cx,
                |p, v, _| {
                    p.breakdowns.insert("model".into(), v);
                },
            ),
            Tab::Sessions => self.request(
                "usage.ledger.sessions",
                json!({"filters":filters,"limit":50,"offset":0}),
                cx,
                |p, v, _| {
                    p.breakdowns.insert("session".into(), v);
                },
            ),
        }
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        self.request(
            "usage.ledger.refresh",
            json!({"operationId":operation_id()}),
            cx,
            |p, value, _| {
                p.scan_id = value["scanId"].as_str().map(str::to_owned);
                p.scan_notice = Some(json!({"state":"running"}));
            },
        );
    }
    fn cancel_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(scan_id) = self.scan_id.clone() else {
            return;
        };
        self.request(
            "usage.ledger.cancel",
            json!({"scanId":scan_id,"operationId":operation_id()}),
            cx,
            |p, _, _| {
                p.refreshing = false;
                p.scan_notice = None;
            },
        );
    }
    pub fn set_project(&mut self, project_id: Option<String>, cx: &mut Context<Self>) {
        self.project_id = project_id;
        self.load(cx);
    }
    fn fmt(value: Option<i64>) -> String {
        let Some(n) = value else { return "—".into() };
        if n >= 1_000_000_000 {
            format!("{:.1}B", n as f64 / 1e9)
        } else if n >= 1_000_000 {
            format!("{:.1}M", n as f64 / 1e6)
        } else {
            let decimal = n.to_string();
            decimal
                .chars()
                .enumerate()
                .flat_map(|(index, digit)| {
                    let comma = index > 0 && (decimal.len() - index) % 3 == 0;
                    comma
                        .then_some(',')
                        .into_iter()
                        .chain(std::iter::once(digit))
                })
                .collect()
        }
    }
    fn metric(&self, title: &str, value: String, detail: &str) -> Div {
        mac::group(self.p.into())
            .w(px(178.))
            .max_w(px(290.))
            .flex_grow_1()
            .min_h(px(94.))
            .p(px(14.))
            .gap(px(5.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(self.p.muted)
                    .child(title.to_owned()),
            )
            .child(
                div()
                    .text_size(px(22.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(value),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(self.p.faint)
                    .child(detail.to_owned()),
            )
    }
    fn provider_name(id: &str) -> &str {
        crate::tiles::usage_provider_name(id)
    }

    fn sync_notice(&self, zh: bool) -> String {
        let prefix = localized(zh, "会话记录", "Session records");
        if self.refreshing {
            let notice = self.scan_notice.as_ref().unwrap_or(&Value::Null);
            let provider = notice["provider"]
                .as_str()
                .map(Self::provider_name)
                .unwrap_or("");
            let read = notice["stats"]["filesRead"].as_i64().unwrap_or(0);
            let found = notice["stats"]["filesFound"].as_i64().unwrap_or(0);
            let state = if notice["phase"] == "pricing" {
                localized(zh, "正在更新价格", "Updating prices")
            } else {
                localized(zh, "正在同步", "Syncing")
            };
            return if provider.is_empty() {
                format!("{prefix} · {state}…")
            } else {
                format!("{prefix} · {state} · {provider} {read}/{found}")
            };
        }
        if let Some(state) = self
            .scan_notice
            .as_ref()
            .and_then(|notice| notice["state"].as_str())
        {
            match state {
                "failed" => {
                    return localized(zh, "同步失败，请重试", "Sync failed. Try again.").into();
                }
                "cancelled" => return localized(zh, "同步已取消", "Sync cancelled").into(),
                _ => {}
            }
        }
        let latest = self.sources["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|source| source["lastRead"].as_str())
            .filter_map(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
            .max();
        if let Some(last_read) = latest {
            let minutes = Utc::now()
                .signed_duration_since(last_read)
                .num_minutes()
                .max(0);
            return if minutes == 0 {
                format!("{prefix} · {}", localized(zh, "刚刚同步", "Just synced"))
            } else if minutes < 60 && zh {
                format!("{prefix} · {minutes} 分钟前同步")
            } else if minutes < 60 {
                format!("{prefix} · Synced {minutes} min ago")
            } else {
                format!(
                    "{prefix} · {}",
                    last_read.with_timezone(&Local).format("%m/%d %H:%M")
                )
            };
        }
        prefix.into()
    }
    fn activate_row(
        row: Stateful<Div>,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let action = Rc::new(action);
        let click = action.clone();
        row.on_click(cx.listener(move |page, _, window, cx| click(page, window, cx)))
            .on_key_down(cx.listener(move |page, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    action(page, window, cx);
                    cx.stop_propagation();
                }
            }))
    }

    fn rows(&self) -> &[Value] {
        let value = match self.tab {
            Tab::Requests => &self.requests,
            Tab::Agents => self.breakdowns.get("provider").unwrap_or(&Value::Null),
            Tab::Models => self.breakdowns.get("model").unwrap_or(&Value::Null),
            Tab::Sessions => self.breakdowns.get("session").unwrap_or(&Value::Null),
        };
        value["items"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    fn render_rows(&self, zh: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = self.p;
        if self.rows().is_empty() {
            let pending = self.issue.is_none()
                && match self.tab {
                    Tab::Requests => self.request_loading,
                    Tab::Agents => !self.breakdowns.contains_key("provider"),
                    Tab::Models => !self.breakdowns.contains_key("model"),
                    Tab::Sessions => !self.breakdowns.contains_key("session"),
                };
            return vec![
                div()
                    .py(px(14.))
                    .text_color(p.muted)
                    .child(if self.loading || pending {
                        localized(zh, "正在加载用量…", "Loading usage…")
                    } else {
                        localized(zh, "此范围没有用量记录", "No usage in this range")
                    })
                    .into_any_element(),
            ];
        }
        self.rows()
            .iter()
            .map(|value| match self.tab {
                Tab::Requests => {
                    let id = value["id"].as_str().unwrap_or_default();
                    let provider = value["provider"].as_str().unwrap_or_default();
                    let model = value["model"].as_str().unwrap_or("—").to_owned();
                    let tip = model.clone();
                    let detail = value.clone();
                    let row = mac::list_row(format!("usage-request-{id}"), p.into(), false)
                        .aria_label(format!("{} · {model}", display_time(&value["time"])))
                        .h(px(34.))
                        .child(
                            div()
                                .w(px(131.))
                                .flex_none()
                                .font_family(crate::MONO_FONT)
                                .child(display_time(&value["time"])),
                        )
                        .child(
                            div()
                                .w(px(145.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(tile(provider, 18., &p))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .child(Self::provider_name(provider).to_owned()),
                                ),
                        )
                        .child(
                            div()
                                .id("request-model-label")
                                .flex_1()
                                .min_w(px(130.))
                                .truncate()
                                .tooltip(move |_, cx| mac::tip(tip.clone(), p.into(), cx))
                                .child(model),
                        )
                        .child(number_cell(Self::fmt(value["freshInput"].as_i64()), 84.))
                        .child(number_cell(Self::fmt(value["output"].as_i64()), 72.))
                        .child(number_cell(Self::fmt(value["cacheRead"].as_i64()), 84.))
                        .child(number_cell(request_money(value["costUsd"].as_f64()), 86.))
                        .child(number_cell(speed(&value["speed"]), 100.));
                    Self::activate_row(row, cx, move |page, _, cx| {
                        page.request_detail = Some(detail.clone());
                        cx.notify()
                    })
                    .into_any_element()
                }
                Tab::Agents | Tab::Models => {
                    let agent = self.tab == Tab::Agents;
                    let key = value["key"].as_str().unwrap_or_default().to_owned();
                    let title = if agent {
                        Self::provider_name(&key).to_owned()
                    } else if key.is_empty() {
                        localized(zh, "未知模型", "Unknown model").to_owned()
                    } else {
                        key.clone()
                    };
                    let tip = title.clone();
                    let quota = self.quotas["agents"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|quota| quota["provider"].as_str() == Some(&key))
                        .and_then(|quota| quota_text(quota, zh));
                    let prefix = if agent { "agent" } else { "model" };
                    let row = mac::list_row(format!("usage-{prefix}-{key}"), p.into(), false)
                        .aria_label(title.clone())
                        .h(px(34.))
                        .when(agent, |row| row.child(tile(&key, 20., &p)))
                        .child(
                            div()
                                .id("breakdown-label")
                                .flex_1()
                                .min_w(px(145.))
                                .truncate()
                                .tooltip(move |_, cx| mac::tip(tip.clone(), p.into(), cx))
                                .child(title),
                        )
                        .when(agent, |row| {
                            row.child(
                                div()
                                    .w(px(210.))
                                    .flex_none()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .child(quota.unwrap_or_default()),
                            )
                        })
                        .child(number_cell(Self::fmt(value["requests"].as_i64()), 90.))
                        .child(number_cell(
                            Self::fmt(value["tokens"]["total"].as_i64()),
                            102.,
                        ))
                        .child(number_cell(percentage(&value["cacheHit"]["rate"]), 90.))
                        .child(number_cell(money(cost(&value["cost"])), 92.))
                        .child(number_cell(speed(&value["outputSpeed"]), 108.));
                    Self::activate_row(row, cx, move |page, _, cx| {
                        page.tab = Tab::Requests;
                        page.apply_picker(
                            if agent { Picker::Agent } else { Picker::Model },
                            Some(key.clone()),
                            cx,
                        );
                    })
                    .into_any_element()
                }
                Tab::Sessions => {
                    let provider = value["provider"].as_str().unwrap_or_default();
                    let native = value["nativeSessionId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let target = value["threadtermSessionId"].as_str().map(str::to_owned);
                    let title = target
                        .as_deref()
                        .and_then(|id| {
                            self.store
                                .read(cx)
                                .sessions
                                .iter()
                                .find(|session| session.id == id)
                                .map(|session| session.title.clone())
                        })
                        .unwrap_or_else(|| native.clone());
                    let tip = title.clone();
                    let row = mac::list_row(
                        format!("usage-session-{provider}:{native}"),
                        p.into(),
                        false,
                    )
                    .aria_label(title.clone())
                    .h(px(34.))
                    .child(tile(provider, 20., &p))
                    .child(
                        div()
                            .id("session-label")
                            .flex_1()
                            .min_w(px(145.))
                            .truncate()
                            .tooltip(move |_, cx| mac::tip(tip.clone(), p.into(), cx))
                            .child(title),
                    )
                    .child(number_cell(display_time(&value["lastOccurredAt"]), 150.))
                    .child(number_cell(Self::fmt(value["requests"].as_i64()), 90.))
                    .child(number_cell(
                        Self::fmt(value["tokens"]["total"].as_i64()),
                        102.,
                    ))
                    .child(number_cell(money(cost(&value["cost"])), 92.));
                    row.when_some(target, |row, session| {
                        Self::activate_row(row, cx, move |page, window, cx| {
                            let _ = page.shell.update(cx, |shell, cx| {
                                shell.open_session(session.clone(), window, cx)
                            });
                        })
                    })
                    .into_any_element()
                }
            })
            .collect()
    }

    fn table_header(&self, zh: bool) -> Div {
        let label = |zh_label, en_label| localized(zh, zh_label, en_label).to_owned();
        let head = div()
            .flex()
            .items_center()
            .px(px(8.))
            .gap(px(6.))
            .h(px(28.))
            .text_size(px(11.))
            .text_color(self.p.muted);
        let requests = label("请求", "Requests");
        let tokens = "Tokens".to_owned();
        let cost = label("成本", "Cost");
        let speed = label("速度", "Speed");
        match self.tab {
            Tab::Requests => head
                .child(div().w(px(131.)).flex_none().child(label("时间", "Time")))
                .child(
                    div()
                        .w(px(145.))
                        .flex_none()
                        .child(label("智能体", "Agent")),
                )
                .child(div().flex_1().min_w(px(130.)).child(label("模型", "Model")))
                .child(number_cell(label("新增输入", "Fresh input"), 84.))
                .child(number_cell(label("输出", "Output"), 72.))
                .child(number_cell(label("缓存读取", "Cache read"), 84.))
                .child(number_cell(cost, 86.))
                .child(number_cell(speed, 100.)),
            Tab::Agents | Tab::Models => head
                .child(
                    div()
                        .flex_1()
                        .min_w(px(145.))
                        .child(if self.tab == Tab::Agents {
                            label("智能体", "Agent")
                        } else {
                            label("模型", "Model")
                        }),
                )
                .when(self.tab == Tab::Agents, |line| {
                    line.child(
                        div()
                            .w(px(210.))
                            .flex_none()
                            .child(label("官方额度", "Official quota")),
                    )
                })
                .child(number_cell(requests, 90.))
                .child(number_cell(tokens, 102.))
                .child(number_cell(label("命中率", "Hit rate"), 90.))
                .child(number_cell(cost, 92.))
                .child(number_cell(speed, 108.)),
            Tab::Sessions => head
                .child(
                    div()
                        .flex_1()
                        .min_w(px(145.))
                        .child(label("会话", "Session")),
                )
                .child(number_cell(label("最后请求", "Last request"), 150.))
                .child(number_cell(requests, 90.))
                .child(number_cell(tokens, 102.))
                .child(number_cell(cost, 92.)),
        }
    }

    fn paging(&self, zh: bool, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let to = self.requests["nextCursor"].as_str().map(str::to_owned);
        div()
            .flex()
            .justify_end()
            .items_center()
            .gap(px(8.))
            .child(
                mac::button(
                    "usage-request-prev",
                    localized(zh, "上一页", "Previous"),
                    p.into(),
                    mac::ButtonKind::Ghost,
                )
                .disabled(self.request_loading || self.request_cursors.is_empty())
                .on_click(cx.listener(|page, _, _, cx| {
                    page.request_cursors.pop();
                    let (_, outside) = page.labels(cx);
                    page.load_active_table(page.filters(outside, cx), cx);
                    cx.notify()
                })),
            )
            .child(
                div()
                    .text_color(p.muted)
                    .font_family(crate::MONO_FONT)
                    .child((self.request_cursors.len() + 1).to_string()),
            )
            .child(
                mac::button(
                    "usage-request-next",
                    localized(zh, "下一页", "Next"),
                    p.into(),
                    mac::ButtonKind::Ghost,
                )
                .disabled(self.request_loading || to.is_none())
                .on_click(cx.listener(move |page, _, _, cx| {
                    if let Some(cursor) = to.clone() {
                        page.request_cursors.push(cursor);
                        let (_, outside) = page.labels(cx);
                        page.load_active_table(page.filters(outside, cx), cx);
                        cx.notify()
                    }
                })),
            )
    }

    fn render_trend(&self, zh: bool, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let points = self.series["points"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let peak = points
            .iter()
            .filter_map(|point| point["tokens"]["total"].as_i64())
            .max()
            .unwrap_or(0)
            .max(1) as f32;
        let controls = mac::segment_track(p.into()).children(
            [
                ("provider", localized(zh, "智能体", "Agents")),
                ("model", localized(zh, "模型", "Models")),
            ]
            .into_iter()
            .map(|(stack, label)| {
                mac::segment(
                    format!("usage-trend-{stack}"),
                    label,
                    p.into(),
                    self.trend_stack == stack,
                )
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.trend_stack = stack;
                    page.load_trend(cx);
                    cx.notify();
                }))
            }),
        );
        let interval = mac::segment_track(p.into()).children(
            [
                (false, localized(zh, "按日", "Day")),
                (true, localized(zh, "按周", "Week")),
            ]
            .into_iter()
            .map(|(weekly, label)| {
                mac::segment(
                    if weekly {
                        "usage-trend-week"
                    } else {
                        "usage-trend-day"
                    },
                    label,
                    p.into(),
                    self.trend_weekly == weekly,
                )
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.trend_weekly = weekly;
                    page.load_trend(cx);
                    cx.notify();
                }))
            }),
        );
        let shades = [
            p.primary,
            p.running,
            p.warning,
            p.danger,
            p.shell_ink,
            p.primary.opacity(0.72),
            p.running.opacity(0.65),
            p.warning.opacity(0.65),
        ];
        let mut series = Vec::<String>::new();
        for point in points {
            for value in point["values"].as_array().into_iter().flatten() {
                if let Some(key) = value["key"].as_str()
                    && !series.iter().any(|id| id == key)
                {
                    series.push(key.to_owned());
                }
            }
        }
        let display_key = |key: &str| {
            if key == "__other__" {
                localized(zh, "其他", "Other").to_owned()
            } else if self.trend_stack == "provider" {
                Self::provider_name(key).to_owned()
            } else if key.is_empty() {
                localized(zh, "未知模型", "Unknown model").to_owned()
            } else {
                key.to_owned()
            }
        };
        let chart = div()
            .flex()
            .items_end()
            .gap(px(2.))
            .h(px(96.))
            .min_w_0()
            .children(points.iter().enumerate().map(|(index, point)| {
                let date = point["start"].as_str().unwrap_or("—");
                let total = Self::fmt(point["tokens"]["total"].as_i64());
                let tip = format!("{date} · {total} Tokens");
                div()
                    .id(("usage-trend-bar", index))
                    .flex()
                    .flex_col()
                    .justify_end()
                    .flex_1()
                    .min_w(px(1.))
                    .h_full()
                    .tooltip(move |_, cx| mac::tip(tip.clone(), p.into(), cx))
                    .children(point["values"].as_array().into_iter().flatten().filter_map(
                        |value| {
                            let count = value["tokens"].as_i64()?;
                            if count <= 0 {
                                return None;
                            }
                            let key = value["key"].as_str().unwrap_or_default();
                            let color =
                                shades[series.iter().position(|id| id == key).unwrap_or_default()
                                    % shades.len()];
                            Some(
                                div()
                                    .w_full()
                                    .h(px((count as f32 / peak * 94.).max(1.)))
                                    .bg(color),
                            )
                        },
                    ))
            }));
        mac::group(p.into())
            .flex_none()
            .p(px(14.))
            .gap(px(9.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(localized(zh, "趋势", "Trend")),
                    )
                    .child(controls)
                    .child(interval),
            )
            .child(chart)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(10.))
                    .text_color(p.muted)
                    .child(
                        points
                            .first()
                            .and_then(|point| point["start"].as_str())
                            .unwrap_or_default()
                            .to_owned(),
                    )
                    .child(
                        points
                            .last()
                            .and_then(|point| point["start"].as_str())
                            .unwrap_or_default()
                            .to_owned(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .children(series.iter().enumerate().map(|(index, key)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(div().size(px(6.)).bg(shades[index % shades.len()]))
                            .child(display_key(key))
                    })),
            )
    }

    fn render_heatmap(&self, zh: bool, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let today = Local::now().date_naive();
        let first = today - Duration::days(364);
        let monday = self.week_start(zh) == "monday";
        let (start, labels) = heatmap_calendar(first, today, monday);
        let points: HashMap<_, _> = self.heatmap["points"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|point| {
                Some((
                    point["start"].as_str()?,
                    heatmap_value(point, self.heat_metric),
                ))
            })
            .collect();
        let max = points.values().copied().flatten().fold(1., f64::max);
        let metric_name = |metric| match metric {
            Metric::Tokens => "Tokens",
            Metric::Requests => localized(zh, "请求", "Requests"),
            Metric::Cost => localized(zh, "成本", "Cost"),
        };
        let legend_side = px(9.);
        let label_width = px(if zh { 26. } else { 30. });
        let week_gap = px(3.);
        let chart_minimum = label_width + (legend_side + week_gap) * 53.;
        let cell = || div().w_full().aspect_ratio(1.);
        let columns = (0..53).map(|column| {
            let mut cells = div()
                .relative()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(week_gap)
                .pt(px(17.));
            if let Some((_, date)) = labels.iter().find(|(index, _)| *index == column) {
                let month = if zh {
                    format!("{}月", date.month())
                } else {
                    date.format("%b").to_string()
                };
                cells = cells.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .text_size(px(10.))
                        .text_color(p.muted)
                        .whitespace_nowrap()
                        .child(month),
                );
            }
            for row in 0..7 {
                let day = start + Duration::days((column * 7 + row) as i64);
                if day < first || day > today {
                    cells = cells.child(cell());
                    continue;
                }
                let label = day.format("%F").to_string();
                let value = points.get(label.as_str()).copied().flatten();
                let opacity = value
                    .filter(|value| *value > 0.)
                    .map_or(0.08, |value| 0.24 + 0.76 * ((value / max).sqrt() as f32));
                let formatted = match self.heat_metric {
                    Metric::Cost => money(value),
                    _ => Self::fmt(Some(value.unwrap_or_default() as i64)),
                };
                let tip = format!("{label} · {} {formatted}", metric_name(self.heat_metric));
                let identity = if day == today {
                    "usage-heatmap-cell".to_owned()
                } else {
                    format!("usage-heatmap-{label}")
                };
                let radius = px(mac::radius::ROW / 2.);
                cells = cells.child(
                    cell()
                        .id(identity.clone())
                        .rounded(radius)
                        .when(day == today, |cell| {
                            cell.accessibility_id(identity)
                                .role(Role::Group)
                                .aria_label(tip.clone())
                        })
                        .bg(p.primary.opacity(opacity))
                        .tooltip(move |_, cx| mac::tip(tip.clone(), p.into(), cx)),
                );
            }
            cells
        });
        let controls = mac::segment_track(p.into()).children(
            [
                (Metric::Tokens, "usage-heat-tokens"),
                (Metric::Requests, "usage-heat-requests"),
                (Metric::Cost, "usage-heat-cost"),
            ]
            .into_iter()
            .map(|(metric, id)| {
                mac::segment(
                    id,
                    metric_name(metric),
                    p.into(),
                    self.heat_metric == metric,
                )
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.heat_metric = metric;
                    cx.notify();
                }))
            }),
        );
        let mut weekdays = div()
            .flex_none()
            .w(label_width)
            .pt(px(17.))
            .flex()
            .flex_col()
            .gap(week_gap)
            .text_size(px(9.))
            .line_height(legend_side)
            .text_color(p.muted);
        let week_labels = if monday {
            if zh {
                ["周一", "", "周三", "", "周五", "", "周日"]
            } else {
                ["Mon", "", "Wed", "", "Fri", "", "Sun"]
            }
        } else if zh {
            ["周日", "", "周二", "", "周四", "", "周六"]
        } else {
            ["Sun", "", "Tue", "", "Thu", "", "Sat"]
        };
        for label in week_labels {
            weekdays = weekdays.child(div().flex_1().min_h_0().flex().items_center().child(label));
        }
        mac::group(p.into())
            .flex_none()
            .p(px(14.))
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(localized(
                                zh,
                                "用量热力图 · 最近 53 周",
                                "Usage heatmap · last 53 weeks",
                            )),
                    )
                    .child(controls),
            )
            .child(
                div()
                    .id("usage-heatmap")
                    .w_full()
                    .min_w_0()
                    .overflow_x_scroll()
                    .child(
                        div()
                            .w_full()
                            .min_w(chart_minimum)
                            .flex()
                            .items_stretch()
                            .gap(week_gap)
                            .child(weekdays)
                            .children(columns),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(10.))
                    .text_color(p.muted)
                    .child(localized(zh, "少", "Less"))
                    .children(
                        [0.08, 0.28, 0.48, 0.72, 1.]
                            .into_iter()
                            .map(|opacity| div().size(legend_side).bg(p.primary.opacity(opacity))),
                    )
                    .child(localized(zh, "多", "More")),
            )
    }

    fn render_shortcuts(&self, zh: bool, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let used = self.sources["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|source| {
                (source["stats"]["facts"].as_i64().unwrap_or_default() > 0)
                    .then(|| source["provider"].as_str())
                    .flatten()
            });
        let icons = mac::segment_track(p.into())
            .flex_wrap()
            .child(
                mac::segment(
                    "usage-tool-all",
                    localized(zh, "全部", "All"),
                    p.into(),
                    self.provider.is_none(),
                )
                .on_click(cx.listener(|page, _, _, cx| page.apply_picker(Picker::Agent, None, cx))),
            )
            .children(used.map(|provider| {
                let name = Self::provider_name(provider).to_owned();
                let key = provider.to_owned();
                mac::icon_button(
                    format!("usage-tool-{provider}"),
                    name,
                    p.into(),
                    tile(provider, 20., &p),
                )
                .when(self.provider.as_deref() == Some(provider), |button| {
                    button.bg(p.fill_selected)
                })
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.apply_picker(Picker::Agent, Some(key.clone()), cx)
                }))
            }));
        let identity = self
            .provider
            .as_deref()
            .map(Self::provider_name)
            .map(str::to_owned);
        let model = self.model.as_deref().map(|value| {
            if value.is_empty() {
                localized(zh, "未知模型", "Unknown model").to_owned()
            } else {
                value.to_owned()
            }
        });
        let project = self.project_id.as_ref().map(|id| {
            self.store
                .read(cx)
                .projects
                .iter()
                .find(|project| &project.id == id)
                .map(|project| project.name.clone())
                .unwrap_or_else(|| localized(zh, "当前项目", "Current project").into())
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(24.))
            .pb(px(12.))
            .child(icons)
            .children(
                [
                    ("usage-clear-provider", identity),
                    ("usage-clear-model", model),
                    ("usage-clear-project", project),
                ]
                .into_iter()
                .filter_map(|(id, display)| Some((id, display?)))
                .map(|(id, display)| {
                    mac::button(id, display, p.into(), mac::ButtonKind::Ghost)
                        .child(icon("x", 12., p.muted))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            match id {
                                "usage-clear-provider" => page.provider = None,
                                "usage-clear-model" => page.model = None,
                                _ => page.project_id = None,
                            }
                            page.load(cx);
                        }))
                }),
            )
    }

    fn picker_menu(&self, picker: Picker, zh: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.p;
        let selected = match picker {
            Picker::Agent => self.provider.as_ref(),
            Picker::Model => self.model.as_ref(),
        };
        let all = localized(zh, "全部", "All");
        let option = |label: String, key: Option<String>| (label, key);
        let items = std::iter::once(option(all.to_owned(), None)).chain(
            self.picker_items
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| {
                    let key = item["key"].as_str().unwrap_or_default();
                    let display = if picker == Picker::Agent {
                        Self::provider_name(key)
                    } else if key.is_empty() {
                        localized(zh, "未知模型", "Unknown model")
                    } else {
                        key
                    };
                    option(display.to_owned(), Some(key.to_owned()))
                }),
        );
        mac::menu(p.into())
            .id("usage-picker-menu")
            .w(px(265.))
            .max_h(px(320.))
            .overflow_y_scroll()
            .children(items.enumerate().map(|(index, (label, key))| {
                let active = selected == key.as_ref();
                let mut row = mac::list_row(("usage-picker-item", index), p.into(), active)
                    .aria_label(label.clone())
                    .child(div().flex_1().min_w_0().truncate().child(label));
                if active {
                    row = row.child(icon("check", 13., p.text));
                }
                Self::activate_row(row, cx, move |page, _, cx| {
                    page.apply_picker(picker, key.clone(), cx)
                })
            }))
    }

    fn render_source(&self, source: &Value, zh: bool, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let id = source["provider"].as_str().unwrap_or("unknown").to_owned();
        let selected = self.selected_source.as_deref() == Some(id.as_str());
        let key = id.clone();
        let state = source_state(source, zh);
        let path = source["root"].as_str().unwrap_or_default().to_owned();
        let tip = path.clone();
        let requests = source["stats"]["facts"].as_i64().unwrap_or(0);
        let files = source["stats"]["filesRead"].as_i64().unwrap_or(0);
        let found = source["stats"]["filesFound"].as_i64().unwrap_or(0);
        let missing = source["missingSources"].as_i64().unwrap_or(0);
        let problems = source["stats"]["problems"].as_object();
        let mut buckets = Vec::new();
        if source["lastRead"].is_string() {
            for bucket in source["bucketsReported"].as_array().into_iter().flatten() {
                let text = match bucket.as_str() {
                    Some("input") => localized(zh, "新增输入", "Fresh input"),
                    Some("output") => localized(zh, "输出", "Output"),
                    Some("cacheRead") => localized(zh, "缓存读取", "Cache reads"),
                    Some("cacheWrite5m" | "cacheWrite1h" | "cacheWriteUnknown") => {
                        localized(zh, "缓存写入", "Cache writes")
                    }
                    Some("reasoning") => localized(zh, "推理", "Reasoning"),
                    _ => continue,
                };
                if !buckets.contains(&text) {
                    buckets.push(text);
                }
            }
        }
        let row = mac::list_row(format!("usage-source-{id}"), p.into(), selected)
            .aria_label(format!("{} · {state}", Self::provider_name(&id)))
            .h(px(44.))
            .child(tile(&id, 20., &p))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(Self::provider_name(&id).to_owned())
                    .child(
                        div()
                            .id("source-path")
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .tooltip(move |_, cx| mac::tip(tip.clone(), p.into(), cx))
                            .child(path),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .text_align(TextAlign::Right)
                    .text_size(px(11.))
                    .child(state)
                    .child(div().text_color(p.muted).child(if zh {
                        format!("{files} 个文件 · {requests} 个请求")
                    } else {
                        format!("{files} files · {requests} requests")
                    })),
            );
        let row = Self::activate_row(row, cx, move |page, _, cx| {
            page.selected_source = if selected { None } else { Some(key.clone()) };
            cx.notify();
        });
        div().flex().flex_col().child(row).when(selected, |group| {
            let counts = if zh {
                format!("已读取 {files}/{found} 个文件 · {missing} 个文件已移除")
            } else {
                format!("{files}/{found} files read · {missing} files removed")
            };
            group.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .px(px(16.))
                    .py(px(8.))
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(counts)
                    .child(format!(
                        "{} · {}",
                        localized(zh, "最近读取", "Last read"),
                        display_time(&source["lastRead"])
                    ))
                    .when(!buckets.is_empty(), |detail| {
                        detail.child(buckets.join(" · "))
                    })
                    .children(problems.into_iter().flatten().map(|(kind, count)| {
                        div()
                            .flex()
                            .gap(px(5.))
                            .child(kind.replace('_', " "))
                            .child(Self::fmt(count.as_i64()))
                    })),
            )
        })
    }

    fn request_sheet(&self, value: &Value, zh: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.p;
        let label = localized(zh, "请求详情", "Request details");
        let provider = value["provider"].as_str().unwrap_or_default();
        let model = value["model"].as_str().unwrap_or("—").to_owned();
        let reason = value["speed"]["excludedReason"].as_str().map(|_| {
            localized(
                zh,
                "输出速度超过 10,000 tok/s，已排除。",
                "Output speed exceeded 10,000 tok/s and was excluded.",
            )
        });
        let rows = [
            (localized(zh, "时间", "Time"), display_time(&value["time"])),
            (
                localized(zh, "新增输入", "Fresh input"),
                Self::fmt(value["freshInput"].as_i64()),
            ),
            (
                localized(zh, "输出", "Output"),
                Self::fmt(value["output"].as_i64()),
            ),
            (
                localized(zh, "缓存读取", "Cache read"),
                Self::fmt(value["cacheRead"].as_i64()),
            ),
            (
                localized(zh, "成本", "Cost"),
                request_money(value["costUsd"].as_f64()),
            ),
            (
                localized(zh, "输出速度", "Output speed"),
                speed(&value["speed"]),
            ),
        ];
        mac::dialog("usage-request-detail", label, p.into())
            .w(px(430.))
            .max_w_full()
            .child(
                mac::dialog_header().child(label).child(
                    mac::icon_button(
                        "usage-detail-close",
                        localized(zh, "关闭", "Close"),
                        p.into(),
                        icon("x", 15., p.text),
                    )
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.request_detail = None;
                        cx.notify();
                    })),
                ),
            )
            .child(
                mac::dialog_body()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(tile(provider, 22., &p))
                            .child(Self::provider_name(provider).to_owned())
                            .child(div().flex_1().min_w_0().truncate().child(model)),
                    )
                    .children(rows.into_iter().map(|(label, value)| {
                        mac::group_row()
                            .justify_between()
                            .child(label)
                            .child(div().font_family(crate::MONO_FONT).child(value))
                    }))
                    .when_some(reason, |body, reason| {
                        body.child(div().text_size(px(11.)).text_color(p.muted).child(reason))
                    }),
            )
    }

    fn tab_button(
        &self,
        id: &'static str,
        label: &'static str,
        active: bool,
        tab: Tab,
        cx: &mut Context<Self>,
    ) -> gpui_kit::base::Button {
        mac::segment(id, label, self.p.into(), active).on_click(cx.listener(
            move |page, _, _, cx| {
                page.tab = tab;
                let (_, outside) = page.labels(cx);
                let filters = page.filters(outside, cx);
                page.load_active_table(filters, cx);
                cx.notify();
            },
        ))
    }
}

impl Render for UsagePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (zh, outside_allowed) = self.labels(cx);
        let p = self.p;
        let requests = self.summary["requests"].as_i64();
        let tokens = self.summary["tokens"]["total"]
            .as_i64()
            .or_else(|| self.summary["tokens"].as_i64());
        let total_cost = cost(&self.summary["cost"]);
        let hit = percentage(&self.summary["cacheHit"]["rate"]);
        let scope_label = |scope: Scope| match (zh, scope) {
            (true, Scope::All) => "全部",
            (true, Scope::ThreadTerm) => "ThreadTerm",
            (true, Scope::Outside) => "外部",
            (false, Scope::All) => "All",
            (false, Scope::ThreadTerm) => "ThreadTerm",
            (false, Scope::Outside) => "Outside",
        };
        let body = self.render_rows(zh, cx);
        let header = div()
            .flex_none()
            .px(px(24.))
            // The shell draws minimize, maximize and close over this corner.
            .pr(px(mac::CAPTION_SIZE * 3. + 8.))
            .pt(px(18.))
            .pb(px(12.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div().flex_1().child(
                    div()
                        .text_size(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if zh { "用量" } else { "Usage" }),
                ),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(self.sync_notice(zh)),
            )
            .child(
                mac::button(
                    "usage-refresh",
                    if self.refreshing {
                        if zh { "取消" } else { "Cancel" }
                    } else {
                        if zh { "同步" } else { "Sync" }
                    },
                    p.into(),
                    mac::ButtonKind::Default,
                )
                .child(icon(
                    if self.refreshing { "x" } else { "refresh-cw" },
                    12.,
                    p.muted,
                ))
                .on_click(cx.listener(|page, _, _, cx| {
                    if page.refreshing {
                        page.cancel_refresh(cx)
                    } else {
                        page.refresh(cx)
                    }
                })),
            )
            .child(
                mac::button(
                    "usage-sources",
                    if zh { "数据来源" } else { "Sources" },
                    p.into(),
                    mac::ButtonKind::Default,
                )
                .on_click(cx.listener(|page, _, _, cx| {
                    page.sources_open = !page.sources_open;
                    cx.notify();
                })),
            );
        let active_scope = self.effective_scope(outside_allowed);
        let scopes = mac::segment_track(p.into()).children(
            [
                ("all", Scope::All),
                ("threadterm", Scope::ThreadTerm),
                ("outside", Scope::Outside),
            ]
            .into_iter()
            .map(|(id, scope)| {
                let disabled = !outside_allowed && scope != Scope::ThreadTerm;
                div()
                    .id(format!("usage-scope-control-{id}"))
                    .when(disabled, |control| {
                        control.tooltip(move |_, cx| {
                            mac::tip(
                                localized(
                                    zh,
                                    "请在设置中开启统计 ThreadTerm 外的用量",
                                    "Enable outside ThreadTerm usage in Settings",
                                ),
                                p.into(),
                                cx,
                            )
                        })
                    })
                    .child(
                        mac::segment(
                            format!("usage-scope-{id}"),
                            scope_label(scope),
                            p.into(),
                            active_scope == scope,
                        )
                        .disabled(disabled)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.scope = scope;
                            page.load(cx);
                        })),
                    )
            }),
        );
        let filters = div()
            .flex_none()
            .px(px(24.))
            .pb(px(9.))
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(8.))
            .child(scopes)
            .child(div().flex_1())
            .children(
                [
                    (
                        Picker::Agent,
                        "usage-filter-agent",
                        localized(zh, "智能体", "Agent"),
                    ),
                    (
                        Picker::Model,
                        "usage-filter-model",
                        localized(zh, "模型", "Model"),
                    ),
                ]
                .into_iter()
                .map(|(picker, id, label)| {
                    mac::button(id, label, p.into(), mac::ButtonKind::Default)
                        .child(icon("chevron-down", 12., p.muted))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.range_open = false;
                            page.open_picker(picker, cx);
                        }))
                }),
            )
            .child(
                mac::button(
                    "usage-range-picker",
                    range_label(self.range, zh),
                    p.into(),
                    mac::ButtonKind::Default,
                )
                .child(icon("chevron-down", 12., p.muted))
                .on_click(cx.listener(|page, _, _, cx| {
                    page.picker = None;
                    page.range_open = !page.range_open;
                    cx.notify();
                })),
            );
        let range_menu = self.range_open.then(|| {
            mac::menu(p.into())
                .id("usage-range-menu")
                .w(px(160.))
                .children(
                    ["today", "7d", "30d", "90d", "year", "custom"]
                        .into_iter()
                        .map(|range| {
                            mac::segment(
                                format!("usage-range-{range}"),
                                range_label(range, zh),
                                p.into(),
                                self.range == range,
                            )
                            .on_click(cx.listener(
                                move |page, _, _, cx| {
                                    page.range = range;
                                    page.range_open = false;
                                    page.custom_error = None;
                                    if range == "custom" {
                                        cx.notify();
                                    } else {
                                        page.load(cx);
                                    }
                                },
                            ))
                        }),
                )
        });
        let shortcuts = self.render_shortcuts(zh, cx);
        let custom_range = (self.range == "custom").then(|| {
            div()
                .flex_none()
                .px(px(24.))
                .pb(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div().w(px(126.)).child(
                        mac::field(p.into()).child(
                            Input::new(&self.custom_from)
                                .accessibility_id("usage-custom-from")
                                .appearance(false)
                                .text_size(px(12.)),
                        ),
                    ),
                )
                .child(div().text_color(p.muted).child("–"))
                .child(
                    div().w(px(126.)).child(
                        mac::field(p.into()).child(
                            Input::new(&self.custom_to)
                                .accessibility_id("usage-custom-to")
                                .appearance(false)
                                .text_size(px(12.)),
                        ),
                    ),
                )
                .child(
                    mac::button(
                        "usage-custom-apply",
                        if zh { "应用" } else { "Apply" },
                        p.into(),
                        mac::ButtonKind::Default,
                    )
                    .on_click(cx.listener(move |page, _, _, cx| {
                        let from =
                            NaiveDate::parse_from_str(&page.custom_from.read(cx).value(), "%F");
                        let to = NaiveDate::parse_from_str(&page.custom_to.read(cx).value(), "%F");
                        if let Some(range) = from
                            .ok()
                            .zip(to.ok())
                            .and_then(|(from, to)| inclusive_days(from, to))
                        {
                            page.custom_range = Some(range);
                            page.custom_error = None;
                            page.load(cx);
                        } else {
                            page.custom_error = Some(
                                if zh {
                                    "请输入有效的开始和结束日期"
                                } else {
                                    "Enter a valid start and end date"
                                }
                                .into(),
                            );
                            cx.notify();
                        }
                    })),
                )
                .when_some(self.custom_error.clone(), |row, message| {
                    row.child(div().text_size(px(11.)).text_color(p.danger).child(message))
                })
        });
        let metrics = div()
            .flex()
            .flex_wrap()
            .gap(px(10.))
            .child(self.metric(
                if zh { "总成本" } else { "Total cost" },
                money(total_cost),
                if zh {
                    "已知模型价格"
                } else {
                    "Known model prices"
                },
            ))
            .child(self.metric(
                if zh { "请求数" } else { "Requests" },
                Self::fmt(requests),
                "",
            ))
            .child(self.metric("Tokens", Self::fmt(tokens), ""))
            .child(self.metric(
                if zh {
                    "缓存命中率"
                } else {
                    "Cache hit rate"
                },
                hit,
                "",
            ))
            .child(
                mac::button(
                    "usage-more-metrics",
                    localized(zh, "更多指标", "More metrics"),
                    p.into(),
                    mac::ButtonKind::Ghost,
                )
                .child(icon(
                    if self.more_metrics {
                        "chevron-up"
                    } else {
                        "chevron-down"
                    },
                    12.,
                    p.muted,
                ))
                .on_click(cx.listener(|page, _, _, cx| {
                    page.more_metrics = !page.more_metrics;
                    cx.notify();
                })),
            );
        let extras = self.more_metrics.then(|| {
            let tokens = &self.summary["tokens"];
            let write_parts = ["cacheWrite5m", "cacheWrite1h", "cacheWriteUnknown"]
                .into_iter()
                .filter_map(|bucket| tokens[bucket].as_i64())
                .collect::<Vec<_>>();
            let writes = (!write_parts.is_empty()).then(|| write_parts.iter().sum());
            div().flex().flex_wrap().gap(px(8.)).children(
                [
                    (
                        localized(zh, "输出速度", "Output speed"),
                        speed(&self.summary["outputSpeed"]),
                    ),
                    (
                        localized(zh, "会话数", "Sessions"),
                        Self::fmt(self.summary["sessions"].as_i64()),
                    ),
                    (
                        localized(zh, "新增输入", "Fresh input"),
                        Self::fmt(tokens["input"].as_i64()),
                    ),
                    (
                        localized(zh, "输出", "Output"),
                        Self::fmt(tokens["output"].as_i64()),
                    ),
                    (
                        localized(zh, "缓存读取", "Cache reads"),
                        Self::fmt(tokens["cacheRead"].as_i64()),
                    ),
                    (localized(zh, "缓存写入", "Cache writes"), Self::fmt(writes)),
                ]
                .into_iter()
                .map(|(key, value)| {
                    mac::group(p.into())
                        .flex_none()
                        .px(px(10.))
                        .py(px(6.))
                        .child(div().text_color(p.muted).text_size(px(11.)).child(key))
                        .child(div().font_family(crate::MONO_FONT).child(value))
                }),
            )
        });
        let sources_dialog = self.sources_open.then(|| {
            let providers = self.sources["providers"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let label = localized(zh, "数据来源", "Data sources");
            mac::dialog("usage-sources-sheet", label, p.into())
                .w(px(620.))
                .max_w_full()
                .max_h(px(560.))
                .child(
                    mac::dialog_header().child(label).child(
                        mac::icon_button(
                            "usage-sources-close",
                            localized(zh, "关闭", "Close"),
                            p.into(),
                            icon("x", 15., p.text),
                        )
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.sources_open = false;
                            cx.notify();
                        })),
                    ),
                )
                .child(
                    mac::dialog_body().child(
                        div()
                            .id("usage-source-list")
                            .max_h(px(480.))
                            .overflow_y_scroll()
                            .children(
                                providers
                                    .iter()
                                    .map(|source| self.render_source(source, zh, cx)),
                            ),
                    ),
                )
        });
        let heatmap = self.render_heatmap(zh, cx);
        let tabs = mac::segment_track(p.into())
            .child(self.tab_button(
                "usage-tab-requests",
                if zh { "请求日志" } else { "Requests" },
                self.tab == Tab::Requests,
                Tab::Requests,
                cx,
            ))
            .child(self.tab_button(
                "usage-tab-agents",
                if zh { "智能体" } else { "Agents" },
                self.tab == Tab::Agents,
                Tab::Agents,
                cx,
            ))
            .child(self.tab_button(
                "usage-tab-models",
                if zh { "模型" } else { "Models" },
                self.tab == Tab::Models,
                Tab::Models,
                cx,
            ))
            .child(self.tab_button(
                "usage-tab-sessions",
                if zh { "会话" } else { "Sessions" },
                self.tab == Tab::Sessions,
                Tab::Sessions,
                cx,
            ));
        let content = div()
            .id("usage-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(24.))
            .pb(px(24.))
            .gap(px(18.))
            .flex()
            .flex_col()
            .child(metrics)
            .when_some(extras, |content, extras| content.child(extras))
            .child(heatmap)
            .child(self.render_trend(zh, cx))
            .child(
                mac::group(p.into())
                    .flex_none()
                    .p(px(12.))
                    .gap(px(6.))
                    .child(tabs)
                    .child(
                        div()
                            .id("usage-table")
                            .w_full()
                            .min_w_0()
                            .overflow_x_scroll()
                            .track_scroll(&self.table_scroll)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w(px(904.))
                                    .child(self.table_header(zh))
                                    .child(mac::separator(p.into()))
                                    .children(body),
                            ),
                    )
                    .when(self.tab == Tab::Requests, |card| {
                        card.child(self.paging(zh, cx))
                    }),
            )
            .when(self.issue.is_some(), |view| {
                view.child(
                    mac::group(p.into())
                        .p(px(12.))
                        .gap(px(7.))
                        .child(div().text_color(p.danger).child(localized(
                            zh,
                            "无法读取用量，请重试同步。",
                            "Usage could not be loaded. Try syncing again.",
                        )))
                        .child(
                            mac::button(
                                "usage-error-details",
                                localized(zh, "详情", "Details"),
                                p.into(),
                                mac::ButtonKind::Ghost,
                            )
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.show_issue = !page.show_issue;
                                cx.notify();
                            })),
                        )
                        .when(self.show_issue, |card| {
                            card.child(self.issue.clone().unwrap_or_default())
                        }),
                )
            });
        let modal = sources_dialog.or_else(|| {
            self.request_detail
                .as_ref()
                .map(|value| self.request_sheet(value, zh, cx))
        });
        div()
            .id("usage-page")
            .accessibility_id("usage-page")
            .role(Role::Group)
            .aria_label(localized(zh, "用量", "Usage"))
            .track_focus(&self.focus)
            .relative()
            .on_key_down(cx.listener(|page, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape"
                    && (page.sources_open
                        || page.request_detail.is_some()
                        || page.picker.is_some()
                        || page.range_open)
                {
                    page.sources_open = false;
                    page.request_detail = None;
                    page.picker = None;
                    page.range_open = false;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .child(header)
            .child(filters)
            .child(shortcuts)
            .when_some(custom_range, |page, picker| page.child(picker))
            .child(content)
            .when_some(
                range_menu.or_else(|| self.picker.map(|picker| self.picker_menu(picker, zh, cx))),
                |page, menu| page.child(div().absolute().top(px(104.)).right(px(24.)).child(menu)),
            )
            .when_some(modal, |page, sheet| {
                page.child(
                    mac::scrim()
                        .flex()
                        .justify_center()
                        .items_start()
                        .pt(px(68.))
                        .px(px(12.))
                        .child(mac::sheet_slide("usage-sheet-slide", sheet)),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{heatmap_calendar, inclusive_days, quota_text};
    use chrono::{Datelike, NaiveDate};
    use serde_json::json;

    #[test]
    fn heatmap_suppresses_a_two_column_opening_month() {
        let first = NaiveDate::from_ymd_opt(2026, 1, 25).unwrap();
        let last = NaiveDate::from_ymd_opt(2026, 3, 12).unwrap();
        let (monday, labels) = heatmap_calendar(first, last, true);
        assert_eq!(monday, NaiveDate::from_ymd_opt(2026, 1, 19).unwrap());
        assert_eq!(labels[0].1.month(), 2);
        let (sunday, labels) = heatmap_calendar(first, last, false);
        assert_eq!(sunday, first);
        assert_eq!(labels[0].1.month(), 2);
        let (_, labels) =
            heatmap_calendar(NaiveDate::from_ymd_opt(2026, 1, 10).unwrap(), last, true);
        assert_eq!(labels[0].1.month(), 1);
    }

    #[test]
    fn quota_uses_remaining_percentage_and_the_official_window_size() {
        let snapshot = json!({"limits":[{"primary":{"usedPercent":6.0,"windowDurationMins":300}}]});
        assert_eq!(
            quota_text(&snapshot, true).as_deref(),
            Some("5 小时剩余 94%")
        );
        assert_eq!(quota_text(&json!({"limits":[]}), false), None);
        let weekly = json!({"limits":[{"label":"Weekly limit","percent":60} ]});
        assert_eq!(quota_text(&weekly, true).as_deref(), Some("每周剩余 40%"));
    }

    #[test]
    fn one_custom_day_uses_an_exclusive_next_midnight() {
        let day = NaiveDate::from_ymd_opt(2026, 11, 29).unwrap();
        assert_eq!(
            inclusive_days(day, day),
            Some((day, day.succ_opt().unwrap()))
        );
        assert_eq!(inclusive_days(day.succ_opt().unwrap(), day), None);
    }
}
