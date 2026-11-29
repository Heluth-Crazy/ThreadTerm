//! Native, read-only Word page renderer.
//!
//! The document parser deliberately keeps this module free of OOXML concerns.  This
//! view measures each page through GPUI's variable-height `ListState`, so large
//! documents do not instantiate every page at once.

use super::tr;
use super::word::{WordBlock, WordComment, WordDocument, WordPage, WordParagraph};
use super::word_parts::page_text;
use crate::{Language, WorkbenchTheme};
use gpui_kit::{base::Scrollbar, prelude::FluentBuilder as _, *};
use std::sync::Arc;
use threadterm_mac as mac;

const PAGE_GUTTER: f32 = 12.;

pub(super) fn render_document(
    document: &Arc<WordDocument>,
    theme: &WorkbenchTheme,
    language: Language,
) -> AnyElement {
    WordPreview {
        document: document.clone(),
        theme: theme.clone(),
        language,
    }
    .into_any_element()
}

#[derive(IntoElement)]
struct WordPreview {
    document: Arc<WordDocument>,
    theme: WorkbenchTheme,
    language: Language,
}

impl RenderOnce for WordPreview {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = ("word-preview", Arc::as_ptr(&self.document) as usize);
        let view = window.use_keyed_state(key, cx, |_, cx: &mut Context<WordView>| {
            cx.on_release(|view, cx| {
                // GPUI keeps decoded image assets until they are removed from its cache.
                for block in view.document.pages.iter().flat_map(|page| &page.blocks) {
                    if let WordBlock::Image(image) = block {
                        image.image.clone().remove_asset(cx);
                    }
                }
            })
            .detach();
            WordView::new(self.document.clone(), self.theme.clone(), self.language)
        });
        view.update(cx, |this, _| {
            this.theme = self.theme;
            this.language = self.language;
        });
        view
    }
}

struct WordView {
    document: Arc<WordDocument>,
    pages: ListState,
    width: Pixels,
    selected_comment: Option<String>,
    theme: WorkbenchTheme,
    language: Language,
}

impl WordView {
    fn new(document: Arc<WordDocument>, theme: WorkbenchTheme, language: Language) -> Self {
        // A conservative hint gives the scrollbar a useful initial size.  GPUI replaces
        // it as visible pages are measured, retaining correct variable page heights.
        let pages = ListState::new(document.pages.len().max(1), ListAlignment::Top, px(640.))
            .with_uniform_item_height(px(document.page_height + PAGE_GUTTER));
        Self {
            document,
            pages,
            width: px(0.),
            selected_comment: None,
            theme,
            language,
        }
    }

    fn comment(&self) -> Option<&WordComment> {
        self.selected_comment.as_deref().and_then(|id| {
            self.document
                .comments
                .iter()
                .find(|comment| comment.id == id)
        })
    }
}

impl Render for WordView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = (&self.theme).into();
        let doc = self.document.clone();
        let theme = self.theme.clone();
        let language = self.language;
        let owner = cx.weak_entity();
        let page_count = doc.pages.len();
        let width = self.width;
        let available = width.as_f32();
        let scale = if available > 0. {
            ((available - PAGE_GUTTER * 2.) / doc.page_width.max(1.)).clamp(0.1, 1.)
        } else {
            0.5
        };

        let page_list = list(self.pages.clone(), move |index, _window, app| {
            let Some(page) = doc.pages.get(index) else {
                return div().into_any_element();
            };
            render_page(
                page,
                index,
                &doc,
                &theme,
                language,
                owner.clone(),
                scale,
                available,
                app,
            )
            .into_any_element()
        })
        .flex_1()
        .min_h_0()
        .w_full();

        let measure_owner = cx.weak_entity();
        let mut root = div()
            .id("word-document-preview")
            .accessibility_id("word-document-preview")
            .role(Role::Document)
            .aria_label(tr(language, "Read-only Word document", "只读 Word 文档"))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(self.theme.panel)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.selected_comment.take().is_some() {
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(page_list)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::vertical(&self.pages).viewport_from_layout()),
            )
            .child(
                canvas(
                    move |bounds, _, cx| {
                        if width != bounds.size.width {
                            let owner = measure_owner.clone();
                            cx.defer(move |cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    if this.width != bounds.size.width {
                                        this.width = bounds.size.width;
                                        this.pages.remeasure();
                                        cx.notify();
                                    }
                                });
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .when(page_count == 0, |root| {
                root.child(
                    div()
                        .id("word-document-empty")
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(self.theme.muted)
                        .child(tr(
                            language,
                            "This document has no pages.",
                            "此文档没有页面。",
                        )),
                )
            });

        if let Some(comment) = self.comment() {
            let close_owner = cx.weak_entity();
            let panel = mac::popover(tokens)
                .id("word-comment-popover")
                .w(px(320.))
                .max_w_full()
                .max_h(px(300.))
                .overflow_y_scroll()
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .on_mouse_down_out(move |_, _, app| {
                    let _ = close_owner.update(app, |this, cx| {
                        this.selected_comment = None;
                        cx.notify();
                    });
                })
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tokens.text)
                                        .child(if comment.author.is_empty() {
                                            tr(language, "Comment", "批注").to_owned()
                                        } else {
                                            comment.author.clone()
                                        }),
                                )
                                .when(!comment.date.is_empty(), |meta| {
                                    meta.child(
                                        div()
                                            .text_xs()
                                            .text_color(tokens.muted)
                                            .child(comment.date.clone()),
                                    )
                                }),
                        )
                        .child(
                            mac::button(
                                "word-comment-close",
                                tr(language, "Close comment", "关闭批注"),
                                tokens,
                                mac::ButtonKind::Ghost,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.selected_comment = None;
                                cx.notify();
                            })),
                        ),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(tokens.text)
                        .whitespace_normal()
                        .child(comment.text.clone()),
                );
            root = root.child(
                div()
                    .absolute()
                    .top(px(12.))
                    .left(px(12.))
                    .right(px(12.))
                    .flex()
                    .justify_end()
                    .child(panel),
            );
        }
        root
    }
}

fn render_page(
    page: &WordPage,
    index: usize,
    document: &WordDocument,
    theme: &WorkbenchTheme,
    language: Language,
    owner: WeakEntity<WordView>,
    scale: f32,
    available: f32,
    _app: &mut App,
) -> impl IntoElement {
    let width = (document.page_width * scale).min(if available > 0. {
        (available - PAGE_GUTTER * 2.).max(1.)
    } else {
        document.page_width
    });
    let height = (document.page_height * scale).max(208.);
    let [top, right, bottom, left] = document.margin;
    let mut paper = mac::elevated(
        div()
            .id(format!("word-page-{index}"))
            .accessibility_id(format!("word-page-{index}"))
            .role(Role::Group)
            .aria_label(match language {
                Language::English => format!("Page {}", index + 1),
                Language::Chinese => format!("第 {} 页", index + 1),
            })
            .w(px(width))
            .min_h(px(height))
            .relative()
            // Paper intentionally remains light in dark mode, like the desktop reader.
            .bg(white())
            .text_color(black().opacity(0.87))
            .font_family(theme.ui_font.clone())
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px((left * scale).clamp(12., 56.)))
                    .pt(px((top * scale).clamp(12., 72.)))
                    .pb(px((bottom * scale).clamp(20., 96.)))
                    .flex_1()
                    .flex()
                    .flex_col()
                    .when(!document.header.is_empty(), |content| {
                        // A header can wrap at narrow page widths. Keeping it in normal
                        // flow reserves its real height before the first paragraph.
                        content.child(
                            div()
                                .mb(px((8. * scale).max(4.)))
                                .text_xs()
                                .text_color(black().opacity(0.55))
                                .whitespace_normal()
                                .child(
                                    document
                                        .header
                                        .iter()
                                        .map(|line| page_text(line, index + 1))
                                        .collect::<Vec<_>>()
                                        .join("  "),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(7.))
                            .children(page.blocks.iter().enumerate().map(|(block_index, block)| {
                                render_block(
                                    block,
                                    index,
                                    block_index,
                                    document,
                                    owner.clone(),
                                    scale,
                                    language,
                                )
                            })),
                    ),
            ),
        mac::Elevation::Card,
        theme.into(),
    );
    if !document.footer.is_empty() || !page.notes.is_empty() {
        paper = paper.child(
            div()
                .absolute()
                .bottom(px((bottom * scale).clamp(8., 80.) / 2.))
                .left(px((left * scale).clamp(12., 56.)))
                .right(px((right * scale).clamp(12., 56.)))
                .text_xs()
                .text_color(black().opacity(0.6))
                .child(
                    document
                        .footer
                        .iter()
                        .map(|line| page_text(line, index + 1))
                        .collect::<Vec<_>>()
                        .join("  "),
                )
                .when(!page.notes.is_empty(), |footer| {
                    footer.child(div().mt(px(3.)).child(page.notes.join("  ")))
                }),
        );
    }
    div()
        .w_full()
        .min_h(px(height + PAGE_GUTTER * 2.))
        .flex()
        .justify_center()
        .pt(px(PAGE_GUTTER))
        .pb(px(PAGE_GUTTER))
        .child(paper)
}

fn render_block(
    block: &WordBlock,
    page: usize,
    block_index: usize,
    document: &WordDocument,
    owner: WeakEntity<WordView>,
    scale: f32,
    language: Language,
) -> AnyElement {
    match block {
        WordBlock::Paragraph(paragraph) => render_paragraph(
            paragraph,
            page,
            block_index,
            document,
            owner,
            scale,
            language,
        ),
        WordBlock::Table(rows) => {
            let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
            div()
                .id(format!("word-table-{page}-{block_index}"))
                .w_full()
                .border_1()
                .border_color(black().opacity(0.28))
                .children(rows.iter().enumerate().map(|(row_index, row)| {
                    div()
                        .id(format!("word-table-row-{page}-{block_index}-{row_index}"))
                        .flex()
                        .w_full()
                        .children((0..columns).map(|column| {
                            div()
                                .id(format!(
                                    "word-table-cell-{page}-{block_index}-{row_index}-{column}"
                                ))
                                .flex_1()
                                .min_w_0()
                                .p(px(4.))
                                .border_r_1()
                                .border_b_1()
                                .border_color(black().opacity(0.2))
                                .text_size(px((13. * scale).max(8.)))
                                .whitespace_normal()
                                .child(row.get(column).cloned().unwrap_or_default())
                        }))
                }))
                .into_any_element()
        }
        WordBlock::Image(image) => {
            let aspect = (image.height / image.width.max(1.)).clamp(0.05, 20.);
            let width = (image.width * scale).clamp(12., 600.);
            div()
                .id(format!("word-image-{page}-{block_index}"))
                .w_full()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id(format!("word-image-alt-{page}-{block_index}"))
                        .aria_label(image.description.clone())
                        .child(
                            img(image.image.clone())
                                .w(px(width))
                                .h(px(width * aspect))
                                .max_w_full(),
                        ),
                )
                .into_any_element()
        }
    }
}

fn render_paragraph(
    paragraph: &WordParagraph,
    page: usize,
    block_index: usize,
    document: &WordDocument,
    owner: WeakEntity<WordView>,
    scale: f32,
    language: Language,
) -> AnyElement {
    let heading_size = paragraph.heading.map(|level| match level {
        1 => 25.,
        2 => 21.,
        3 => 18.,
        _ => 16.,
    });
    let font_size = heading_size
        .or_else(|| paragraph.runs.iter().find_map(|run| run.size))
        .unwrap_or(14.);
    let mut line = div()
        .id(format!("word-paragraph-{page}-{block_index}"))
        .w_full()
        .flex()
        .items_start()
        .text_size(px((font_size * scale).max(8.)))
        .line_height(px((font_size * scale * 1.42).max(11.)))
        .when(paragraph.heading.is_some(), |line| {
            line.font_weight(FontWeight::SEMIBOLD)
        });
    if paragraph.numbering {
        line = line.child(
            div()
                .min_w(px(28.))
                .flex_none()
                .pr(px(6.))
                .text_color(black().opacity(0.8))
                .child(paragraph.list_label.clone().unwrap_or_else(|| "•".into())),
        );
    }
    let mut text = String::new();
    let mut highlights = Vec::new();
    for run in &paragraph.runs {
        let start = text.len();
        text.push_str(&run.text);
        let end = text.len();
        if start == end {
            continue;
        }
        let color = run
            .color
            .map(|[r, g, b]| rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)).into());
        highlights.push((
            start..end,
            HighlightStyle {
                color,
                font_weight: run.bold.then_some(FontWeight::BOLD),
                font_style: run.italic.then_some(FontStyle::Italic),
                underline: run.underline.then_some(UnderlineStyle::default()),
                background_color: (!run.comment_ids.is_empty()).then_some(black().opacity(0.08)),
                ..Default::default()
            },
        ));
    }
    let mut content = div()
        .flex_1()
        .min_w_0()
        .whitespace_normal()
        .child(StyledText::new(text).with_highlights(highlights));
    content = content.children(paragraph.references.iter().filter_map(|id| {
        document
            .comments
            .iter()
            .find(|comment| comment.id == *id)
            .map(|comment| {
                let id = comment.id.clone();
                let owner = owner.clone();
                let anchor_id = format!("word-comment-{id}");
                mac::button(
                    anchor_id.clone(),
                    tr(language, "Comment", "批注"),
                    mac::Tokens::neutral(false),
                    mac::ButtonKind::Ghost,
                )
                .ml(px(3.))
                .accessibility_id(anchor_id)
                .accessibility_label(format!(
                    "{}: {}",
                    if comment.author.is_empty() {
                        tr(language, "Comment", "批注")
                    } else {
                        &comment.author
                    },
                    comment.text
                ))
                .on_click(move |_, _, app| {
                    let _ = owner.update(app, |this, cx| {
                        this.selected_comment = Some(id.clone());
                        cx.notify();
                    });
                })
            })
    }));
    line.child(content).into_any_element()
}
