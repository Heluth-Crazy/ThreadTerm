//! Selection and safe bulk actions for right-panel tabs.
use super::*;

impl Shell {
    pub(super) fn select_panel_tab(
        &mut self,
        item: Content,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = if extend {
            let state = self.session_content();
            let anchor = state.and_then(|state| state.current).unwrap_or_default();
            let target = state
                .and_then(|state| state.items.iter().position(|tab| tab == &item))
                .unwrap_or(anchor);
            state
                .map(|state| state.items[anchor.min(target)..=anchor.max(target)].to_vec())
                .unwrap_or_default()
        } else {
            vec![item.clone()]
        };
        self.content.tab_selection = selected;
        self.open_content(item, window, cx);
    }

    fn panel_tab_dirty(&self, item: &Content, cx: &App) -> bool {
        let Content::File { path } = item else {
            return false;
        };
        self.active
            .as_ref()
            .and_then(|id| self.content.sessions.get(id))
            .and_then(|state| {
                state
                    .editor
                    .as_ref()
                    .map(|(workbench, _)| workbench.clone())
            })
            .is_some_and(|workbench| workbench.read(cx).document_is_dirty(path, cx))
    }

    pub(super) fn close_panel_tab_items(
        &mut self,
        items: Vec<Content>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if items.iter().any(|item| self.panel_tab_dirty(item, cx)) {
            self.content.dirty_close = Some(items);
            cx.notify();
            return;
        }
        for item in &items {
            self.close_content_item(item, window, cx);
        }
        self.content.tab_selection.clear();
        self.persist_panel();
    }

    pub(super) fn restore_closed_panel_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self
            .active
            .as_ref()
            .and_then(|id| self.content.sessions.get_mut(id))
            .and_then(|state| state.recently_closed.pop())
        else {
            return;
        };
        self.open_content(item, window, cx);
    }

    /// Returns true when the keystroke belonged to the panel tab strip.
    pub(crate) fn handle_panel_tab_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.panel_open() {
            return false;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if key == "t" && modifiers.control && modifiers.shift {
            self.restore_closed_panel_tab(window, cx);
            return true;
        }
        let Some(state) = self.session_content() else {
            return false;
        };
        let Some(current) = state.selected().cloned() else {
            return false;
        };
        let items = state.items.clone();
        let index = state.current.unwrap_or_default();
        let targets = if key == "w" && modifiers.control && modifiers.shift {
            items.into_iter().filter(|item| item != &current).collect()
        } else if key == "w" && modifiers.control && modifiers.alt {
            items.into_iter().skip(index.saturating_add(1)).collect()
        } else if key == "w" && modifiers.control {
            if self.content.tab_selection.is_empty() {
                vec![current]
            } else {
                self.content.tab_selection.clone()
            }
        } else {
            return false;
        };
        self.close_panel_tab_items(targets, window, cx);
        true
    }

    pub(super) fn open_panel_tab_menu(
        &mut self,
        item: Content,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.content.tab_menu = Some(item);
        // Pointer coordinates are window-relative; this menu is a child of
        // the panel, so retain a panel-local anchor to avoid a displaced menu
        // when the drawer is narrow or the panel is docked on the right.
        self.content.tab_menu_position = Some(
            self.content
                .panel_bounds
                .get()
                .map(|bounds| point(position.x - bounds.left(), position.y - bounds.top()))
                .unwrap_or(position),
        );
        cx.notify();
    }

    pub(super) fn render_panel_tab_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let target = self.content.tab_menu.clone()?;
        let position = self
            .content
            .tab_menu_position
            .unwrap_or(point(px(8.), px(39.)));
        let p = self.p;
        let zh = self.zh;
        let selected = if self.content.tab_selection.is_empty() {
            vec![target.clone()]
        } else {
            self.content.tab_selection.clone()
        };
        let copy_value = match &target {
            Content::File { path } | Content::Diff { path, .. } => Some(path.clone()),
            Content::Browser { service } => self.panel_browser_url(*service, cx),
            _ => None,
        };
        let choices = [
            (
                "close-selected",
                if zh {
                    "关闭所选标签"
                } else {
                    "Close selected tabs"
                },
                selected,
            ),
            (
                "close-others",
                if zh {
                    "关闭其他标签"
                } else {
                    "Close other tabs"
                },
                self.session_content()?
                    .items
                    .iter()
                    .filter(|item| *item != &target)
                    .cloned()
                    .collect(),
            ),
            (
                "close-right",
                if zh {
                    "关闭右侧标签"
                } else {
                    "Close tabs to the right"
                },
                {
                    let state = self.session_content()?;
                    let index = state.items.iter().position(|item| item == &target)?;
                    state.items.iter().skip(index + 1).cloned().collect()
                },
            ),
            (
                "close-all",
                if zh {
                    "关闭全部标签"
                } else {
                    "Close all tabs"
                },
                self.session_content()?.items.clone(),
            ),
        ];
        let mut menu = div()
            .id("panel-tab-menu")
            .role(Role::Menu)
            .absolute()
            .left(position.x)
            .top(position.y)
            .w(px(220.))
            .p(px(6.))
            .rounded(px(8.))
            .bg(p.raised)
            .border_1()
            .border_color(p.border)
            .shadow_md()
            .occlude()
            .on_mouse_down_out(cx.listener(|shell, _, _, cx| {
                shell.content.tab_menu = None;
                shell.content.tab_menu_position = None;
                cx.notify();
            }));
        if let Some(value) = copy_value {
            let label = if matches!(target, Content::Browser { .. }) {
                if zh { "复制网址" } else { "Copy URL" }
            } else {
                if zh { "复制路径" } else { "Copy path" }
            };
            menu = menu.child(
                div()
                    .id("copy-panel-tab-location")
                    .role(Role::MenuItem)
                    .h(px(30.))
                    .px(px(9.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .hover(move |row| row.bg(p.fill_hover))
                    .child(label)
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
                        shell.content.tab_menu = None;
                        shell.content.tab_menu_position = None;
                        cx.notify();
                    })),
            );
        }
        for (id, label, items) in choices {
            menu = menu.child(
                div()
                    .id(id)
                    .role(Role::MenuItem)
                    .h(px(30.))
                    .px(px(9.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .hover(move |row| row.bg(p.fill_hover))
                    .child(label)
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.content.tab_menu = None;
                        shell.content.tab_menu_position = None;
                        shell.close_panel_tab_items(items.clone(), window, cx);
                    })),
            );
        }
        Some(menu.into_any_element())
    }

    pub(super) fn render_dirty_panel_close(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let items = self.content.dirty_close.clone()?;
        let discard_items = items.clone();
        let save_items = items.clone();
        let saving = !self.content.panel_save_pending.is_empty();
        let save_error = self.content.panel_save_error.clone();
        let p = self.p;
        let zh = self.zh;
        let button = |id: &'static str, label: &'static str| {
            gpui_kit::base::Button::new(id)
                .accessibility_id(id)
                .accessibility_label(label)
                .h(px(28.))
                .px(px(10.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(move |row| row.bg(p.fill_hover))
                .child(label)
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .id("dirty-panel-dialog")
                .role(Role::Dialog)
                .aria_label(if zh {
                    "有未保存的更改"
                } else {
                    "Unsaved changes"
                })
                .bg(hsla(0., 0., 0., 0.35))
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(340.))
                        .p(px(16.))
                        .rounded(px(10.))
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.border)
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(if zh {
                            "有未保存的更改"
                        } else {
                            "There are unsaved changes"
                        })
                        .when_some(save_error, |card, error| {
                            card.child(div().text_color(p.danger).text_size(px(12.)).child(error))
                        })
                        .when(saving, |card| {
                            card.child(if zh { "正在保存…" } else { "Saving…" })
                        })
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    button(
                                        "dirty-close-cancel",
                                        if zh { "取消" } else { "Cancel" },
                                    )
                                    .on_click(cx.listener(
                                        |shell, _, _, cx| {
                                            shell.content.dirty_close = None;
                                            shell.content.panel_save_pending.clear();
                                            shell.content.panel_save_error = None;
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    button(
                                        "dirty-close-discard",
                                        if zh { "丢弃" } else { "Discard" },
                                    )
                                    .when(!saving, |button| {
                                        button.on_click(cx.listener(move |shell, _, window, cx| {
                                            shell.discard_dirty_panel_tabs(
                                                discard_items.clone(),
                                                window,
                                                cx,
                                            )
                                        }))
                                    }),
                                )
                                .child(
                                    button(
                                        "dirty-close-save",
                                        if zh {
                                            "保存并关闭"
                                        } else {
                                            "Save and close"
                                        },
                                    )
                                    .when(!saving, |button| {
                                        button.on_click(cx.listener(move |shell, _, window, cx| {
                                            shell.save_dirty_panel_tabs(
                                                save_items.clone(),
                                                window,
                                                cx,
                                            )
                                        }))
                                    }),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn save_dirty_panel_tabs(
        &mut self,
        items: Vec<Content>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.content.panel_save_pending.is_empty() {
            return;
        }
        self.content.panel_save_error = None;
        self.content.panel_save_pending = items
            .iter()
            .filter_map(|item| match item {
                Content::File { path } if self.panel_tab_dirty(item, cx) => Some(path.clone()),
                _ => None,
            })
            .collect();
        self.start_next_panel_document_save(window, cx);
    }

    fn start_next_panel_document_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        loop {
            let Some(path) = self.content.panel_save_pending.first().cloned() else {
                let items = self.content.dirty_close.take().unwrap_or_default();
                self.close_panel_tab_items(items, window, cx);
                return;
            };
            let item = Content::File { path: path.clone() };
            if !self.panel_tab_dirty(&item, cx) {
                self.content.panel_save_pending.remove(0);
                continue;
            }
            let editor = self
                .active
                .as_ref()
                .and_then(|id| self.content.sessions.get(id))
                .and_then(|state| state.editor.as_ref().map(|(wb, _)| wb.clone()));
            let started = editor.is_some_and(|editor| {
                editor.update(cx, |wb, cx| wb.save_panel_document(&path, cx))
            });
            if started {
                cx.notify();
                return;
            }
            self.content.panel_save_pending.clear();
            self.content.panel_save_error = Some(if self.zh {
                "无法保存该文档；请检查文件并重试。".into()
            } else {
                "Could not start saving this document. Check it and retry.".into()
            });
            cx.notify();
            return;
        }
    }

    pub(crate) fn panel_document_save_finished(
        &mut self,
        path: &str,
        clean: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .content
            .panel_save_pending
            .first()
            .is_none_or(|pending| pending != path)
        {
            return;
        }
        if !clean {
            self.content.panel_save_pending.clear();
            self.content.panel_save_error = Some(if self.zh {
                "文件在保存时发生了新的更改；请检查后重试。".into()
            } else {
                "The document changed while saving. Review it and retry.".into()
            });
            cx.notify();
            return;
        }
        self.content.panel_save_pending.remove(0);
        self.start_next_panel_document_save(window, cx);
    }

    pub(crate) fn panel_document_save_failed(
        &mut self,
        path: &str,
        message: String,
        cx: &mut Context<Self>,
    ) {
        if self
            .content
            .panel_save_pending
            .first()
            .is_none_or(|pending| pending != path)
        {
            return;
        }
        self.content.panel_save_pending.clear();
        self.content.panel_save_error = Some(message);
        cx.notify();
    }

    fn discard_dirty_panel_tabs(
        &mut self,
        items: Vec<Content>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = self
            .active
            .as_ref()
            .and_then(|id| self.content.sessions.get(id))
            .and_then(|state| state.editor.as_ref().map(|(wb, _)| wb.clone()));
        if let Some(editor) = editor {
            for item in &items {
                if let Content::File { path } = item {
                    editor.update(cx, |wb, cx| wb.discard_panel_document(path, cx));
                }
            }
        }
        self.content.dirty_close = None;
        self.content.panel_save_pending.clear();
        self.content.panel_save_error = None;
        self.close_panel_tab_items(items, window, cx);
    }
}
