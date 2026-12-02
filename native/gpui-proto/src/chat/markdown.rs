use std::{
    cell::RefCell,
    ops::Range,
    sync::{Arc, LazyLock},
};

use gpui_kit::{
    base::{
        MarkdownExtensions, MarkdownNode, MarkdownParseContext, TextView, TextViewState,
        TextViewStyle,
        markdown_ast::Node,
        text::{CodeBlock, CodeBlockHighlighterFn},
    },
    prelude::FluentBuilder as _,
    *,
};
use threadterm_mac as mac;

use crate::palette::Palette;

use super::{body_text, generated_ui::InsertText, secondary_text};

mod extras;
mod extras_renderer;
pub(super) mod pictures;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Surface {
    Conversation,
    Group,
}

pub(super) fn parse_extensions(fold_json: bool, surface: Surface) -> MarkdownExtensions {
    let extensions = extras::parsers(MarkdownExtensions::default()
        .parser_revision(u64::from(fold_json) | (u64::from(surface == Surface::Group) << 1))
        .soft_line_breaks()
        .decimal_lists()
        .html_details()
        .image_node(move |image| (surface == Surface::Conversation).then(|| pictures::parse(image)))
        .block_parser(move |node, context| parse_fold(node, context, fold_json)));
    if surface == Surface::Conversation {
        extensions.text_links(file_links)
    } else {
        extensions
    }
}

pub(crate) type Navigation = Arc<dyn Fn(&str, &mut Window, &mut App) + Send + Sync>;

#[derive(IntoElement)]
pub(crate) struct MarkdownView {
    view: TextView,
    palette: Palette,
    zh: bool,
    fold_json: bool,
    surface: Surface,
    navigate: Option<Navigation>,
    insert: Option<InsertText>,
}

impl RenderOnce for MarkdownView {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        configure(self, &mac::Typography::current(cx))
    }
}

/// Recognize explicit line locations in rendered text. The runtime owns file
/// resolution and containment, and receives no request until the link is used.
fn file_links(text: &str) -> Vec<(Range<usize>, SharedString)> {
    static TOKENS: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"[\p{Latin}0-9:/\\._+~@%$#&=?-]+").unwrap());
    if !text.contains(':') || text.len() > 1_000_000 {
        return Vec::new();
    }
    TOKENS
        .find_iter(text)
        .filter_map(|token| {
            let location = token.as_str().trim_end_matches('.');
            let (path, line, column) = crate::shell::file_location(location);
            let line = line?;
            if line > 1_000_000
                || column.is_some_and(|column| column > 1_000_000)
                || path.contains(['?', '=', '&', '#'])
                || path.contains("://")
            {
                return None;
            }
            if let Some((drive, tail)) = path.split_once(':') {
                let drive = drive.strip_prefix('/').unwrap_or(drive);
                if drive.len() != 1
                    || !drive.as_bytes()[0].is_ascii_alphabetic()
                    || !tail.starts_with(['/', '\\'])
                    || tail.contains(':')
                {
                    return None;
                }
            }
            let name = path.rsplit(['/', '\\']).next()?;
            let has_extension = name.rsplit_once('.').is_some_and(|(stem, extension)| {
                !stem.is_empty()
                    && extension.len() <= 16
                    && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    && extension.bytes().any(|byte| byte.is_ascii_alphabetic())
            });
            if !has_extension
                && !["readme", "makefile", "dockerfile"]
                    .iter()
                    .any(|file| name.eq_ignore_ascii_case(file))
            {
                return None;
            }
            // Markdown links decode one URL layer. A literal percent in a native file name must survive it.
            Some((
                token.start()..token.start() + location.len(),
                location.replace('%', "%25").into(),
            ))
        })
        .take(256)
        .collect()
}

pub(crate) fn view(
    state: &Entity<TextViewState>,
    p: Palette,
    zh: bool,
    surface: Surface,
    navigate: Option<Navigation>,
) -> MarkdownView {
    view_with_insert(state, p, zh, surface, navigate, None)
}

pub(super) fn view_with_insert(
    state: &Entity<TextViewState>,
    p: Palette,
    zh: bool,
    surface: Surface,
    navigate: Option<Navigation>,
    insert: Option<InsertText>,
) -> MarkdownView {
    MarkdownView { view: TextView::new(state), palette: p, zh, fold_json: true, surface, navigate, insert }
}

pub(super) fn transient(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    p: Palette,
    zh: bool,
    navigate: Option<Navigation>,
    insert: Option<InsertText>,
) -> MarkdownView {
    MarkdownView {
        view: TextView::markdown(id, text),
        palette: p,
        zh,
        fold_json: true,
        surface: Surface::Conversation,
        navigate,
        insert,
    }
}

fn configure(markdown: MarkdownView, typography: &mac::Typography) -> TextView {
    let MarkdownView { view, palette: p, zh, fold_json, surface, navigate, insert } = markdown;
    let tokens = p.into();
    let body_size = typography.chat_size();
    let style = TextViewStyle::default()
        .with_dark(p.dark)
        .with_foreground(p.text)
        .with_muted_foreground(p.muted)
        .with_link(p.primary)
        .with_selection(p.primary.opacity(0.22))
        .with_code_background(p.raised)
        .with_border(p.border)
        .with_strikethrough_thickness(px(1.6))
        .with_paragraph_gap(rems(0.55))
        .with_heading(move |level| {
            let ratio = match level {
                1 => 1.30,
                2 => 1.18,
                3 => 1.06,
                4 => 1.0,
                5 => 0.94,
                _ => 0.89,
            };
            StyleRefinement::default()
                .text_size(body_size * ratio)
                .mt(px(12.))
                .mb(px(3.))
        })
        .with_code_block(mac::markdown_code_with_size(tokens, typography.code_font(), typography.code_size()))
        .with_inline_code(HighlightStyle {
            background_color: Some(p.soft),
            ..Default::default()
        })
        .with_inline_code_style(mac::markdown_inline_code().font(typography.code_font()).text_size(typography.code_size()))
        .with_table({
            let mut table = StyleRefinement::default().bg(hsla(0., 0., 0., 0.));
            table.overflow.x = Some(Overflow::Scroll);
            table
        })
        .with_table_head(
            StyleRefinement::default()
                .bg(hsla(0., 0., 0., 0.))
                .font_weight(FontWeight::BOLD),
        )
        .with_table_cell(StyleRefinement::default().px(px(8.)).py(px(5.)));
    let fold_navigation = navigate.clone();
    let fold_insert = insert.clone();
    let extensions = parse_extensions(fold_json, surface)
        .code_action_header()
        .language_highlighter("diff", diff_highlighter(p))
        .table_scrollbar(move |handle| mac::markdown_scrollbar(handle, tokens))
        .image_renderer(pictures::NODE, move |node, _, window, cx| {
            pictures::render(node, tokens, zh, window, cx)
        })
        .block_renderer("chat-fold", move |node, window, cx| {
            render_fold(node, p, zh, surface, fold_navigation.clone(), fold_insert.clone(), window, cx)
        });
    let extensions = extras::renderers(extensions, p, zh, insert);

    body_text(view, typography)
        .selectable(true)
        .style(style)
        .markdown_extensions(extensions)
        .link(|link, _| crate::shell::is_chat_link(&link.url).then(|| link.clone()))
        .on_link_click(move |href, event, window, cx| {
            let activate = match event {
                ClickEvent::Mouse(click) => {
                    matches!(click.up.button, MouseButton::Left | MouseButton::Middle)
                }
                ClickEvent::Touch(click) => !click.long_press,
                ClickEvent::Keyboard(_) => true,
            };
            if !activate {
                return;
            }
            if let Some(navigate) = &navigate {
                navigate(href, window, cx);
            } else if url::Url::parse(href)
                .is_ok_and(|url| matches!(url.scheme(), "https" | "http" | "mailto"))
            {
                cx.open_url(href);
            }
        })
        .code_block_actions(move |block, _, _| {
            let code = block.code().clone();
            let language = block.lang().unwrap_or_else(|| if zh { "纯文本" } else { "Plain text" }.into());
            div().w_full().min_w_0().flex().justify_between().items_center().gap(px(6.))
                .child(div().min_w_0().truncate().text_size(px(12.)).text_color(p.muted).child(language))
                .child(
                mac::button(
                    "copy-code",
                    if zh { "复制" } else { "Copy" },
                    tokens,
                    mac::ButtonKind::Ghost,
                )
                .accessibility_id("copy-code")
                .opacity(0.)
                .group_hover("chat-code", |s| s.opacity(1.))
                .focus_visible(move |s| mac::focus_ring(s, tokens).opacity(1.))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()));
                }),
            )
        })
}

type DiffCache = Option<((Hsla, Hsla, Hsla), Arc<CodeBlockHighlighterFn>)>;

fn diff_highlighter(p: Palette) -> Arc<CodeBlockHighlighterFn> {
    thread_local! {
        static CACHE: RefCell<DiffCache> = const { RefCell::new(None) };
    }
    let palette = (p.running, p.danger, p.raised);
    CACHE.with_borrow_mut(|cached| {
        if let Some((colors, highlighter)) = cached
            && *colors == palette
        {
            return highlighter.clone();
        }
        let add = mac::label_ink(p.running, p.raised);
        let remove = mac::label_ink(p.danger, p.raised);
        let highlighter: Arc<CodeBlockHighlighterFn> =
            Arc::new(move |block| diff_styles(block, add, remove));
        *cached = Some((palette, highlighter.clone()));
        highlighter
    })
}

fn diff_styles(
    block: &CodeBlock,
    add: Hsla,
    remove: Hsla,
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let code = block.code();
    let mut start = 0;
    code.split_inclusive('\n')
        .filter_map(|line| {
            let offset = start;
            start += line.len();
            let color = match line.as_bytes().first() {
                Some(b'+') if !line.starts_with("+++ ") => add,
                Some(b'-') if !line.starts_with("--- ") => remove,
                _ => return None,
            };
            Some((
                offset..offset + line.trim_end_matches('\n').len(),
                HighlightStyle {
                    color: Some(color),
                    ..Default::default()
                },
            ))
        })
        .collect()
}

/// Use a standalone bold first line as the heading, the way the desktop
/// transcript does. A preview of other thoughts removes inline delimiters.
pub(super) fn thought(text: &str) -> (String, &str) {
    static LINK: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"!?\[([^\]]*)\]\([^)]*\)").unwrap());
    static PREFIX: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^\s*(?:#{1,6}|[-*+]|\d+\.)[ \t]+").unwrap());
    let text = text.trim();
    let line = text.lines().next().unwrap_or_default().trim_end();
    if let Some(title) = line
        .strip_prefix("**")
        .and_then(|line| line.strip_suffix("**"))
        && !title.contains('*')
    {
        return (title.trim().to_owned(), text[line.len()..].trim());
    }
    let line = LINK.replace_all(line, "$1");
    let line = PREFIX.replace(&line, "");
    (
        line.replace(['`'], "")
            .replace("**", "")
            .replace("__", "")
            .replace("~~", "")
            .trim()
            .to_owned(),
        text,
    )
}

#[derive(Clone)]
enum Fold {
    Details {
        summary: String,
        body: String,
        open: bool,
    },
    Json {
        lines: usize,
    },
}

fn parse_fold(node: &Node, cx: &MarkdownParseContext<'_>, fold_json: bool) -> Option<MarkdownNode> {
    let fold = match node {
        Node::Code(code)
            if fold_json
                && code
                    .lang
                    .as_deref()
                    .is_some_and(|lang| lang.eq_ignore_ascii_case("json")) =>
        {
            let lines = code.value.lines().count();
            if lines <= 20 && code.value.len() <= 2048 {
                return None;
            }
            Fold::Json { lines }
        }
        Node::Html(html) => parse_details(&html.value)?,
        _ => return None,
    };
    let label = match &fold {
        Fold::Details { summary, .. } => summary.clone(),
        Fold::Json { .. } => "JSON".to_owned(),
    };
    Some(
        MarkdownNode::new("chat-fold", fold)
            .text(label)
            .markdown(cx.node_source(node).unwrap_or_default().to_owned()),
    )
}

fn parse_details(html: &str) -> Option<Fold> {
    use std::sync::LazyLock;
    static DETAILS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?is)\A\s*<details\b([^>]*)>\s*(?:<summary\b[^>]*>(.*?)</summary\s*>)?(.*?)</details\s*>\s*\z").unwrap()
    });
    static TAG: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"<[^>]*>").unwrap());
    static OPEN: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)(?:^|\s)open(?:\s|=|$)").unwrap());
    let parts = DETAILS.captures(html)?;
    Some(Fold::Details {
        summary: parts.get(2).map_or_else(String::new, |text| {
            TAG.replace_all(text.as_str(), "")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        }),
        body: parts[3].trim().to_owned(),
        open: OPEN.is_match(&parts[1]),
    })
}

pub(super) fn summary_fold(
    id: ElementId,
    label: SharedString,
    expanded: bool,
    tokens: mac::Tokens,
    typography: &mac::Typography,
) -> base::Button {
    mac::style_button(
        base::Button::new(id).accessibility_label(label.clone()),
        tokens,
        mac::ButtonKind::Ghost,
    )
    .max_w_full()
    .h_auto()
    .min_h(px(mac::BUTTON_HEIGHT))
    .py(px(3.))
    .justify_start()
    .aria_expanded(expanded)
    .child(secondary_text(div().min_w_0().whitespace_normal(), typography).child(label))
}

fn render_fold(
    node: &MarkdownNode,
    p: Palette,
    zh: bool,
    surface: Surface,
    navigate: Option<Navigation>,
    insert: Option<InsertText>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(fold) = node.data::<Fold>() else {
        return div().into_any_element();
    };
    let key = node.source_range().map_or(0, |range| range.start);
    let (label, open) = match fold {
        Fold::Details { summary, open, .. } => {
            let summary = if summary.is_empty() {
                if zh { "详情" } else { "Details" }
            } else {
                summary
            };
            (summary.to_owned(), *open)
        }
        Fold::Json { lines } => (
            if zh {
                format!("JSON · {lines} 行")
            } else {
                format!("JSON · {lines} lines")
            },
            false,
        ),
    };
    let state = window.use_keyed_state(("markdown-fold", key), cx, |_, _| open);
    let expanded = *state.read(cx);
    let focus = window.use_keyed_state(("markdown-fold-focus", key), cx, |_, cx| cx.focus_handle());
    let focus = focus.read(cx).clone();
    let t = p.into();
    let button = summary_fold("toggle".into(), label.into(), expanded, t, &mac::Typography::current(cx));
    mac::group(t)
        .id(("markdown-disclosure", key))
        .flex()
        .flex_col()
        .when(expanded, |fold| fold.on_key_down({
            let state = state.clone();
            let focus = focus.clone();
            move |event, window, cx| {
                if event.keystroke.key == "escape" {
                    state.update(cx, |open, cx| {
                        *open = false;
                        cx.notify();
                    });
                    focus.focus(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }
        }))
        .child(
            button.track_focus(&focus).on_click(move |_, _, cx| {
                state.update(cx, |open, cx| {
                    *open = !*open;
                    cx.notify();
                });
            }),
        )
        .when(expanded, |this| {
            let id = ("markdown-fold-body", key);
            let (view, fold_json) = match fold {
                Fold::Details { body, .. } => (TextView::markdown(id, body.clone()), true),
                Fold::Json { .. } => (TextView::markdown(id, node.as_markdown().to_owned()), false),
            };
            let body = MarkdownView { view, palette: p, zh, fold_json, surface, navigate, insert };
            this.child(div().min_w_0().px(px(8.)).pb(px(6.)).child(body))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Fold, file_links, parse_details, thought};

    #[test]
    fn file_links_keep_literal_paths_and_skip_urls_and_non_locations() {
        let text = r"见src/main.rs:27:4。C:\docs\note%20.md:4, Makefile:2 and docs/a.ts#L7C8.
                     https://example.test/src/a.rs:9, https://host?q=src/a.rs:2, 3.14:2, src/a.rs:0";
        let links: Vec<_> = file_links(text)
            .into_iter()
            .map(|(span, href)| (&text[span], href.to_string()))
            .collect();
        assert_eq!(
            links,
            [
                ("src/main.rs:27:4", "src/main.rs:27:4".into()),
                (r"C:\docs\note%20.md:4", r"C:\docs\note%2520.md:4".into()),
                ("Makefile:2", "Makefile:2".into()),
                ("docs/a.ts#L7C8", "docs/a.ts#L7C8".into()),
            ]
        );
    }

    #[test]
    fn thinking_disclosure_uses_a_plain_summary_and_keeps_the_markdown_body() {
        assert_eq!(
            thought("**Check the renderer**\n\n- Read `chat.rs`"),
            ("Check the renderer".to_owned(), "- Read `chat.rs`")
        );
        let text = "## See [the file](src/chat.rs)\n\n~~Old~~";
        assert_eq!(thought(text), ("See the file".to_owned(), text));
    }

    #[test]
    fn details_keep_the_body_and_honor_the_html_open_attribute() {
        let html = "<DETAILS open><summary>Show <b>more</b></summary>\n\n**Body**\n</DETAILS>";
        assert!(matches!(
            parse_details(html),
            Some(Fold::Details { summary, body, open: true })
                if summary == "Show more" && body == "**Body**"
        ));
        assert!(parse_details("<details><summary>Incomplete</summary>").is_none());
    }
}
