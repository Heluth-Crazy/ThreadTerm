//! Native usage ledger page. The runtime remains the source of truth: this view
//! requests compact aggregates and a bounded request page, never local history.

use chrono::{Datelike, Duration, Local, NaiveDate, Utc};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    rc::Rc,
    sync::LazyLock,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use threadterm_client::protocol::ProviderCapability;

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

impl Metric {
    fn label(self, zh: bool) -> &'static str {
        match self {
            Self::Tokens => localized(zh, "词元", "Tokens"),
            Self::Requests => localized(zh, "请求", "Requests"),
            Self::Cost => localized(zh, "成本", "Cost"),
        }
    }

    fn axis_label(self, amount: f64) -> String {
        match self {
            Self::Cost => money(Some(amount)),
            Self::Tokens | Self::Requests => UsagePage::compact_count(Some(amount as i64)),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Picker {
    Agent,
    Model,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TrendGrain {
    Day,
    Week,
    Month,
}

impl TrendGrain {
    fn key(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
        }
    }

    fn label(self, zh: bool) -> &'static str {
        match self {
            Self::Day => localized(zh, "按日", "Day"),
            Self::Week => localized(zh, "按周", "Week"),
            Self::Month => localized(zh, "按月", "Month"),
        }
    }

    fn period(self, point: &Value) -> String {
        let start = point["start"].as_str().unwrap_or("—");
        if self == Self::Day {
            return start.to_owned();
        }
        let end = point["end"]
            .as_str()
            .and_then(|date| NaiveDate::parse_from_str(date, "%F").ok())
            .and_then(|date| date.pred_opt());
        end.map_or_else(|| start.to_owned(), |date| format!("{start} – {date}"))
    }

    /// The axis label under a bar: the month itself for 按月, the period's first day otherwise.
    fn tick(self, point: &Value) -> String {
        let start = point["start"].as_str().unwrap_or_default();
        match self {
            Self::Month => start.get(..7).unwrap_or(start).to_owned(),
            Self::Day | Self::Week => start.to_owned(),
        }
    }
}

fn localized(zh: bool, chinese: &'static str, english: &'static str) -> &'static str {
    if zh { chinese } else { english }
}

fn provider_display_name<'a>(id: &'a str, catalogue: &'a [ProviderCapability]) -> &'a str {
    catalogue
        .iter()
        .find(|provider| provider.id == id && !provider.name.trim().is_empty())
        .map(|provider| provider.name.as_str())
        .unwrap_or_else(|| crate::tiles::usage_provider_name(id))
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
    if source["found"] == false {
        return localized(zh, "未找到", "Not found");
    }
    match source["status"].as_str() {
        Some("ready") => localized(zh, "已找到", "Found"),
        Some("partial") => localized(zh, "部分记录未读取", "Some records could not be read"),
        Some("not_installed") => localized(zh, "未找到", "Not found"),
        Some("cancelled") => localized(zh, "同步已取消", "Sync cancelled"),
        Some("failed") => localized(zh, "读取出错", "Read failed"),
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

/// The runtime's cost: each request's reported cost, else its API-equivalent estimate. It is null
/// while prices are recalculated; falling back to `reportedUsd` then showed only the few tools
/// that report a cost ($250 of about $15,000 on 11-30).
fn cost(value: &Value) -> Option<f64> {
    value["apiEquivalentUsd"].as_f64()
}

/// The cost card's second line: repricing, or how much of the range has no price.
fn cost_detail(summary: &Value, zh: bool) -> String {
    if summary["pricingPending"] == true {
        return localized(zh, "价格更新中…", "Updating prices…").into();
    }
    let priced = summary["cost"]["pricedTokens"].as_f64().unwrap_or(0.);
    let unpriced = summary["cost"]["unpricedTokens"].as_f64().unwrap_or(0.);
    let share = if priced + unpriced > 0. {
        unpriced / (priced + unpriced)
    } else {
        0.
    };
    if share <= 0. {
        return localized(zh, "按 API 价格估算", "API-equivalent").into();
    }
    let percent = if share < 0.01 {
        "<1%".to_owned()
    } else {
        format!("{:.0}%", share * 100.)
    };
    if zh {
        format!("按 API 价格估算 · {percent} 词元无价格")
    } else {
        format!("API-equivalent · {percent} of tokens unpriced")
    }
}

fn money(value: Option<f64>) -> String {
    match value {
        Some(value) if value > 0. && value < 0.01 => "<$0.01".into(),
        Some(value) => format!("${value:.2}"),
        None => "—".into(),
    }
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
        .text_align(TextAlign::Right)
        .child(value)
}

fn display_time(value: &Value) -> String {
    local_time(value, "%m/%d %H:%M:%S")
}

fn local_time(value: &Value, format: &str) -> String {
    value
        .as_str()
        .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map_or_else(
            || "—".into(),
            |value| value.with_timezone(&Local).format(format).to_string(),
        )
}

fn source_found(source: &Value) -> bool {
    source["found"]
        .as_bool()
        .unwrap_or_else(|| matches!(source["status"].as_str(), Some("ready" | "partial")))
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

/// The probe enables this explicitly and reads the trace after the present.
/// Keep file I/O out of the interval being measured.
pub(crate) struct UsageOpenTrace {
    path: PathBuf,
    started: Instant,
    unix_ns: u128,
    events: RefCell<Vec<String>>,
    next_rpc: Cell<usize>,
    presented: Cell<bool>,
}

impl UsageOpenTrace {
    fn record(&self, event: &str, detail: impl std::fmt::Display) {
        let micros = self.started.elapsed().as_micros();
        self.events
            .borrow_mut()
            .push(format!("{}\t{micros}\t{event}\t{detail}\n", self.unix_ns));
        if self.presented.get() {
            self.flush();
        }
    }

    fn start_rpc(&self, method: &str, params: &Value) -> usize {
        let id = self.next_rpc.get();
        self.next_rpc.set(id + 1);
        let kind = match method {
            "usage.ledger.summary" if params["includeTrendRanks"] == true => "ranks",
            "usage.ledger.series" if params["stack"] == "tokens" => "heatmap",
            "usage.ledger.series" => "trend",
            _ => "-",
        };
        self.record("rpc_start", format_args!("{id}\t{method}\t{kind}"));
        id
    }

    fn flush(&self) {
        let mut events = self.events.borrow_mut();
        if !events.is_empty()
            && let Ok(mut file) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
        {
            let _ = file.write_all(events.concat().as_bytes());
            events.clear();
        }
    }
}

impl Drop for UsageOpenTrace {
    fn drop(&mut self) {
        self.flush();
    }
}

#[derive(Clone)]
struct TrendTip {
    tokens: mac::Tokens,
    date: String,
    total: String,
    series: Vec<(Hsla, String)>,
    label: String,
}

impl Render for TrendTip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        mac::tooltip(self.tokens)
            .id("mac-tooltip")
            .accessibility_id("mac-tooltip")
            .role(Role::Tooltip)
            .aria_label(self.label.clone())
            .max_w(px(360.).min((window.viewport_size().width - px(12.)).max(px(1.))))
            .flex()
            .flex_col()
            .whitespace_normal()
            .child(self.date.clone())
            .child(self.total.clone())
            .children(self.series.iter().map(|(color, label)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(mac::chart_swatch(*color))
                    .child(div().min_w_0().child(label.clone()))
            }))
    }
}

pub struct UsagePage {
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    pub p: Palette,
    focus: FocusHandle,
    scroll: ScrollHandle,
    sources_scroll: ScrollHandle,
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
    trend_ranks: Option<Value>,
    has_history: Option<bool>,
    heatmap: Value,
    sources: Value,
    requests: Value,
    request_cursors: Vec<String>,
    request_loading: bool,
    initial_details_pending: bool,
    request_detail: Option<Value>,
    quotas: Value,
    loading: bool,
    refreshing: bool,
    scan_id: Option<String>,
    scan_notice: Option<Value>,
    source_buttons: [FocusHandle; 2],
    source_opener: Option<FocusHandle>,
    /// The row that opened the request detail: focus returns to it when the sheet closes (standard §6).
    request_opener: Option<FocusHandle>,
    selected_source: Option<String>,
    generation: u64,
    custom_error: Option<String>,
    heat_metric: Metric,
    more_metrics: bool,
    trend_stack: &'static str,
    trend_grain: TrendGrain,
    picker: Option<Picker>,
    range_open: bool,
    filter_anchor: Option<(Bounds<Pixels>, FocusHandle)>,
    filter_focus: [FocusHandle; 3],
    filter_menu_focus: FocusHandle,
    picker_items: Value,
    table_scroll: ScrollHandle,
    issue: Option<String>,
    show_issue: bool,
    open_trace: Option<Rc<UsageOpenTrace>>,
    _subscriptions: Vec<Subscription>,
}

impl UsagePage {
    pub(crate) fn trace_open() -> Option<Rc<UsageOpenTrace>> {
        let path = std::env::var_os("THREADTERM_QA_USAGE_OPEN_TRACE")?;
        let trace = Rc::new(UsageOpenTrace {
            path: path.into(),
            started: Instant::now(),
            unix_ns: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_nanos(),
            events: RefCell::new(Vec::new()),
            next_rpc: Cell::new(0),
            presented: Cell::new(false),
        });
        trace.record("command", "open Usage");
        Some(trace)
    }

    pub fn new(
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        p: Palette,
        project_id: Option<String>,
        open_trace: Option<Rc<UsageOpenTrace>>,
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
                    if page.has_history != Some(true) {
                        page.load_history(cx);
                    }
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
            sources_scroll: ScrollHandle::new(),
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
            trend_ranks: None,
            has_history: None,
            heatmap: Value::Null,
            sources: Value::Null,
            requests: Value::Null,
            request_cursors: Vec::new(),
            request_loading: false,
            initial_details_pending: true,
            request_detail: None,
            quotas: Value::Null,
            loading: true,
            refreshing: false,
            scan_id: None,
            scan_notice: None,
            source_buttons: std::array::from_fn(|_| cx.focus_handle()),
            source_opener: None,
            request_opener: None,
            selected_source: None,
            generation: 0,
            custom_error: None,
            heat_metric: Metric::Tokens,
            more_metrics: false,
            trend_stack: "provider",
            trend_grain: TrendGrain::Day,
            picker: None,
            range_open: false,
            filter_anchor: None,
            filter_focus: std::array::from_fn(|_| cx.focus_handle()),
            filter_menu_focus: cx.focus_handle(),
            picker_items: Value::Null,
            table_scroll: ScrollHandle::new(),
            issue: None,
            show_issue: false,
            open_trace,
            _subscriptions: subscriptions,
        };
        page.load(cx);
        page.load_history(cx);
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
        let trace = self.open_trace.clone().map(|trace| {
            let id = trace.start_rpc(method, &params);
            (trace, id)
        });
        let request = self.store.read(cx).request(method, params);
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = request.await;
            if let Some((trace, id)) = &trace {
                let status = if result.is_ok() { "ok" } else { "error" };
                trace.record("rpc_reply", format_args!("{id}\t{status}"));
            }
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
                if let Some((trace, id)) = &trace {
                    trace.record("rpc_applied", id);
                }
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
        self.series = Value::Null;
        self.breakdowns.clear();
        self.picker = None;
        self.range_open = false;
        self.filter_anchor = None;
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
            } else if p.trend_grain == TrendGrain::Week && week != p.week_start(zh) {
                p.load_trend(cx);
            }
        });
        self.load_trend(cx);
        self.request("usage.ledger.sources", json!({}), cx, |page, value, _| {
            if value["scan"]["state"] == "running" {
                page.refreshing = true;
                page.scan_id = value["scan"]["scanId"].as_str().map(str::to_owned);
            }
            page.sources = value;
        });
        if !self.initial_details_pending {
            self.load_details(filters, cx);
        }
        cx.notify();
    }

    fn load_details(&mut self, filters: Value, cx: &mut Context<Self>) {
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
        self.load_active_table(filters, cx);
    }

    fn finish_initial_load(&self, cx: &mut Context<Self>) {
        if !self.initial_details_pending || self.loading || self.has_history == Some(false) {
            return;
        }
        let has_trend = self.series["points"].is_array();
        if !has_trend && self.issue.is_none() {
            return;
        }
        if has_trend && let Some(trace) = &self.open_trace {
            trace.record("render_ready", "cards and trend");
        }
        // GPUI presents the drawn scene before draining deferred app effects.
        let page = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = page.update(cx, |page, cx| {
                if !page.initial_details_pending {
                    return;
                }
                if has_trend && let Some(trace) = &page.open_trace {
                    trace.presented.set(true);
                    trace.record("presented", "first cards and trend frame");
                }
                page.initial_details_pending = false;
                let (_, outside) = page.labels(cx);
                page.load_details(page.filters(outside, cx), cx);
                page.open_trace.take();
            });
        });
    }

    fn load_history(&mut self, cx: &mut Context<Self>) {
        let (_, outside) = self.labels(cx);
        let method = "usage.ledger.summary";
        let params = json!({"filters":self.filters(outside, cx), "includeTrendRanks":true});
        let trace = self.open_trace.clone().map(|trace| {
            let id = trace.start_rpc(method, &params);
            (trace, id)
        });
        let request = self.store.read(cx).request(method, params);
        cx.spawn(async move |this, cx| {
            let result = request.await;
            if let Some((trace, id)) = &trace {
                let status = if result.is_ok() { "ok" } else { "error" };
                trace.record("rpc_reply", format_args!("{id}\t{status}"));
            }
            let _ = this.update(cx, |page, cx| {
                match result {
                    Ok(value) => {
                        page.has_history = value["trendRanks"]["hasFacts"].as_bool();
                        page.trend_ranks = Some(value["trendRanks"].clone());
                    }
                    Err(error) => {
                        page.issue = Some(error.to_string());
                        page.trend_ranks = Some(Value::Null);
                    }
                }
                page.load_trend(cx);
                if let Some((trace, id)) = &trace {
                    trace.record("rpc_applied", id);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn trend_keys(&self) -> Vec<&str> {
        let mut keys = self.trend_ranks.as_ref().unwrap_or(&Value::Null)[self.trend_stack]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(7)
            .collect::<Vec<_>>();
        let selected = if self.trend_stack == "provider" {
            &self.provider
        } else {
            &self.model
        };
        if let Some(key) = selected.as_deref()
            && !keys.contains(&key)
        {
            keys = vec![key];
        }
        keys
    }

    fn load_trend(&mut self, cx: &mut Context<Self>) {
        if self.trend_ranks.is_none() {
            return;
        }
        let (zh, outside) = self.labels(cx);
        let filters = self.filters(outside, cx);
        let grain = self.trend_grain;
        let granularity = grain.key();
        let week = self.week_start(zh);
        let stack = self.trend_stack;
        let params = json!({"filters":filters,"granularity":granularity,"stack":stack,
            "weekStart":week,"rankedKeys":self.trend_keys()});
        self.series = Value::Null;
        self.request("usage.ledger.series", params, cx, move |page, value, _| {
            if page.trend_stack == stack
                && page.trend_grain == grain
                && (grain != TrendGrain::Week || page.week_start(zh) == week)
            {
                page.series = value;
            }
        });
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

    fn close_filter_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.range_open = false;
        if let Some((_, trigger)) = self.filter_anchor.take() {
            trigger.focus(window, cx);
        }
        cx.notify();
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

    fn compact_count(amount: Option<i64>) -> String {
        match amount {
            Some(n @ 10_000..=999_499) => format!("{:.0}K", n as f64 / 1e3),
            Some(999_500..=999_999) => "1.0M".into(),
            _ => Self::fmt(amount),
        }
    }
    fn metric(&self, title: &str, value: String, detail: &str) -> Div {
        mac::group(self.p.into())
            .flex_1()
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
            .when(!detail.is_empty(), |card| {
                card.child(
                    div()
                        .text_size(px(12.))
                        .text_color(self.p.muted)
                        .child(detail.to_owned()),
                )
            })
    }
    fn metric_row(cards: [Div; 4]) -> Div {
        let [first, second, third, fourth] = cards;
        div()
            .flex()
            .flex_wrap()
            .gap(px(10.))
            .children([[first, second], [third, fourth]].map(|pair| {
                div()
                    .flex()
                    .flex_basis(px(310.))
                    .flex_grow_1()
                    .min_w_0()
                    .gap(px(10.))
                    .children(pair)
            }))
    }
    fn provider_name<'a>(&self, id: &'a str, cx: &'a App) -> &'a str {
        provider_display_name(id, &self.store.read(cx).providers)
    }

    fn sync_notice(&self, zh: bool, cx: &App) -> String {
        let prefix = localized(zh, "会话记录", "Session records");
        if self.refreshing {
            let notice = self.scan_notice.as_ref().unwrap_or(&Value::Null);
            let provider = notice["provider"]
                .as_str()
                .map(|id| self.provider_name(id, cx))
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
        let latest = if let Some(last_completed) = self.sources.get("lastCompletedSync") {
            last_completed
                .as_str()
                .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
        } else {
            self.sources["providers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|source| source["lastRead"].as_str())
                .filter_map(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
                .max()
        };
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
        format!("{prefix} · {}", localized(zh, "尚未同步", "Never synced"))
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
                                        .child(self.provider_name(provider, cx).to_owned()),
                                ),
                        )
                        .child(
                            div()
                                .id("request-model-label")
                                .flex_1()
                                .min_w(px(130.))
                                .truncate()
                                .font_family(crate::MONO_FONT)
                                .tooltip(move |_, cx| mac::tip(tip.clone(), p.into(), cx))
                                .child(model),
                        )
                        .child(number_cell(Self::fmt(value["freshInput"].as_i64()), 84.))
                        .child(number_cell(Self::fmt(value["output"].as_i64()), 72.))
                        .child(number_cell(Self::fmt(value["cacheRead"].as_i64()), 84.))
                        .child(number_cell(request_money(value["costUsd"].as_f64()), 86.))
                        .child(number_cell(speed(&value["speed"]), 100.));
                    Self::activate_row(row, cx, move |page, window, cx| {
                        page.request_opener = window.focused(cx);
                        page.request_detail = Some(detail.clone());
                        cx.notify()
                    })
                    .into_any_element()
                }
                Tab::Agents | Tab::Models => {
                    let agent = self.tab == Tab::Agents;
                    let key = value["key"].as_str().unwrap_or_default().to_owned();
                    let title = if agent {
                        self.provider_name(&key, cx).to_owned()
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
                                .when(!agent, |label| label.font_family(crate::MONO_FONT))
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
        let tokens = Metric::Tokens.label(zh).to_owned();
        let cost = label("成本", "Cost");
        let p = self.p;
        // Most rows show — here: Codex and Claude Code logs carry no generation time (owner 11-30 asked why).
        let speed = |width: f32| {
            let tip = localized(
                zh,
                "按工具日志里的生成耗时计算。Codex 和 Claude Code 的日志不记录生成耗时，显示为 —。",
                "From the generation time in each tool's log. Codex and Claude Code logs do not record it, so they show —.",
            );
            div()
                .id(SharedString::from(format!("usage-speed-header-{width}")))
                .flex_none()
                .child(number_cell(label("速度", "Speed"), width))
                .tooltip(move |_, cx| mac::tip(tip, p.into(), cx))
        };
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
                .child(speed(100.)),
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
                .child(speed(108.)),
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
            [TrendGrain::Day, TrendGrain::Week, TrendGrain::Month]
            .into_iter()
            .map(|grain| {
                mac::segment(
                    format!("usage-trend-{}", grain.key()),
                    grain.label(zh),
                    p.into(),
                    self.trend_grain == grain,
                )
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.trend_grain = grain;
                    page.load_trend(cx);
                    cx.notify();
                }))
            }),
        );
        let metric = self.heat_metric;
        let numeric = |amount: Option<f64>| match metric {
            Metric::Cost => money(amount),
            _ => Self::fmt(amount.map(|value| value as i64)),
        };
        let metric_name = metric.label(zh);
        let shades = p.usage_trend();
        let keys = self.trend_keys();
        let mut labels = keys
            .iter()
            .map(|key| {
                if self.trend_stack == "provider" {
                    self.provider_name(key, cx).to_owned()
                } else if key.is_empty() {
                    localized(zh, "未知模型", "Unknown model").to_owned()
                } else {
                    (*key).to_owned()
                }
            })
            .collect::<Vec<_>>();
        labels.resize(7, String::new());
        labels.push(localized(zh, "其他", "Other").into());
        let mut visible = [false; 8];
        let bars = points
            .iter()
            .map(|point| {
                let mut slots = [0.; 8];
                for value in point["values"].as_array().into_iter().flatten() {
                    let key = value["key"].as_str().unwrap_or_default();
                    let slot = keys.iter().position(|ranked| *ranked == key).unwrap_or(7);
                    let amount = match metric {
                        Metric::Tokens => value["tokens"].as_f64(),
                        Metric::Requests => value["requests"].as_f64(),
                        Metric::Cost => value["costUsd"].as_f64(),
                    };
                    if let Some(amount) = amount.filter(|amount| *amount > 0.) {
                        slots[slot] += amount;
                        visible[slot] = true;
                    }
                }
                slots
            })
            .collect::<Vec<_>>();
        let peak = bars
            .iter()
            .map(|segments| segments.iter().sum::<f64>())
            .fold(0., f64::max);
        let empty = !points
            .iter()
            .any(|point| point["requests"].as_i64().unwrap_or(0) > 0);
        let card = mac::group(p.into())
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
            );
        if empty {
            return card.child(
                div()
                    .id("usage-trend-empty")
                    .h(px(113.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(p.muted)
                    .child(if self.series.is_null() && self.issue.is_none() {
                        localized(zh, "正在加载用量…", "Loading usage…")
                    } else {
                        localized(zh, "此范围没有用量", "No usage in this range")
                    }),
            );
        }

        const PLOT_HEIGHT: f64 = 96.;
        const TREND_BAR_MAX_WIDTH: f32 = 40.;
        let chart =
            div()
                .relative()
                .flex()
                .items_end()
                .gap(px(2.))
                .h(px(PLOT_HEIGHT as f32))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(relative(0.5))
                        .h(px(1.))
                        .bg(mac::Tokens::from(p).hairline()),
                )
                .children(bars.iter().enumerate().map(|(index, slots)| {
                    let point = &points[index];
                    let date = self.trend_grain.period(point);
                    let total = if metric == Metric::Cost && cost(&point["cost"]).is_none() {
                        None
                    } else {
                        Some(slots.iter().sum())
                    };
                    let mut segments = slots
                        .iter()
                        .copied()
                        .enumerate()
                        .filter(|(_, value)| *value > 0.)
                        .collect::<Vec<_>>();
                    let mut ordered = segments.clone();
                    ordered.sort_by(|left, right| right.1.total_cmp(&left.1));
                    let total_label = format!(
                        "{} · {} {metric_name}",
                        localized(zh, "合计", "Total"),
                        numeric(total)
                    );
                    let mut label = format!("{date}\n{total_label}");
                    let series = ordered
                        .into_iter()
                        .map(|(slot, amount)| {
                            let line = format!("{} {}", labels[slot], numeric(Some(amount)));
                            label.push('\n');
                            label.push_str(&line);
                            (shades[slot], line)
                        })
                        .collect();
                    let tip = TrendTip {
                        tokens: p.into(),
                        date,
                        total: total_label,
                        series,
                        label,
                    };
                    let count = segments.len() as f64;
                    let gaps = segments.len().saturating_sub(1) as f64;
                    let total = total.unwrap_or(0.);
                    let proportional =
                        (PLOT_HEIGHT * total / peak.max(f64::MIN_POSITIVE) - gaps - count).max(0.);
                    segments.reverse();
                    // The slot is the hover target; the bar inside keeps a readable width when a
                    // range has only a few periods (按月 over 30 days draws two).
                    div()
                        .id(("usage-trend-bar", index))
                        .accessibility_id(format!("usage-trend-bar-{index}"))
                        .role(Role::Group)
                        .aria_label(tip.label.clone())
                        .flex()
                        .justify_center()
                        .items_end()
                        .flex_1()
                        .min_w(px(1.))
                        .h_full()
                        .tooltip(move |_, cx| cx.new(|_| tip.clone()).into())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .justify_end()
                                .w_full()
                                .max_w(px(TREND_BAR_MAX_WIDTH))
                                .h_full()
                                .gap(px(1.))
                                .children(segments.into_iter().enumerate().map(
                                    |(index, (slot, amount))| {
                                        div()
                                            .flex_none()
                                            .w_full()
                                            .h(px((1. + proportional * amount / total) as f32))
                                            .bg(shades[slot])
                                            .when(index == 0, |top| {
                                                top.rounded_t(px(mac::radius::CHART_BAR))
                                            })
                                    },
                                )),
                        )
                }));
        let last = points.len() - 1;
        let tick_count = points.len().min(6);
        let grain = self.trend_grain;
        // Few periods: one label centred under each bar. Many: six labels spread along the axis.
        let ticks = if points.len() <= 6 {
            div()
                .flex()
                .gap(px(2.))
                .text_size(px(10.))
                .text_color(p.muted)
                .children(points.iter().map(|point| {
                    div()
                        .flex_1()
                        .min_w(px(1.))
                        .flex()
                        .justify_center()
                        .child(grain.tick(point))
                }))
        } else {
            div()
                .flex()
                .justify_between()
                .text_size(px(10.))
                .text_color(p.muted)
                .children((0..tick_count).map(|tick| {
                    let index = (tick * last + (tick_count - 1) / 2) / (tick_count - 1).max(1);
                    grain.tick(&points[index])
                }))
        };
        let axis_label = metric.axis_label(peak);
        card.child(
            div().id("usage-trend-plot").overflow_x_scroll().child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .min_w(px((points.len() as f32 * 3. - 2.).max(330.)))
                    .child(
                        div()
                            .id("usage-trend-axis-max")
                            .accessibility_id("usage-trend-axis-max")
                            .role(Role::Label)
                            .aria_label(axis_label.clone())
                            .text_size(px(10.))
                            .text_color(p.muted)
                            .child(axis_label),
                    )
                    .child(chart)
                    .child(ticks),
            ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .text_size(px(11.))
                .text_color(p.muted)
                .children(
                    labels
                        .into_iter()
                        .enumerate()
                        .filter(|(slot, _)| visible[*slot])
                        .map(|(index, label)| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(div().size(px(6.)).bg(shades[index]))
                                .child(label)
                        }),
                ),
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
        let legend_side = px(9.);
        let label_width = px(if zh { 26. } else { 30. });
        let week_gap = px(3.);
        const WEEKS: usize = 53;
        let weeks = WEEKS as f32;
        let chart_minimum = label_width + (legend_side + week_gap) * weeks;
        let cell = || div().w_full().aspect_ratio(1.);
        let columns = (0..WEEKS).map(|column| {
            let mut cells = div()
                .relative()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(week_gap)
                .pt(px(17.));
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
                let tip = format!("{label} · {} {formatted}", self.heat_metric.label(zh));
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
                    metric.label(zh),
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
        let grid = div().w_full().min_w(chart_minimum).flex().items_stretch();
        let grid = if self.heatmap.is_null() {
            // Reserve the weekday and column gaps, then the height of seven square cells.
            grid.child(div().flex_none().w(label_width + week_gap * weeks))
                .child(
                    div()
                        .flex_1()
                        .pt(px(17.) + week_gap * 6.)
                        .child(div().w_full().aspect_ratio(weeks / 7.)),
                )
        } else {
            let months = labels.into_iter().map(|(column, date)| {
                let month = if zh {
                    format!("{}月", date.month())
                } else {
                    date.format("%b").to_string()
                };
                // Each label starts at its week. Only the spacer shrinks if the label needs
                // the remaining space, so the label's right edge stops at the grid edge.
                let fraction = column as f32 / weeks;
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .flex()
                    .child(
                        div()
                            .w(relative(fraction))
                            .min_w_0()
                            .ml(week_gap * fraction)
                            .flex_shrink(1.),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.))
                            .text_color(p.muted)
                            .whitespace_nowrap()
                            .child(month),
                    )
            });
            grid.min_w(chart_minimum - label_width - week_gap).child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap(week_gap)
                    .children(columns)
                    .children(months),
            )
        };
        let scroller = div()
            .id("usage-heatmap")
            .w_full()
            .min_w_0()
            .overflow_x_scroll()
            .child(grid);
        // The weekday labels sit outside the scroller, so reading the latest weeks keeps 周一…周日 in view.
        let heat = if self.heatmap.is_null() {
            scroller.into_any_element()
        } else {
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_stretch()
                .gap(week_gap)
                .child(weekdays)
                .child(scroller.flex_1())
                .into_any_element()
        };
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
            .child(heat)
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
            .id("usage-tool-row")
            .accessibility_id("usage-tool-row")
            .role(Role::Group)
            .aria_label(localized(zh, "用量工具", "Usage tools"))
            .flex_wrap()
            .gap(px(2.))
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
                let name = self.provider_name(provider, cx).to_owned();
                let key = provider.to_owned();
                mac::icon_button(
                    format!("usage-tool-{provider}"),
                    name,
                    p.into(),
                    tile(provider, 18., &p),
                )
                // Segment height inside the track, so the row stays 28 px.
                .size(px(24.))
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
            .map(|id| self.provider_name(id, cx))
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
                        self.provider_name(key, cx)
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
            .accessibility_id("usage-picker-menu")
            .role(Role::ListBox)
            .aria_label(match picker {
                Picker::Agent => localized(zh, "智能体", "Agent"),
                Picker::Model => localized(zh, "模型", "Model"),
            })
            .w(px(265.))
            .max_h(px(320.))
            .overflow_y_scroll()
            .children(items.enumerate().map(|(index, (label, key))| {
                let content = div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when_some(key.as_deref().filter(|_| picker == Picker::Agent), |row, id| {
                        row.child(tile(id, 16., &p))
                    })
                    .child(div().min_w_0().truncate().child(label.clone()));
                mac::menu_choice_with_content(
                    format!("usage-picker-item-{index}"),
                    label,
                    p.into(),
                    selected == key.as_ref(),
                    false,
                    content,
                )
                .role(Role::ListBoxOption)
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.close_filter_menu(window, cx);
                    page.apply_picker(picker, key.clone(), cx);
                }))
            }))
    }

    fn render_source(&self, source: &Value, zh: bool, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let id = source["provider"].as_str().unwrap_or("unknown").to_owned();
        let selected = self.selected_source.as_deref() == Some(id.as_str());
        let available = source_found(source);
        let key = id.clone();
        let state = source_state(source, zh);
        let path = crate::shell::menus::display_path(source["root"].as_str().unwrap_or_default());
        let tip = path.clone();
        let name = self.provider_name(&id, cx).to_owned();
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
            .aria_label(format!("{name} · {state}"))
            .h(px(44.))
            .text_color(if available { p.text } else { p.muted })
            .child(
                div()
                    .opacity(if available { 1. } else { 0.65 })
                    .child(tile(&id, 20., &p)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(name)
                    .child(
                        div()
                            .id("source-path")
                            .min_w_0()
                            .whitespace_nowrap()
                            .text_ellipsis_middle()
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
                            .child(problem_label(kind, zh))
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
        let model_tip = model.clone();
        let timing = &value["speed"];
        let reason = if timing["excludedReason"] == "above_10000_tokens_per_second" {
            Some(localized(zh, "超过 10,000 tok/s", "Over 10,000 tok/s"))
        } else if timing["tokensPerSecond"].is_null() {
            Some(localized(
                zh,
                "这个工具的日志没有记录生成耗时",
                "The tool's log has no generation time",
            ))
        } else {
            None
        };
        let date = local_time(&value["time"], "%Y-%m-%d %H:%M:%S");
        let session = if let Some(id) = value["threadtermSessionId"].as_str() {
            let target = id.to_owned();
            let title = self
                .store
                .read(cx)
                .sessions
                .iter()
                .find(|session| session.id == id)
                .map(|session| session.title.clone())
                .or_else(|| value["sessionTitle"].as_str().map(str::to_owned))
                .unwrap_or_else(|| "ThreadTerm".into());
            mac::button("usage-detail-session", "", p.into(), mac::ButtonKind::Ghost)
                .accessibility_label(title.clone())
                .role(Role::Link)
                .max_w_full()
                .px(px(4.))
                // A link (standard §3): muted, text colour and underline under the pointer.
                .text_color(p.muted)
                .hover(move |s| s.text_color(p.text).underline())
                .child(div().min_w_0().truncate().child(title.clone()))
                .tooltip(move |_, cx| mac::tip(title.clone(), p.into(), cx))
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.request_detail = None;
                    let _ = page.shell.update(cx, |shell, cx| {
                        shell.open_session(target.clone(), window, cx)
                    });
                    cx.notify();
                }))
                .into_any_element()
        } else {
            div()
                .child(if value["scope"] == "threadterm" {
                    "ThreadTerm"
                } else {
                    localized(zh, "外部", "Outside")
                })
                .into_any_element()
        };
        let detail_row = |label, value: AnyElement| {
            mac::group_row()
                .min_h(px(28.))
                .px_0()
                .py_0()
                .child(
                    div()
                        .flex_none()
                        .w(px(92.))
                        .text_color(p.muted)
                        .child(label),
                )
                .child(div().min_w_0().flex_1().flex().justify_end().child(value))
        };
        let rows = [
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
        ];
        mac::dialog("usage-request-detail", label, p.into())
            .w(px(430.))
            .max_w_full()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                mac::dialog_header().child(label).child(
                    mac::icon_button(
                        "usage-detail-close",
                        localized(zh, "关闭", "Close"),
                        p.into(),
                        icon("x", 15., p.text),
                    )
                    .on_click(cx.listener(|page, _, window, cx| page.close_request_detail(window, cx))),
                ),
            )
            .child(
                mac::dialog_body()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.))
                            .child(tile(provider, 22., &p))
                            .child(self.provider_name(provider, cx).to_owned())
                            .child(
                                div()
                                    .id("usage-detail-model")
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(crate::MONO_FONT)
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .tooltip(move |_, cx| mac::tip(model_tip.clone(), p.into(), cx))
                                    .child(model),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(p.muted)
                                    .text_size(px(11.))
                                    .child(date),
                            ),
                    )
                    .child(mac::separator(p.into()).mx_0())
                    .child(detail_row(localized(zh, "会话", "Session"), session))
                    .children(
                        rows.into_iter()
                            .map(|(label, value)| detail_row(label, value.into_any_element())),
                    )
                    .child(detail_row(
                        localized(zh, "输出速度", "Output speed"),
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .py(px(3.))
                            .child(speed(timing))
                            .when_some(reason, |value, reason| {
                                value.child(
                                    div().text_size(px(11.)).text_color(p.muted).child(reason),
                                )
                            })
                            .into_any_element(),
                    )),
            )
    }

    fn sync_button(
        &self,
        id: &'static str,
        zh: bool,
        kind: mac::ButtonKind,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.p;
        let label = if self.refreshing {
            localized(zh, "取消", "Cancel")
        } else {
            localized(zh, "同步", "Sync")
        };
        mac::button(id, label, p.into(), kind)
            .flex_row_reverse()
            .when(self.refreshing, |button| {
                // The shared spinner holds still under reduced motion.
                button.child(crate::spinner("usage-sync-spinner", icon("loader-circle", 12., p.muted)))
            })
            .when(!self.refreshing, |button| {
                let ink = if kind == mac::ButtonKind::Primary {
                    p.on_accent
                } else {
                    p.muted
                };
                button.child(icon("refresh-cw", 12., ink))
            })
            .on_click(cx.listener(|page, _, _, cx| {
                if page.refreshing {
                    page.cancel_refresh(cx);
                } else {
                    page.refresh(cx);
                }
            }))
    }

    fn sources_button(
        &self,
        id: &'static str,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focus = self.source_buttons[usize::from(id == "usage-empty-sources")].clone();
        mac::button(
            id,
            localized(zh, "数据来源", "Data sources"),
            self.p.into(),
            mac::ButtonKind::Default,
        )
        .track_focus(&focus)
        .aria_expanded(self.source_opener.as_ref() == Some(&focus))
        .on_click(cx.listener(move |page, _, window, cx| {
            page.close_filter_menu(window, cx);
            page.sources_scroll = ScrollHandle::new();
            page.selected_source = None;
            page.source_opener = Some(focus.clone());
            cx.notify();
        }))
    }

    fn close_request_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_detail = None;
        self.request_opener.take().unwrap_or_else(|| self.focus.clone()).focus(window, cx);
        cx.notify();
    }

    fn close_sources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(opener) = self.source_opener.take() {
            opener.focus(window, cx);
            cx.notify();
        }
    }

    fn empty_dashboard(&self, zh: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("usage-empty")
            .accessibility_id("usage-empty")
            .role(Role::Group)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .justify_center()
            .items_center()
            .gap(px(8.))
            .child(icon("chart-column", 28., self.p.muted))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(localized(
                zh, "还没有用量记录", "No usage records yet",
            )))
            .child(div().text_color(self.p.muted).child(localized(
                zh,
                "同步会读取本机智能体的会话记录，只读，不上传",
                "Sync reads agent session records on this device without changing or uploading them.",
            )))
            .child(
                div().flex().gap(px(8.)).mt(px(5.))
                    .child(self.sync_button("usage-empty-sync", zh, mac::ButtonKind::Primary, cx))
                    .child(self.sources_button("usage-empty-sources", zh, cx)),
            )
    }

    fn sources_sheet(&self, zh: bool, height: Pixels, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.p;
        let mut providers: Vec<_> = self.sources["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .collect();
        providers.sort_by_key(|source| !source_found(source));
        let found = providers
            .iter()
            .take_while(|source| source_found(source))
            .count();
        let count = providers.len();
        let label = localized(zh, "数据来源", "Data sources");
        mac::dialog("usage-sources-sheet", label, p.into())
            .w(px(620.))
            .max_w_full()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                mac::dialog_header().child(label).child(
                    mac::icon_button(
                        "usage-sources-close",
                        localized(zh, "关闭", "Close"),
                        p.into(),
                        icon("x", 15., p.text),
                    )
                    .on_click(cx.listener(|page, _, window, cx| page.close_sources(window, cx))),
                ),
            )
            .child(
                mac::dialog_body()
                    .gap(px(8.))
                    .child(div().text_size(px(12.)).text_color(p.muted).child(if zh {
                        format!("{count} 个来源 · {found} 个已找到")
                    } else {
                        format!("{count} sources · {found} found")
                    }))
                    .child(
                        div()
                            .relative()
                            .child(
                                div()
                                    .id("usage-source-list")
                                    .accessibility_id("usage-source-list")
                                    .role(Role::List)
                                    .aria_label(label)
                                    .max_h((height - px(172.)).max(px(44.)))
                                    .pr(px(8.))
                                    .overflow_y_scroll()
                                    .track_scroll(&self.sources_scroll)
                                    .children(
                                        providers
                                            .into_iter()
                                            .map(|source| self.render_source(source, zh, cx)),
                                    ),
                            )
                            .child(mac::sheet_scrollbar(&self.sources_scroll, p.into())),
                    ),
            )
    }

    fn dashboard(&self, zh: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.p;
        let summary = if !self.loading && self.summary["requests"].as_i64().unwrap_or(0) > 0 {
            &self.summary
        } else {
            &Value::Null
        };
        let metrics = Self::metric_row([
            self.metric(
                localized(zh, "总成本", "Total cost"),
                money(cost(&summary["cost"])),
                &cost_detail(summary, zh),
            ),
            self.metric(
                localized(zh, "请求数", "Requests"),
                Self::compact_count(summary["requests"].as_i64()),
                "",
            ),
            self.metric(
                Metric::Tokens.label(zh),
                Self::compact_count(summary["tokens"]["total"].as_i64()),
                "",
            ),
            self.metric(
                localized(zh, "缓存命中率", "Cache hit rate"),
                percentage(&summary["cacheHit"]["rate"]),
                "",
            ),
        ]);
        let more = div().flex().justify_end().child(
            mac::button(
                "usage-more-metrics",
                if self.more_metrics {
                    localized(zh, "收起指标", "Show fewer metrics")
                } else {
                    localized(zh, "更多指标", "More metrics")
                },
                p.into(),
                mac::ButtonKind::Ghost,
            )
            .aria_expanded(self.more_metrics)
            .text_color(p.muted)
            .on_click(cx.listener(|page, _, _, cx| {
                page.more_metrics = !page.more_metrics;
                cx.notify();
            })),
        );
        let extras = self.more_metrics.then(|| {
            let tokens = &summary["tokens"];
            let writes = ["cacheWrite5m", "cacheWrite1h", "cacheWriteUnknown"]
                .into_iter()
                .filter_map(|bucket| tokens[bucket].as_i64())
                .reduce(|left, right| left + right);
            let split = |first, second| match (first, second) {
                (None, None) => "—".into(),
                _ => format!(
                    "{} / {}",
                    Self::compact_count(first),
                    Self::compact_count(second)
                ),
            };
            Self::metric_row([
                self.metric(
                    localized(zh, "输出速度", "Output speed"),
                    speed(&summary["outputSpeed"]),
                    "",
                ),
                self.metric(
                    localized(zh, "会话数", "Sessions"),
                    Self::fmt(summary["sessions"].as_i64()),
                    "",
                ),
                self.metric(
                    localized(zh, "新增输入 / 输出", "Fresh input / Output"),
                    split(tokens["input"].as_i64(), tokens["output"].as_i64()),
                    "",
                ),
                self.metric(
                    localized(zh, "缓存读取 / 写入", "Cache read / Write"),
                    split(tokens["cacheRead"].as_i64(), writes),
                    "",
                ),
            ])
            .id("usage-more-metrics-panel")
            .accessibility_id("usage-more-metrics-panel")
            .role(Role::Group)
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
        let body = self.render_rows(zh, cx);
        let table_empty = body.is_empty().then(|| {
            let pending = self.issue.is_none()
                && match self.tab {
                    Tab::Requests => self.request_loading,
                    Tab::Agents => !self.breakdowns.contains_key("provider"),
                    Tab::Models => !self.breakdowns.contains_key("model"),
                    Tab::Sessions => !self.breakdowns.contains_key("session"),
                };
            div()
                .flex()
                .justify_center()
                .py(px(14.))
                .text_color(p.muted)
                .child(if self.loading || self.initial_details_pending || pending {
                    localized(zh, "正在加载用量…", "Loading usage…")
                } else {
                    localized(zh, "此范围没有用量记录", "No usage in this range")
                })
        });
        div()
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
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(4.))
                    .child(metrics)
                    .child(more)
                    .when_some(extras, |metrics, extras| metrics.child(extras)),
            )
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
                    .when_some(table_empty, |card, empty| card.child(empty))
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
                        .child(mac::technical_details(
                            "usage-error",
                            self.issue.clone().unwrap_or_default(),
                            self.show_issue,
                            zh,
                            p.into(),
                            None,
                            cx,
                            cx.listener(|page, _, _, cx| {
                                page.show_issue = !page.show_issue;
                                cx.notify();
                            }),
                        )),
                )
            })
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
                if !page.initial_details_pending {
                    let (_, outside) = page.labels(cx);
                    let filters = page.filters(outside, cx);
                    page.load_active_table(filters, cx);
                }
                cx.notify();
            },
        ))
    }
}

impl Render for UsagePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.finish_initial_load(cx);
        static TABULAR: LazyLock<FontFeatures> =
            LazyLock::new(|| FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])));
        let (zh, outside_allowed) = self.labels(cx);
        let p = self.p;
        let scope_label = |scope: Scope| match (zh, scope) {
            (true, Scope::All) => "全部",
            (true, Scope::ThreadTerm) => "ThreadTerm",
            (true, Scope::Outside) => "外部",
            (false, Scope::All) => "All",
            (false, Scope::ThreadTerm) => "ThreadTerm",
            (false, Scope::Outside) => "Outside",
        };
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
            // The page replaces the session header, so its title row moves the window; the
            // buttons in it keep their clicks (an interactive child owns its own hit area).
            .window_control_area(WindowControlArea::Drag)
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
                    .child(self.sync_notice(zh, cx)),
            )
            .child(self.sync_button("usage-refresh", zh, mac::ButtonKind::Default, cx))
            .child(self.sources_button("usage-sources", zh, cx));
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
                    // A 24 px segment in the 2 px track: 28 px, the height of the buttons beside it (standard §1).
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
                .enumerate()
                .map(|(index, (picker, id, label))| {
                    let trigger = mac::MenuTrigger::default();
                    let focus = self.filter_focus[index].clone();
                    let opened = self.picker == Some(picker);
                    trigger.track(mac::menu_trigger(
                        mac::button(id, label, p.into(), mac::ButtonKind::Default)
                            .track_focus(&focus)
                            .aria_expanded(opened),
                        opened,
                    ))
                    .on_click(cx.listener(move |page, _, window, cx| {
                        if page.picker == Some(picker) {
                            page.close_filter_menu(window, cx);
                        } else if let Some(position) = trigger.bounds() {
                            page.range_open = false;
                            page.filter_anchor = Some((position, focus.clone()));
                            page.filter_menu_focus.focus(window, cx);
                            page.open_picker(picker, cx);
                        }
                    }))
                }),
            )
            .child({
                let trigger = mac::MenuTrigger::default();
                let focus = self.filter_focus[2].clone();
                trigger.track(mac::menu_trigger(mac::button(
                    "usage-range-picker",
                    range_label(self.range, zh),
                    p.into(),
                    mac::ButtonKind::Default,
                ).track_focus(&focus).aria_expanded(self.range_open), self.range_open))
                .on_click(cx.listener(move |page, _, window, cx| {
                    if page.range_open {
                        page.close_filter_menu(window, cx);
                    } else if let Some(position) = trigger.bounds() {
                        page.picker = None;
                        page.range_open = true;
                        page.filter_anchor = Some((position, focus.clone()));
                        page.filter_menu_focus.focus(window, cx);
                        cx.notify();
                    }
                }))
            });
        let range_menu = self.range_open.then(|| {
            mac::menu(p.into())
                .id("usage-range-menu")
                .accessibility_id("usage-range-menu")
                .role(Role::ListBox)
                .aria_label(localized(zh, "日期范围", "Date range"))
                .w(px(160.))
                .children(
                    ["today", "7d", "30d", "90d", "year", "custom"]
                        .into_iter()
                        .map(|range| {
                            mac::menu_choice(
                                format!("usage-range-{range}"),
                                range_label(range, zh),
                                p.into(),
                                self.range == range,
                                false,
                            )
                            .role(Role::ListBoxOption)
                            .on_click(cx.listener(
                                move |page, _, window, cx| {
                                    page.close_filter_menu(window, cx);
                                    page.range = range;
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
                // Wraps at 1000 px or 150 % so the error stays in view (standard §7).
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    div().w(px(126.)).child(
                        mac::field(p.into())
                            .when(
                                self.custom_from
                                    .read(cx)
                                    .focus_handle(cx)
                                    .is_focused(window),
                                |field| mac::focus_ring(field, p.into()),
                            )
                            .child(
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
                        mac::field(p.into())
                            .when(
                                self.custom_to.read(cx).focus_handle(cx).is_focused(window),
                                |field| mac::focus_ring(field, p.into()),
                            )
                            .child(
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
        let sources_open = self.source_opener.is_some();
        let sources_dialog = sources_open
            .then(|| self.sources_sheet(zh, window.viewport_size().height, cx));
        let modal = sources_dialog.or_else(|| {
            self.request_detail
                .as_ref()
                .map(|value| self.request_sheet(value, zh, cx))
        });
        let scroll = self.scroll.clone();
        let show_dashboard = self.has_history != Some(false);
        let separator = canvas(
            move |_, _, _| show_dashboard && scroll.offset().y < px(0.),
            move |bounds, scrolled, window, _| {
                if scrolled {
                    window.paint_quad(fill(bounds, mac::Tokens::from(p).hairline()));
                }
            },
        )
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(px(1.));
        let content = if show_dashboard {
            self.dashboard(zh, cx)
        } else {
            self.empty_dashboard(zh, cx)
        };
        div()
            .id("usage-page")
            .accessibility_id("usage-page")
            .role(Role::Group)
            .aria_label(localized(zh, "用量", "Usage"))
            .track_focus(&self.focus)
            .relative()
            .on_key_down(cx.listener(|page, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape"
                    && (page.source_opener.is_some()
                        || page.request_detail.is_some()
                        || page.picker.is_some()
                        || page.range_open)
                {
                    if page.picker.is_some() || page.range_open {
                        page.close_filter_menu(window, cx);
                    } else if page.source_opener.is_some() {
                        page.close_sources(window, cx);
                    } else {
                        page.close_request_detail(window, cx);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .font_features(TABULAR.clone())
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .child(header)
                    .child(filters)
                    .child(shortcuts)
                    .when_some(custom_range, |page, picker| page.child(picker))
                    .child(separator),
            )
            .child(content)
            .when_some(
                self.filter_anchor.as_ref().and_then(|(position, _)| {
                    range_menu.or_else(|| self.picker.map(|picker| self.picker_menu(picker, zh, cx)))
                        .map(|menu| (*position, menu))
                }),
                |page, (position, menu)| page.child(deferred(
                    mac::menu_below(position, mac::MenuAlignment::Trailing).child(
                        menu.track_focus(&self.filter_menu_focus)
                            .on_mouse_down_out(cx.listener(move |page, event: &MouseDownEvent, window, cx| {
                                if !position.contains(&event.position) {
                                    page.close_filter_menu(window, cx);
                                }
                            })),
                    ),
                ).with_priority(2)),
            )
            .when_some(modal, |page, sheet| {
                page.child(
                    mac::scrim()
                        .id("usage-scrim")
                        // An outside click closes either sheet (standard §6).
                        .on_click(cx.listener(move |page, _, window, cx| {
                            if sources_open {
                                page.close_sources(window, cx)
                            } else {
                                page.close_request_detail(window, cx)
                            }
                        }))
                        .flex()
                        .justify_center()
                        .items_start()
                        .pt(px(68.))
                        .pb(px(16.))
                        .px(px(12.))
                        .child(mac::sheet_slide("usage-sheet-slide", sheet)),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Metric, TrendGrain, cost_detail, heatmap_calendar, inclusive_days, provider_display_name,
        quota_text,
    };
    use chrono::{Datelike, NaiveDate};
    use serde_json::json;

    #[test]
    fn usage_names_prefer_the_catalogue_and_fall_back_for_missing_names() {
        let catalogue = serde_json::from_value::<Vec<_>>(json!([
            {"id": "claude", "name": "Claude from catalogue"},
            {"id": "gemini", "name": " "}
        ]))
        .unwrap();
        assert_eq!(
            provider_display_name("claude", &catalogue),
            "Claude from catalogue"
        );
        assert_eq!(provider_display_name("gemini", &catalogue), "Gemini");
        assert_eq!(provider_display_name("kimi", &catalogue), "Kimi");
    }

    #[test]
    fn usage_tokens_have_a_localized_metric_name() {
        assert_eq!(Metric::Tokens.label(true), "词元");
        assert_eq!(Metric::Tokens.label(false), "Tokens");
    }

    #[test]
    fn monthly_trend_uses_calendar_series_and_inclusive_end_labels() {
        let point = json!({"start":"2026-02-01", "end":"2026-03-01"});
        assert_eq!(TrendGrain::Month.key(), "month");
        assert_eq!(TrendGrain::Month.label(true), "按月");
        assert_eq!(TrendGrain::Month.period(&point), "2026-02-01 – 2026-02-28");
        assert_eq!(TrendGrain::Day.period(&point), "2026-02-01");
        assert_eq!(TrendGrain::Month.tick(&point), "2026-02");
        assert_eq!(TrendGrain::Day.tick(&point), "2026-02-01");
    }

    #[test]
    fn chinese_price_coverage_line_uses_localized_token_units() {
        let summary = json!({"cost":{"pricedTokens":82,"unpricedTokens":18}});
        assert_eq!(cost_detail(&summary, true), "按 API 价格估算 · 18% 词元无价格");
    }

    #[test]
    fn trend_scale_uses_the_active_metric_format() {
        assert_eq!(Metric::Tokens.axis_label(364_589.), "365K");
        assert_eq!(Metric::Tokens.axis_label(2_160_000.), "2.2M");
        assert_eq!(Metric::Requests.axis_label(31_650.), "32K");
        assert_eq!(Metric::Requests.axis_label(750.), "750");
        assert_eq!(Metric::Cost.axis_label(1.126), "$1.13");
    }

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

/// A scanner problem key in words (standard §5: no raw keys in the zh UI).
fn problem_label(kind: &str, zh: bool) -> String {
    let (cn, en) = match kind {
        "depth_limit" => ("目录层级过深，已跳过", "Folder too deep, skipped"),
        "invalid_json" => ("记录无法解析", "Record could not be parsed"),
        "invalid_zstd" | "truncated_zstd_frame" | "unsupported_zstd_window" => ("压缩文件无法解压", "Compressed file could not be read"),
        "reader_panicked" | "scanner_error" => ("读取程序出错", "The reader failed"),
        "record_too_large" => ("记录过大，已跳过", "Record too large, skipped"),
        "symlink_skipped" => ("已跳过链接文件", "Symbolic link skipped"),
        "truncated_last_line" => ("最后一行未写完", "Last line incomplete"),
        "unreadable" => ("文件无法读取", "File could not be read"),
        "unreadable_or_unsupported_database" => ("数据库无法读取", "Database could not be read"),
        other if other.starts_with("database_error_") => ("数据库读取出错", "Database read error"),
        other if other.starts_with("io_error_") => ("文件读取出错", "File read error"),
        other if other.starts_with("unsupported_") => ("版本不受支持", "Unsupported version"),
        _ => ("其他问题", ""),
    };
    if zh {
        cn.to_owned()
    } else if en.is_empty() {
        kind.replace('_', " ")
    } else {
        en.to_owned()
    }
}
