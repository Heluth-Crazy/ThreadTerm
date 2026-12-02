use super::*;
use crate::browser::markup::{self, ImageContentRect, Mark, Markup, Tool};
use base64::Engine as _;

pub(super) struct MarkupEditor {
    shot: Shot,
    image: Arc<Image>,
    markup: Markup,
    tool: Tool,
    drag: Option<Vec<markup::Point>>,
    content: Rc<Cell<Option<ImageContentRect>>>,
    saving: Option<u64>,
    failed: bool,
}

fn paint_mark(mark: &Mark, content: ImageContentRect, window: &mut Window) {
    let width = px((mark.width * content.width.min(content.height)).max(1.));
    let color = rgba(u32::from_be_bytes(mark.color.0));
    for points in mark.canvas_paths(content) {
        let mut path = PathBuilder::stroke(width);
        for (index, (x, y)) in points.into_iter().enumerate() {
            if index == 0 {
                path.move_to(point(px(x), px(y)));
            } else {
                path.line_to(point(px(x), px(y)));
            }
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

fn contained_image(
    bounds: Bounds<Pixels>,
    shot_width: u32,
    shot_height: u32,
) -> Option<ImageContentRect> {
    let width: f32 = bounds.size.width.into();
    let height: f32 = bounds.size.height.into();
    if width <= 0. || height <= 0. || shot_width == 0 || shot_height == 0 {
        return None;
    }
    let ratio = (width / shot_width as f32).min(height / shot_height as f32);
    let image_width = shot_width as f32 * ratio;
    let image_height = shot_height as f32 * ratio;
    let left: f32 = bounds.left().into();
    let top: f32 = bounds.top().into();
    Some(ImageContentRect {
        x: left + (width - image_width) / 2.,
        y: top + (height - image_height) / 2.,
        width: image_width,
        height: image_height,
    })
}

impl Browser {
    pub(super) fn open_design_markup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shot) = self
            .design
            .edit()
            .filter(|note| !note.source_gone)
            .and_then(|note| note.screenshot.clone())
        else {
            return;
        };
        let Some(bytes) = shot
            .png_data_url
            .strip_prefix("data:image/png;base64,")
            .and_then(|data| base64::engine::general_purpose::STANDARD.decode(data).ok())
        else {
            return;
        };
        self.revert_design_styles();
        self.design.markup = Some(MarkupEditor {
            markup: Markup::from_shot(&shot),
            shot,
            image: Arc::new(Image::from_bytes(ImageFormat::Png, bytes)),
            tool: Tool::Pen,
            drag: None,
            content: Default::default(),
            saving: None,
            failed: false,
        });
        self.design.close_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn cancel_design_markup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.design.markup = None;
        self.design
            .input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    fn design_mark_color(&self) -> markup::Color {
        let [_, red, green, blue] = crate::palette::packed(self.p.primary).to_be_bytes();
        markup::Color([red, green, blue, 255])
    }

    fn begin_design_mark(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(editor) = self.design.markup.as_mut() else {
            return;
        };
        let Some(rect) = editor.content.get() else {
            return;
        };
        let (x, y) = (position.x.into(), position.y.into());
        if editor.saving.is_some() || !rect.contains(x, y) {
            return;
        }
        editor.drag = rect.normalize(x, y).map(|point| vec![point, point]);
        cx.notify();
    }

    fn update_design_mark(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(editor) = self.design.markup.as_mut() else {
            return;
        };
        let Some(point) = editor
            .content
            .get()
            .and_then(|r| r.normalize(position.x.into(), position.y.into()))
        else {
            return;
        };
        let Some(points) = &mut editor.drag else {
            return;
        };
        if editor.tool == Tool::Pen && points.len() < 4096 {
            if points.last() != Some(&point) {
                points.push(point);
            }
        } else if let Some(end) = points.last_mut() {
            *end = point;
        }
        cx.notify();
    }

    fn finish_design_mark(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.update_design_mark(position, cx);
        let color = self.design_mark_color();
        if let Some(editor) = &mut self.design.markup
            && let Some(points) = editor.drag.take()
            && let Some(mark) = Mark::new(editor.tool, points, color, 0.012)
        {
            editor.markup.push(mark);
            cx.notify();
        }
    }

    fn undo_design_mark(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.design.markup
            && editor.saving.is_none()
        {
            editor.markup.undo();
            cx.notify();
        }
    }

    fn save_design_markup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note_id) = self.design.edit().map(|note| note.id.clone()) else {
            return;
        };
        let request = self.design.request();
        let location = self.page_fence.location_revision();
        let Some(editor) = &mut self.design.markup else {
            return;
        };
        if editor.saving.is_some() || editor.markup.marks.is_empty() {
            return;
        }
        editor.saving = Some(request);
        let source = editor.shot.clone();
        let source_id = source.id.clone();
        let markup = editor.markup.clone();
        cx.spawn_in(window, async move |browser, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { markup.render_copy(&source) })
                .await;
            let _ = browser.update_in(cx, |browser, window, cx| {
                let Some(editor) = browser.design.markup.as_mut() else {
                    return;
                };
                if editor.saving != Some(request) {
                    return;
                }
                if browser.page_fence.location_revision() != location {
                    browser.cancel_design_markup(window, cx);
                    return;
                }
                editor.saving = None;
                match result {
                    Ok(shot) => {
                        if let Some(Surface::Edit(note, _)) = browser.design.surface.as_mut()
                            && note.id == note_id
                            && note
                                .screenshot
                                .as_ref()
                                .is_some_and(|image| image.id == source_id)
                        {
                            if !note.id.is_empty() {
                                browser.design.queue.borrow_mut().replace_screenshot(
                                    &note.id,
                                    &source_id,
                                    shot.clone(),
                                );
                            }
                            note.screenshot = Some(shot);
                        }
                        browser.cancel_design_markup(window, cx);
                    }
                    Err(_) => {
                        editor.failed = true;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_design_markup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editor = self.design.markup.as_ref()?;
        let zh = self.zh;
        let tokens = self.p.into();
        let label = tr(zh, "标绘截图", "Mark up screenshot");
        let content = editor.content.clone();
        let (width, height) = (editor.shot.width, editor.shot.height);
        let marks = editor.markup.marks.clone();
        let draft = editor.drag.as_ref().and_then(|points| {
            Mark::new(editor.tool, points.clone(), self.design_mark_color(), 0.012)
        });
        let paint = canvas(
            move |bounds, _, _| {
                let rect = contained_image(bounds, width, height);
                content.set(rect);
                rect
            },
            move |_, rect, window, _| {
                if let Some(content) = rect {
                    for mark in marks.iter().chain(draft.iter()) {
                        paint_mark(mark, content, window);
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let toolbar_button = |tool, id, text, cx: &mut Context<Self>| {
            mac::button(
                id,
                text,
                tokens,
                if editor.tool == tool {
                    mac::ButtonKind::Primary
                } else {
                    mac::ButtonKind::Ghost
                },
            )
            .aria_selected(editor.tool == tool)
            .h(px(26.))
            .disabled(editor.saving.is_some())
            .on_click(cx.listener(move |browser, _, _, cx| {
                if let Some(editor) = &mut browser.design.markup {
                    editor.tool = tool;
                    cx.notify();
                }
            }))
        };
        Some(
            div()
                .id("design-markup-editor")
                .accessibility_id("design-markup-editor")
                .role(Role::Group)
                .aria_label(label)
                .flex()
                .flex_col()
                .gap(px(6.))
                .capture_key_down(cx.listener(|browser, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key.eq_ignore_ascii_case("z")
                        && event.keystroke.modifiers == Modifiers::control()
                        && !event.is_held
                    {
                        browser.undo_design_mark(cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(32.))
                        .gap(px(2.))
                        .child(toolbar_button(
                            Tool::Pen,
                            "design-markup-pen",
                            tr(zh, "笔", "Pen"),
                            cx,
                        ))
                        .child(toolbar_button(
                            Tool::Rectangle,
                            "design-markup-rectangle",
                            tr(zh, "矩形", "Rectangle"),
                            cx,
                        ))
                        .child(toolbar_button(
                            Tool::Ellipse,
                            "design-markup-ellipse",
                            tr(zh, "椭圆", "Ellipse"),
                            cx,
                        ))
                        .child(toolbar_button(
                            Tool::Arrow,
                            "design-markup-arrow",
                            tr(zh, "箭头", "Arrow"),
                            cx,
                        ))
                        .child(
                            mac::button(
                                "design-markup-undo",
                                tr(zh, "撤销", "Undo"),
                                tokens,
                                mac::ButtonKind::Ghost,
                            )
                            .h(px(26.))
                            .disabled(editor.saving.is_some() || editor.markup.marks.is_empty())
                            .on_click(
                                cx.listener(|browser, _, _, cx| browser.undo_design_mark(cx)),
                            ),
                        ),
                )
                .child(
                    div()
                        .id("design-markup-canvas")
                        .accessibility_id("design-markup-canvas")
                        .role(Role::Group)
                        .aria_label(tr(zh, "截图画布", "Screenshot canvas"))
                        .relative()
                        .w_full()
                        .h(px(175.))
                        .overflow_hidden()
                        .bg(tokens.control)
                        .child(
                            img(editor.image.clone())
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        )
                        .child(paint)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|browser, event: &MouseDownEvent, _, cx| {
                                browser.begin_design_mark(event.position, cx)
                            }),
                        )
                        .on_mouse_move(cx.listener(|browser, event: &MouseMoveEvent, _, cx| {
                            browser.update_design_mark(event.position, cx)
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|browser, event: &MouseUpEvent, _, cx| {
                                browser.finish_design_mark(event.position, cx)
                            }),
                        )
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(|browser, event: &MouseUpEvent, _, cx| {
                                browser.finish_design_mark(event.position, cx)
                            }),
                        ),
                )
                .when(editor.failed, |el| {
                    el.child(div().text_color(self.p.muted).child(tr(
                        zh,
                        "无法保存截图副本",
                        "Could not save a screenshot copy",
                    )))
                })
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(6.))
                        .child(
                            mac::button(
                                "design-markup-cancel",
                                tr(zh, "取消", "Cancel"),
                                tokens,
                                mac::ButtonKind::Default,
                            )
                            .track_focus(&self.design.close_focus)
                            .on_click(cx.listener(
                                |browser, _, window, cx| browser.cancel_design_markup(window, cx),
                            )),
                        )
                        .child(
                            mac::button(
                                "design-markup-save",
                                tr(zh, "保存副本", "Save copy"),
                                tokens,
                                mac::ButtonKind::Primary,
                            )
                            .disabled(editor.saving.is_some() || editor.markup.marks.is_empty())
                            .on_click(cx.listener(
                                |browser, _, window, cx| browser.save_design_markup(window, cx),
                            )),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{contained_image, markup};
    use gpui_kit::{Bounds, point, px, size};
    #[test]
    fn contain_accounts_for_letterboxing_at_either_scale() {
        for scale in [1.25, 1.5] {
            let bounds = Bounds {
                origin: point(px(10. * scale), px(20. * scale)),
                size: size(px(300. * scale), px(200. * scale)),
            };
            let rect = contained_image(bounds, 400, 100).unwrap();
            assert_eq!((rect.width, rect.height), (300. * scale, 75. * scale));
            assert_eq!(
                rect.normalize(rect.x + rect.width / 2., rect.y + rect.height / 2.)
                    .unwrap(),
                markup::Point { x: 0.5, y: 0.5 }
            );
            assert!(!rect.contains(rect.x + 1., rect.y - 1.));
        }
    }
}
