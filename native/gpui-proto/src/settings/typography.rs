use super::*;
use gpui_kit::component::{
    input::{Textarea, TextareaState},
    slider::{Slider, SliderEvent, SliderState},
};
use serde_json::Map;
use threadterm_client::protocol::{AppearanceTypography, Settings};

type Fields = Map<String, Value>;

struct LocalTypography(Entity<Preferences>);
impl Global for LocalTypography {}

#[derive(Clone, Copy)]
enum Issue {
    Unsupported,
    SaveFailed,
}

struct Preferences {
    store: Entity<Store>,
    saved: Fields,
    revision: i64,
    preview: Fields,
    queued: Fields,
    in_flight: Fields,
    conflicts: Fields,
    writing: bool,
    issue: Option<Issue>,
    _store_events: Subscription,
}

fn fields(current: Option<&AppearanceTypography>) -> Fields {
    current
        .and_then(|current| serde_json::to_value(current).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn replay(before: &Fields, current: &Fields, edits: Fields) -> (Fields, Fields) {
    let mut pending = Fields::new();
    let mut conflicts = Fields::new();
    for (key, value) in edits {
        let latest = current.get(&key).unwrap_or(&Value::Null);
        if latest == &value {
            continue;
        }
        if before.get(&key).unwrap_or(&Value::Null) == latest {
            pending.insert(key, value);
        } else {
            conflicts.insert(key, value);
        }
    }
    (pending, conflicts)
}

fn local(cx: &App) -> Option<Entity<Preferences>> {
    cx.try_global::<LocalTypography>()
        .map(|state| state.0.clone())
}

pub(crate) fn init(store: Entity<Store>, cx: &mut App) {
    let source = store.read(cx).settings.clone();
    let state = cx.new(|cx| {
        let events = cx.subscribe(&store, |this: &mut Preferences, store, event, cx| {
            if matches!(event, StoreEvent::Changed | StoreEvent::Ready) {
                let settings = &store.read(cx).settings;
                if settings.revision >= this.revision {
                    this.saved = fields(settings.appearance_typography.as_ref());
                    this.revision = settings.revision;
                    this.publish(cx);
                }
            }
        });
        Preferences {
            store,
            saved: fields(source.appearance_typography.as_ref()),
            revision: source.revision,
            preview: Fields::new(),
            queued: Fields::new(),
            in_flight: Fields::new(),
            conflicts: Fields::new(),
            writing: false,
            issue: None,
            _store_events: events,
        }
    });
    cx.set_global(LocalTypography(state.clone()));
    state.update(cx, |state, cx| state.publish(cx));
}

pub(crate) fn zoom(delta: Option<i8>, cx: &mut App) {
    if let Some(state) = local(cx) {
        state.update(cx, |state, cx| {
            let current = size_value(&state.effective(), UI_SIZE);
            let next = delta.map_or(UI_SIZE.default, |delta| {
                (i16::from(current) + i16::from(delta))
                    .clamp(i16::from(UI_SIZE.min), i16::from(UI_SIZE.max)) as u8
            });
            state.enqueue(UI_SIZE.key, json!(next), cx);
        });
    }
}

impl Preferences {
    fn effective(&self) -> Fields {
        let mut current = self.saved.clone();
        for changes in [
            &self.in_flight,
            &self.conflicts,
            &self.queued,
            &self.preview,
        ] {
            current.extend(changes.clone());
        }
        current
    }

    fn publish(&self, cx: &mut Context<Self>) {
        crate::apply_typography(resolve(&self.effective(), cx), cx);
        cx.notify();
    }

    fn preview(&mut self, key: &'static str, value: Value, cx: &mut Context<Self>) {
        self.preview.insert(key.into(), value);
        self.publish(cx);
    }

    fn enqueue(&mut self, key: &'static str, value: Value, cx: &mut Context<Self>) {
        let follows = match key {
            "composerFamily" | "composerSize" => Some(("composerFollowChat", true)),
            "terminalFamily" | "terminalSize" => Some(("terminalFollowCode", false)),
            _ => None,
        };
        if let Some((follow, default)) = follows
            && self
                .effective()
                .get(follow)
                .and_then(Value::as_bool)
                .unwrap_or(default)
        {
            self.queued.insert(follow.into(), json!(false));
        }
        self.enqueue_change(key, value, cx);
    }

    fn enqueue_change(&mut self, key: &'static str, value: Value, cx: &mut Context<Self>) {
        self.preview.remove(key);
        self.conflicts.remove(key);
        self.queued.insert(key.into(), value);
        self.issue = None;
        self.publish(cx);
        self.flush(cx);
    }

    fn resolve_conflicts(&mut self, keep_mine: bool, cx: &mut Context<Self>) {
        self.issue = None;
        let conflicts = std::mem::take(&mut self.conflicts);
        if keep_mine {
            self.queued.extend(conflicts);
        }
        self.publish(cx);
        self.flush(cx);
    }

    fn flush(&mut self, cx: &mut Context<Self>) {
        if self.writing {
            return;
        }
        let mut pending = std::mem::take(&mut self.queued);
        pending.retain(|key, value| self.saved.get(key).unwrap_or(&Value::Null) != value);
        if pending.is_empty() {
            return;
        }
        self.writing = true;
        self.in_flight = pending.clone();
        let before = self.saved.clone();
        let store = self.store.clone();
        let request = store.read(cx).update_settings(
            json!({"appearanceTypography": pending}),
            self.revision,
        );
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let conflict = result.as_ref().err().is_some_and(|error| {
                error.code.as_deref() == Some("revision_conflict")
                    || error.message.contains("revision_conflict")
            });
            let current = if conflict {
                let snapshot = cx.update(|cx| store.read(cx).request("runtime.snapshot", json!({})));
                snapshot.await.ok().and_then(|v| {
                    serde_json::from_value::<Settings>(v["settings"].clone()).ok()
                })
            } else {
                result
                    .as_ref()
                    .ok()
                    .and_then(|v| serde_json::from_value::<Settings>(v.clone()).ok())
            };
            let _ = this.update(cx, |state, cx| {
                state.writing = false;
                state.in_flight.clear();
                if let Some(current) = current {
                    if current.revision >= state.revision {
                        state.revision = current.revision;
                        state.saved = fields(current.appearance_typography.as_ref());
                    }
                    state.store.update(cx, |store, cx| {
                        if current.revision >= store.settings.revision {
                            store.settings = current;
                            cx.emit(StoreEvent::Changed);
                        }
                    });
                    if conflict {
                        pending.extend(std::mem::take(&mut state.queued));
                        let (pending, conflicts) = replay(&before, &state.saved, pending);
                        state.queued.extend(pending);
                        state.conflicts.extend(conflicts);
                    }
                } else if conflict {
                    // Keep the user's edits available if the revision changed
                    // but the new snapshot could not be read.
                    pending.extend(std::mem::take(&mut state.queued));
                    state.conflicts.extend(pending);
                    state.issue = Some(Issue::SaveFailed);
                } else {
                    let unsupported = result.as_ref().err().is_some_and(unsupported_settings_patch);
                    state.issue = Some(if unsupported {
                        Issue::Unsupported
                    } else {
                        Issue::SaveFailed
                    });
                    state.preview.clear();
                    state.queued.clear();
                    if unsupported {
                        state.conflicts.clear();
                    }
                }
                state.publish(cx);
                state.flush(cx);
            });
        })
        .detach();
    }
}

struct Fonts {
    all: Vec<String>,
    mono: Option<Vec<String>>,
}
impl Global for Fonts {}

fn fonts(cx: &mut App) -> &mut Fonts {
    if cx.try_global::<Fonts>().is_none() {
        let mut all = cx.text_system().all_font_names();
        all.sort_unstable_by_key(|family| family.to_lowercase());
        all.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        cx.set_global(Fonts { all, mono: None });
    }
    cx.global_mut::<Fonts>()
}

fn family(
    value: Option<&Value>,
    default: &str,
    fallbacks: &[&str],
    installed: &[String],
) -> SharedString {
    value
        .and_then(Value::as_str)
        .into_iter()
        .chain(std::iter::once(default))
        .chain(fallbacks.iter().copied())
        .find_map(|candidate| {
            installed
                .iter()
                .find(|family| family.eq_ignore_ascii_case(candidate))
        })
        .map_or_else(|| default.to_owned().into(), |family| family.clone().into())
}

fn resolve(values: &Fields, cx: &mut App) -> mac::Typography {
    let installed = &fonts(cx).all;
    let ui_family = family(
        values.get("uiFamily"),
        crate::UI_FONT,
        &["Arial"],
        installed,
    );
    let code_family = family(
        values.get("codeFamily"),
        crate::MONO_FONT,
        &["Consolas", "Courier New"],
        installed,
    );
    let composer_follows = values
        .get("composerFollowChat")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let terminal_follows = values
        .get("terminalFollowCode")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let chat_px = f32::from(size_value(values, CHAT_SIZE));
    let code_px = f32::from(size_value(values, CODE_SIZE));
    mac::Typography {
        ui_zoom: f32::from(size_value(values, UI_SIZE)) / f32::from(UI_SIZE.default),
        ui_family: ui_family.clone(),
        chat_px,
        composer_family: if composer_follows {
            ui_family
        } else {
            family(
                values.get("composerFamily"),
                crate::UI_FONT,
                &["Arial"],
                installed,
            )
        },
        composer_px: if composer_follows {
            chat_px
        } else {
            f32::from(size_value(values, COMPOSER_SIZE))
        },
        code_family: code_family.clone(),
        code_px,
        terminal_family: if terminal_follows {
            code_family
        } else {
            family(
                values.get("terminalFamily"),
                "Cascadia Code",
                &["Cascadia Mono", "Consolas"],
                installed,
            )
        },
        terminal_px: if terminal_follows {
            code_px
        } else {
            f32::from(size_value(values, TERMINAL_SIZE))
        },
    }
}

#[derive(Clone, Copy)]
struct SizeField {
    key: &'static str,
    id: &'static str,
    title: (&'static str, &'static str),
    min: u8,
    max: u8,
    default: u8,
}

const UI_SIZE: SizeField = SizeField {
    key: "uiSize",
    id: "typography-ui-size",
    title: ("界面字号", "Interface size"),
    min: 11,
    max: 20,
    default: 13,
};
const CHAT_SIZE: SizeField = SizeField {
    key: "chatSize",
    id: "typography-chat-size",
    title: ("聊天正文字号", "Chat text size"),
    min: 12,
    max: 24,
    default: 14,
};
const COMPOSER_SIZE: SizeField = SizeField {
    key: "composerSize",
    id: "typography-composer-size",
    title: ("输入框字号", "Composer size"),
    min: 12,
    max: 24,
    default: 14,
};
const CODE_SIZE: SizeField = SizeField {
    key: "codeSize",
    id: "typography-code-size",
    title: ("代码字号", "Code size"),
    min: 10,
    max: 20,
    default: 12,
};
const TERMINAL_SIZE: SizeField = SizeField {
    key: "terminalSize",
    id: "typography-terminal-size",
    title: ("终端字号", "Terminal size"),
    min: 8,
    max: 24,
    default: 13,
};

fn size_value(values: &Fields, field: SizeField) -> u8 {
    values
        .get(field.key)
        .and_then(Value::as_u64)
        .and_then(|value| u8::try_from(value).ok())
        .map_or(field.default, |value| value.clamp(field.min, field.max))
}

pub(super) fn import_preview(current: &Value, incoming: &Value, zh: bool) -> String {
    let items = [
        ("uiFamily", "界面字体", "Interface font"),
        ("uiSize", "界面字号", "Interface size"),
        ("chatSize", "聊天正文字号", "Chat text size"),
        (
            "composerFollowChat",
            "输入框跟随正文",
            "Composer follows chat",
        ),
        ("composerFamily", "输入框字体", "Composer font"),
        ("composerSize", "输入框字号", "Composer size"),
        ("codeFamily", "代码字体", "Code font"),
        ("codeSize", "代码字号", "Code size"),
        (
            "terminalFollowCode",
            "终端跟随代码",
            "Terminal follows code",
        ),
        ("terminalFamily", "终端字体", "Terminal font"),
        ("terminalSize", "终端字号", "Terminal size"),
    ];
    let value = |value: &Value| match value {
        Value::String(family) => family.clone(),
        Value::Number(px) => format!("{px} px"),
        Value::Bool(true) => tr(zh, "开启", "On").into(),
        Value::Bool(false) => tr(zh, "关闭", "Off").into(),
        _ => tr(zh, "默认", "Default").into(),
    };
    items
        .into_iter()
        .filter(|(key, _, _)| current[*key] != incoming[*key])
        .map(|(key, cn, en)| {
            format!(
                "{} {} → {}",
                tr(zh, cn, en),
                value(&current[key]),
                value(&incoming[key])
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Clone, Copy)]
struct FontField {
    key: &'static str,
    id: &'static str,
    title: (&'static str, &'static str),
    mono: bool,
}

const UI_FONT: FontField = FontField {
    key: "uiFamily",
    id: "typography-ui-font",
    title: ("界面字体", "Interface font"),
    mono: false,
};
const COMPOSER_FONT: FontField = FontField {
    key: "composerFamily",
    id: "typography-composer-font",
    title: ("输入框字体", "Composer font"),
    mono: false,
};
const CODE_FONT: FontField = FontField {
    key: "codeFamily",
    id: "typography-code-font",
    title: ("代码字体", "Code font"),
    mono: true,
};
const TERMINAL_FONT: FontField = FontField {
    key: "terminalFamily",
    id: "typography-terminal-font",
    title: ("终端字体", "Terminal font"),
    mono: true,
};

#[derive(Default)]
pub(super) struct TypographyControls {
    sliders: HashMap<&'static str, Entity<SliderState>>,
    search: Option<Entity<InputState>>,
    sample: Option<Entity<TextareaState>>,
}

fn update(cx: &mut App, f: impl FnOnce(&mut Preferences, &mut Context<Preferences>)) {
    if let Some(preferences) = local(cx) {
        preferences.update(cx, f);
    }
}

pub(super) fn cancel_preview(cx: &mut App) {
    update(cx, |state, cx| {
        if !state.preview.is_empty() {
            state.preview.clear();
            state.publish(cx);
        }
    });
}

pub(super) fn observe(cx: &mut Context<Dialog>) -> Option<Subscription> {
    let state = local(cx)?;
    Some(cx.observe(&state, |_, _, cx| cx.notify()))
}

fn mono_fonts(cx: &mut App) -> &[String] {
    if fonts(cx).mono.is_none() {
        let system = cx.text_system().clone();
        let mono = fonts(cx)
            .all
            .iter()
            .filter(|family| {
                let font = system.resolve_font(&font(family.to_string()));
                let advance = |ch| {
                    system
                        .advance(font, px(16.), ch)
                        .ok()
                        .map(|size| f32::from(size.width))
                };
                let Some(width) = advance('0').filter(|width| *width > 0.) else {
                    return false;
                };
                ['i', 'W', 'M', '@', '#', '.', ' ']
                    .into_iter()
                    .all(|ch| advance(ch).is_some_and(|other| (other - width).abs() < 0.01))
            })
            .cloned()
            .collect();
        fonts(cx).mono = Some(mono);
    }
    fonts(cx).mono.as_deref().unwrap()
}

fn row(narrow: bool) -> Div {
    mac::group_row().when(narrow, |row| row.flex_col().items_start())
}

fn font_list_height(position: Bounds<Pixels>, viewport: Pixels) -> Pixels {
    let available = position.top().max(viewport - position.bottom());
    let chrome = mac::FIELD_HEIGHT + mac::MENU_PADDING * 2. + 4. + 12.;
    (available - px(chrome)).clamp(px(mac::MENU_ITEM_HEIGHT), px(164.))
}

impl Dialog {
    fn font_picker(
        &mut self,
        field: FontField,
        resolved: &SharedString,
        values: &Fields,
        zh: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.p;
        let t = p.into();
        let label = tr(zh, field.title.0, field.title.1);
        let opened = self.popup.as_deref() == Some(field.id);
        let position = self.popup_position.filter(|_| opened);
        let bounds = mac::MenuTrigger::default();
        let focus = self.popup_trigger_focus(field.id, cx);
        let chosen = values.get(field.key).and_then(Value::as_str);
        let missing = chosen.is_some_and(|chosen| !chosen.eq_ignore_ascii_case(resolved.as_ref()));
        let actual = resolved.clone();
        let search = if let Some(search) = &self.typography_controls.search {
            search.clone()
        } else {
            let search = cx.new(|cx| {
                InputState::new(w, cx).placeholder(tr(zh, "搜索本机字体", "Search installed fonts"))
            });
            self._subscriptions
                .push(cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                }));
            self.typography_controls.search = Some(search.clone());
            search
        };
        let trigger_search = search.clone();
        let trigger_focus = focus.clone();
        let mut control = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .min_w_0()
            .max_w_full()
            .child(
                bounds.track(mac::menu_trigger(button(field.id, actual.clone(), p), opened))
                    .aria_label(format!("{label} · {actual}"))
                    .aria_expanded(opened)
                    .w(px(200.))
                    .max_w_full()
                    .min_w_0()
                    .truncate()
                    .justify_between()
                    .track_focus(&trigger_focus)
                    .child(icon("chevrons-up-down", 12., p.muted))
                    .on_click(cx.listener(move |dialog, _, window, cx| {
                        if opened {
                            dialog.popup = None;
                            dialog.popup_position = None;
                            trigger_focus.focus(window, cx);
                        } else {
                            dialog.popup_position = bounds.bounds();
                            dialog.popup = Some(field.id.into());
                            trigger_search.update(cx, |search, cx| {
                                search.set_value("", window, cx);
                                search.focus(window, cx);
                            });
                        }
                        cx.notify();
                    })),
            );
        if missing {
            control = control.child(hint(format!("{} {}", tr(zh, "使用", "Using"), actual), p));
        }
        let default = match field.key {
            "codeFamily" => crate::MONO_FONT,
            "terminalFamily" => "Cascadia Code",
            _ => crate::UI_FONT,
        };
        if chosen.is_some_and(|chosen| !chosen.eq_ignore_ascii_case(default)) {
            control = control.child(self.typography_reset(field.id, field.key, json!(default), zh, cx));
        }
        if let Some(position) = position {
            let query = search.read(cx).value().to_lowercase();
            let families = if field.mono {
                mono_fonts(cx)
            } else {
                &fonts(cx).all
            };
            let matches: Vec<_> = families
                .iter()
                .filter(|family| family.to_lowercase().contains(&query))
                .cloned()
                .collect();
            let first = matches.first().cloned();
            let enter_focus = focus.clone();
            let outside_focus = focus.clone();
            let mut list = div()
                .id(SharedString::from(format!("{}-options", field.id)))
                .accessibility_id(format!("{}-options", field.id))
                .role(Role::ListBox)
                .aria_label(label)
                .max_h(font_list_height(position, w.viewport_size().height))
                .overflow_y_scroll()
                .flex()
                .flex_col();
            for family in matches {
                let option = SharedString::from(family.clone());
                let tooltip = option.clone();
                let return_focus = focus.clone();
                list = list.child(
                    mac::menu_choice_with_content(
                        option.clone(),
                        option.clone(),
                        t,
                        family.eq_ignore_ascii_case(actual.as_ref()),
                        false,
                        div()
                            .min_w_0()
                            .whitespace_nowrap()
                            .text_ellipsis_middle()
                            .child(option.clone()),
                    )
                    .role(Role::ListBoxOption)
                    .font(mac::Typography::font(option))
                    .tooltip(move |_, cx| mac::tip(tooltip.clone(), t, cx))
                    .on_click(cx.listener(move |dialog, _, window, cx| {
                        update(cx, |state, cx| state.enqueue(field.key, json!(family), cx));
                        dialog.popup = None;
                        dialog.popup_position = None;
                        return_focus.focus(window, cx);
                        cx.notify();
                    })),
                );
            }
            let menu = mac::menu(t)
                    .id(SharedString::from(format!("{}-menu", field.id)))
                    .w(px(320.))
                    .max_w(w.viewport_size().width - px(16.))
                    .gap(px(4.))
                    .on_mouse_down_out(cx.listener(move |dialog, event: &MouseDownEvent, window, cx| {
                        if dialog.popup.as_deref() == Some(field.id) && !position.contains(&event.position) {
                            dialog.popup = None;
                            dialog.popup_position = None;
                            outside_focus.focus(window, cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .capture_key_down(cx.listener(
                        move |dialog, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "enter"
                                && search.read(cx).focus_handle(cx).is_focused(window)
                                && let Some(family) = &first
                            {
                                update(cx, |state, cx| state.enqueue(field.key, json!(family), cx));
                                dialog.popup = None;
                                dialog.popup_position = None;
                                enter_focus.focus(window, cx);
                                cx.stop_propagation();
                                cx.notify();
                            }
                        },
                    ))
                    .child(
                        mac::field(t).child(
                            Input::new(self.typography_controls.search.as_ref().unwrap())
                                .aria_label(tr(zh, "搜索本机字体", "Search installed fonts"))
                                .appearance(false)
                                .bordered(false)
                                .px(px(6.)),
                        ),
                    )
                    .child(list);
            control = control.child(
                deferred(mac::menu_below(position, mac::MenuAlignment::Trailing).child(menu))
                    .with_priority(2),
            );
        }
        control
    }

    fn typography_reset(
        &self,
        id: &'static str,
        key: &'static str,
        default: Value,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        button(
            format!("{id}-reset"),
            tr(zh, "恢复默认", "Restore default"),
            self.p,
        )
        .flex_none()
        .focusable()
        .on_click(cx.listener(move |_, _, _, cx| {
            // The runtime merges settings patches recursively. Write the
            // resolved default to replace the saved value for this field.
            update(cx, |state, cx| state.enqueue_change(key, default.clone(), cx));
        }))
    }

    fn typography_slider(
        &mut self,
        field: SizeField,
        values: &Fields,
        zh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let size = size_value(values, field);
        let state = if let Some(state) = self.typography_controls.sliders.get(field.key) {
            if state.read(cx).value().end().round() as u8 != size {
                state.update(cx, |state, cx| state.set_value(f32::from(size), window, cx));
            }
            state.clone()
        } else {
            let state = cx.new(|_| {
                SliderState::new()
                    .min(f32::from(field.min))
                    .max(f32::from(field.max))
                    .step(1.)
                    .default_value(f32::from(size))
            });
            self._subscriptions
                .push(cx.subscribe(&state, move |_, _, event, cx| match event {
                    SliderEvent::Change(value) => update(cx, |state, cx| {
                        state.preview(field.key, json!(value.end().round() as u8), cx);
                    }),
                    SliderEvent::Release(value) => update(cx, |state, cx| {
                        state.enqueue(field.key, json!(value.end().round() as u8), cx);
                    }),
                }));
            self.typography_controls
                .sliders
                .insert(field.key, state.clone());
            state
        };
        let title = tr(zh, field.title.0, field.title.1);
        div()
            .id(field.id)
            .accessibility_id(field.id)
            .role(Role::Group)
            .aria_label(title)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .capture_key_down(cx.listener(move |_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" {
                    update(cx, |state, cx| {
                        if let Some(value) = state.preview.get(field.key).cloned() {
                            state.enqueue(field.key, value, cx);
                        }
                    });
                    cx.stop_propagation();
                }
            }))
            .child(
                Slider::new(&state)
                    .w(px(128.))
                    .h(px(mac::FIELD_HEIGHT))
                    .flex_none()
                    .accessibility_label(title),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .child(format!("{size} px")),
            )
            .when(size != field.default, |row| {
                row.child(self.typography_reset(field.id, field.key, json!(field.default), zh, cx))
            })
    }

    pub(super) fn typography(
        &mut self,
        zh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(preferences) = local(cx) else {
            return div();
        };
        let state = preferences.read(cx);
        let values = state.effective();
        let issue = state.issue;
        let conflicted = !state.conflicts.is_empty();
        let p = self.p;
        let t = p.into();
        let styles = mac::Typography::current(cx);
        let viewport = window.viewport_size().width;
        let navigation = if viewport < px(760.) {
            px(170.)
        } else {
            px(228.)
        };
        let body_width = (viewport * 0.9).min(px(880.)) - navigation - px(28. + 39.);
        let narrow = body_width < px(440.);
        let target = self.search_target.clone();
        let mut rows = div().flex().flex_col().child(mac::group_row().child(labels(
            tr(zh, "字体与字号", "Fonts and sizes"),
            "",
            p,
        )));
        if let Some(issue) = issue {
            let label = match issue {
                Issue::Unsupported => tr(
                    zh,
                    "更新运行时后即可保存字体设置。",
                    "A newer runtime is needed to save font settings.",
                ),
                Issue::SaveFailed => tr(
                    zh,
                    "字体设置未能保存。",
                    "Font settings could not be saved.",
                ),
            };
            rows = rows.child(mac::group_row().child(
                div().id("typography-error").accessibility_id("typography-error")
                    .role(Role::Alert).aria_label(label).child(label),
            ));
        }
        for (field, resolved) in [
            (UI_FONT, &styles.ui_family),
            (COMPOSER_FONT, &styles.composer_family),
            (CODE_FONT, &styles.code_family),
            (TERMINAL_FONT, &styles.terminal_family),
        ] {
            let hidden = match field.key {
                "composerFamily" => values
                    .get("composerFollowChat")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                "terminalFamily" => values
                    .get("terminalFollowCode")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                _ => false,
            };
            if !hidden || target.as_deref() == Some(field.id) {
                let control = self.font_picker(field, resolved, &values, zh, window, cx);
                rows = rows.child(divider(p)).child(
                    self.indexed_card(
                        field.id,
                        row(narrow)
                            .child(labels(tr(zh, field.title.0, field.title.1), "", p))
                            .child(control),
                    ),
                );
            }
            let (field_size, follow) = match field.key {
                "uiFamily" => (UI_SIZE, None),
                "composerFamily" => (
                    COMPOSER_SIZE,
                    Some((
                        "composerFollowChat",
                        "typography-composer-follow",
                        tr(zh, "跟随聊天正文", "Follow chat text"),
                    )),
                ),
                "codeFamily" => (CODE_SIZE, None),
                _ => (
                    TERMINAL_SIZE,
                    Some((
                        "terminalFollowCode",
                        "typography-terminal-follow",
                        tr(zh, "跟随代码字体和字号", "Follow the code font and size"),
                    )),
                ),
            };
            if let Some((key, id, label)) = follow {
                rows = rows.child(divider(p)).child(
                    self.indexed_card(
                        id,
                        row(narrow).child(labels(label, "", p)).child(
                            toggle(id, label, hidden, p)
                                .focusable()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    update(cx, |state, cx| state.enqueue(key, json!(!hidden), cx));
                                })),
                        ),
                    ),
                );
            }
            if !hidden || target.as_deref() == Some(field_size.id) {
                let detail = if field_size.key == UI_SIZE.key {
                    tr(
                        zh,
                        "同时按比例调整间距和图标",
                        "Also scales spacing and icons",
                    )
                } else {
                    ""
                };
                let slider = self.typography_slider(field_size, &values, zh, window, cx);
                rows = rows.child(divider(p)).child(
                    self.indexed_card(
                        field_size.id,
                        row(narrow)
                            .child(labels(
                                tr(zh, field_size.title.0, field_size.title.1),
                                detail,
                                p,
                            ))
                            .child(slider),
                    ),
                );
            }
            if field.key == UI_FONT.key {
                rows = rows.child(mac::group_row().child(self.interface_sample(zh, cx)));
                let slider = self.typography_slider(CHAT_SIZE, &values, zh, window, cx);
                rows = rows.child(divider(p)).child(
                    self.indexed_card(
                        CHAT_SIZE.id,
                        row(narrow)
                            .child(labels(tr(zh, CHAT_SIZE.title.0, CHAT_SIZE.title.1), "", p))
                            .child(slider),
                    ),
                );
                rows = rows.child(
                    mac::group_row().child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .gap(px(6.))
                            .text_size(styles.chat_size())
                            .line_height(styles.chat_size() * 1.55)
                            .child("我们来检查一下这个改动。")
                            .child("Here’s how the update works.")
                            .child("• 变更已保存 · Changes saved"),
                    ),
                );
            } else if field.key == COMPOSER_FONT.key {
                let sample = self.typography_controls.sample.get_or_insert_with(|| {
                    cx.new(|cx| {
                        TextareaState::new(window, cx)
                            .rows(2)
                            .default_value("你好，试试输入与换行。\nTry editing these two lines.")
                    })
                });
                rows = rows.child(
                    // A field is one 28 px line; the two-line sample grows it to its text.
                    mac::group_row().child(
                        mac::field(t).w_full().h_auto().py(px(6.)).child(
                            Textarea::new(sample)
                                .appearance(false)
                                .bordered(false)
                                .aria_label(tr(zh, "输入框预览", "Composer preview"))
                                .font(styles.composer_font())
                                .text_size(styles.composer_size())
                                .line_height(styles.composer_size() * 1.5)
                                .px_0(),
                        ),
                    ),
                );
            } else if field.key == CODE_FONT.key {
                rows = rows.child(
                    mac::group_row().child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .gap(px(4.))
                            .font(styles.code_font())
                            .text_size(styles.code_size())
                            .line_height(styles.code_size() * 1.65)
                            .child("Il1 O0")
                            .child(StyledText::new("    // 中文注释"))
                            .child(div().text_color(t.danger).child("-   old_value"))
                            .child(div().text_color(mac::label_ink(p.running, p.bg)).child("+   new_value")),
                    ),
                );
            } else {
                rows = rows.child(mac::group_row().child(terminal_sample(&styles, t, zh, window)));
            }
        }
        if conflicted {
            rows = rows.child(
                mac::group_row()
                    .flex_wrap()
                    .child(labels(
                        tr(
                            zh,
                            "字体设置已在其他窗口更改",
                            "Font settings changed in another window",
                        ),
                        "",
                        p,
                    ))
                    .child(
                        button(
                            "typography-use-saved",
                            tr(zh, "使用已保存值", "Use saved values"),
                            p,
                        )
                        .focusable()
                        .on_click(cx.listener(|_, _, _, cx| {
                            update(cx, |state, cx| state.resolve_conflicts(false, cx))
                        })),
                    )
                    .child(
                        button(
                            "typography-keep-mine",
                            tr(zh, "保留我的修改", "Keep my changes"),
                            p,
                        )
                        .focusable()
                        .on_click(cx.listener(|_, _, _, cx| {
                            update(cx, |state, cx| state.resolve_conflicts(true, cx))
                        })),
                    ),
            );
        }
        mac::group(t).w_full().child(rows)
    }

    fn interface_sample(&mut self, zh: bool, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        div().flex().flex_col().gap(px(6.)).w_full().child(
            // Not a setting: a list row and a menu at the chosen size, under a muted 预览 label as the accent preview.
            mac::group_row()
                .px_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(div().text_color(p.muted).child(tr(zh, "预览", "Preview")))
                        .child(labels(
                            tr(zh, "会话示例", "Sample session"),
                            tr(zh, "今天", "Today"),
                            p,
                        )),
                )
                .child(self.select(
                    "typography-interface-sample",
                    vec![
                        ("view".into(), tr(zh, "查看", "View").into()),
                        ("open".into(), tr(zh, "打开", "Open").into()),
                    ],
                    "view",
                    |_, _, _, _| {},
                    cx,
                )),
        )
    }
}

fn terminal_sample(
    styles: &mac::Typography,
    tokens: mac::Tokens,
    zh: bool,
    window: &Window,
) -> Div {
    let metrics = threadterm_terminal::TerminalFontMetrics::measure(
        window,
        styles.terminal_font(),
        styles.terminal_size(),
    );
    let height = metrics.cell_height * 2.0;
    mac::field(tokens)
        .w_full()
        .h_auto()
        .p(px(8.))
        .overflow_hidden()
        .child(
            div()
                .id("typography-terminal-preview")
                .role(Role::Image)
                .aria_label(tr(zh, "终端网格预览", "Terminal grid preview"))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            for (row, text) in ["┌─ ThreadTerm 中文", "└─ $ echo ready "]
                                .into_iter()
                                .enumerate()
                            {
                                let y = bounds.origin.y + metrics.cell_height * row as f32;
                                let mut x = bounds.origin.x;
                                for character in text.chars() {
                                    let line = window.text_system().shape_line(
                                        character.to_string().into(),
                                        metrics.font_size,
                                        &[TextRun {
                                            len: character.len_utf8(),
                                            font: metrics.font.clone(),
                                            color: tokens.text,
                                            background_color: None,
                                            underline: None,
                                            strikethrough: None,
                                        }],
                                        None,
                                    );
                                    for run in &line.runs {
                                        for glyph in &run.glyphs {
                                            let position =
                                                point(x, y + metrics.baseline) + glyph.position;
                                            let _ = window.paint_glyph(
                                                position,
                                                run.font_id,
                                                glyph.id,
                                                metrics.font_size,
                                                tokens.text,
                                            );
                                        }
                                    }
                                    let cells = if matches!(character, '中' | '文') {
                                        2.
                                    } else {
                                        1.
                                    };
                                    x += metrics.cell_width * cells;
                                }
                                if row == 1 {
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(x, y),
                                            size(metrics.cell_width, metrics.cell_height),
                                        ),
                                        tokens.accent,
                                    ));
                                }
                            }
                        },
                    )
                    .h(height)
                    .w_full(),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::{CHAT_SIZE, CODE_SIZE, COMPOSER_SIZE, Fields, TERMINAL_SIZE, UI_SIZE, font_list_height, replay, size_value};
    use gpui_kit::{Bounds, point, px, size};
    use serde_json::json;

    #[test]
    fn font_list_fits_on_the_roomier_side_and_caps_tall_lists() {
        let trigger = |top| Bounds::new(point(px(12.), px(top)), size(px(200.), px(28.)));
        assert_eq!(font_list_height(trigger(440.), px(500.)), px(164.));
        assert_eq!(font_list_height(trigger(12.), px(500.)), px(164.));
        assert_eq!(font_list_height(trigger(100.), px(250.)), px(68.));
    }

    #[test]
    fn replay_merges_unrelated_edits_and_returns_same_field_conflicts() {
        let before = json!({"uiSize": 13, "codeSize": 12, "terminalSize": 13})
            .as_object()
            .unwrap()
            .clone();
        let latest = json!({"uiSize": 16, "codeSize": 12, "terminalSize": 14})
            .as_object()
            .unwrap()
            .clone();
        let changes = json!({"uiSize": 15, "codeSize": 17, "terminalSize": 14})
            .as_object()
            .unwrap()
            .clone();
        let (pending, conflicts) = replay(&before, &latest, changes);
        assert_eq!(json!(pending), json!({"codeSize": 17}));
        assert_eq!(json!(conflicts), json!({"uiSize": 15}));
    }

    #[test]
    fn older_settings_use_domain_defaults_and_invalid_legacy_sizes_stay_in_range() {
        let values = Fields::new();
        for field in [UI_SIZE, CHAT_SIZE, COMPOSER_SIZE, CODE_SIZE, TERMINAL_SIZE] {
            assert_eq!(size_value(&values, field), field.default);
        }
        let invalid = json!({"uiSize": 50, "terminalSize": 3})
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(size_value(&invalid, UI_SIZE), 20);
        assert_eq!(size_value(&invalid, TERMINAL_SIZE), 8);
    }
}
