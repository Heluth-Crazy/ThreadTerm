//! Native display and Markdown admission for chat formulas, diagrams and generated UI.

use std::{
    collections::{HashMap, HashSet},
    io::Write as _,
    path::Path,
    sync::Arc,
};

use gpui_kit::{
    base::{
        InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
        MarkdownPlugin, markdown_ast::Node,
    },
    prelude::FluentBuilder as _,
    *,
};
use threadterm_mac as mac;

use crate::{CJK_FONT, UI_FONT, palette::Palette};

use super::{
    super::{code_text, generated_ui::{self, GeneratedUiSpec, InsertText}, secondary_text},
    extras_renderer::{
        self, Asset, Colors, Failure, Key, Kind, MemoryCache, Outcome, Queue, Request,
    },
};

const BLOCK: &str = "chat-extra-block";
const INLINE: &str = "chat-extra-math";

pub(super) fn parsers(extensions: MarkdownExtensions) -> MarkdownExtensions {
    extensions
        .plugin(InlineMathParser)
        .block_parser(parse_block)
}

pub(super) fn renderers(
    extensions: MarkdownExtensions,
    palette: Palette,
    zh: bool,
    insert: Option<InsertText>,
) -> MarkdownExtensions {
    extensions
        .image_renderer(INLINE, move |node, context, window, cx| {
            InlineMathRenderer { palette, zh }.render(node, context, window, cx)
        })
        .block_renderer(BLOCK, move |node, window, cx| {
            let position = node.source_range().map_or(0, |range| range.start);
            window.with_element_namespace(("chat-extra", position), |window| {
                render_block(node, palette, zh, insert.clone(), window, cx)
            })
        })
}

struct InlineMathParser;

impl MarkdownPlugin for InlineMathParser {
    fn name(&self) -> &str {
        INLINE
    }
    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        parse_inline(node, cx)
    }
}

struct InlineMathRenderer {
    palette: Palette,
    zh: bool,
}

impl InlineMathRenderer {
    fn render(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let math = node.data::<Formula>()?;
        let typography = mac::Typography::current(cx);
        let request = request(
            math.kind,
            math.source.clone(),
            self.palette,
            context.font_size().into(),
            window,
        );
        let (key, cached, admission) = prepare(request, cx);
        let mut wrapper = div().relative().max_w(px(440.));
        let mut baseline = None;
        match cached {
            Some(Ok(asset)) => {
                let metrics = asset.metrics;
                let fit = (440. / metrics.width).min(1.);
                let size = size(px(metrics.width * fit), px(metrics.height * fit));
                wrapper = wrapper.child(bitmap(&asset, size, math.source.as_ref()));
                baseline = Some(px((metrics.height - metrics.depth) * fit));
            }
            Some(Err(failure)) => {
                return Some(inline_math_error(
                    math.source.as_ref(),
                    &failure,
                    key,
                    self.palette,
                    self.zh,
                    &typography,
                ));
            }
            None => {
                wrapper = wrapper.child(source(
                    math.source.as_ref(),
                    self.palette,
                    Some(rendering(self.zh)),
                    true,
                    &typography,
                ));
                if let Some(admission) = admission {
                    wrapper = wrapper.child(admission);
                }
            }
        }
        let inline = InlineElement::new(wrapper);
        Some(match baseline {
            Some(baseline) => inline.with_baseline(baseline),
            None => inline,
        })
    }
}

struct Formula {
    kind: Kind,
    source: Arc<str>,
}

enum Extra {
    Source(Arc<str>),
    Render(Formula),
    Generated(Arc<str>, Result<GeneratedUiSpec, String>),
}

fn parse_inline(node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
    let Node::InlineMath(_) = node else {
        return None;
    };
    let raw = cx.node_source(node)?;
    let (kind, body) = tokenize_inline(raw)?;
    Some(
        MarkdownNode::new(INLINE, inline_formula(kind, body))
        .text(raw.to_owned())
        .accessibility_label(body.to_owned()),
    )
}

/// A formula inside a sentence stays on its line. `$$…$$` there keeps display-size operators
/// (`\displaystyle`) but not KaTeX's display mode, whose block margins and centring lifted the
/// formula above the text around it.
fn inline_formula(kind: Kind, body: &str) -> Formula {
    let source = match kind {
        Kind::DisplayMath => format!(r"\displaystyle {body}").into(),
        Kind::InlineMath | Kind::Mermaid => body.into(),
    };
    Formula {
        kind: Kind::InlineMath,
        source,
    }
}

fn tokenize_inline(raw: &str) -> Option<(Kind, &str)> {
    if let Some(body) = raw
        .strip_prefix("$$")
        .and_then(|text| text.strip_suffix("$$"))
    {
        let body = body.trim();
        return (!body.is_empty() && !body.contains('$')).then_some((Kind::DisplayMath, body));
    }
    let body = raw.strip_prefix('$')?.strip_suffix('$')?;
    if body.is_empty()
        || body.starts_with(char::is_whitespace)
        || body.ends_with(char::is_whitespace)
        || body.contains(['\n', '\r'])
    {
        return None;
    }
    let mut chars = body.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                chars.next()?;
            }
            '$' => return None,
            _ => {}
        }
    }
    Some((Kind::InlineMath, body))
}

fn block_end(raw: &str, delimiter: char, min: usize) -> bool {
    let Some((_, last)) = raw.trim_end_matches(['\r', '\n']).rsplit_once('\n') else {
        return false;
    };
    let last = last.trim_start_matches([' ', '\t', '>']).trim_end();
    last.len() >= min && last.chars().all(|ch| ch == delimiter)
}

fn parse_block(node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
    let raw = cx.node_source(node)?;
    let extra = match node {
        Node::Math(math) => {
            let opening = raw.chars().take_while(|&ch| ch == '$').count();
            if let Some((Kind::DisplayMath, body)) = tokenize_inline(raw) {
                Extra::Render(Formula {
                    kind: Kind::DisplayMath,
                    source: body.into(),
                })
            } else if opening == 2 && block_end(raw, '$', 2) {
                Extra::Render(Formula {
                    kind: Kind::DisplayMath,
                    source: math.value.trim().into(),
                })
            } else {
                Extra::Source(raw.into())
            }
        }
        Node::Code(code) => {
            let language = code.lang.as_deref()?;
            let kind = if language.eq_ignore_ascii_case("mermaid") {
                Some(Kind::Mermaid)
            } else if language.eq_ignore_ascii_case("threadterm-ui") {
                None
            } else {
                return None;
            };
            let delimiter = raw.chars().next()?;
            let length = raw.chars().take_while(|&ch| ch == delimiter).count();
            if !matches!(delimiter, '`' | '~') || length < 3 || !block_end(raw, delimiter, length) {
                Extra::Source(raw.into())
            } else if let Some(kind) = kind {
                Extra::Render(Formula {
                    kind,
                    source: code.value.as_str().into(),
                })
            } else {
                Extra::Generated(
                    code.value.as_str().into(),
                    generated_ui::parse_generated_ui(&code.value),
                )
            }
        }
        // The Markdown parser can represent a same-line display formula as inline math.
        Node::Paragraph(paragraph) if paragraph.children.len() == 1 => {
            let child = &paragraph.children[0];
            if !matches!(child, Node::InlineMath(_)) {
                return None;
            }
            let (Kind::DisplayMath, body) = tokenize_inline(cx.node_source(child)?)? else {
                return None;
            };
            Extra::Render(Formula {
                kind: Kind::DisplayMath,
                source: body.into(),
            })
        }
        _ => return None,
    };
    Some(
        MarkdownNode::new(BLOCK, extra)
            .text(raw.to_owned())
            .markdown(raw.to_owned()),
    )
}

fn css(color: Hsla) -> String {
    let color = color.to_rgb();
    format!(
        "rgba({},{},{},{})",
        (color.r * 255.).round() as u8,
        (color.g * 255.).round() as u8,
        (color.b * 255.).round() as u8,
        color.a,
    )
}

fn request(kind: Kind, source: Arc<str>, p: Palette, font_size: f32, window: &Window) -> Request {
    Request {
        kind,
        source,
        colors: Colors {
            soft: css(p.soft),
            text: css(p.text),
            border: css(p.border),
            muted: css(p.muted),
            surface: css(p.bg),
        },
        font: format!("\"{UI_FONT}\", \"{CJK_FONT}\", sans-serif"),
        font_size,
        scale: window.scale_factor(),
    }
}

#[derive(Default)]
struct Images {
    cache: MemoryCache,
    queue: Option<Queue>,
    pending: HashMap<Key, HashSet<AnyWindowHandle>>,
    retry: HashSet<AnyWindowHandle>,
}
impl Global for Images {}

fn prepare(request: Request, cx: &mut App) -> (Key, Option<Outcome>, Option<Canvas<()>>) {
    let key = request.key();
    let cached = cx
        .try_global::<Images>()
        .is_some()
        .then(|| cx.global_mut::<Images>().cache.get(key))
        .flatten();
    let admission = cached.is_none().then(|| {
        canvas(
            move |bounds, window, cx| {
                let visible = window
                    .content_mask()
                    .bounds
                    .dilate(px(160.))
                    .intersect(&bounds);
                if visible.size.height > px(0.) && visible.size.width > px(0.) {
                    window.defer(cx, move |window, cx| submit(key, request, window, cx));
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    });
    (key, cached, admission)
}

fn submit(key: Key, request: Request, window: &mut Window, cx: &mut App) {
    if !cx.has_global::<Images>() {
        cx.set_global(Images::default());
    }
    let handle = window.window_handle();
    let images = cx.global_mut::<Images>();
    if images.cache.get(key).is_some() {
        return;
    }
    if let Some(waiters) = images.pending.get_mut(&key) {
        waiters.insert(handle);
        return;
    }
    let submit = (|| {
        if request.source.len() > extras_renderer::MAX_SOURCE {
            return Err(Failure::TooLarge);
        }
        if images.queue.is_none() {
            let root = crate::browser::native_root()
                .ok_or_else(|| Failure::Unavailable("Missing native data path".into()))?;
            images.queue =
                Some(Queue::new(root).map_err(|error| Failure::Unavailable(error.to_string()))?);
        }
        images.queue.as_ref().unwrap().submit(key, request)
    })();
    match submit {
        Ok(receiver) => {
            images.pending.insert(key, HashSet::from([handle]));
            cx.spawn(async move |cx| {
                let value = receiver
                    .await
                    .unwrap_or_else(|_| Err(Failure::Unavailable("Queue closed".into())));
                cx.update(|cx| {
                    let images = cx.global_mut::<Images>();
                    let mut handles = images.pending.remove(&key).unwrap_or_default();
                    handles.extend(images.retry.drain());
                    images.cache.put(key, value);
                    for handle in handles {
                        let _ = handle.update(cx, |_, window, _| window.refresh());
                    }
                });
            })
            .detach();
        }
        Err(Failure::Busy) => {
            images.retry.insert(handle);
        }
        Err(error) => {
            if error.is_fatal() {
                images.queue = None;
            }
            images.cache.put(key, Err(error));
            window.refresh();
        }
    }
}

fn rendering(zh: bool) -> &'static str {
    if zh {
        "正在渲染…"
    } else {
        "Rendering…"
    }
}
fn math_error(zh: bool) -> &'static str {
    if zh { "公式错误" } else { "Math error" }
}
fn diagram_error(zh: bool) -> &'static str {
    if zh { "图表错误" } else { "Diagram error" }
}

fn source(text: &str, p: Palette, status: Option<&'static str>, inline: bool, typography: &mac::Typography) -> Stateful<Div> {
    let t = p.into();
    let mut source = div()
        .id("extra-source")
        .min_w_0()
        .max_w_full()
        .text_color(p.text);
    if inline {
        source.style().refine(&mac::markdown_inline_code());
        source = code_text(source, typography)
            .bg(p.soft)
            .flex()
            .items_center()
            .gap(px(5.));
    } else {
        source.style().refine(&mac::markdown_code_with_size(t, typography.code_font(), typography.code_size()));
        source = source.w_full().max_h(px(230.)).overflow_y_scroll();
    }
    let text: SharedString = text.to_owned().into();
    source
        .child(div().min_w_0().child(text))
        .when_some(status, |el, status| {
            el.child(div().font(crate::ui_font()).text_size(px(11.)).line_height(px(16.)).text_color(p.muted).child(status))
        })
}

fn message(failure: &Failure, zh: bool) -> &'static str {
    match (failure, zh) {
        (Failure::TooLarge, true) => "内容不能超过 64 KiB。",
        (Failure::TooLarge, false) => "Content exceeds 64 KiB.",
        (Failure::Busy, true) => "渲染队列已满，稍后重新打开会话。",
        (Failure::Busy, false) => "The render queue is full. Reopen the session shortly.",
        (Failure::Timeout, true) => "渲染超时，请检查源内容。",
        (Failure::Timeout, false) => "Rendering timed out. Check the source.",
        (Failure::Invalid(_), true) => "请检查源内容的语法。",
        (Failure::Invalid(_), false) => "Check the source syntax.",
        (Failure::Unavailable(_), true) => "渲染服务暂不可用。",
        (Failure::Unavailable(_), false) => "The renderer is unavailable.",
    }
}

fn inline_math_error(
    raw: &str,
    failure: &Failure,
    key: Key,
    p: Palette,
    zh: bool,
    typography: &mac::Typography,
) -> InlineElement {
    let tokens = p.into();
    let title = math_error(zh);
    let detail = format!("{title} · {}", message(failure, zh));
    let label = format!("{detail} {raw}");
    let mut error = code_text(div(), typography)
        .id("inline-math-error")
        .accessibility_id("inline-math-error")
        .role(Role::Label)
        .aria_label(label)
        .max_w(px(440.))
        .bg(p.soft)
        .text_color(mac::label_ink(p.danger, p.soft))
        .whitespace_nowrap()
        .text_ellipsis()
        .tooltip(move |_, cx| mac::tip(detail.clone(), tokens, cx))
        .when(failure.is_fatal(), |error| {
            error
                .role(Role::Button)
                .tab_stop(true)
                .cursor_pointer()
                .focus_visible(move |style| mac::focus_ring(style, tokens))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    cx.global_mut::<Images>().cache.remove(key);
                    window.refresh();
                })
        })
        .child(SharedString::from(raw.to_owned()));
    error.style().refine(&mac::markdown_inline_code());
    InlineElement::new(error).with_baseline(typography.code_size() * (13. / 12.))
}

fn error_source(
    title: &'static str,
    failure: &Failure,
    raw: &str,
    key: Option<Key>,
    p: Palette,
    zh: bool,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let typography = mac::Typography::current(cx);
    let detail = match failure {
        Failure::Invalid(detail) | Failure::Unavailable(detail) => Some(detail.clone()),
        _ => None,
    };
    let error = format!("{title} · {}", message(failure, zh));
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w_0()
        .child(secondary_text(div().min_w_0(), &typography).text_color(p.danger).child(error))
        .when_some(detail, |el, detail| {
            let tokens = p.into();
            let label = if zh { "技术细节" } else { "Technical details" };
            let state = window.use_keyed_state("extra-error-detail", cx, |_, _| false);
            let open = *state.read(cx);
            el.child(
                super::summary_fold("render-error-detail".into(), label.into(), open, tokens, &typography).on_click(
                    move |_, _, cx| {
                        state.update(cx, |open, cx| {
                            *open = !*open;
                            cx.notify();
                        })
                    },
                ),
            )
            .when(open, |el| el.child(source(&detail, p, None, false, &typography)))
        })
        .when_some(key.filter(|_| failure.is_fatal()), |el, key| {
            el.child(
                mac::button(
                    "retry-render",
                    if zh { "重试" } else { "Retry rendering" },
                    p.into(),
                    mac::ButtonKind::Default,
                )
                .on_click(move |_, window, cx| {
                    cx.global_mut::<Images>().cache.remove(key);
                    window.refresh();
                }),
            )
        })
        .child(source(raw, p, None, title == math_error(zh), &typography))
}

fn bitmap(asset: &Asset, size: Size<Pixels>, label: &str) -> Stateful<Div> {
    div()
        .id("extra-image")
        .role(Role::Image)
        .aria_label(label.to_owned())
        .w(size.width)
        .h(size.height)
        .flex_none()
        .child(
            img(asset.image.clone())
                .size_full()
                .object_fit(ObjectFit::Fill),
        )
}

fn render_block(
    node: &MarkdownNode,
    p: Palette,
    zh: bool,
    insert: Option<InsertText>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let typography = mac::Typography::current(cx);
    match node.data::<Extra>() {
        Some(Extra::Source(raw)) => source(raw, p, None, false, &typography).into_any_element(),
        Some(Extra::Generated(_, Ok(spec))) => {
            generated_ui::render_generated_ui(spec, p, zh, &typography, insert).into_any_element()
        }
        Some(Extra::Generated(raw, Err(detail))) => error_source(
            if zh {
                "生成式界面格式无效"
            } else {
                "Invalid generated UI"
            },
            &Failure::Invalid(detail.clone()),
            raw,
            None,
            p,
            zh,
            window,
            cx,
        )
        .into_any_element(),
        Some(Extra::Render(formula)) => {
            let key = node.source_range().map_or(0, |range| range.start);
            let font_size = if formula.kind == Kind::Mermaid { 13.5 } else { typography.chat_size().into() };
            let request = request(formula.kind, formula.source.clone(), p, font_size, window);
            let (render_key, cached, admission) = prepare(request, cx);
            let frame = div().id(("extra-block", key)).relative().min_w_0().w_full();
            match (formula.kind, cached) {
                (Kind::Mermaid, result) => frame
                    .child(mermaid(formula, render_key, result, p, zh, window, cx))
                    .when_some(admission, |el, admission| el.child(admission))
                    .into_any_element(),
                (_, Some(Ok(asset))) => {
                    let scroll = window
                        .use_keyed_state(("math-scroll", key), cx, |_, _| ScrollHandle::new());
                    let size = size(px(asset.metrics.width), px(asset.metrics.height));
                    frame
                        .py(px(8.))
                        .child(scrolling_bitmap(
                            &asset,
                            size,
                            &formula.source,
                            scroll.read(cx).clone(),
                            p,
                            None,
                        ))
                        .into_any_element()
                }
                (_, Some(Err(error))) => frame
                    .child(error_source(
                        math_error(zh),
                        &error,
                        &formula.source,
                        Some(render_key),
                        p,
                        zh,
                        window,
                        cx,
                    ))
                    .into_any_element(),
                (_, None) => frame
                    .child(source(&formula.source, p, Some(rendering(zh)), false, &typography))
                    .when_some(admission, |el, admission| el.child(admission))
                    .into_any_element(),
            }
        }
        None => div().into_any_element(),
    }
}

fn scrolling_bitmap(
    asset: &Asset,
    size: Size<Pixels>,
    label: &str,
    handle: ScrollHandle,
    p: Palette,
    height: Option<Pixels>,
) -> Div {
    div()
        .relative()
        .w_full()
        .min_w_0()
        .child(
            div()
                .id("extra-scroll")
                .min_w_0()
                .w_full()
                .overflow_x_scroll()
                .when_some(height, |el, h| el.max_h(h).overflow_y_scroll())
                .track_scroll(&handle)
                .child(
                    div()
                        .min_w_full()
                        .w(size.width)
                        .flex()
                        .justify_center()
                        .child(bitmap(asset, size, label)),
                ),
        )
        .child(mac::markdown_scrollbar(&handle, p.into()))
}

struct Diagram {
    raw: bool,
    fullscreen: bool,
    zoom: Option<f32>,
    export_failed: bool,
    export_selection: Option<usize>,
    export_anchor: mac::MenuTrigger,
    export_trigger_focus: FocusHandle,
    export_menu_focus: FocusHandle,
    toolbar_focus: FocusHandle,
    focus: FocusHandle,
    prior_focus: Option<FocusHandle>,
    viewport: ScrollHandle,
    large_viewport: ScrollHandle,
}

fn mermaid(
    formula: &Formula,
    key: Key,
    result: Option<Outcome>,
    p: Palette,
    zh: bool,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let typography = mac::Typography::current(cx);
    let title = if zh { "图表" } else { "Diagram" };
    let t = p.into();
    let state = window.use_keyed_state("mermaid-state", cx, |_, cx| Diagram {
        raw: false,
        fullscreen: false,
        zoom: None,
        export_failed: false,
        export_selection: None,
        export_anchor: mac::MenuTrigger::default(),
        export_trigger_focus: cx.focus_handle(),
        export_menu_focus: cx.focus_handle(),
        toolbar_focus: cx.focus_handle(),
        focus: cx.focus_handle(),
        prior_focus: None,
        viewport: ScrollHandle::new(),
        large_viewport: ScrollHandle::new(),
    });
    let diagram = state.read(cx);
    let raw = diagram.raw;
    let fullscreen = diagram.fullscreen;
    let failed = diagram.export_failed;
    let asset = result.as_ref().and_then(|value| value.as_ref().ok());
    let viewport = window.viewport_size();
    let toggle = state.clone();
    let copy = formula.source.clone();
    let large = state.clone();
    let export = state.clone();
    let open = diagram.export_selection.is_some();
    let toolbar_focused =
        window.last_input_was_keyboard() && diagram.toolbar_focus.contains_focused(window, cx);
    let can_export_image = asset.is_some();
    let toolbar = div()
        .id("diagram-toolbar")
        .track_focus(&diagram.toolbar_focus)
        .flex()
        .absolute()
        .top(px(4.))
        .right(px(8.))
        .gap(px(2.))
        .opacity(if open || toolbar_focused { 1. } else { 0. })
        .group_hover("mermaid-diagram", |style| style.opacity(1.))
        .child(
            mac::button(
                "diagram-source",
                if raw {
                    title
                } else if zh {
                    "源码"
                } else {
                    "Source"
                },
                t,
                mac::ButtonKind::Ghost,
            )
            .px(px(8.))
            .aria_expanded(raw)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                toggle.update(cx, |s, cx| {
                    s.raw = !s.raw;
                    cx.notify();
                })
            }),
        )
        .child(
            mac::button(
                "diagram-copy",
                if zh { "复制" } else { "Copy" },
                t,
                mac::ButtonKind::Ghost,
            )
            .px(px(8.))
            .accessibility_label(if zh { "复制源码" } else { "Copy source" })
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()))
            }),
        )
        .child(
            mac::button(
                "diagram-large",
                if zh { "放大" } else { "Enlarge" },
                t,
                mac::ButtonKind::Ghost,
            )
            .px(px(8.))
            .disabled(!can_export_image)
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                let prior = window.focused(cx);
                let focus = large.update(cx, |s, cx| {
                    s.fullscreen = true;
                    s.prior_focus = prior;
                    cx.notify();
                    s.focus.clone()
                });
                window.focus(&focus, cx);
            }),
        )
        .child(
            diagram.export_anchor.track(mac::menu_trigger(
                mac::button(
                    "diagram-export",
                    if zh { "导出" } else { "Export" },
                    t,
                    mac::ButtonKind::Ghost,
                )
                .px(px(8.))
                .track_focus(&diagram.export_trigger_focus)
                .aria_expanded(open)
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let focus = export.update(cx, |s, cx| {
                        if s.export_selection.is_some() {
                            s.export_selection = None;
                            cx.notify();
                            s.export_trigger_focus.clone()
                        } else {
                            s.export_selection = Some(if can_export_image { 0 } else { 2 });
                            cx.notify();
                            s.export_menu_focus.clone()
                        }
                    });
                    window.focus(&focus, cx);
                }),
                open,
            )),
        );
    let body = match result.as_ref() {
        Some(Err(error)) => error_source(
            diagram_error(zh),
            error,
            &formula.source,
            Some(key),
            p,
            zh,
            window,
            cx,
        )
        .into_any_element(),
        _ if raw => source(&formula.source, p, None, false, &typography).into_any_element(),
        Some(Ok(asset)) => diagram_bitmap(asset, diagram, p, viewport, false).into_any_element(),
        None => source(&formula.source, p, Some(rendering(zh)), false, &typography).into_any_element(),
    };
    mac::group(t)
        .w_full()
        .min_w_0()
        .relative()
        .group("mermaid-diagram")
        .p(px(8.))
        .pt(px(mac::BUTTON_HEIGHT + 8.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .when(failed, |group| {
            group.child(div().text_color(p.danger).child(if zh {
                "图表保存失败，请选择其他位置。"
            } else {
                "Couldn't save the diagram. Choose another location."
            }))
        })
        .child(body)
        .child(toolbar)
        .children(diagram_export_menu(
            &state,
            formula.source.clone(),
            asset.cloned(),
            p,
            cx,
        ))
        .when(fullscreen && asset.is_some(), |group| {
            group.child(diagram_sheet(asset.unwrap(), &state, p, zh, viewport, cx))
        })
}

const DIAGRAM_EXPORTS: [&str; 3] = ["svg", "png", "mmd"];

fn close_diagram_export(state: &Entity<Diagram>, window: &mut Window, cx: &mut App) {
    let focus = state.update(cx, |diagram, cx| {
        diagram.export_selection = None;
        cx.notify();
        diagram.export_trigger_focus.clone()
    });
    window.focus(&focus, cx);
}

fn diagram_export_menu(
    state: &Entity<Diagram>,
    raw: Arc<str>,
    asset: Option<Arc<Asset>>,
    p: Palette,
    cx: &App,
) -> Option<impl IntoElement> {
    let diagram = state.read(cx);
    let first = if asset.is_some() { 0 } else { 2 };
    let selected = diagram.export_selection?.max(first);
    let bounds = diagram.export_anchor.bounds()?;
    let last = DIAGRAM_EXPORTS.len() - 1;
    let outside = state.clone();
    let keyboard = state.clone();
    let source = raw.clone();
    let image = asset.clone();
    let menu = mac::menu(p.into())
        .id("diagram-export-menu")
        .accessibility_id("diagram-export-menu")
        .role(Role::Menu)
        .track_focus(&diagram.export_menu_focus)
        .min_w(px(100.))
        .on_mouse_down_out(move |event, window, cx| {
            if !bounds.contains(&event.position) {
                close_diagram_export(&outside, window, cx);
            }
        })
        .capture_key_down(move |event, window, cx| {
            let next = match event.keystroke.key.as_str() {
                "escape" => {
                    close_diagram_export(&keyboard, window, cx);
                    None
                }
                "tab" => {
                    close_diagram_export(&keyboard, window, cx);
                    if event.keystroke.modifiers.shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    None
                }
                "enter" | "space" => {
                    close_diagram_export(&keyboard, window, cx);
                    export_diagram(
                        &keyboard,
                        DIAGRAM_EXPORTS[selected],
                        source.clone(),
                        image.clone(),
                        cx,
                    );
                    None
                }
                "down" => Some(if selected == last {
                    first
                } else {
                    selected + 1
                }),
                "up" => Some(if selected <= first {
                    last
                } else {
                    selected - 1
                }),
                "home" => Some(first),
                "end" => Some(last),
                _ => return,
            };
            cx.stop_propagation();
            if let Some(next) = next {
                keyboard.update(cx, |diagram, cx| {
                    diagram.export_selection = Some(next);
                    cx.notify();
                });
            }
        })
        .children(
            DIAGRAM_EXPORTS
                .into_iter()
                .enumerate()
                .map(|(index, format)| {
                    let export = state.clone();
                    let raw = raw.clone();
                    let asset = asset.clone();
                    let label = format.to_ascii_uppercase();
                    mac::menu_item(
                        format!("save-diagram-{format}"),
                        label.clone(),
                        p.into(),
                        index == selected,
                        index < first,
                    )
                    .focusable(false)
                    .child(label)
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        close_diagram_export(&export, window, cx);
                        export_diagram(&export, format, raw.clone(), asset.clone(), cx);
                    })
                }),
        );
    Some(
        deferred(mac::menu_below(bounds, mac::MenuAlignment::Trailing).child(menu))
            .with_priority(2),
    )
}

fn diagram_bitmap(
    asset: &Asset,
    state: &Diagram,
    p: Palette,
    viewport: Size<Pixels>,
    large: bool,
) -> Div {
    let max_height = viewport.height * if large { 0.70 } else { 0.60 };
    let width = (viewport.width - px(if large { 64. } else { 340. }))
        .clamp(px(80.), px(if large { 1500. } else { 720. }));
    let fit = (f32::from(width) / asset.metrics.width)
        .min(f32::from(max_height) / asset.metrics.height)
        .min(1.);
    let factor = if large {
        state.zoom.unwrap_or(fit)
    } else {
        fit
    };
    let size = size(
        px(asset.metrics.width * factor),
        px(asset.metrics.height * factor),
    );
    let handle = if large {
        state.large_viewport.clone()
    } else {
        state.viewport.clone()
    };
    scrolling_bitmap(asset, size, "Mermaid", handle, p, Some(max_height))
}

fn close_diagram(state: &Entity<Diagram>, window: &mut Window, cx: &mut App) {
    let prior = state.update(cx, |s, cx| {
        s.fullscreen = false;
        cx.notify();
        s.prior_focus.take()
    });
    if let Some(focus) = prior {
        window.focus(&focus, cx);
    }
}

fn diagram_sheet(
    asset: &Asset,
    state: &Entity<Diagram>,
    p: Palette,
    zh: bool,
    viewport: Size<Pixels>,
    cx: &App,
) -> impl IntoElement {
    let t = p.into();
    let title = if zh { "图表" } else { "Diagram" };
    let close = state.clone();
    let backdrop = state.clone();
    let escape = state.clone();
    let diagram = state.read(cx);
    let zoom = diagram.zoom;
    let buttons = [
        ("fit", if zh { "适应" } else { "Fit" }, None, false),
        ("actual", "100 %", Some(1.), false),
        (
            "minus",
            if zh { "缩小" } else { "Zoom out" },
            Some((zoom.unwrap_or(1.) - 0.25).max(0.25)),
            zoom.is_some_and(|z| z <= 0.25),
        ),
        (
            "plus",
            if zh { "放大" } else { "Zoom in" },
            Some((zoom.unwrap_or(1.) + 0.25).min(4.)),
            zoom.is_some_and(|z| z >= 4.),
        ),
    ];
    let controls = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .children(buttons.into_iter().map(|(id, label, next, disabled)| {
            let change = state.clone();
            mac::button(id, label, t, mac::ButtonKind::Default)
                .selected(matches!(id, "fit" | "actual") && zoom == next)
                .disabled(disabled)
                .on_click(move |_, _, cx| {
                    change.update(cx, |s, cx| {
                        s.zoom = next;
                        cx.notify();
                    })
                })
        }));
    let layer = div().relative().w(viewport.width).h(viewport.height).child(
        mac::scrim()
            .id("diagram-backdrop")
            .flex()
            .items_start()
            .justify_center()
            .pt(px(mac::SHEET_TOP))
            .on_click(move |_, window, cx| close_diagram(&backdrop, window, cx))
            .child(mac::sheet_slide(
                "diagram-slide",
                mac::dialog("diagram-sheet", title, t)
                    .tab_group()
                    .track_focus(&diagram.focus)
                    .w((viewport.width - px(24.)).min(px(1540.)))
                    .max_h(viewport.height - px(mac::SHEET_TOP + 12.))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .on_key_down(move |event, window, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            close_diagram(&escape, window, cx);
                        }
                    })
                    .child(
                        mac::dialog_header().child(title).child(
                            mac::button(
                                "close-diagram",
                                if zh { "关闭" } else { "Close" },
                                t,
                                mac::ButtonKind::Ghost,
                            )
                            .on_click(move |_, window, cx| close_diagram(&close, window, cx)),
                        ),
                    )
                    .child(
                        mac::dialog_body()
                            .gap(px(8.))
                            .child(controls)
                            .child(diagram_bitmap(asset, diagram, p, viewport, true)),
                    ),
            )),
    );
    deferred(anchored().position(point(px(0.), px(0.))).child(layer))
}

fn export_diagram(
    state: &Entity<Diagram>,
    format: &'static str,
    source: Arc<str>,
    asset: Option<Arc<Asset>>,
    cx: &mut App,
) {
    let bytes = match format {
        "mmd" => Some(source.as_bytes().to_vec()),
        "svg" => asset
            .as_ref()
            .and_then(|value| value.svg.as_ref())
            .map(|svg| svg.as_bytes().to_vec()),
        "png" => asset.as_ref().map(|value| value.png.clone()),
        _ => None,
    };
    let Some(bytes) = bytes else { return };
    let pick = cx.prompt_for_new_path(Path::new("."), Some(&format!("diagram.{format}")));
    let weak = state.downgrade();
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(path))) = pick.await else {
            return;
        };
        let save = cx
            .background_executor()
            .spawn(async move {
                let mut file =
                    tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
                file.write_all(&bytes)?;
                file.persist(path)?;
                anyhow::Ok(())
            })
            .await;
        let _ = weak.update(cx, |s, cx| {
            s.export_failed = save.is_err();
            cx.notify();
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::base::{
        MarkdownExtensions,
        text::editor_host::{BlockNode, parse_markdown},
    };

    use super::{Extra, Formula, Kind, block_end, inline_formula, parsers, tokenize_inline};

    #[test]
    fn display_delimiters_inside_a_sentence_render_inline() {
        let formula = inline_formula(Kind::DisplayMath, r"\frac{1}{2}");
        assert_eq!(formula.kind, Kind::InlineMath);
        assert_eq!(formula.source.as_ref(), r"\displaystyle \frac{1}{2}");
        let plain = inline_formula(Kind::InlineMath, "x^2");
        assert_eq!((plain.kind, plain.source.as_ref()), (Kind::InlineMath, "x^2"));
    }

    #[test]
    fn tokenizer_checks_delimiters_and_marked_whitespace() {
        assert_eq!(
            tokenize_inline(r"$x+\$y$"),
            Some((Kind::InlineMath, r"x+\$y"))
        );
        assert_eq!(
            tokenize_inline("$$ x^2 $$"),
            Some((Kind::DisplayMath, "x^2"))
        );
        for source in ["$ x$", "$x $", "$x\ny$", "$x", "$a$$b$", "$$$x$$$", "`$x$`"] {
            assert_eq!(tokenize_inline(source), None, "{source}");
        }
    }

    #[test]
    fn incomplete_block_delimiters_stay_source() {
        assert!(block_end("$$\nx^2\n$$", '$', 2));
        assert!(!block_end("$$\nx^2", '$', 2));
        assert!(block_end("```mermaid\nflowchart TD\n```", '`', 3));
        assert!(!block_end("````mermaid\nflowchart TD\n```", '`', 4));
    }

    #[test]
    fn markdown_recognizes_math_in_cjk_but_keeps_code_and_escaped_dollars_opaque() {
        let extensions = Arc::new(parsers(MarkdownExtensions::default()));
        let input = r"先算 $x^2$ 再读 `$literal$` 与 \$escaped\$。

```txt
$code$
$$wall$$
```

$$
\frac{1}{2}
$$";
        let blocks = parse_markdown(input, extensions).unwrap();
        let [
            BlockNode::Paragraph(paragraph),
            BlockNode::CodeBlock(code),
            BlockNode::Custom { node, .. },
        ] = blocks.as_slice()
        else {
            panic!("expected paragraph, code and display formula");
        };
        let formulas: Vec<_> = paragraph
            .children()
            .iter()
            .filter_map(|inline| inline.as_custom()?.data::<Formula>())
            .map(|math| math.source.as_ref())
            .collect();
        assert_eq!(formulas, ["x^2"]);
        assert_eq!(code.code().as_ref(), "$code$\n$$wall$$");
        assert!(
            matches!(node.data::<Extra>(), Some(Extra::Render(math)) if math.kind == Kind::DisplayMath)
        );
    }

    #[test]
    fn completing_special_fences_promotes_only_the_finished_blocks() {
        let extensions = Arc::new(parsers(MarkdownExtensions::default()));
        for (open, close, kind) in [
            ("$$\nx^2", "\n$$", Kind::DisplayMath),
            ("```mermaid\nflowchart TD\nA --> B", "\n```", Kind::Mermaid),
        ] {
            let waiting = parse_markdown(open, extensions.clone()).unwrap();
            let [BlockNode::Custom { node, .. }] = waiting.as_slice() else {
                panic!("expected an incomplete custom block");
            };
            assert!(
                matches!(node.data::<Extra>(), Some(Extra::Source(raw)) if raw.as_ref() == open)
            );
            let complete = parse_markdown(&format!("{open}{close}"), extensions.clone()).unwrap();
            let [BlockNode::Custom { node, .. }] = complete.as_slice() else {
                panic!("expected a completed custom block");
            };
            assert!(
                matches!(node.data::<Extra>(), Some(Extra::Render(formula)) if formula.kind == kind)
            );
        }
    }
}
