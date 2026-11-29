//! The sender dialog belongs to the session that opened it. Its subscriptions and
//! timers go away with that dialog, including when the same session is reopened.
use super::{Dialog, Shell};
use crate::{
    palette::Palette,
    session_link::build_session_link,
    store::{Store, StoreEvent, operation_id},
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Duration};
use threadterm_client::protocol::Session;

fn tr(zh: bool, en: &'static str, cn: &'static str) -> &'static str {
    if zh { cn } else { en }
}

struct Locator {
    machine: String,
    project: String,
    branch: String,
    id: String,
    title: String,
    pin: Option<String>,
}

impl Locator {
    fn clipboard(&self) -> String {
        self.pin
            .as_deref()
            .and_then(|pin| build_session_link(pin, &self.id, &self.title).ok())
            .unwrap_or_else(|| {
                format!(
                    "{} · {} · {} · ID {}",
                    self.machine, self.project, self.branch, self.id
                )
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Sending,
    Delivered,
    Opened,
    Declined,
    NoResponse,
    Expired,
    Failed,
}

struct Attempt {
    request: String,
    device: String,
    name: String,
    phase: Phase,
    error: String,
}

impl Attempt {
    fn receipt(&mut self, data: &Value) {
        if data["requestId"] != self.request
            || data["deviceId"] != self.device
            || !matches!(
                self.phase,
                Phase::Sending | Phase::Delivered | Phase::NoResponse
            )
        {
            return;
        }
        self.phase = match data["state"].as_str() {
            Some("delivered") => Phase::Delivered,
            Some("opened") => Phase::Opened,
            Some("declined") => Phase::Declined,
            Some("expired") => Phase::Expired,
            _ => return,
        };
    }

    fn timeout(&mut self, request: &str) {
        if self.request == request && self.phase == Phase::Sending {
            self.phase = Phase::NoResponse;
        }
    }

    fn message(&self, zh: bool) -> String {
        let n = &self.name;
        match (self.phase, zh) {
            (Phase::Sending, _) => tr(zh, "Sending…", "正在发送…").into(),
            (Phase::Delivered, true) => format!("已送达{n}，等待对方打开"),
            (Phase::Opened, true) => format!("已在{n}上打开"),
            (Phase::Declined, true) => format!("{n}选择了忽略"),
            (Phase::NoResponse, true) => {
                format!("{n}没有响应（对方可能没有运行 ThreadTerm 或版本较旧）")
            }
            (Phase::Delivered, false) => format!("Delivered to {n}, waiting for them to open"),
            (Phase::Opened, false) => format!("Opened on {n}"),
            (Phase::Declined, false) => format!("{n} dismissed the request"),
            (Phase::NoResponse, false) => {
                format!("No response from {n}. ThreadTerm may be closed or out of date.")
            }
            (Phase::Expired, _) => tr(zh, "The request expired", "请求已过期").into(),
            (Phase::Failed, _) => self.error.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Device {
    id: String,
    name: String,
    online: bool,
}

fn devices(list: &Value) -> Vec<Device> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            if row["profile"] != "desktop" || !row["revokedAt"].is_null() {
                return None;
            }
            Some(Device {
                id: row["id"].as_str()?.into(),
                name: row["name"].as_str()?.into(),
                online: row["connected"] == true,
            })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SendSection {
    Remote,
    Loading,
    Available,
    Older,
    Unavailable,
}

fn capability(remote: bool, status: Option<&Value>) -> SendSection {
    if remote {
        return SendSection::Remote;
    }
    match status {
        Some(v) if v["sessionHandoff"] == true => SendSection::Available,
        Some(_) => SendSection::Older,
        None => SendSection::Unavailable,
    }
}

fn user_error(code: Option<&str>, zh: bool) -> &'static str {
    match code {
        Some("device_offline") => tr(zh, "The computer is offline", "对方电脑已离线"),
        Some("device_revoked" | "device_not_found") => {
            tr(zh, "The computer is no longer paired", "这台电脑已撤销配对")
        }
        Some("unsupported_device") => tr(zh, "Choose a paired computer", "请选择已配对的电脑"),
        Some("session_not_found") => tr(zh, "The session no longer exists", "会话已不存在"),
        _ => tr(
            zh,
            "Could not send. Check the runtime connection.",
            "发送失败，请检查后台连接。",
        ),
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum Control {
    Copy,
    Send(String),
    Retry,
    Manage,
    Done,
}

pub(super) struct HandoffDialog {
    owner: WeakEntity<Shell>,
    store: Entity<Store>,
    p: Palette,
    zh: bool,
    locator: Locator,
    section: SendSection,
    rows: Vec<Device>,
    list_failed: bool,
    attempt: Option<Attempt>,
    handles: HashMap<Control, FocusHandle>,
    copied: bool,
    copied_task: Option<Task<()>>,
    _monitor: Option<Task<()>>,
    _events: Subscription,
}

impl Shell {
    pub(super) fn open_handoff(
        &mut self,
        s: &Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let zh = self.zh;
        let remote = self.machine.is_some();
        let project = self
            .projects
            .iter()
            .find(|p| Some(&p.id) == s.project_id.as_ref());
        let locator = Locator {
            machine: self
                .machine
                .as_ref()
                .map(|m| m.name.clone())
                .unwrap_or_else(|| {
                    std::env::var("COMPUTERNAME")
                        .unwrap_or_else(|_| tr(zh, "This computer", "本机").into())
                }),
            project: project
                .map(|p| p.name.clone())
                .unwrap_or_else(|| tr(zh, "No project", "无项目").into()),
            branch: super::catalogue_checkout::resolve_checkout(
                s.project_id.as_deref(),
                s.worktree_path.as_deref(),
                &self.projects,
                &self.trees,
                zh,
            )
            .display,
            pin: self.machine.as_ref().map(|m| m.pin.clone()),
            id: s.id.clone(),
            title: s.title.clone(),
        };
        let owner = cx.weak_entity();
        let store = self.store.clone();
        let p = self.p;
        let view = cx.new(|cx| {
            let events = cx.subscribe(&store, |v: &mut HandoffDialog, _, event, cx| {
                if let StoreEvent::Runtime(e) = event
                    && e.event == "session.handoffReceipt"
                    && let Some(attempt) = &mut v.attempt
                {
                    attempt.receipt(&e.data);
                    cx.notify();
                }
            });
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            let monitor = (!remote).then(|| {
                cx.spawn(async move |view, cx| {
                    loop {
                        let Ok(client) = view.update(cx, |v, cx| v.store.read(cx).client()) else {
                            break;
                        };
                        let (status, list) = if let Some(client) = client {
                            let (status, list) = futures::join!(
                                client.request("device.status", json!({})),
                                client.request("device.list", json!({}))
                            );
                            (status.ok(), list.ok())
                        } else {
                            (None, None)
                        };
                        if view
                            .update(cx, |v, cx| {
                                v.section = capability(false, status.as_ref());
                                v.locator.pin = status
                                    .as_ref()
                                    .and_then(|s| s["tlsFingerprint"].as_str())
                                    .and_then(|s| threadterm_client::peer::normalize_pin(s).ok());
                                v.list_failed = list.is_none();
                                v.rows = list.as_ref().map(devices).unwrap_or_default();
                                cx.notify();
                            })
                            .is_err()
                        {
                            break;
                        }
                        cx.background_executor().timer(Duration::from_secs(2)).await;
                    }
                })
            });
            HandoffDialog {
                owner,
                store,
                p,
                zh,
                locator,
                section: if remote {
                    SendSection::Remote
                } else {
                    SendSection::Loading
                },
                rows: vec![],
                list_failed: false,
                attempt: None,
                handles: HashMap::from([(Control::Copy, focus)]),
                copied: false,
                copied_task: None,
                _monitor: monitor,
                _events: events,
            }
        });
        self.dialog = Some(Dialog::Handoff(view));
        cx.notify();
    }

    pub(super) fn close_handoff(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        self.restore_focus(w, cx);
        cx.notify();
    }
}

impl HandoffDialog {
    fn can_send(&self, row: &Device) -> bool {
        self.section == SendSection::Available
            && row.online
            && !self
                .attempt
                .as_ref()
                .is_some_and(|a| a.device == row.id && a.phase == Phase::Sending)
    }

    fn controls(&self) -> Vec<Control> {
        let mut controls = vec![Control::Copy];
        controls.extend(
            self.rows
                .iter()
                .filter(|row| self.can_send(row))
                .map(|row| Control::Send(row.id.clone())),
        );
        if self.can_retry() {
            controls.push(Control::Retry);
        }
        controls.extend([Control::Manage, Control::Done]);
        controls
    }

    fn can_retry(&self) -> bool {
        self.attempt.as_ref().is_some_and(|a| {
            matches!(a.phase, Phase::Expired | Phase::NoResponse | Phase::Failed)
                && self
                    .rows
                    .iter()
                    .any(|r| r.id == a.device && self.can_send(r))
        })
    }

    fn send(&mut self, device: String, cx: &mut Context<Self>) {
        let Some(row) = self
            .rows
            .iter()
            .find(|r| r.id == device && self.can_send(r))
        else {
            return;
        };
        let request = operation_id();
        self.attempt = Some(Attempt {
            request: request.clone(),
            device: device.clone(),
            name: row.name.clone(),
            phase: Phase::Sending,
            error: String::new(),
        });
        let client = self.store.read(cx).client();
        let params = json!({"operationId":request,"deviceId":device,"sessionId":self.locator.id});
        let timer_request = request.clone();
        cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(10))
                .await;
            let _ = view.update(cx, |v, cx| {
                if let Some(a) = &mut v.attempt {
                    a.timeout(&timer_request);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.spawn(async move |view, cx| {
            let code = if let Some(client) = client {
                match client.request("session.handoff", params).await {
                    Ok(_) => return,
                    Err(e) => e.code,
                }
            } else {
                None
            };
            let _ = view.update(cx, |v, cx| {
                if let Some(a) = &mut v.attempt
                    && a.request == request
                    && matches!(a.phase, Phase::Sending | Phase::NoResponse)
                {
                    if matches!(code.as_deref(), Some("method_not_found" | "unknown_method")) {
                        v.section = SendSection::Older;
                        v.attempt = None;
                    } else {
                        a.error = user_error(code.as_deref(), v.zh).into();
                        a.phase = Phase::Failed;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn activate(&mut self, action: Control, w: &mut Window, cx: &mut Context<Self>) {
        match action {
            Control::Copy => {
                if self.section == SendSection::Loading {
                    return;
                }
                cx.write_to_clipboard(ClipboardItem::new_string(self.locator.clipboard()));
                self.copied = true;
                self.copied_task = Some(cx.spawn(async |view, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(1500))
                        .await;
                    let _ = view.update(cx, |v, cx| {
                        v.copied = false;
                        cx.notify();
                    });
                }));
            }
            Control::Send(id) => self.send(id, cx),
            Control::Retry => {
                if let Some(a) = &self.attempt
                    && self.can_retry()
                {
                    self.send(a.device.clone(), cx);
                }
            }
            Control::Manage => {
                let _ = self.owner.update(cx, |shell, cx| {
                    shell.dialog = None;
                    if shell.machine.is_some()
                        && let Some(hub) = shell.computers.clone()
                    {
                        hub.update(cx, |hub, cx| hub.manage_devices(cx));
                    } else {
                        shell.open_settings("computers", w, cx);
                    }
                    cx.notify();
                });
            }
            Control::Done => {
                let _ = self
                    .owner
                    .update(cx, |shell, cx| shell.close_handoff(w, cx));
            }
        }
        cx.notify();
    }

    pub(super) fn cycle_focus(&self, backwards: bool, w: &mut Window, cx: &mut Context<Self>) {
        let controls = self.controls();
        let n = controls.len();
        let active = controls
            .iter()
            .position(|c| self.handles.get(c).is_some_and(|f| f.is_focused(w)));
        let next = match (active, backwards) {
            (Some(i), true) => (i + n - 1) % n,
            (Some(i), false) => (i + 1) % n,
            (None, true) => n - 1,
            (None, false) => 0,
        };
        if let Some(handle) = self.handles.get(&controls[next]) {
            handle.focus(w, cx);
        }
    }

    fn button(
        &self,
        id: String,
        label: &str,
        action: Control,
        primary: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::base::Button {
        let p = self.p;
        let handle = (id != "handoff-pair")
            .then(|| self.handles.get(&action))
            .flatten()
            .cloned();
        let small = matches!(action, Control::Send(_) | Control::Retry);
        gpui_kit::base::Button::new(SharedString::from(id.clone()))
            .focusable(handle.is_some())
            .accessibility_id(SharedString::from(id))
            .role(Role::Button)
            .aria_label(label.to_string())
            .flex_none()
            .h(px(if small { 24. } else { 28. }))
            .px(px(if small { 8. } else { 10. }))
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.))
            .text_color(if primary { p.on_accent } else { p.primary })
            .when(primary, |el| el.bg(p.primary))
            .when(action == Control::Done, |el| {
                el.bg(p.control).text_color(p.text)
            })
            .hover(move |s| {
                if primary {
                    s.opacity(0.88)
                } else {
                    s.bg(p.fill_hover)
                }
            })
            .when_some(handle.clone(), |el, h| el.track_focus(&h).tab_stop(true))
            .focus_visible(move |el| {
                el.border_1()
                    .border_color(if primary { p.on_accent } else { p.primary })
            })
            .cursor_pointer()
            .child(label.to_string())
            .on_click(cx.listener(move |v, _, w, cx| {
                if let Some(h) = &handle {
                    h.focus(w, cx);
                }
                v.activate(action.clone(), w, cx);
            }))
    }
}

impl Render for HandoffDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let t = |en, cn| tr(zh, en, cn);
        let muted = || div().text_size(px(12.)).text_color(p.muted);
        let remote = self.section == SendSection::Remote;
        let host = if remote {
            &self.locator.machine
        } else {
            t("This computer", "本机")
        };
        let meta = format!(
            "{host} · {} · {} ·",
            self.locator.project, self.locator.branch
        );
        let full = self.locator.id.clone();
        let id = format!("ID {}", full.chars().take(8).collect::<String>());
        let controls = self.controls();
        for control in &controls {
            self.handles
                .entry(control.clone())
                .or_insert_with(|| cx.focus_handle());
        }
        // A send, retry or device refresh can remove the focused button. Keep
        // the modal on the key dispatch path so Tab and Escape still work.
        if !controls.iter().any(|c| self.handles[c].is_focused(window)) {
            self.handles[&Control::Copy].focus(window, cx);
        }
        let listing = self.locator.pin.is_none() && self.section != SendSection::Loading;
        let copy_label = if self.copied {
            t("Copied", "已复制")
        } else if listing {
            t("Copy session location", "复制会话位置")
        } else {
            t("Copy session link", "复制会话链接")
        };
        let hint = if listing {
            t(
                "Copies the computer, project, branch and full session ID.",
                "复制电脑名、项目、分支和完整会话 ID。",
            )
        } else {
            t(
                "Press Ctrl K on a paired computer and paste the link to open this session.",
                "在另一台已配对的电脑上按 Ctrl K 粘贴，即可打开这个会话",
            )
        };
        let message = |id: &'static str, value: &'static str| {
            muted()
                .id(id)
                .accessibility_id(id)
                .role(Role::Label)
                .aria_label(value)
                .aria_value(value)
                .child(value)
        };
        let mut body = div()
            .id("handoff-dialog-body")
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_color(p.text)
            .child(
                div()
                    .id("handoff-title")
                    .accessibility_id("handoff-title")
                    .role(Role::Label)
                    .aria_label(self.locator.title.clone())
                    .aria_value(self.locator.title.clone())
                    .truncate()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.locator.title.clone()),
            )
            .child(
                muted()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(div().min_w_0().truncate().child(meta))
                    .child(
                        div()
                            .id("handoff-full-id")
                            .accessibility_id("handoff-full-id")
                            .role(Role::Label)
                            .aria_label(format!("ID {full}"))
                            .aria_value(format!("ID {full}"))
                            .font_family(crate::MONO_FONT)
                            .flex_none()
                            .child(id)
                            .tooltip(move |w, cx| crate::tooltip(full.clone(), w, cx)),
                    ),
            )
            .child(
                div().mt(px(8.)).flex().child(
                    self.button("handoff-copy".into(), copy_label, Control::Copy, true, cx)
                        .disabled(self.section == SendSection::Loading),
                ),
            )
            .child(message("handoff-copy-hint", hint));
        if !remote {
            body = body.child(
                message(
                    "handoff-send-section",
                    t("Send to a paired computer", "发送到已配对的电脑"),
                )
                .mt(px(8.)),
            );
            if self.section == SendSection::Older {
                body = body.child(message(
                    "handoff-older-runtime",
                    t(
                        "Update this computer’s runtime to send directly",
                        "本机后台版本较旧，更新后可直接发送",
                    ),
                ));
            }
            let mut rows = div().flex().flex_col();
            if self.section == SendSection::Loading {
                rows = rows.child(muted().child(t("Loading computers…", "正在读取电脑…")));
            } else if self.list_failed {
                rows = rows.child(
                    muted().child(t("Could not load paired computers", "无法读取已配对的电脑")),
                );
            } else if self.rows.is_empty() {
                rows = rows.child(
                    muted()
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .child(message(
                            "handoff-empty",
                            t("No paired computers ·", "还没有配对的电脑 ·"),
                        ))
                        .child(self.button(
                            "handoff-pair".into(),
                            t("Pair a computer…", "配对电脑…"),
                            Control::Manage,
                            false,
                            cx,
                        )),
                );
            }
            for row in &self.rows {
                let color = machine_color(&row.id, p);
                let reason = if self.section == SendSection::Older {
                    t(
                        "Update this computer’s runtime to send directly",
                        "本机后台版本较旧，更新后可直接发送",
                    )
                } else if row.online && self.section == SendSection::Available {
                    t("Sending…", "正在发送…")
                } else if row.online {
                    t("The runtime is unavailable", "无法连接后台")
                } else {
                    t("This computer is offline", "对方电脑已离线")
                };
                let mut el = gpui_kit::base::Button::new(SharedString::from(format!(
                    "handoff-row-{}",
                    row.id
                )))
                .focusable(false)
                .accessibility_id(SharedString::from(format!("handoff-row-{}", row.id)))
                .role(Role::Group)
                .aria_label(format!(
                    "{} · {}",
                    row.name,
                    if row.online {
                        t("Online", "在线")
                    } else {
                        t("Offline", "离线")
                    }
                ))
                .h(px(32.))
                .flex()
                .items_center()
                .gap(px(9.))
                .child(
                    div()
                        .size(px(16.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().rounded_full().size(px(16.)).bg(color)),
                )
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_size(px(13.))
                        .child(row.name.clone()),
                )
                .child(muted().child(if row.online {
                    t("Online", "在线")
                } else {
                    t("Offline", "离线")
                }));
                if self.can_send(row) {
                    el = el.child(self.button(
                        format!("handoff-send-{}", row.id),
                        t("Send", "发送"),
                        Control::Send(row.id.clone()),
                        false,
                        cx,
                    ));
                } else {
                    el = el
                        .disabled(true)
                        .aria_description(reason)
                        .opacity(0.65)
                        .tooltip(move |w, cx| crate::tooltip(reason, w, cx));
                    if row.online {
                        el = el.child(
                            muted()
                                .w(px(40.))
                                .flex()
                                .justify_center()
                                .child(t("Send", "发送")),
                        );
                    } else {
                        el = el.child(div().w(px(40.)));
                    }
                }
                rows = rows.child(el);
            }
            body = body.child(rows);
            if let Some(a) = &self.attempt {
                let status = a.message(zh);
                let glyph = match a.phase {
                    Phase::Sending => "loader-circle",
                    Phase::Opened => "check",
                    Phase::Delivered => "check-check",
                    Phase::Declined => "x",
                    _ => "clock",
                };
                body = body.child(
                    muted()
                        .id("handoff-status")
                        .accessibility_id("handoff-status")
                        .aria_label(status.clone())
                        .role(Role::Status)
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .child(
                            div()
                                .mt(px(if zh { 3. } else { 2. }))
                                .flex_none()
                                .child(crate::icon(glyph, 14., p.muted)),
                        )
                        .child(div().flex_1().min_w_0().child(status))
                        .when(self.can_retry(), |el| {
                            el.child(self.button(
                                "handoff-retry".into(),
                                t("Retry", "重试"),
                                Control::Retry,
                                false,
                                cx,
                            ))
                        }),
                );
            }
        }
        body.child(
            div()
                .mt(px(10.))
                .flex()
                .justify_between()
                .child(self.button(
                    "handoff-manage".into(),
                    t("Manage devices…", "管理设备…"),
                    Control::Manage,
                    false,
                    cx,
                ))
                .child(self.button(
                    "handoff-done".into(),
                    t("Done", "完成"),
                    Control::Done,
                    false,
                    cx,
                )),
        )
    }
}

// Incoming pairings have no user-selected registry color. Keep their mark stable across refreshes.
fn machine_color(id: &str, p: Palette) -> Hsla {
    let colors = [
        p.primary,
        rgb(0x239a84).into(),
        rgb(0x9470ba).into(),
        rgb(0xbc8049).into(),
    ];
    colors[id
        .bytes()
        .fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize))
        % colors.len()]
}

#[cfg(test)]
mod tests {
    use super::{Attempt, Locator, Phase, SendSection, capability, devices};
    use crate::session_link::parse_session_link;
    use serde_json::json;

    #[test]
    fn remote_and_legacy_senders_keep_the_locator() {
        assert_eq!(capability(true, None), SendSection::Remote);
        assert_eq!(capability(false, Some(&json!({}))), SendSection::Older);
        assert_eq!(capability(false, None), SendSection::Unavailable);
        assert_eq!(
            capability(false, Some(&json!({"sessionHandoff":true}))),
            SendSection::Available
        );
        let locator = Locator {
            machine: "Desk".into(),
            project: "P".into(),
            branch: "main".into(),
            id: "whole-session-id".into(),
            title: "同名".into(),
            pin: None,
        };
        assert_eq!(locator.clipboard(), "Desk · P · main · ID whole-session-id");
    }

    #[test]
    fn equal_title_locators_keep_their_distinct_session_ids() {
        let locator = |id: &str| Locator {
            machine: "Desk".into(),
            project: "Cards".into(),
            branch: "main".into(),
            id: id.into(),
            title: "UI parity".into(),
            pin: Some("ab".repeat(32)),
        };
        let first = parse_session_link(&locator("session-a").clipboard()).unwrap();
        let second = parse_session_link(&locator("session-b").clipboard()).unwrap();
        assert_eq!(first.title, second.title);
        assert_eq!(first.id, "session-a");
        assert_eq!(second.id, "session-b");
    }

    #[test]
    fn targets_include_offline_computers_and_exclude_revoked_devices_and_phones() {
        let rows = devices(
            &json!([{"id":"a","name":"One","profile":"desktop","connected":true},
            {"id":"b","name":"Two","profile":"desktop","connected":false},
            {"id":"f","name":"Phone","profile":"phone"},
            {"id":"x","name":"Removed","profile":"desktop","revokedAt":"yesterday"}]),
        );
        assert_eq!(rows.len(), 2);
        assert!(rows[0].online);
        assert!(!rows[1].online);
    }

    #[test]
    fn timeout_retry_and_receipts_are_scoped_to_the_attempt() {
        let mut a = Attempt {
            request: "r".into(),
            device: "d".into(),
            name: "Desk".into(),
            phase: Phase::Sending,
            error: String::new(),
        };
        a.timeout("old");
        assert_eq!(a.phase, Phase::Sending);
        a.timeout("r");
        assert_eq!(a.phase, Phase::NoResponse);
        let receipt = |r, d, s| json!({"requestId":r,"deviceId":d,"state":s});
        a.receipt(&receipt("old", "d", "declined"));
        a.receipt(&receipt("r", "other", "opened"));
        assert_eq!(a.phase, Phase::NoResponse);
        a.receipt(&receipt("r", "d", "delivered"));
        a.timeout("r");
        assert_eq!(a.phase, Phase::Delivered);
        a.receipt(&receipt("r", "d", "opened"));
        a.receipt(&receipt("r", "d", "expired"));
        assert_eq!(a.phase, Phase::Opened);
    }
}
