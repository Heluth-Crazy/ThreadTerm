//! SettingsDialog.tsx, rendered as a GPUI overlay over the current workspace.
mod agents;
mod appearance;
mod browser;
mod colors;
mod computers;
mod controls;
mod data;
mod mobile;
mod plugins;
mod provider;
pub(crate) mod quick;
mod terminal;
pub(crate) mod terminal_icons;
pub(crate) mod theme;
mod tools;
mod usage;
pub(crate) mod widgets;

use crate::{
    icon,
    machines::Computers,
    palette::Palette,
    shell::Shell,
    store::{Store, StoreEvent, operation_id},
};
use gpui_kit::{
    component::input::{Input, InputEvent, InputState},
    prelude::FluentBuilder as _,
    *,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use widgets::*;

#[derive(Clone, Copy)]
struct Tab {
    id: &'static str,
    en: &'static str,
    cn: &'static str,
    tint: u32,
    group: u8,
}
const TABS: [Tab; 11] = [
    Tab {
        id: "appearance",
        en: "Appearance",
        cn: "外观",
        tint: 0x1c1c1e,
        group: 0,
    },
    Tab {
        id: "controls",
        en: "Shortcuts",
        cn: "快捷键",
        tint: 0x8e8e93,
        group: 0,
    },
    Tab {
        id: "terminal",
        en: "Terminal",
        cn: "终端",
        tint: 0x3a3a3c,
        group: 0,
    },
    Tab {
        id: "browser",
        en: "Browser",
        cn: "浏览器",
        tint: 0x007aff,
        group: 0,
    },
    Tab {
        id: "agents",
        en: "Agents",
        cn: "智能体",
        tint: 0x5856d6,
        group: 1,
    },
    Tab {
        id: "tools",
        en: "Tools",
        cn: "工具",
        tint: 0x8e8e93,
        group: 1,
    },
    Tab {
        id: "plugins",
        en: "Plugins",
        cn: "插件",
        tint: 0xaf52de,
        group: 1,
    },
    Tab {
        id: "computers",
        en: "Computers",
        cn: "电脑",
        tint: 0x0a84ff,
        group: 2,
    },
    Tab {
        id: "mobile",
        en: "Phones",
        cn: "手机",
        tint: 0x34c759,
        group: 2,
    },
    Tab {
        id: "data",
        en: "Data",
        cn: "数据",
        tint: 0x30b0c7,
        group: 3,
    },
    Tab {
        id: "usage",
        en: "Usage",
        cn: "用量",
        tint: 0xff9500,
        group: 3,
    },
];
fn tr<'a>(zh: bool, cn: &'a str, en: &'a str) -> &'a str {
    if zh { cn } else { en }
}
fn visible(t: Tab, peer: bool, windows: bool, zh: bool, query: &str) -> bool {
    !(peer && matches!(t.id, "data" | "mobile" | "computers"))
        && (windows || t.id != "terminal")
        && format!("{} {}", tr(zh, t.cn, t.en), t.id)
            .to_lowercase()
            .contains(&query.trim().to_lowercase())
}
fn items(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn string<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

pub struct Dialog {
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    computers: Option<Entity<Computers>>,
    pub p: Palette,
    tab: &'static str,
    focus: FocusHandle,
    search: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
    popup: Option<String>,
    notes: HashMap<&'static str, Entity<gpui_kit::component::input::TextareaState>>,
    color_pickers: HashMap<String, Entity<gpui_kit::component::color_picker::ColorPickerState>>,
    data_poll: Option<Task<()>>,
    tool_git: Option<(Entity<threadterm_workbench::Workbench>, Subscription)>,
    browser_prefs: Option<crate::browser::Preferences>,
    fields: HashMap<String, Entity<InputState>>,
    resources: HashMap<&'static str, Value>,
    busy: std::collections::HashSet<&'static str>,
    saving: bool,
    revision: i64,
    issue: Option<String>,
    detail: Option<String>,
    confirmation: Option<(String, Value)>,
    draft: Value,
}

impl Dialog {
    pub fn new(
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        computers: Option<Entity<Computers>>,
        p: Palette,
        initial: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        let zh = store.read(cx).zh();
        let search = cx.new(|cx| InputState::new(w, cx).placeholder(tr(zh, "搜索", "Search")));
        let subs = vec![
            cx.subscribe(&store, |s, store, e: &StoreEvent, cx| {
                if let StoreEvent::Runtime(event) = e {
                    if let Some((wb, _)) = &s.tool_git {
                        wb.update(cx, |wb, cx| wb.on_runtime_event(event, cx));
                    }
                    match (s.tab, event.event.as_str(), event.data["kind"].as_str()) {
                        ("agents", "state.changed", Some("providers")) => {
                            s.load("provider.list", cx)
                        }
                        ("mobile", "state.changed", Some(kind))
                            if kind.starts_with("device") || kind.starts_with("remote") =>
                        {
                            s.load("device.status", cx);
                            s.load("device.list", cx)
                        }
                        ("usage", "state.changed", Some("settings"))
                            if !s.busy.contains("ledger-write") =>
                        {
                            s.load("usage.ledger.settings", cx)
                        }
                        ("plugins", "state.changed", Some("plugins")) => s.load("plugin.list", cx),
                        _ => {}
                    }
                }
                if matches!(e, StoreEvent::Changed) {
                    if s.tab == "agents" {
                        s.check_installs(cx);
                    }
                    s.revision = s.revision.max(store.read(cx).settings.revision);
                    cx.notify()
                }
            }),
            cx.subscribe(&search, |_, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    cx.notify()
                }
            }),
        ];
        let revision = store.read(cx).settings.revision;
        let mut s = Self {
            store,
            shell,
            computers,
            p,
            tab: "appearance",
            focus,
            search,
            _subscriptions: subs,
            popup: None,
            fields: HashMap::new(),
            browser_prefs: None,
            tool_git: None,
            color_pickers: HashMap::new(),
            data_poll: None,
            notes: HashMap::new(),
            resources: HashMap::new(),
            busy: Default::default(),
            saving: false,
            revision,
            issue: None,
            detail: None,
            confirmation: None,
            draft: json!({}),
        };
        s.activate(initial, cx);
        s
    }
    fn activate(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if id != self.tab {
            self.end_colors(cx);
        }
        self.tab = TABS
            .iter()
            .find(|t| {
                t.id == id && visible(**t, self.store.read(cx).is_peer(), cfg!(windows), true, "")
            })
            .map_or("appearance", |t| t.id);
        self.issue = None;
        self.popup = None;
        self.confirmation = None;
        self.data_poll = (self.tab == "data").then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(5))
                        .await;
                    if this
                        .update(cx, |s, cx| s.load("session.processes", cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
        });
        if self.tab == "agents" {
            self.load_install_runs(cx);
            self.check_installs(cx);
        }
        if self.tab == "data" {
            self.run(
                "runtime.snapshot",
                json!({}),
                "setting-count",
                |s, snapshot, _| {
                    let count = snapshot["settings"]
                        .as_object()
                        .map(|m| m.keys().filter(|k| k.as_str() != "revision").count());
                    s.resources.insert("setting-count", json!(count));
                },
                cx,
            );
        }
        for &method in match self.tab {
            "controls" | "terminal" => &["terminal.host"][..],
            "agents" => &["provider.list"][..],
            "plugins" => &["plugin.list"][..],
            "data" => &["data.status", "session.processes"][..],
            "usage" => &["usage.ledger.settings", "usage.ledger.sources"][..],
            "mobile" => &["device.status", "device.list"][..],
            _ => &[][..],
        } {
            self.load(method, cx)
        }
        cx.notify()
    }
    fn resource(&self, key: &str) -> &Value {
        self.resources.get(key).unwrap_or(&Value::Null)
    }
    fn load(&mut self, method: &'static str, cx: &mut Context<Self>) {
        self.call(method, json!({}), method, cx)
    }
    fn call(
        &mut self,
        method: &'static str,
        params: Value,
        key: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.run(
            method,
            params,
            key,
            move |s, v, cx| {
                if key == "usage.ledger.settings" {
                    s.receive_ledger(v);
                    return;
                }
                s.resources.insert(key, v);
                if key == "provider.list" {
                    s.check_installs(cx);
                }
            },
            cx,
        )
    }
    fn run(
        &mut self,
        method: &'static str,
        params: Value,
        key: &'static str,
        done: impl FnOnce(&mut Self, Value, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if !self.busy.insert(key) {
            return;
        }
        self.issue = None;
        let req = self.store.read(cx).request(method, params);
        cx.spawn(async move |this, cx| {
            let result = req.await;
            let _ = this.update(cx, |s, cx| {
                s.busy.remove(key);
                match result {
                    Ok(v) => done(s, v, cx),
                    Err(e) => s.issue = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify()
    }
    fn patch(&mut self, patch: Value, cx: &mut Context<Self>) {
        self.patch_then(patch, |_, _| {}, cx)
    }
    fn patch_then(
        &mut self,
        patch: Value,
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.saving {
            return;
        }
        self.saving = true;
        self.issue = None;
        let req = self.store.read(cx).update_settings(patch, self.revision);
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let result = req.await;
            let _ = store.update(cx, |store, cx| {
                if let Ok(v) = &result
                    && let Ok(settings) =
                        serde_json::from_value::<threadterm_client::protocol::Settings>(v.clone())
                    && settings.revision >= store.settings.revision
                {
                    store.settings = settings;
                    cx.emit(StoreEvent::Changed);
                } else {
                    store.reload(false, cx)
                }
            });
            let _ = this.update(cx, |s, cx| {
                s.saving = false;
                match result {
                    Ok(v) => {
                        if let Some(rev) = v["revision"].as_i64() {
                            s.revision = rev
                        }
                        done(s, cx);
                    }
                    Err(e) => s.issue = Some(e.to_string()),
                }
                cx.notify()
            });
        })
        .detach();
        cx.notify()
    }
    fn close(&self, w: &mut Window, cx: &mut Context<Self>) {
        let _ = self.shell.update(cx, |s, cx| s.close_settings(w, cx));
    }
}
impl Render for Dialog {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.store.read(cx).zh();
        let peer = self.store.read(cx).is_peer();
        let query = self.search.read(cx).value();
        let tabs: Vec<_> = TABS
            .into_iter()
            .filter(|t| visible(*t, peer, cfg!(windows), zh, &query))
            .collect();
        let title = TABS
            .iter()
            .find(|t| t.id == self.tab)
            .map(|t| tr(zh, t.cn, t.en))
            .unwrap_or("");
        let body = match self.tab {
            "controls" => self.controls(zh, w, cx),
            "terminal" => self.terminal(zh, cx),
            "browser" => self.browser(zh, w, cx),
            "agents" => self.agents(zh, w, cx),
            "tools" => self.tools(zh, w, cx),
            "plugins" => self.plugins(zh, cx),
            "computers" => self.computers_tab(),
            "mobile" => self.mobile(zh, w, cx),
            "data" => self.data(zh, w, cx),
            "usage" => self.usage(zh, w, cx),
            _ => self.appearance(zh, w, cx),
        };
        let nav = div()
            .id("settings-nav")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(10.))
            .children(tabs.iter().enumerate().map(|(i, t)| {
                let t = *t;
                let active = t.id == self.tab;
                let name = tr(zh, t.cn, t.en);
                let id = format!("settings-tab-{}", t.id);
                div()
                    .id(SharedString::from(id.clone()))
                    .accessibility_id(id)
                    .role(Role::Tab)
                    .aria_selected(active)
                    .aria_label(name)
                    .h(px(28.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .px(px(8.))
                    .when(i > 0 && tabs[i - 1].group != t.group, |v| v.mt(px(10.)))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(active, |v| v.bg(p.primary).text_color(p.on_accent))
                    .when(!active, |v| v.hover(move |s| s.bg(p.fill_hover)))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        w.focus(&s.focus, cx);
                        s.activate(t.id, cx)
                    }))
                    .child(
                        div()
                            .size(px(20.))
                            .rounded(px(5.))
                            .bg(rgb(t.tint))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                svg()
                                    .path(format!("settings/{}.svg", t.id))
                                    .size(px(13.))
                                    .text_color(white()),
                            ),
                    )
                    .child(name)
            }))
            .when(tabs.is_empty(), |d| {
                d.child(hint(tr(zh, "没有匹配的设置", "No matching settings"), p))
            });
        let side = div()
            .w(px(if f32::from(w.viewport_size().width) < 760. {
                170.
            } else {
                228.
            }))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(p.border)
            .bg(p.sidebar)
            .child(
                div()
                    .mx(px(10.))
                    .mt(px(9.))
                    .mb(px(10.))
                    .px(px(8.))
                    .h(px(28.))
                    .flex_none()
                    .rounded(px(7.))
                    .bg(p.fill_selected)
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon("search", 14., p.muted))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.search)
                                .appearance(false)
                                .accessibility_id("settings-search"),
                        ),
                    ),
            )
            .child(
                div()
                    .mx(px(10.))
                    .mt(px(2.))
                    .mb(px(8.))
                    .p(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .size(px(32.))
                            .rounded_full()
                            .bg(rgb(0x8e8e93))
                            .text_color(white())
                            .text_size(px(12.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child("LU"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .line_height(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr(zh, "本地用户", "Local user")),
                            )
                            .child(
                                div()
                                    .line_height(px(14.))
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .child(tr(zh, "本地配置", "Local profile")),
                            ),
                    ),
            )
            .child(nav);
        let viewport = w.viewport_size();
        div()
            .id("settings-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(hsla(0., 0., 0., 0.35))
            .on_click(cx.listener(|s, _, w, cx| s.close(w, cx)))
            .child(
                div()
                    .id("settings-window")
                    .relative()
                    .role(Role::Dialog)
                    .aria_label(tr(zh, "设置", "Settings"))
                    .tab_group()
                    .track_focus(&self.focus)
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .capture_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                        let key = e.keystroke.key.as_str();
                        if key == "escape" {
                            if s.tool_git.take().is_some()
                                || s.popup.take().is_some()
                                || s.confirmation.take().is_some()
                            {
                                cx.notify()
                            } else {
                                s.close(w, cx)
                            }
                            cx.stop_propagation();
                            return;
                        }
                        if let Some(k) = s
                            .popup
                            .clone()
                            .filter(|k| matches!(k.as_str(), "showMainWindow" | "floatLastSession"))
                        {
                            s.capture_shortcut(&k, &e.keystroke, cx);
                            cx.stop_propagation();
                            return;
                        }
                        if !s.focus.is_focused(w) || tabs.is_empty() {
                            return;
                        }
                        let n = tabs.len();
                        let i = tabs.iter().position(|t| t.id == s.tab).unwrap_or(n - 1);
                        let next = match key {
                            "down" => (i + 1) % n,
                            "up" => (i + n - 1) % n,
                            "home" => 0,
                            "end" => n - 1,
                            _ => return,
                        };
                        s.activate(tabs[next].id, cx);
                        cx.stop_propagation();
                    }))
                    .w(px((f32::from(viewport.width) * 0.9).min(880.)))
                    .h(px((f32::from(viewport.height) * 0.9).min(610.)))
                    .rounded(px(10.))
                    .overflow_hidden()
                    .shadow_lg()
                    .flex()
                    .bg(p.bg)
                    .text_color(p.text)
                    .text_size(px(13.))
                    .child(side)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .h(px(46.))
                                    .flex_none()
                                    .pl(px(18.))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(15.))
                                            .child(title),
                                    )
                                    .child(crate::tip(
                                        div()
                                            .id("settings-close")
                                            .accessibility_id("settings-close")
                                            .aria_label(tr(zh, "关闭设置", "Close settings"))
                                            .role(Role::Button)
                                            .size(px(46.))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .hover(|d| d.bg(rgb(0xe81123)).text_color(white()))
                                            .on_click(cx.listener(|s, _, w, cx| s.close(w, cx)))
                                            .child(icon("x", 13., p.text)),
                                        tr(zh, "关闭", "Close"),
                                    )),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("settings-body-{}", self.tab)))
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .px(px(28.))
                                    .pt(px(4.))
                                    .pb(px(28.))
                                    .when_some(self.issue.clone(), |d, e| {
                                        d.child(
                                            div()
                                                .id("settings-feedback")
                                                .role(Role::Alert)
                                                .text_color(rgb(0xda4942))
                                                .child(e),
                                        )
                                    })
                                    .child(body),
                            ),
                    )
                    .when_some(self.tool_git.as_ref().map(|(v, _)| v.clone()), |v, wb| {
                        v.child(
                            div()
                                .absolute()
                                .inset_0()
                                .occlude()
                                .bg(p.bg)
                                .flex()
                                .flex_col()
                                .child(
                                    row()
                                        .p(px(12.))
                                        .child(tr(zh, "文件与更改", "Files and changes"))
                                        .child(
                                            button("tool-git-close", tr(zh, "关闭", "Close"), p)
                                                .on_click(cx.listener(|s, _, _, cx| {
                                                    s.tool_git = None;
                                                    cx.notify()
                                                })),
                                        ),
                                )
                                .child(div().flex_1().min_h_0().child(wb)),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{TABS, visible};
    #[test]
    fn nav_matches_the_active_locale_and_wire_ids() {
        assert!(visible(TABS[1], false, true, true, "  CONTRO  "));
        assert!(visible(TABS[1], false, true, true, "快捷"));
        assert!(!visible(TABS[1], false, true, false, "快捷"));
    }
    #[test]
    fn machine_visibility() {
        for t in TABS {
            assert_eq!(
                visible(t, true, true, true, ""),
                !matches!(t.id, "mobile" | "data" | "computers")
            );
            assert_eq!(visible(t, false, false, true, ""), t.id != "terminal");
        }
    }
}
