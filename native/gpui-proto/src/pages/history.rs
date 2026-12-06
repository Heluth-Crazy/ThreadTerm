use super::*;
use serde::Deserialize;
use serde_json::json;
use threadterm_client::protocol::ChatItem;

/// A native record is deliberately identified by the provider/native-id pair.
/// A native id is only unique inside one provider, so never reduce this to a
/// title, cwd, or the native id alone.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogHistoryItem {
    provider: String,
    native_id: String,
    title: String,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    resumable: bool,
}

pub struct CatalogHistory {
    store: Entity<Store>,
    p: Palette,
    state: CatalogHistoryState,
    selected: Option<CatalogHistoryItem>,
    transcript: Option<Vec<ChatItem>>,
    technical_open: bool,
    reload_focus: FocusHandle,
    generation: u64,
    _subscription: Subscription,
}

#[derive(Clone)]
enum CatalogHistoryState {
    Loading,
    Ready(Vec<CatalogHistoryItem>),
    Empty,
    Error(String),
}

impl CatalogHistory {
    pub fn new(
        store: Entity<Store>,
        p: Palette,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // A reconnect invalidates the old reader.  Reload then, but avoid a
        // scan for every ordinary Store::Changed snapshot refresh.
        let subscription = cx.subscribe(&store, |this, _, event: &StoreEvent, cx| {
            if matches!(event, StoreEvent::Ready) {
                this.reload(cx);
            }
        });
        let mut rail = Self {
            store,
            p,
            state: CatalogHistoryState::Loading,
            selected: None,
            transcript: None,
            technical_open: false,
            reload_focus: cx.focus_handle(),
            generation: 0,
            _subscription: subscription,
        };
        rail.reload(cx);
        rail
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.state = CatalogHistoryState::Loading;
        self.selected = None;
        self.transcript = None;
        self.technical_open = false;

        // Unlike a saved ThreadTerm session, history has no local catalogue
        // entry.  Ask every runtime-advertised provider and keep the response
        // records intact; unsupported readers report a compact partial error.
        let providers: Vec<String> = self
            .store
            .read(cx)
            .providers
            .iter()
            .map(|provider| provider.id.clone())
            .collect();
        let requests: Vec<_> = providers
            .iter()
            .map(|provider| {
                self.store
                    .read(cx)
                    .request("history.list", json!({"provider": provider, "limit": 80}))
            })
            .collect();

        cx.spawn(async move |this, cx| {
            let mut items = Vec::new();
            let mut first_error = None;
            for request in requests {
                match request.await {
                    Ok(value) => match serde_json::from_value::<HistoryList>(value) {
                        Ok(list) => items.extend(list.items),
                        Err(error) => {
                            first_error.get_or_insert_with(|| error.to_string());
                        }
                    },
                    Err(error) => {
                        first_error.get_or_insert_with(|| error.to_string());
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                items.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
                this.state = if items.is_empty() {
                    first_error.map_or(CatalogHistoryState::Empty, CatalogHistoryState::Error)
                } else {
                    // A list is still useful when one provider cannot scan;
                    // do not discard successful read-only records.
                    CatalogHistoryState::Ready(items)
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn read(&mut self, item: CatalogHistoryItem, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let provider = item.provider.clone();
        let native_id = item.native_id.clone();
        let request = self.store.read(cx).request(
            "history.read",
            json!({"provider": provider, "nativeId": native_id}),
        );
        self.selected = Some(item);
        self.transcript = None;
        self.technical_open = false;
        self.state = CatalogHistoryState::Loading;
        cx.spawn(async move |this, cx| {
            let result: Result<Vec<ChatItem>, String> = match request.await {
                Ok(value) => serde_json::from_value(value).map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                match result {
                    Ok(transcript) => {
                        this.transcript = Some(transcript);
                        this.state = CatalogHistoryState::Ready(Vec::new());
                    }
                    Err(error) => this.state = CatalogHistoryState::Error(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn back_to_list(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.transcript = None;
        self.reload(cx);
    }
}

#[derive(Deserialize)]
struct HistoryList {
    #[serde(default)]
    items: Vec<CatalogHistoryItem>,
}

/// A transcript speaker in words (standard §5): the native reader reports `user` / `assistant`.
fn history_role(role: &str, zh: bool) -> String {
    match (role, zh) {
        ("user", true) => "你".into(),
        ("assistant", true) => "智能体".into(),
        ("system", true) => "系统".into(),
        ("tool", true) => "工具".into(),
        ("user", false) => "You".into(),
        ("assistant", false) => "Agent".into(),
        (other, _) => other.to_owned(),
    }
}
fn history_stamp(updated_at: &str) -> String {
    updated_at
        .chars()
        .take(16)
        .collect::<String>()
        .replace('T', " ")
}

fn history_preview(item: &ChatItem) -> String {
    item.parts
        .iter()
        .filter_map(|part| part.text.as_deref())
        .find(|text| !text.trim().is_empty())
        .map(|text| text.replace('\n', " "))
        .unwrap_or_else(|| "—".to_owned())
}

impl Render for CatalogHistory {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.store.read(cx).zh();
        let selected = self.selected.clone();
        let loading = matches!(self.state, CatalogHistoryState::Loading);
        let error = match &self.state {
            CatalogHistoryState::Error(error) => Some(error.clone()),
            _ => None,
        };
        let items = match &self.state {
            CatalogHistoryState::Ready(items) if selected.is_none() => items.clone(),
            _ => Vec::new(),
        };

        div()
            .id("catalog-history")
            .size_full()
            .overflow_y_scroll()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().text_size(px(11.5)).text_color(p.muted).child(
                                if zh {
                                    "读取不会启动或恢复会话"
                                } else {
                                    "Reading never starts or resumes a session"
                                },
                            )),
                    )
                    .child(
                        div()
                            .id("catalog-history-reload")
                            .accessibility_id("catalog-history-reload")
                            .role(Role::Button)
                            .aria_label(if zh {
                                "重新加载本机历史"
                            } else {
                                "Reload native history"
                            })
                            .h(px(mac::BUTTON_HEIGHT))
                            .track_focus(&self.reload_focus)
                            .tab_stop(true)
                            .px(px(9.))
                            .rounded(px(6.))
                            .bg(p.fill_hover)
                            .text_size(px(11.5))
                            .text_color(p.text)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .hover(move |this| this.bg(p.fill_selected))
                            .focus_visible(move |button| mac::focus_ring(button, p.into()))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reload_focus.focus(window, cx);
                                this.reload(cx);
                            }))
                            .child(if zh { "重新加载" } else { "Reload" }),
                    ),
            )
            .when_some(selected.clone(), |this, selected| {
                let transcript = self.transcript.clone();
                this.child(
                    div()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(p.border)
                        .bg(threadterm_mac::Tokens::from(p).group_fill())
                        .p(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("catalog-history-back")
                                .accessibility_id("catalog-history-back")
                                .role(Role::Button)
                                .aria_label(if zh {
                                    "返回历史列表"
                                } else {
                                    "Back to history list"
                                })
                                .tab_stop(true)
                                .text_size(px(11.5))
                                // A link (standard §3): muted, text colour and underline under the pointer, no arrow.
                                .text_color(p.muted)
                                .hover(move |link| link.text_color(p.text).underline())
                                .focus_visible(move |link| threadterm_mac::focus_ring(link, p.into()))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.back_to_list(cx)))
                                .child(if zh {
                                    "返回全部记录"
                                } else {
                                    "Back to all records"
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(selected.title.clone()),
                        )
                        .child(div().text_size(px(11.5)).text_color(p.muted).child(format!(
                            "{} · {}",
                            crate::tiles::usage_provider_name(&selected.provider),
                            history_stamp(&selected.updated_at)
                        )))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.muted)
                                .truncate()
                                .child(selected.cwd.as_deref().map(crate::shell::menus::display_path).unwrap_or_else(|| {
                                    if zh {
                                        "未记录工作目录".into()
                                    } else {
                                        "No recorded working directory".into()
                                    }
                                })),
                        )
                        .child(div().text_size(px(11.)).text_color(p.faint).child(
                            if selected.resumable {
                                if zh {
                                    "可恢复（此处仅只读）"
                                } else {
                                    "Resumable (read-only here)"
                                }
                            } else if zh {
                                "只读"
                            } else {
                                "Read-only"
                            },
                        ))
                        .when(loading, |this| {
                            this.child(div().text_size(px(11.5)).text_color(p.muted).child(
                                if zh {
                                    "正在读取记录…"
                                } else {
                                    "Reading transcript…"
                                },
                            ))
                        })
                        // A one-line summary; the reader's own error under 技术细节 + 复制 (standard §5).
                        .when_some(error.clone(), |this, error| {
                            this.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(p.danger)
                                    .child(if zh { "无法读取这条记录。" } else { "This record could not be read." }),
                            )
                            .child(threadterm_mac::technical_details_keyed(
                                "catalog-history-read-technical",
                                error,
                                zh,
                                p.into(),
                                window,
                                cx,
                            ))
                        })
                        .when_some(transcript, |this, transcript| {
                            this.children(transcript.into_iter().map(|message| {
                                div()
                                    .rounded(px(7.))
                                    .bg(p.bubble)
                                    .px(px(9.))
                                    .py(px(7.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.muted)
                                            .child(history_role(&message.role, zh)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(p.text)
                                            .line_clamp(3)
                                            .child(history_preview(&message)),
                                    )
                            }))
                        }),
                )
            })
            .when(selected.is_none() && loading, |this| {
                this.child(
                    div()
                        .pt(px(24.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(if zh {
                            "正在扫描本机历史…"
                        } else {
                            "Scanning native history…"
                        }),
                )
            })
            .when(selected.is_none() && !loading && error.is_some(), |this| {
                let details = error.clone().unwrap_or_default();
                let summary = if zh {
                    "无法读取本机历史。请确认智能体服务正在运行后重试。"
                } else {
                    "Native history could not be read. Check that the agent service is running, then try again."
                };
                this.child(
                    div()
                        .rounded(px(8.))
                        .bg(rgb(0xff453a).opacity(0.10))
                        .p(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(0xff453a))
                                .child(summary),
                        )
                        .child(threadterm_mac::technical_details(
                            "catalog-history-technical",
                            details,
                            self.technical_open,
                            zh,
                            p.into(),
                            None,
                            cx,
                            cx.listener(|this, _, _, cx| {
                                this.technical_open = !this.technical_open;
                                cx.notify();
                            }),
                        )),
                )
            })
            .when(
                selected.is_none() && !loading && error.is_none() && items.is_empty(),
                |this| {
                    this.child(
                        div()
                            .pt(px(24.))
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child(if zh {
                                "没有可读取的本机历史。"
                            } else {
                                "No native history is available to read."
                            }),
                    )
                },
            )
            .when(selected.is_none() && !items.is_empty(), |this| {
                this.children(items.into_iter().map(|item| {
                    let key = format!("catalog-history-{}-{}", item.provider, item.native_id);
                    let aria = format!("{} · {}", item.title, crate::tiles::usage_provider_name(&item.provider));
                    let read = item.clone();
                    div()
                        .id(SharedString::from(key.clone()))
                        .accessibility_id(key)
                        .role(Role::Button)
                        .aria_label(aria)
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.border)
                        .bg(threadterm_mac::Tokens::from(p).group_fill())
                        .p(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .cursor_pointer()
                        .hover(move |this| this.bg(p.fill_hover))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.read(read.clone(), cx)),
                        )
                        .child(tile(&item.provider, 22., &p))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(item.title),
                                )
                                .child(div().text_size(px(11.)).text_color(p.muted).child(
                                    format!(
                                        "{} · {}",
                                        crate::tiles::usage_provider_name(&item.provider),
                                        history_stamp(&item.updated_at)
                                    ),
                                ))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(10.5))
                                        .text_color(p.faint)
                                        .child(item.cwd.as_deref().map(crate::shell::menus::display_path).unwrap_or_else(|| {
                                            if zh {
                                                "未记录工作目录".into()
                                            } else {
                                                "No recorded working directory".into()
                                            }
                                        })),
                                ),
                        )
                        .child(div().text_size(px(11.)).text_color(p.primary).child(if zh {
                            "读取"
                        } else {
                            "Read"
                        }))
                }))
            })
    }
}
