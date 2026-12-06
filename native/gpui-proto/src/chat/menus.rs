//! Popovers above the chat composer.  Keeping them here gives the add button,
//! suggestions and option picker one anchored surface and prevents the native
//! composer from falling back to an OS picker for actions the desktop exposes.

use crate::icon;
use super::mentions::{
    SlashKeyIntent, slash_click_allowed, slash_hover_allowed, slash_key_intent,
};
use super::{ChatView, MODEL_MENU, UiOption};
use crate::icons::file_type_icon;
use crate::store::operation_id;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::json;

pub(super) const ADD_MENU: &str = "\0add-menu";
pub(super) const QUICK_MESSAGES_MENU: &str = "quick-messages";
pub(super) const REVIEW_MENU: &str = "\0review";

// Input resolves editor actions before dispatching a raw KeyDownEvent.
// Reserve only the visible picker's keys so the same event (including is_held)
// reaches its capture handler. Text editing and IME keep their ordinary bindings.
pub(crate) fn bind_menu_keys(cx: &mut App) {
    let bind = |keys: &[&'static str], context: &'static str, cx: &mut App| {
        cx.bind_keys(keys.iter().copied().map(|key| KeyBinding::new(key, NoAction, Some(context))));
    };
    bind(&["up", "down", "enter", "escape"], "ChatSuggestions > Input", cx);
    bind(&["tab"], "ChatCompletion > Input", cx);
    bind(&["enter"], "ChatCompleted > Input", cx);
    bind(&["ctrl-enter"], "ChatQuestion > Input", cx);
    // #88: the composer pastes itself, so a screenshot on the clipboard can become an attachment.
    bind(&["ctrl-v"], "ChatComposer > Input", cx);
    let navigation = &["up", "down", "home", "end", "enter", "escape", "tab", "shift-tab"];
    bind(navigation, "ChatModelKeys", cx);
    bind(navigation, "ChatModelKeys > Input", cx);
}

#[derive(Default)]
pub(super) struct ReviewPicker {
    pub loading: bool,
    pub providers: Vec<(String, String)>,
    pub scopes: Vec<String>,
    pub provider: Option<String>,
    pub scope: Option<String>,
    pub depth: String,
    pub focus: String,
    pub draft: Option<(u64, String)>,
    pub issue: Option<String>,
}

impl ChatView {
    pub(super) fn composer_is_composing(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.composer
            .update(cx, |editor, cx| editor.marked_text_range(window, cx).is_some())
    }

    pub(super) fn menu_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.composer_is_composing(window, cx) {
            return false;
        }
        if self.choosing.is_some() {
            if event.keystroke.key == "escape" {
                self.choosing = None;
                cx.notify();
                return true;
            }
            return false;
        }
        let text = self.composer.read(cx).value().to_string();
        if self.menu_dismissed.as_deref() == Some(text.as_str()) {
            // Completion dismisses the menu. Consume only the auto-repeat from
            // that same Enter/Tab press so it cannot immediately submit the
            // completed command; the next fresh press remains available.
            if !event.keystroke.modifiers.modified()
                && event.keystroke.key == "enter" && text.trim_start().starts_with('/') {
                if !event.is_held { self.send(window, cx); }
                return true;
            }
            return event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "tab");
        }
        if event.keystroke.modifiers.shift {
            return false;
        }
        let mentions = &self.mention_matches_cached;
        if !mentions.is_empty() {
            let count = mentions.len();
            match event.keystroke.key.as_str() {
                "up" | "down" => {
                    self.menu_index = if event.keystroke.key == "up" {
                        (self.menu_index + count - 1) % count
                    } else {
                        (self.menu_index + 1) % count
                    };
                    let groups: Vec<_> = mentions.iter().map(|item| item.group).collect();
                    let headers = 1 + groups[..=self.menu_index]
                        .windows(2)
                        .filter(|pair| pair[0] != pair[1])
                        .count();
                    self.menu_scroll.scroll_to_item(self.menu_index + headers);
                }
                "escape" => self.menu_dismissed = Some(text),
                "enter" | "tab" if !event.is_held => {
                    if let Some(item) = mentions.get(self.menu_index % count).cloned() {
                        self.accept_mention(item, window, cx);
                    }
                }
                "enter" | "tab" => {}
                _ => return false,
            }
            cx.notify();
            return true;
        }
        if self.slash_query(cx).is_none() {
            return false;
        }
        let slash = self.slash_matches(cx);
        let count = slash.len();
        let key_intent = slash_key_intent(
            event.keystroke.key.as_str(),
            event.is_held,
            self.slash.selected_id.is_some(),
            count,
        );
        if count == 0 {
            match key_intent {
                SlashKeyIntent::Dismiss => {
                    self.menu_dismissed = Some(text);
                    cx.notify();
                    return true;
                }
                _ => return false,
            }
        }
        if key_intent == SlashKeyIntent::Pass {
            return false;
        }
        if key_intent == SlashKeyIntent::Dismiss && self.slash.selected_id.is_none() {
            self.menu_dismissed = Some(text);
            cx.notify();
            return true;
        }
        match event.keystroke.key.as_str() {
            "up" | "down" => {
                let current = self
                    .slash
                    .selected_id
                    .as_ref()
                    .and_then(|id| slash.iter().position(|item| &item.id == id));
                self.menu_index = if event.keystroke.key == "up" {
                    current.map_or(count - 1, |index| (index + count - 1) % count)
                } else {
                    current.map_or(0, |index| (index + 1) % count)
                };
                self.slash.selected_id = Some(slash[self.menu_index].id.clone());
                self.slash.explicit_selection = true;
                self.slash.catalogue_changed = false;
                let headers = if self
                    .slash_query(cx)
                    .is_some_and(|query| query.query.is_empty())
                {
                    let groups: Vec<_> = slash.iter().map(|item| item.group).collect();
                    1 + groups[..=self.menu_index].windows(2).filter(|pair| pair[0] != pair[1]).count()
                } else {
                    0
                };
                self.menu_scroll.scroll_to_item(self.menu_index + headers);
            }
            "escape" => self.menu_dismissed = Some(text),
            "tab" if !event.is_held => {
                if let Some(item) = self
                    .slash
                    .selected_id
                    .as_ref()
                    .and_then(|id| slash.iter().find(|item| &item.id == id))
                    .cloned()
                {
                    self.complete_slash(item, window, cx);
                }
            }
            "enter" if !event.is_held => {
                if let Some(item) = self
                    .slash
                    .selected_id
                    .as_ref()
                    .and_then(|id| slash.iter().find(|item| &item.id == id))
                    .cloned()
                {
                    self.activate_slash(item, self.slash.explicit_selection, window, cx);
                }
            }
            "enter" | "tab" => {}
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Read provider and scope choices before showing the explicit review
    /// confirmation sheet.  Nothing costly starts from the menu click itself.
    pub(super) fn open_code_review_picker(&mut self, cx: &mut Context<Self>) {
        if !self.validate_local_slash_context(cx) {
            return;
        }
        self.open_code_review_picker_with(String::new(), None, cx);
    }

    pub(super) fn open_code_review_from_draft(&mut self, cx: &mut Context<Self>) {
        if !self.validate_local_slash_context(cx) {
            return;
        }
        let text = self.composer.read(cx).value().to_string();
        let focus = text
            .trim()
            .strip_prefix("/code-review")
            .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
            .map(str::trim)
            .unwrap_or_default()
            .to_owned();
        self.open_code_review_picker_with(focus, Some((self.composer_generation, text)), cx);
    }

    fn open_code_review_picker_with(
        &mut self,
        focus: String,
        draft: Option<(u64, String)>,
        cx: &mut Context<Self>,
    ) {
        if self.epoch(cx).is_none() {
            return;
        }
        let session_id = self.session_id.clone();
        self.review_picker = ReviewPicker {
            loading: true,
            depth: "standard".into(),
            focus,
            draft,
            ..Default::default()
        };
        self.choosing = Some(REVIEW_MENU.into());
        let request = self.store.read(cx).request("codeReview.options", json!({"sessionId": session_id}));
        cx.spawn(async move |this, cx| {
            let options = request.await;
            let _ = this.update(cx, |this, cx| {
                let options = match options {
                    Ok(options) => options,
                    Err(error) => {
                        this.review_picker.loading = false;
                        this.review_picker.issue = Some(error.message);
                        cx.notify();
                        return;
                    }
                };
                let providers: Vec<(String, String)> = options
                    .get("providers")
                    .and_then(|value| value.as_array())
                    .map(|providers| {
                        providers
                            .iter()
                            .filter(|provider| provider.get("available").and_then(|value| value.as_bool()) == Some(true))
                            .filter_map(|provider| {
                                Some((
                                    provider.get("id")?.as_str()?.to_owned(),
                                    provider.get("name").and_then(|value| value.as_str()).unwrap_or_default().to_owned(),
                                ))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let scopes: Vec<String> = options
                    .get("scopes")
                    .and_then(|value| value.as_array())
                    .map(|scopes| {
                        scopes
                            .iter()
                            .filter(|scope| scope.get("available").and_then(|value| value.as_bool()) == Some(true))
                            .filter_map(|scope| scope.get("kind")?.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let focus = std::mem::take(&mut this.review_picker.focus);
                let draft = this.review_picker.draft.take();
                this.review_picker = ReviewPicker {
                    issue: options["active"].as_str().map(|_| {
                        if this.zh {
                            "代码审查正在运行。".to_owned()
                        } else {
                            "A code review is already running.".to_owned()
                        }
                    }),
                    provider: providers.first().map(|(id, _)| id.clone()),
                    scope: scopes.first().cloned(),
                    providers,
                    scopes,
                    depth: "standard".into(),
                    focus,
                    draft,
                    ..Default::default()
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Queue a feedback note for the active turn without turning it into a new
    /// user message.  Preserve text typed after the click while the receipt is
    /// in flight.
    fn feedback_enabled(&self, cx: &App) -> bool {
        self.ui.steer == "note"
            && self.active_turn(cx).is_some()
            && self.should_queue(cx)
            && self.writable(cx)
            && self.busy.is_none()
            && self.attachments.is_empty()
            && !self.composer.read(cx).value().trim().is_empty()
    }

    fn send_live_feedback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(epoch) = self.epoch(cx) else { return };
        if !self.feedback_enabled(cx) {
            return;
        }
        let generation = self.composer_generation;
        let Some(turn_id) = self.active_turn(cx).and_then(|turn| turn.turn_id.clone()) else {
            self.notice =
                Some(if self.zh { "当前没有可接收反馈的回合。" } else { "No running turn can receive feedback." }.into());
            return;
        };
        let text = self.composer.read(cx).value().trim().to_owned();
        if text.is_empty() {
            self.notice = Some(if self.zh { "请先输入反馈。" } else { "Type feedback first." }.into());
            return;
        }
        let session_id = self.session_id.clone();
        self.choosing = None;
        self.busy = Some("feedback".into());
        let request = self.store.read(cx).request(
            "chat.feedback.add",
            json!({"sessionId": session_id, "turnId": turn_id, "text": text, "operationId": operation_id(), "leaseEpoch": epoch}),
        );
        cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match result {
                    Ok(_) => {
                        if this.composer_generation == generation && this.composer.read(cx).value().trim() == text {
                            this.composer.update(cx, |composer, cx| composer.set_value("", window, cx));
                        }
                        this.notice = Some(if this.zh { "反馈已发送。" } else { "Feedback sent." }.into())
                    }
                    Err(error) => this.notice = Some(super::raw_notice(error.message)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm_code_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review_picker.loading {
            return;
        }
        if !self.validate_local_slash_context(cx) {
            return;
        }
        let (Some(epoch), Some(provider), Some(scope)) =
            (self.epoch(cx), self.review_picker.provider.clone(), self.review_picker.scope.clone())
        else {
            return;
        };
        let focus = self.review_picker.focus.trim().to_owned();
        let draft = self.review_picker.draft.clone();
        let mut params = json!({"sessionId": self.session_id, "provider": provider, "depth": self.review_picker.depth, "scope": {"kind": scope}, "operationId": operation_id(), "leaseEpoch": epoch});
        if !focus.is_empty() {
            params["focus"] = json!(focus);
        }
        let request = self.store.read(cx).request("codeReview.start", params);
        self.review_picker.loading = true;
        cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.review_picker.loading = false;
                match result {
                    Ok(_) => {
                        if let Some((generation, text)) = draft.as_ref()
                            && this.composer_generation == *generation
                            && this.composer.read(cx).value().as_ref() == text.as_str()
                        {
                            this.composer
                                .update(cx, |composer, cx| composer.set_value("", window, cx));
                        }
                        this.review_picker = ReviewPicker::default();
                        this.choosing = None;
                    }
                    Err(error) => this.review_picker.issue = Some(error.message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The `/`, `@`, add and option menus.  The caller anchors this immediately
    /// above the composer, where it cannot be clipped by the transcript list.
    pub(super) fn render_composer_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        use threadterm_mac as mac;
        let p = self.p;
        let zh = self.zh;
        let composer_text = self.composer.read(cx).value().to_string();
        if self.choosing.as_deref() == Some("live-feedback-confirm") {
            let text = self.composer.read(cx).value().trim().to_owned();
            return Some(
                mac::dialog("live-feedback-confirm", if zh { "发送实时反馈" } else { "Send live feedback" }, p.into())
                    .w(px(320.).min((window.viewport_size().width - px(24.)).max(px(1.)))).p(px(12.))
                    .gap(px(8.))
                    .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(if zh {
                        "发送实时反馈"
                    } else {
                        "Send live feedback"
                    }))
                    .child(div().text_size(px(12.)).text_color(p.muted).child(SharedString::from(text)))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                mac::button("feedback-cancel", if zh { "取消" } else { "Cancel" }, p.into(), mac::ButtonKind::Default)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.choosing = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                mac::button("feedback-send", if zh { "发送" } else { "Send" }, p.into(), mac::ButtonKind::Primary)
                                    .on_click(cx.listener(|this, _, window, cx| this.send_live_feedback(window, cx))),
                            ),
                    )
                    .into_any_element(),
            );
        }
        if self.choosing.as_deref() == Some(REVIEW_MENU) {
            let picker = &self.review_picker;
            let provider = picker.provider.clone();
            let scope = picker.scope.clone();
            let depth = picker.depth.clone();
            let start_enabled = !picker.loading && provider.is_some() && scope.is_some();
            let start_reason = if picker.loading {
                if zh { "正在加载审查选项" } else { "Loading review options" }
            } else if picker.provider.is_none() {
                if zh { "请选择审查提供商" } else { "Choose a review provider" }
            } else if picker.scope.is_none() {
                if zh { "请选择审查范围" } else { "Choose a review scope" }
            } else {
                ""
            };
            return Some(
                mac::dialog("code-review-dialog", if zh { "代码审查" } else { "Code review" }, p.into())
                    .accessibility_id("code-review-dialog")
                    .role(Role::Dialog)
                    .occlude()
                    .max_h(px(500.).min((window.viewport_size().height - px(mac::SHEET_TOP + 12.)).max(px(1.))))
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.choosing = None;
                        cx.notify();
                    }))
                    .w(px(360.).min((window.viewport_size().width - px(24.)).max(px(1.))))
                    .flex()
                    .flex_col()
                    .child(div()
                    .id("code-review-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(12.))
                    .pb(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(if zh {
                        "代码审查"
                    } else {
                        "Code review"
                    }))
                    .when(!picker.focus.is_empty(), |this| {
                        this.child(div().text_size(px(12.)).text_color(p.muted).child(
                            SharedString::from(format!(
                                "{}{}",
                                if zh { "审查重点：" } else { "Focus: " },
                                picker.focus
                            )),
                        ))
                    })
                    .when(picker.loading, |this| {
                        this.child(div().text_size(px(12.)).text_color(p.muted).child(if zh {
                            "正在加载选项…"
                        } else {
                            "Loading options…"
                        }))
                    })
                    .when(!picker.loading && (picker.providers.is_empty() || picker.scopes.is_empty()), |this| {
                        this.child(div().text_size(px(12.)).text_color(p.muted).child(
                            match (picker.providers.is_empty(), zh) {
                                (true, true) => "没有可用的代码审查提供商。",
                                (true, false) => "No code-review provider is available.",
                                (false, true) => "没有可审查的范围。",
                                (false, false) => "No scope is available to review.",
                            },
                        ))
                    })
                    // One line in words; the runtime's message under 技术细节 + 复制 (standard §5).
                    .when_some(picker.issue.clone(), |this, issue| {
                        this.child(div().text_size(px(12.)).text_color(p.danger).child(if zh {
                            "无法准备代码审查。"
                        } else {
                            "Code review could not be prepared."
                        }))
                        .child(mac::technical_details_keyed("code-review-issue-technical", issue, zh, p.into(), window, cx))
                    })
                    .when(!picker.loading && !picker.providers.is_empty(), |this| {
                        this.child(div().text_size(px(11.5)).text_color(p.muted).child(if zh {
                            "提供商"
                        } else {
                            "Provider"
                        }))
                        .children(picker.providers.iter().map(|(id, name)| {
                            let id = id.clone();
                            let selected = provider.as_deref() == Some(id.as_str());
                            mac::menu_choice_row(
                                SharedString::from(format!("review-provider-{id}")),
                                name.clone(),
                                p.into(),
                                selected,
                                false,
                                false,
                            )
                                .accessibility_id(SharedString::from(format!("review-provider-{id}")))
                                .role(Role::RadioButton)
                                .aria_toggled(if selected { Toggled::True } else { Toggled::False })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.review_picker.provider = Some(id.clone());
                                    cx.notify();
                                }))
                                .child(SharedString::from(name.clone()))
                        }))
                        .when(!picker.scopes.is_empty(), |this| {
                            this.child(div().text_size(px(11.5)).text_color(p.muted).child(if zh {
                                "范围"
                            } else {
                                "Scope"
                            }))
                        })
                        .children(picker.scopes.iter().map(|item| {
                            let item = item.clone();
                            let caption = match (item.as_str(), zh) {
                                ("uncommitted", true) => "未提交的改动",
                                ("session", true) => "本会话的改动",
                                ("branch", true) => "分支与基础分支",
                                ("uncommitted", false) => "Uncommitted changes",
                                ("session", false) => "This chat’s changes",
                                _ => "Branch vs base",
                            };
                            let selected = scope.as_deref() == Some(item.as_str());
                            mac::menu_choice_row(
                                SharedString::from(format!("review-scope-{item}")),
                                caption,
                                p.into(),
                                selected,
                                false,
                                false,
                            )
                                .accessibility_id(SharedString::from(format!("review-scope-{item}")))
                                .role(Role::RadioButton)
                                .aria_toggled(if selected { Toggled::True } else { Toggled::False })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.review_picker.scope = Some(item.clone());
                                    cx.notify();
                                }))
                                .child(SharedString::from(caption))
                        }))
                        .child(div().text_size(px(11.5)).text_color(p.muted).child(if zh {
                            "深度"
                        } else {
                            "Depth"
                        }))
                        .child(mac::segment_track(p.into()).w_full().children(["quick", "standard", "thorough"].into_iter().map(|item| {
                            let selected = depth == item;
                            mac::segment(
                                SharedString::from(format!("review-depth-{item}")),
                                match (item, zh) {
                                    ("quick", true) => "快速",
                                    ("standard", true) => "标准",
                                    ("thorough", true) => "深入",
                                    ("quick", false) => "Quick",
                                    ("standard", false) => "Standard",
                                    _ => "Thorough",
                                },
                                p.into(),
                                selected,
                            )
                                .flex_1()
                                .accessibility_id(SharedString::from(format!("review-depth-{item}")))
                                .role(Role::RadioButton)
                                .aria_toggled(if selected { Toggled::True } else { Toggled::False })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.review_picker.depth = item.into();
                                    cx.notify();
                                }))
                        })))
                    })
                    )
                    // Standard §7: the body scrolls, the buttons stay in view.
                    .child(
                        div()
                            .flex_none()
                            .px(px(12.))
                            .pt(px(8.))
                            .pb(px(12.))
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                mac::button(
                                    "review-cancel",
                                    if zh { "取消" } else { "Cancel" },
                                    p.into(),
                                    mac::ButtonKind::Default,
                                )
                                    .accessibility_id("review-cancel")
                                    .accessibility_label(if zh { "取消代码审查" } else { "Cancel code review" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.choosing = None;
                                        this.review_picker = ReviewPicker::default();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                mac::button(
                                    "review-start",
                                    if zh { "开始审查" } else { "Start review" },
                                    p.into(),
                                    mac::ButtonKind::Primary,
                                )
                                    .accessibility_id("review-start")
                                    .accessibility_label(if zh { "开始代码审查" } else { "Start code review" })
                                    .disabled(!start_enabled)
                                    .when(!start_enabled, |button| {
                                        button.tooltip(move |window, cx| {
                                            crate::tooltip(start_reason, window, cx)
                                        })
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm_code_review(window, cx)
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
        }
        let panel = || mac::menu(p.into()).w_full().max_w(px(760.));
        let action_row = |id: &'static str, label: &'static str| {
            mac::menu_item(id, label, p.into(), false, false).accessibility_id(id)
        };

        if self.choosing.as_deref() == Some(ADD_MENU) && self.writable(cx) {
            return Some(
                panel()
                    .id("composer-add-menu")
                    .accessibility_id("composer-add-menu")
                    .role(Role::Menu)
                    .occlude()
                    .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                        s.choosing = None;
                        cx.notify();
                    }))
                    .w(px(230.))
                    .child(
                        action_row("attach-image", if zh { "附加文件" } else { "Attach files" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.choosing = None;
                                this.attach(cx);
                                cx.notify();
                            }))
                            .child(mac::menu_ink(icon("paperclip", 14., p.muted), p.muted, false))
                            .child(if zh { "附加文件…" } else { "Attach files…" }),
                    )
                    .child(
                        action_row("quick-messages", if zh { "快捷消息" } else { "Quick messages" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.choosing = Some(QUICK_MESSAGES_MENU.into());
                                cx.notify();
                            }))
                            .child(mac::menu_ink(icon("sparkles", 14., p.muted), p.muted, false))
                            .child(div().flex_1().child(if zh { "快捷消息" } else { "Quick messages" })),
                    )
                    .child(
                        action_row("slash-commands", if zh { "斜杠命令" } else { "Slash commands" })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.choosing = None;
                                this.composer.update(cx, |composer, cx| {
                                    // Commands occupy the first word. The explicit browser
                                    // therefore prefixes an existing draft in one undo step.
                                    if !composer.value().starts_with('/') {
                                        composer.replace_text_in_range(Some(0..0), "/", window, cx);
                                    }
                                    composer.focus(window, cx);
                                });
                                cx.notify();
                            }))
                            .child(mac::menu_ink(icon("square-slash", 14., p.muted), p.muted, false))
                            .child(if zh { "斜杠命令" } else { "Slash commands" }),
                    )
                    .child(
                        action_row("code-review", if zh { "代码审查" } else { "Code review" })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_code_review_picker(cx);
                                // The menu row goes away with the menu; keep focus in the composer so Esc reaches
                                // menu_key and closes the sheet (standard §6), as it does after /code-review.
                                this.composer.update(cx, |composer, cx| composer.focus(window, cx));
                            }))
                            .child(mac::menu_ink(icon("clipboard-check", 14., p.muted), p.muted, false))
                            .child(if zh { "代码审查…" } else { "Code review…" }),
                    )
                    .child(
                        action_row("live-feedback", if zh { "实时反馈" } else { "Live feedback" })
                            .disabled(!self.feedback_enabled(cx))
                            .when(self.feedback_enabled(cx), |s| {
                                s.on_click(cx.listener(|this, _, _, cx| {
                                    this.choosing = Some("live-feedback-confirm".into());
                                    cx.notify();
                                }))
                            })
                            .child(mac::menu_ink(icon("clock", 14., p.muted), p.muted, false))
                            .child(if zh { "实时反馈…" } else { "Live feedback…" }),
                    )
                    .into_any_element(),
            );
        }

        if self.choosing.as_deref() == Some(QUICK_MESSAGES_MENU) && self.writable(cx) {
            let snippets = crate::settings::quick::messages(self.store.read(cx).settings.extra.get("quickMessages"));
            return Some(
                panel()
                    .id("quick-messages-menu")
                    .role(Role::Menu)
                    .occlude()
                    .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                        s.choosing = None;
                        cx.notify();
                    }))
                    .w(px(230.))
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .child(
                        action_row("add-menu-back", if zh { "返回" } else { "Back" })
                            .accessibility_id("add-menu-back")
                            .role(Role::Button)
                            .aria_label(if zh { "返回" } else { "Back" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.choosing = Some(ADD_MENU.into());
                                cx.notify();
                            }))
                            .child(mac::menu_ink(icon("arrow-left", 14., p.muted), p.muted, false))
                            .child(if zh { "快捷消息" } else { "Quick messages" }),
                    )
                    .when(snippets.is_empty(), |s| {
                        s.child(div().p(px(8.)).text_color(p.muted).text_size(px(12.)).child(if zh {
                            "还没有快捷消息。请在设置中添加。"
                        } else {
                            "No quick messages yet. Add them in Settings."
                        }))
                    })
                    .children(snippets.into_iter().map(|message| {
                        let id = format!("insert-{}", message.id);
                        mac::menu_item(SharedString::from(id.clone()), message.title.clone(), p.into(), false, false)
                            .h(px(38.)).accessibility_id(id)
                            .role(Role::Button)
                            .aria_label(message.title.clone())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(div().truncate().child(message.title))
                                    .child(div().truncate().text_size(px(11.)).text_color(p.muted).child(message.text.clone())),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.composer.update(cx, |composer, cx| {
                                    composer.replace_text_in_range(None, &message.text, window, cx);
                                    composer.focus(window, cx);
                                });
                                this.choosing = None;
                                cx.notify();
                            }))
                    }))
                    .into_any_element(),
            );
        }

        let suggestion_height = (window.viewport_size().height * 0.45).min(px(288.));
        let suggestions = |id: &'static str| {
            panel()
                .id(id)
                .accessibility_id(id)
                .role(Role::ListBox)
                .w_full()
                .max_h(suggestion_height)
                .mb(px(0.))
                .overflow_y_scroll().track_scroll(&self.menu_scroll)
        };
        let heading = |label: SharedString, capped: bool, separated: bool| {
            div()
                .h(px(if separated { 28. } else { 24. }))
                .flex_none()
                .px(px(10.))
                .flex()
                .items_center()
                .when(separated, |s| s.mt(px(4.)).border_t_1().border_color(p.border))
                .child(div().flex_1().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(p.muted).child(label))
                .when(capped, |s| {
                    s.child(div().text_size(px(11.)).text_color(p.faint).child(if zh {
                        "更多结果——继续输入以筛选"
                    } else {
                        "More results — keep typing to filter"
                    }))
                })
        };
        let choice = |id: String, label: String, selected: bool| {
            mac::menu_item(SharedString::from(id.clone()), label, p.into(), selected, false)
                .accessibility_id(id).role(Role::ListBoxOption).aria_selected(selected).focusable(false)
        };
        let available = self.choosing.is_none() && self.menu_dismissed.as_deref() != Some(&composer_text) && self.writable(cx);
        if available && self.mention_query(cx).is_some() {
            let mut menu = suggestions("mention-menu");
            let mut prev = "";
            for (ix, item) in self.mention_matches_cached.iter().enumerate() {
                let (label, glyph) = match item.group {
                    "files" => (if zh { "文件" } else { "Files" }, "file"),
                    "sessions" => (if zh { "会话" } else { "Sessions" }, "message-square"),
                    "commits" => (if zh { "提交" } else { "Commits" }, "git-commit-horizontal"),
                    "agents" => (if zh { "代理" } else { "Agents" }, "bot"),
                    _ => (if zh { "技能" } else { "Skills" }, "sparkles"),
                };
                if prev != item.group {
                    menu = menu.child(heading(
                        label.into(),
                        item.group_total > super::mentions::LIMIT,
                        ix > 0,
                    ));
                    prev = item.group;
                }
                let pick = item.clone();
                menu = menu.child(
                    choice(format!("mention-{ix}"), item.label.clone(), self.menu_index == ix)
                        .aria_label(item.label.clone())
                        .on_mouse_move(cx.listener(move |s, _, window, cx| {
                            if s.menu_index != ix && !s.composer_is_composing(window, cx) {
                                s.menu_index = ix;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| this.accept_mention(pick.clone(), window, cx)))
                        .child(if item.group == "files" {
                            // ux2-d: align the viewport to the filename in its actual menu font.
                            let label_font = Font { weight: FontWeight::MEDIUM, ..crate::ui_font() };
                            let offset = threadterm_workbench::icons::optical::file_label_icon_offset(
                                &item.label, label_font, px(12.), window,
                            );
                            div().relative().top(offset - px(0.5)).flex_none()
                                .child(file_type_icon(&item.label, 14., &p)).into_any_element()
                        } else {
                            mac::menu_ink(icon(glyph, 14., p.muted), p.muted, self.menu_index == ix).into_any_element()
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(item.label.clone()),
                        )
                        .child(mac::menu_ink(div(), p.muted, self.menu_index == ix).min_w_0().truncate().text_size(px(11.)).child(item.detail.clone())),
                );
            }
            if prev.is_empty() {
                menu = menu.child(div().p(px(8.)).text_size(px(12.)).text_color(p.muted).child(if zh {
                    "没有匹配的文件、会话、提交、代理或技能"
                } else {
                    "No matching files, sessions, commits, agents or skills"
                }));
            }
            return Some(menu.into_any_element());
        }
        if available && self.slash_query(cx).is_some() {
            let mut menu = div().id("slash-list")
                .accessibility_id("slash-list")
                .role(Role::ListBox)
                .w_full().min_h_0()
                .overflow_y_scroll().track_scroll(&self.menu_scroll);
            let query_empty = self
                .slash_query(cx)
                .is_some_and(|query| query.query.is_empty());
            if self.slash.catalogue_changed {
                let update_message = if zh {
                    "目录已更新，请重新选择"
                } else {
                    "The catalogue changed. Choose again."
                };
                menu = menu.child(
                    div()
                        .id("slash-catalogue-update")
                        .accessibility_id("slash-catalogue-update")
                        .role(Role::Status)
                        .aria_label(update_message)
                        .px(px(10.))
                        .py(px(7.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(update_message),
                );
            }
            let mut prev = "";
            let slash_items = self.slash_matches(cx);
            for (ix, item) in slash_items.into_iter().enumerate() {
                if query_empty && prev != item.group {
                    let label: SharedString = match item.group {
                        "app" if zh => "应用".into(),
                        "app" => "App".into(),
                        "agent" => item.runs_in.clone().into(),
                        _ if zh => "技能".into(),
                        _ => "Skills".into(),
                    };
                    menu = menu.child(heading(label, false, ix > 0));
                }
                prev = item.group;
                let label = item.invocation.clone();
                let detail = item.detail.clone();
                let runs_in = item.runs_in.clone();
                let aria = format!("{label}, {detail}, {runs_in}");
                let pick = item.clone();
                let hover = item.clone();
                menu = menu.child(
                    choice(format!("slash-{}", item.id), aria.clone(), self.slash.selected_id.as_ref() == Some(&item.id))
                        .aria_label(aria)
                        .on_mouse_move(cx.listener(move |this, _, window, cx| {
                            if !slash_hover_allowed(
                                this.composer_is_composing(window, cx),
                                this.slash.catalogue_changed,
                            ) {
                                return;
                            }
                            this.menu_index = ix;
                            this.slash.selected_id = Some(hover.id.clone());
                            this.slash.explicit_selection = false;
                            cx.notify();
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if slash_click_allowed(this.composer_is_composing(window, cx)) {
                                this.activate_slash(pick.clone(), true, window, cx)
                            }
                        }))
                        .child(
                            div().min_w(px(92.)).max_w(relative(0.45)).truncate()
                                .font_family(crate::MONO_FONT).text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM).child(label),
                        )
                        .child(mac::menu_ink(div(), p.muted, self.slash.selected_id.as_ref() == Some(&item.id)).flex_1().min_w_0().truncate().text_size(px(12.)).child(detail))
                        .child(
                            mac::menu_ink(div(), p.faint, self.slash.selected_id.as_ref() == Some(&item.id))
                                .flex_none().text_size(px(10.5)).child(runs_in),
                        )
                        .when(item.also_skill, |s| {
                            s.child(div().px(px(6.)).rounded(px(4.)).bg(p.soft).text_size(px(10.5)).child(if zh {
                                "技能"
                            } else {
                                "Skill"
                            }))
                        }),
                );
            }
            if prev.is_empty() {
                menu = menu.child(
                    div()
                        .p(px(8.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(if zh {
                            "没有匹配的命令或技能；按 Esc 保留原文"
                        } else {
                            "No matching command or skill. Press Esc to keep the text."
                        }),
                );
            }
            return Some(panel().id("slash-menu").accessibility_id("slash-menu").role(Role::Group)
                .w_full().max_w(px(734.)).max_h(suggestion_height).mb(px(0.))
                .child(menu)
                .child(div().flex_none().mt(px(4.)).pt(px(4.)).px(px(9.)).border_t_1().border_color(p.border)
                    .text_size(px(11.)).text_color(p.muted)
                    .child(if zh { "↑↓ 选择 · Tab 补全 · Enter 确认 · Esc 关闭" }
                        else { "↑↓ Select · Tab Complete · Enter Confirm · Esc Close" }))
                .into_any_element());
        }

        let choosing = self.choosing.clone()?;
        if choosing == MODEL_MENU {
            return Some(super::model_menu::render(self, window, cx));
        }
        let shown: Vec<&UiOption> = self
            .ui
            .options
            .iter()
            .filter(|option| option.id == choosing)
            .collect();
        (!shown.is_empty()).then(|| {
            let mut menu = panel()
                .id("option-menu")
                .w(px(230.))
                .max_h(px(300.))
                .overflow_y_scroll()
                .track_scroll(&self.menu_scroll)
                .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                    this.choosing = None;
                    cx.notify();
                }))
                .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        this.choosing = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }));
            for option in shown {
                let current = option.value.clone();
                menu = menu.child(
                    div()
                        .px(px(10.))
                        .py(px(4.))
                        .text_size(px(11.5))
                        .text_color(p.faint)
                        .child(SharedString::from(super::options::title(option, zh))),
                );
                menu = menu.children(option.choices.iter().map(|(value, name)| {
                    let (option_id, value_set) = (option.id.clone(), value.clone());
                    let selected = *value == current;
                    let id = format!("choice-{}-{value}", option.id);
                    let label = SharedString::from(super::options::choice_text(option, value, name, zh));
                    // The check column on the left, as every menu (standard §4).
                    mac::menu_choice_row(SharedString::from(id.clone()), label.clone(), p.into(), selected, false, false)
                        .role(Role::RadioButton).aria_toggled(if selected { Toggled::True } else { Toggled::False })
                        .accessibility_id(id.clone()).track_focus(&self.control_focus(&id, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_option(option_id.clone(), value_set.clone(), cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.5))
                                .child(label),
                        )
                }));
            }
            menu.into_any_element()
        })
    }
}
