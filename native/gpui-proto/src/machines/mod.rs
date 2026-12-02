//! Local Computers settings and lifetime of the other runtime windows.
pub(crate) mod handoff;
mod project;
mod registry;
mod settings;
mod tree;
pub(crate) mod watcher;
pub use project::{ProjectForm, project_overlay};
pub use registry::Machine;
pub use tree::rows;

/// Small, presentation-safe projection for the sidebar's computer switcher.
#[derive(Clone)]
pub(crate) struct SidebarMachine {
    pub id: String,
    pub name: String,
    pub online: bool,
}

use crate::{
    palette::Palette,
    shell::{Options, Shell},
    store::{Link, Store, StoreEvent, operation_id},
};
use anyhow::{Context as _, Result, ensure};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    *,
};
use registry::{Registry, validate_label};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use threadterm_client::{
    Client,
    peer::{Checked, Enrollment},
};

#[derive(Clone)]
pub enum Action {
    Open,
    Session(String),
    LinkedSession {
        id: String,
        title: String,
        request_id: Option<String>,
        machine_id: Option<String>,
    },
    New(Option<String>, Option<String>),
    Draft(crate::new_session::DraftScope, String), // ux-w3: carry the unsent text to the selected machine
    AddProject,
}
#[derive(Default)]
struct Folds {
    closed: bool,
    projects: HashSet<String>,
    branches: HashSet<String>,
    more: HashSet<String>,
}
struct Watch {
    store: Entity<Store>,
    _observe: Subscription,
    _events: Subscription,
    folds: Folds,
}
struct Offer {
    payload: String,
    code: String,
    id: String,
    expires: chrono::DateTime<chrono::Local>,
    qr: Arc<Image>,
}
enum Outcome {
    Status(Value),
    Offer(Offer),
    Checked(Checked, String),
    Added(Enrollment, String, String),
    Refresh,
}

pub struct Computers {
    store: Entity<Store>,
    pub p: Palette,
    registry: Option<Registry>,
    enabled: bool,
    watches: HashMap<String, Watch>,
    windows: HashMap<String, (AnyWindowHandle, WeakEntity<Shell>)>,
    local_folds: Folds,
    owner: WeakEntity<Shell>,
    menu: Option<String>,
    status: Value,
    devices: Vec<Value>,
    offer: Option<Offer>,
    text: Entity<InputState>,
    name: Entity<InputState>,
    color: Entity<InputState>,
    relay: Entity<InputState>,
    checked: Option<Checked>,
    busy: bool,
    confirm_reset: bool,
    pairing_issue: Option<String>,
    pairing_details: bool,
    issue: Option<String>,
    notice: Option<String>,
    generation: u64,
    _subscriptions: Vec<Subscription>,
    refresh_task: Option<Task<()>>,
    expiry_task: Option<Task<()>>,
    handoffs: handoff::Handoffs,
    handoff_expiry_task: Option<Task<()>>,
    window: AnyWindowHandle,
}
impl Computers {
    pub(crate) fn sidebar_machines(&self, cx: &App) -> Vec<SidebarMachine> {
        let mut machines = vec![SidebarMachine {
            id: "local".into(),
            name: if self.store.read(cx).zh() { "本机" } else { "This computer" }.into(),
            online: self.store.read(cx).link == Link::Connected,
        }];
        for entry in self.entries() {
            let online = self
                .watches
                .get(&entry.id)
                .is_some_and(|watch| watch.store.read(cx).link == Link::Connected);
            machines.push(SidebarMachine {
                id: entry.id.clone(),
                name: entry.name.clone(),
                online,
            });
        }
        machines
    }

    pub(crate) fn open_from_sidebar(&mut self, id: &str, cx: &mut Context<Self>) {
        self.show(id, Action::Open, cx);
    }

    pub fn new(
        store: Entity<Store>,
        owner: WeakEntity<Shell>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (registry, issue) = match Registry::open() {
            Ok(r) => (Some(r), None),
            Err(e) => (None, Some(e.to_string())),
        };
        let text = cx.new(|cx| InputState::new(window, cx).placeholder("threadterm://pair?data=…"));
        let name = cx.new(|cx| InputState::new(window, cx));
        let color = cx.new(|cx| InputState::new(window, cx).default_value("#3fb8a6"));
        let relay =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://relay.example.com"));
        let subscriptions = vec![
            cx.subscribe(&store, |this, _, event: &StoreEvent, cx| {
                let gate = this.store.read(cx).settings.remote_machines["enabled"] == true;
                if gate != this.enabled {
                    this.enabled = gate;
                    this.generation += 1;
                    this.busy = false;
                    this.checked = None;
                    this.pairing_issue = None;
                    this.pairing_details = false;
                    this.confirm_reset = false;
                    this.offer = None;
                    this.status = Value::Null;
                    this.devices.clear();
                    this.sync(cx);
                    this.refresh(cx);
                } else if matches!(event, StoreEvent::Ready)
                    || matches!(event,StoreEvent::Runtime(e) if e.event=="state.changed")
                {
                    this.refresh(cx);
                }
            }),
            cx.subscribe(&text, |this, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.checked = None;
                    this.pairing_issue = None;
                    this.pairing_details = false;
                    cx.notify();
                }
            }),
        ];
        Self {
            store,
            p,
            registry,
            enabled: false,
            watches: HashMap::new(),
            windows: HashMap::new(),
            local_folds: Folds::default(),
            owner,
            menu: None,
            status: Value::Null,
            devices: vec![],
            offer: None,
            text,
            name,
            color,
            relay,
            checked: None,
            busy: false,
            confirm_reset: false,
            pairing_issue: None,
            pairing_details: false,
            issue,
            notice: None,
            generation: 0,
            _subscriptions: subscriptions,
            refresh_task: None,
            expiry_task: None,
            handoffs: Default::default(),
            handoff_expiry_task: None,
            window: window.window_handle(),
        }
    }
    pub(crate) fn entries(&self) -> &[Machine] { // ux-w3
        self.registry.as_ref().map_or(&[], |r| &r.entries)
    }
    /// Appearance preferences belong to the computer running this window.
    /// Remote shells share this hub, whose store remains the local runtime.
    pub(crate) fn local_settings_store(&self) -> Entity<Store> {
        self.store.clone()
    }
    pub(crate) fn zh(&self, cx: &App) -> bool {
        self.store.read(cx).zh()
    }
    pub(crate) fn local_pin(&self) -> Option<String> {
        self.status["tlsFingerprint"]
            .as_str()
            .and_then(|pin| threadterm_client::peer::normalize_pin(pin).ok())
    }
    pub(crate) fn machine_for_pin(&self, pin: &str) -> Option<(String, String)> {
        let pin = threadterm_client::peer::normalize_pin(pin).ok()?;
        self.entries()
            .iter()
            .find(|machine| machine.pin == pin)
            .map(|machine| (machine.id.clone(), machine.name.clone()))
    }
    pub(crate) fn manage_devices(&mut self, cx: &mut Context<Self>) {
        let handle = self.window;
        let owner = self.owner.clone();
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                window.activate_window();
                let _ = owner.update(cx, |shell, cx| shell.open_settings("computers", window, cx));
            });
        });
    }
    fn retire(&mut self, id: &str, cx: &mut Context<Self>) {
        self.watches.remove(id);
        if let Some((handle, _)) = self.windows.remove(id) {
            let _ = handle.update(cx, |_, win, _| win.remove_window());
        }
    }
    fn sync(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<_> = self
            .watches
            .keys()
            .filter(|id| !self.enabled || !self.entries().iter().any(|m| &m.id == *id))
            .cloned()
            .collect();
        for id in ids {
            self.retire(&id, cx);
        }
        if self.enabled
            && let Some(endpoint) = self.store.read(cx).endpoint()
        {
            for machine in self.entries().to_vec() {
                if self.watches.contains_key(&machine.id) {
                    continue;
                }
                let profile = machine.profile(endpoint.clone());
                let store = cx.new(|cx| Store::peer(profile, true, cx));
                let observe = cx.observe(&store, |_, _, cx| cx.notify());
                let watch_id = machine.id.clone();
                let machine_name = machine.name.clone();
                let events = cx.subscribe(&store, move |this, _, event: &StoreEvent, cx| {
                    if let StoreEvent::Runtime(event) = event
                        && event.event == "session.handoffRequested"
                    {
                        this.handoffs
                            .receive(watch_id.clone(), &machine_name, &event.data);
                        this.schedule_handoff_expiry(cx);
                    }
                    cx.notify();
                });
                self.watches.insert(
                    machine.id,
                    Watch {
                        store,
                        _observe: observe,
                        _events: events,
                        folds: Folds::default(),
                    },
                );
            }
        }
        cx.notify();
    }
    fn schedule_handoff_expiry(&mut self, cx: &mut Context<Self>) {
        self.handoff_expiry_task = None;
        let Some(delay) = self.handoffs.next_expiry() else {
            return;
        };
        self.handoff_expiry_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                this.handoffs.expire();
                this.schedule_handoff_expiry(cx);
                cx.notify();
            });
        }));
    }

    pub(crate) fn open_handoff(
        &mut self,
        machine_id: String,
        request_id: String,
        session_id: String,
        title: String,
        cx: &mut Context<Self>,
    ) {
        if !self.handoffs.actionable(&machine_id, &request_id) {
            return;
        }
        if let Err(error) = self.open(
            &machine_id,
            Action::LinkedSession {
                id: session_id,
                title,
                request_id: Some(request_id),
                machine_id: Some(machine_id.clone()),
            },
            cx,
        ) {
            self.issue = Some(error.to_string());
        }
        cx.notify();
    }

    pub(crate) fn decline_handoff(
        &mut self,
        machine_id: String,
        request_id: String,
        cx: &mut Context<Self>,
    ) {
        if !self.handoffs.actionable(&machine_id, &request_id) {
            return;
        }
        self.handoffs.remove(&machine_id, &request_id);
        self.ack_handoff(machine_id, request_id, "declined", cx);
        cx.notify();
    }

    pub(crate) fn ack_opened(
        &mut self,
        machine_id: String,
        request_id: String,
        cx: &mut Context<Self>,
    ) {
        if !self.handoffs.actionable(&machine_id, &request_id) {
            return;
        }
        self.handoffs.remove(&machine_id, &request_id);
        self.ack_handoff(machine_id, request_id, "opened", cx);
        cx.notify();
    }

    fn ack_handoff(
        &mut self,
        machine_id: String,
        request_id: String,
        state: &'static str,
        cx: &mut Context<Self>,
    ) {
        let client = self
            .watches
            .get(&machine_id)
            .and_then(|watch| watch.store.read(cx).client());
        let Some(client) = client else {
            self.issue = Some("Computer disconnected".into());
            return;
        };
        cx.spawn(async move |_, _| {
            let _ = client
                .request(
                    "session.handoffAck",
                    json!({
                        "requestId": request_id,
                        "state": state,
                    }),
                )
                .await;
        })
        .detach();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_task = None;
        let Some(client) = self.store.read(cx).client() else {
            return;
        };
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let (status, devices) = futures::join!(
                client.request("device.status", json!({})),
                client.call::<Vec<Value>>("device.list", json!({}))
            );
            let _ = this.update(cx, |this, cx| {
                match (status, devices) {
                    (Ok(status), Ok(devices)) => {
                        this.set_status(status, cx);
                        this.devices = devices
                            .into_iter()
                            .filter(|d| d["profile"] == "desktop")
                            .collect();
                    }
                    (Err(e), _) => this.issue = Some(e.to_string()),
                    (_, Err(e)) => this.issue = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
    }
    fn set_status(&mut self, value: Value, cx: &mut Context<Self>) {
        if value["irohRelayUrl"] != self.status["irohRelayUrl"] {
            let relay = self.relay.clone();
            let url = value["irohRelayUrl"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let _ = self.window.update(cx, |_, w, cx| {
                relay.update(cx, |field, cx| field.set_value(url, w, cx))
            });
        }
        self.status = value;
    }
    fn run(
        &mut self,
        future: impl Future<Output = Result<Outcome>> + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy || !self.enabled {
            return;
        }
        self.busy = true;
        self.issue = None;
        self.notice = None;
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = future.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.busy = false;
                if let Err(e) = result.and_then(|out| this.apply(out, cx)) {
                    this.issue = Some(format!("{e:#}"));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn apply(&mut self, out: Outcome, cx: &mut Context<Self>) -> Result<()> {
        match out {
            Outcome::Status(v) => self.set_status(v, cx),
            Outcome::Refresh => self.refresh(cx),
            Outcome::Offer(o) => {
                let delay = (o.expires - chrono::Local::now())
                    .to_std()
                    .unwrap_or_default();
                self.offer = Some(o);
                self.expiry_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(delay).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                }));
            }
            Outcome::Checked(check, text) => {
                if self.text.read(cx).value().as_str() == text {
                    self.checked = Some(check);
                }
            }
            Outcome::Added(e, name, color) => {
                let changed = self
                    .watches
                    .iter()
                    .filter_map(|(id, watch)| match &watch.store.read(cx).link {
                        Link::Failed { reason, .. } if reason.contains("pin-mismatch") => {
                            Some(id.clone())
                        }
                        _ => None,
                    })
                    .collect();
                let registry = self
                    .registry
                    .as_mut()
                    .context("Computer registry unavailable")?;
                if let Some(id) = registry.add(name, color, e, &changed)? {
                    self.retire(&id, cx);
                }
                self.sync(cx);
                let (text, name) = (self.text.clone(), self.name.clone());
                let _ = self.window.update(cx, |_, w, cx| {
                    for input in [text, name] {
                        input.update(cx, |i, cx| i.set_value("", w, cx));
                    }
                });
                self.notice = Some(
                    if self.store.read(cx).zh() {
                        "电脑已添加"
                    } else {
                        "Computer added"
                    }
                    .into(),
                );
            }
        }
        Ok(())
    }
    fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.issue = None;
        let store = self.store.read(cx);
        let change = store.update_settings(json!({"remoteMachines":{"enabled":enabled}}),store.settings.revision);
        cx.spawn(async move |this, cx| {
            let result = change.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                if let Err(error) = result {
                    s.issue = Some(error.to_string());
                }
                s.store.update(cx, |store, cx| store.reload(false, cx));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn client(&self, cx: &App) -> Result<Client> {
        self.store.read(cx).client().context("Runtime disconnected")
    }
    fn command(&mut self, method: &'static str, params: Value, cx: &mut Context<Self>) {
        let client = self.client(cx);
        self.run(
            async move {
                let reply = client?.request(method, params).await?;
                Ok(if method == "device.revoke" {
                    Outcome::Refresh
                } else {
                    Outcome::Status(reply)
                })
            },
            cx,
        );
    }
    fn create_offer(&mut self, cx: &mut Context<Self>) {
        let client = self.client(cx);
        let previous = self.offer.as_ref().map(|o| o.id.clone());
        self.run(
            async move {
                let client = client?;
                let status = client.request("device.status", json!({})).await?;
                if status["enabled"] != true {
                    client
                        .request("device.enable", json!({"operationId": operation_id()}))
                        .await?;
                }
                if let Some(id) = previous {
                    client
                        .request(
                            "device.pairing.cancel",
                            json!({"pairingId": id, "operationId": operation_id()}),
                        )
                        .await?;
                }
                let offer = client.request("device.pairing.create", json!({
                "profile": "desktop", "permission": "fullcontrol", "operationId": operation_id()
            })).await?;
                let field = |key: &str| offer[key].as_str().context("Invalid pairing offer");
                let payload = field("qrPayload")?.to_owned();
                let svg = qrcode::QrCode::new(payload.as_bytes())?
                    .render::<qrcode::render::svg::Color>()
                    .build();
                Ok(Outcome::Offer(Offer {
                    payload,
                    code: threadterm_client::peer::check_code(field("tlsFingerprint")?)?,
                    id: field("id")?.into(),
                    expires: chrono::DateTime::parse_from_rfc3339(field("expiresAt")?)?.into(),
                    qr: Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())),
                }))
            },
            cx,
        );
    }
    fn check(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.enabled {
            return;
        }
        self.pairing_details = false;
        let text = self.text.read(cx).value().to_string();
        self.pairing_issue = Checked::validate_text(&text).err().map(|error| format!("{error:#}"));
        if self.pairing_issue.is_some() {
            self.issue = None;
            cx.notify();
            return;
        }
        if let Err(error) = self
            .registry
            .as_ref()
            .context("Computer registry unavailable")
            .and_then(|registry| registry.check_encryption())
        {
            self.issue = Some(error.to_string());
            cx.notify();
            return;
        }
        let local = self.store.read(cx).endpoint();
        self.run(
            async move {
                let check =
                    Checked::prepare(text.clone(), local.context("Runtime disconnected")?).await?;
                Ok(Outcome::Checked(check, text))
            },
            cx,
        );
    }
    fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let name = self.name.read(cx).value().trim().to_owned();
        let color = self.color.read(cx).value().to_string();
        if let Err(e) = validate_label(&name, &color) {
            self.issue = Some(e.to_string());
            cx.notify();
            return;
        }
        let Some(check) = self.checked.take() else {
            return;
        };
        self.run(
            async move {
                Ok(Outcome::Added(
                    check.confirm(name.clone()).await?,
                    name,
                    color,
                ))
            },
            cx,
        );
    }
    fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        let result = self
            .registry
            .as_mut()
            .context("Computer registry unavailable")
            .and_then(|r| r.remove(id));
        self.notice = None;
        if let Err(e) = result {
            self.issue = Some(e.to_string());
        } else {
            self.issue = None;
            self.notice = Some(
                if self.store.read(cx).zh() {
                    "已移除电脑"
                } else {
                    "Computer removed"
                }
                .into(),
            );
            self.sync(cx);
        }
        cx.notify();
    }
    fn show(&mut self, id: &str, action: Action, cx: &mut Context<Self>) {
        if let Err(e) = self.open(id, action, cx) {
            self.issue = Some(e.to_string());
        }
        cx.notify();
    }
    fn navigate(
        &self,
        handle: AnyWindowHandle,
        view: WeakEntity<Shell>,
        action: Action,
        cx: &mut Context<Self>,
    ) {
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, w, cx| {
                w.activate_window();
                let _ = view.update(cx, |s, cx| {
                    s.machine_action = Some(action);
                    cx.notify();
                });
            });
        });
    }
    pub(crate) fn open(&mut self, id: &str, action: Action, cx: &mut Context<Self>) -> Result<()> {
        if id == "local" {
            self.navigate(self.window, self.owner.clone(), action, cx);
            return Ok(());
        }
        ensure!(self.enabled, "Computer connections disabled");
        let machine = self
            .entries()
            .iter()
            .find(|m| m.id == id)
            .context("Computer unavailable")?
            .clone();
        if let Some((handle, view)) = self.windows.get(id)
            && view.upgrade().is_some()
        {
            self.navigate(*handle, view.clone(), action, cx);
            return Ok(());
        }
        let profile = machine.profile(
            self.store
                .read(cx)
                .endpoint()
                .context("Local runtime unavailable")?,
        );
        let store = cx.new(|cx| Store::peer(profile, false, cx));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1280.), px(800.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some(format!("ThreadTerm · {}", machine.name).into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            ..Default::default()
        };
        let hub = cx.entity();
        let (handle, shell) = gpui_kit::open_window(options, cx, |w, cx| {
            cx.new(|cx| {
                let mut shell = Shell::new(self.p, store, vec![], Options::default(), w, cx);
                shell.machine = Some(machine);
                shell.load_peer_sidebar_mode(); // ux2-b
                shell.machine_action = Some(action);
                shell
            })
        })?;
        // GPUI draws once inside open_window. Attach the shared sidebar after that
        // first draw so it cannot read this entity during the opening update.
        shell.update(cx, |s, cx| {
            s.share_computers(hub, cx);
            cx.notify();
        });
        self.windows.insert(id.into(), (handle, shell.downgrade()));
        Ok(())
    }
}
