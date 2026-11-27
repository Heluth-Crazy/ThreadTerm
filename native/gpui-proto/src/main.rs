//! ThreadTerm main window, rebuilt in GPUI to judge visual fidelity against the React UI.
//! Static data from `reference/fixture.json` (the same fixture the reference screenshots use); no runtime.
//!
//!   cargo run -- [--light] [--top]

mod assets;
mod palette;

use std::sync::Arc;

use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

use palette::Palette;

const FIXTURE: &str = include_str!("../reference/fixture.json");
const UI_FONT: &str = "Segoe UI";
const MONO_FONT: &str = "Cascadia Mono";

// ── Small building blocks ────────────────────────────────────────────────────────────────────────

fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(px(size))
        .flex_none()
        .text_color(color)
}

/// The session list's AgentTile: brand gradient, inset edge, top highlight, 72% mark.
fn tile(provider: &str, size: f32, p: &Palette) -> Div {
    let (top, bottom) = match provider {
        "claude" => (rgb(0xE8947A), rgb(0xD3694A)),
        "codex" => (rgb(0xA99CFF), rgb(0x3D46F2)),
        "kimi" | "pi" => (rgb(0x34343A), rgb(0x111114)),
        _ => (p.shell_a.to_rgb(), p.shell_b.to_rgb()),
    };
    let brand = matches!(provider, "claude" | "codex" | "kimi" | "pi");
    let mark_scale = if provider == "codex" { 0.84 } else { 0.72 };
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.27))
        .bg(linear_gradient(180., linear_color_stop(top, 0.), linear_color_stop(bottom, 1.)))
        .shadow(vec![
            BoxShadow { color: hsla(0., 0., 0., 0.45), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(1.), inset: true },
            BoxShadow { color: hsla(0., 0., 1., 0.30), offset: point(px(0.), px(1.)), blur_radius: px(0.), spread_radius: px(0.), inset: true },
        ])
        .flex()
        .items_center()
        .justify_center()
        .child(if brand {
            img(SharedString::from(format!("tiles/{provider}.svg"))).size(px(size * mark_scale)).into_any_element()
        } else {
            svg().path("tiles/shell.svg").size(px(size * 0.72)).text_color(p.shell_ink).into_any_element()
        })
}

fn icon_button(id: impl Into<ElementId>, name: &str, p: &Palette) -> Stateful<Div> {
    let hover = p.fill_hover;
    div()
        .id(id.into())
        .flex_none()
        .size(px(28.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(icon(name, 15., p.muted))
}

// ── Fixture ──────────────────────────────────────────────────────────────────────────────────────

struct Session {
    id: String,
    project: String,
    title: String,
    provider: String,
    status: String,
}

struct Project {
    id: String,
    name: String,
}

struct Turn {
    user: String,
    summary: String,
    answer: String,
    footer: String,
}

fn load_fixture() -> (Vec<Project>, Vec<Session>, Vec<Turn>) {
    let fx: Value = serde_json::from_str(FIXTURE).expect("fixture.json");
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let projects = fx["projects"].as_array().unwrap().iter().map(|p| Project { id: s(&p["id"]), name: s(&p["name"]) }).collect();
    let sessions = fx["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| Session { id: s(&v["id"]), project: s(&v["projectId"]), title: s(&v["title"]), provider: s(&v["provider"]), status: s(&v["status"]) })
        .collect();
    let items = fx["items"].as_array().unwrap();
    let mut turns = Vec::new();
    let mut user = String::new();
    for item in items {
        let parts = item["parts"].as_array().unwrap();
        if item["role"] == "user" {
            user = parts.iter().map(|part| s(&part["text"])).collect::<Vec<_>>().join("\n");
            continue;
        }
        let tools = |name: &str| parts.iter().filter(|part| part["type"] == "tool" && part["toolName"] == name).count();
        let elapsed = item["elapsedMs"].as_u64().unwrap_or(0) / 1000;
        let summary = format!(
            "用时 {}m {}s · 查看 {} 个文件 · 搜索 {} 次 · 运行 {} 条命令 · 修改 {} 个文件",
            elapsed / 60, elapsed % 60, tools("Read"), tools("Grep"), tools("commandExecution"), tools("Edit"),
        );
        let answer = parts.iter().filter(|part| part["phase"] == "final_answer").map(|part| s(&part["text"])).collect::<Vec<_>>().join("\n\n");
        let usage = &item["turnUsage"];
        let k = |v: &Value| format!("{:.1}k", v.as_f64().unwrap_or(0.) / 1000.);
        let footer = format!("{} · {} 输入 · {} 输出", s(&item["turnModel"]), k(&usage["inputTokens"]), k(&usage["outputTokens"]));
        turns.push(Turn { user: std::mem::take(&mut user), summary, answer, footer });
    }
    (projects, sessions, turns)
}

// ── The window ───────────────────────────────────────────────────────────────────────────────────

struct Shell {
    p: Palette,
    projects: Vec<Project>,
    sessions: Vec<Session>,
    turns: Vec<Turn>,
    active: String,
    composer: Entity<TextareaState>,
    chat_scroll: ScrollHandle,
    scroll_to_end: bool,
}

impl Shell {
    fn new(p: Palette, top: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (projects, sessions, turns) = load_fixture();
        let composer = cx.new(|cx| TextareaState::new(window, cx).placeholder("发送消息，或输入 / 命令").auto_grow(2, 8));
        Self { p, projects, sessions, turns, active: "chat-1".into(), composer, chat_scroll: ScrollHandle::new(), scroll_to_end: !top }
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let nav_row = |id: &'static str, glyph: &'static str, label: &'static str, count: Option<&'static str>| {
            div()
                .id(id)
                .h(px(28.))
                .mx(px(10.))
                .px(px(8.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .hover(move |s| s.bg(p.fill_hover))
                .child(icon(glyph, 15., p.primary))
                .child(div().flex_1().text_color(p.text).child(label))
                .when_some(count, |this, count| this.child(div().text_size(px(12.)).text_color(p.muted).child(count)))
        };
        let mut tree: Vec<AnyElement> = Vec::new();
        for project in &self.projects {
            tree.push(
                div()
                    .id(SharedString::from(format!("project-{}", project.id)))
                    .h(px(28.))
                    .mx(px(10.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .hover(move |s| s.bg(p.fill_hover))
                    .child(icon("folder", 15., p.primary))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(SharedString::from(project.name.clone())))
                    .into_any_element(),
            );
            for session in self.sessions.iter().filter(|s| s.project == project.id) {
                let active = session.id == self.active;
                let id = session.id.clone();
                tree.push(
                    div()
                        .id(SharedString::from(format!("session-{}", session.id)))
                        .h(px(28.))
                        .mt(px(1.))
                        .mx(px(10.))
                        .pl(px(36.))
                        .pr(px(8.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .relative()
                        .cursor_pointer()
                        .when(active, |this| this.bg(p.fill_selected))
                        .when(!active, |this| this.hover(move |s| s.bg(p.fill_hover)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.active = id.clone();
                            cx.notify();
                        }))
                        .child(tile(&session.provider, 16., &p))
                        .child(div().flex_1().min_w_0().truncate().text_color(p.text).child(SharedString::from(session.title.clone())))
                        .when(session.status == "running" && !active, |this| this.child(div().size(px(6.)).rounded_full().bg(p.running)))
                        .when(active, |this| {
                            this.child(
                                div()
                                    .size(px(20.))
                                    .rounded(px(5.))
                                    .bg(p.fill_selected)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("check", 12., p.text)),
                            )
                            .child(div().absolute().right(px(-8.)).top(px(7.)).child(icon("ellipsis", 14., p.muted)))
                        })
                        .into_any_element(),
                );
            }
        }

        div()
            .w(px(244.))
            .h_full()
            .flex_none()
            .bg(p.sidebar)
            .flex()
            .flex_col()
            .text_size(px(13.))
            // Top row: logo, sidebar toggle, inbox bell, new chat.
            .child(
                div()
                    .h(px(46.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .child(
                        div()
                            .size(px(18.))
                            .rounded(px(5.))
                            .bg(linear_gradient(180., linear_color_stop(rgb(0x8f7dff), 0.), linear_color_stop(rgb(0x5a46e6), 1.)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("square-terminal", 12., hsla(0., 0., 1., 1.))),
                    )
                    .child(div().flex_1())
                    .child(icon_button("toggle-sidebar", "panel-left", &p).bg(p.fill_selected))
                    .child(div().w(px(4.)))
                    .child(icon_button("bell", "bell", &p))
                    .child(div().w(px(4.)))
                    .child(icon_button("new-chat", "square-pen", &p)),
            )
            // Search.
            .child(
                div()
                    .mx(px(10.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .bg(p.fill_selected)
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon("search", 14., p.faint))
                    .child(div().flex_1().text_color(p.faint).child("搜索"))
                    .child(div().text_size(px(11.)).text_color(p.faint).child("Ctrl K")),
            )
            .child(div().h(px(9.)))
            .child(nav_row("inbox", "inbox", "待处理", None))
            .child(nav_row("terminals", "square-terminal", "所有终端", Some("4")))
            // Projects header with the Projects / Recent switch.
            .child(
                div()
                    .mt(px(14.))
                    .mb(px(4.))
                    .mx(px(10.))
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .child(div().flex_1().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(p.faint).child("项目"))
                    .child(
                        div()
                            .flex()
                            .p(px(2.))
                            .rounded(px(6.))
                            .bg(p.fill_hover)
                            .text_size(px(11.))
                            .child(div().px(px(6.)).py(px(1.)).rounded(px(4.)).bg(p.control).text_color(p.text).font_weight(FontWeight::SEMIBOLD).child("项目"))
                            .child(div().px(px(6.)).py(px(1.)).text_color(p.muted).child("最近")),
                    )
                    .child(div().w(px(6.)))
                    .child(icon("ellipsis", 14., p.faint)),
            )
            .child(div().id("tree").flex_1().overflow_y_scroll().flex().flex_col().children(tree))
            // Account footer.
            .child(
                div()
                    .h(px(56.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .size(px(26.))
                            .rounded_full()
                            .bg(p.fill_selected)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("user", 14., p.muted)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(12.5)).text_color(p.text).child("本地用户"))
                            .child(div().text_size(px(11.)).text_color(p.muted).child("本地配置")),
                    )
                    .child(icon("chevron-up", 14., p.muted))
                    .child(div().w(px(12.)))
                    .child(icon("settings", 15., p.muted)),
            )
    }

    fn header(&self, session: &Session) -> impl IntoElement {
        let p = self.p;
        let control = |id: &'static str, glyph: &'static str, area: WindowControlArea, danger: bool| {
            div()
                .id(id)
                .w(px(46.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .window_control_area(area)
                .hover(move |s| if danger { s.bg(rgb(0xe81123)) } else { s.bg(p.fill_hover) })
                .child(icon(glyph, 14., p.text))
        };
        div()
            .h(px(46.))
            .flex_none()
            .pl(px(10.))
            .flex()
            .items_center()
            .bg(p.bg)
            .window_control_area(WindowControlArea::Drag)
            .child(icon_button("back", "chevron-left", &p))
            .child(
                div()
                    .ml(px(10.))
                    .w(px(286.))
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).truncate().child(SharedString::from(session.title.clone())))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .child("ThreadTerm-v3 ·")
                            .child(icon("git-branch", 10., p.muted))
                            .child("ThreadTerm-v3"),
                    ),
            )
            // Run box.
            .child(
                div()
                    .w(px(380.))
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .bg(p.soft)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .child(icon("play", 12., p.muted))
                    .child(div().size(px(6.)).rounded_full().bg(p.faint))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child("运行"))
                    .child(div().flex_1().text_color(p.muted).child("选择命令"))
                    .child(icon("chevrons-up-down", 12., p.faint)),
            )
            .child(div().flex_1())
            // Tool group.
            .child(
                div()
                    .h(px(30.))
                    .px(px(2.))
                    .rounded(px(8.))
                    .bg(p.soft)
                    .flex()
                    .items_center()
                    .child(icon_button("files", "file", &p))
                    .child(icon_button("find", "search", &p))
                    .child(icon_button("git", "git-branch", &p))
                    .child(icon_button("diff", "diff", &p))
                    .child(icon_button("browser", "globe", &p)),
            )
            .child(div().w(px(8.)))
            .child(icon_button("info", "info", &p))
            .child(icon_button("more", "ellipsis", &p))
            .child(div().w(px(20.)))
            .child(
                div()
                    .h_full()
                    .flex()
                    .child(control("min", "minus", WindowControlArea::Min, false))
                    .child(control("max", "square", WindowControlArea::Max, false))
                    .child(control("close", "x", WindowControlArea::Close, true)),
            )
    }

    fn tab_bar(&self, session: &Session) -> impl IntoElement {
        let p = self.p;
        div()
            .h(px(44.))
            .flex_none()
            .bg(p.tabbar)
            .pl(px(20.))
            .pr(px(12.))
            .flex()
            .items_end()
            .child(
                div()
                    .h(px(34.))
                    .w(px(164.))
                    .px(px(10.))
                    .rounded_t(px(8.))
                    .bg(p.bg)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tile(&session.provider, 14., &p))
                    .child(div().flex_1().truncate().text_color(p.text).child(SharedString::from(session.title.clone())))
                    .child(icon("x", 12., p.muted)),
            )
            .child(div().h(px(34.)).px(px(12.)).flex().items_center().child(icon("plus", 15., p.muted)))
            .child(div().flex_1())
            .child(div().h(px(34.)).flex().items_center().child(icon("ellipsis", 15., p.muted)))
    }

    fn turn(&self, index: usize, turn: &Turn) -> impl IntoElement {
        let p = self.p;
        let code_block = {
            let mut s = StyleRefinement::default();
            s = s
                .bg(p.raised)
                .rounded(px(9.))
                .px(px(12.))
                .py(px(10.))
                .border_1()
                .border_color(p.border)
                .font_family(MONO_FONT)
                .text_size(px(12.))
                .line_height(px(19.8));
            s
        };
        let style = TextViewStyle::default()
            .paragraph_gap(rems(0.55))
            .heading_font_size(|level, _| px(match level { 1 => 19., 2 => 15.93, _ => 14. }))
            .code_block(code_block)
            .inline_code(HighlightStyle { background_color: Some(p.soft), ..Default::default() })
            .table({
                let mut s = StyleRefinement::default().bg(hsla(0., 0., 0., 0.)).rounded(px(0.));
                s.overflow.x = Some(Overflow::Scroll);
                s
            })
            .table_head(StyleRefinement::default().bg(hsla(0., 0., 0., 0.)).font_weight(FontWeight::BOLD))
            .table_cell(StyleRefinement::default().px(px(8.)).py(px(5.)));
        div()
            .flex()
            .flex_col()
            // User bubble.
            .child(
                div().flex().justify_end().child(
                    div()
                        .max_w(px(560.))
                        .px(px(14.))
                        .py(px(8.))
                        .rounded(px(18.))
                        .bg(p.bubble)
                        .text_color(p.text)
                        .text_size(px(13.5))
                        .line_height(px(21.6))
                        .child(SharedString::from(turn.user.clone())),
                ),
            )
            // The turn's activity fold, closed.
            .child(
                div()
                    .mt(px(18.))
                    .ml(px(-8.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .text_color(p.muted)
                    .hover(move |s| s.bg(p.fill_hover))
                    .child(icon("check", 12., p.muted))
                    .child(div().flex_1().child(SharedString::from(turn.summary.clone())))
                    .child(icon("chevron-right", 13., p.faint)),
            )
            // The answer.
            .child(
                div()
                    .mt(px(20.))
                    .text_size(px(13.5))
                    .line_height(px(22.3))
                    .text_color(p.text)
                    .child(TextView::markdown(SharedString::from(format!("answer-{index}")), SharedString::from(turn.answer.clone())).selectable(true).style(style).code_block_actions(|_, _, _| div())),
            )
            .child(div().mt(px(24.)).text_size(px(11.)).text_color(p.muted).child(SharedString::from(turn.footer.clone())))
    }

    fn composer(&self) -> impl IntoElement {
        let p = self.p;
        div()
            .w(px(760.))
            .flex_none()
            .mb(px(16.))
            .rounded(px(14.))
            .border_1()
            .border_color(p.border)
            .bg(p.composer)
            .shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.08), offset: point(px(0.), px(2.)), blur_radius: px(12.), spread_radius: px(-2.), inset: false }])
            .px(px(7.))
            .pb(px(7.))
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(8.))
                    .pt(px(10.))
                    .text_size(px(13.5))
                    .line_height(px(20.25))
                    .child(Textarea::new(&self.composer).appearance(false).bordered(false).text_size(px(13.5))),
            )
            .child(
                div()
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon_button("attach", "plus", &p))
                    .child(div().flex_1())
                    .child(
                        div()
                            .h(px(24.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .hover(move |s| s.bg(p.fill_hover))
                            .child("Opus 5.5")
                            .child(icon("chevron-down", 12., p.faint)),
                    )
                    .child(
                        div()
                            .size(px(28.))
                            .rounded_full()
                            .bg(p.primary)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("arrow-up", 15., hsla(0., 0., 1., 1.))),
                    ),
            )
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        if self.scroll_to_end {
            self.scroll_to_end = false;
            cx.on_next_frame(window, |this, _, cx| {
                this.chat_scroll.scroll_to_bottom();
                cx.notify();
            });
        }
        let session = self.sessions.iter().find(|s| s.id == self.active).unwrap_or(&self.sessions[0]);
        let turns: Vec<AnyElement> = if session.id == "chat-1" {
            self.turns.iter().enumerate().map(|(i, t)| self.turn(i, t).into_any_element()).collect()
        } else {
            vec![div().pt(px(120.)).flex().justify_center().text_color(p.muted).child("（原型只带了一段示例对话）").into_any_element()]
        };
        div()
            .size_full()
            .flex()
            .bg(p.bg)
            .font_family(UI_FONT)
            .text_color(p.text)
            .child(self.sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.header(session))
                    .child(self.tab_bar(session))
                    .child(
                        div()
                            .id("chat")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.chat_scroll)
                            .child(div().w(px(676.)).mx_auto().pt(px(26.)).pb(px(40.)).children(turns)),
                    )
                    .child(div().flex().justify_center().child(self.composer())),
            )
    }
}

fn apply_theme(p: &Palette, cx: &mut App) {
    Theme::change(if p.dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    let theme = Theme::global_mut(cx);
    theme.font_family = UI_FONT.into();
    theme.font_size = px(13.);
    theme.mono_font_family = MONO_FONT.into();
    theme.mono_font_size = px(12.);
    theme.radius = px(6.);
    theme.colors.background = p.bg;
    theme.colors.foreground = p.text;
    theme.colors.border = p.border;
    theme.colors.muted = p.soft;
    theme.colors.muted_foreground = p.muted;
    theme.colors.accent = p.soft;
    theme.colors.accent_foreground = p.text;
    theme.colors.table = hsla(0., 0., 0., 0.);
    theme.colors.table_head = hsla(0., 0., 0., 0.);
    theme.colors.table_head_foreground = p.text;
    theme.colors.table_row_border = p.border;
    theme.colors.link = p.primary;
    theme.colors.caret = p.primary;
    theme.colors.selection = p.primary.opacity(0.28);
    theme.colors.input = p.border;
    theme.colors.ring = p.primary;
    theme.colors.table_hover = hsla(0., 0., 0., 0.);
    match serde_json::from_value::<HighlightTheme>(p.highlight_json()) {
        Ok(highlight) => theme.highlight_theme = Arc::new(highlight),
        Err(error) => eprintln!("syntax theme: {error}"),
    }
    Theme::sync_base(cx);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let light = args.iter().any(|a| a == "--light");
    let top = args.iter().any(|a| a == "--top");
    let palette = if light { Palette::light() } else { Palette::dark() };
    let started = std::time::Instant::now();

    gpui_kit::application().with_assets(assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        apply_theme(&palette, cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1420.), px(880.)), cx))),
            titlebar: Some(TitlebarOptions { title: Some("ThreadTerm (GPUI prototype)".into()), appears_transparent: true, traffic_light_position: None }),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(palette, top, window, cx))).expect("open window");
        eprintln!("window opened after {} ms", started.elapsed().as_millis());
    });
}
