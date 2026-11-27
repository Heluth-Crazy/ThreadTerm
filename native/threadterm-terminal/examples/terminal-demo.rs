//! Set THREADTERM_V3_PIPE and THREADTERM_V3_DATA, then pass --session ID [--light].
#[path = "../reference/ime_probe.rs"]
mod ime_probe;
use anyhow::{Context as _, Result, ensure};
use futures::{channel::mpsc as events, executor::block_on};
use gpui_kit::*;
use serde_json::{Value, json};
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use threadterm_client::{Client, Endpoint};
use threadterm_terminal::{TerminalHost, TerminalTheme, TerminalView};

enum Action {
    Input(String),
    Resize(u16, u16),
    Exit,
}
struct Host {
    tx: mpsc::Sender<Action>,
    probe: bool,
}
fn stamp() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}
impl TerminalHost for Host {
    fn input(&self, data: String) {
        if self.probe && data == "~" {
            eprintln!("key {:.6}", stamp())
        }
        let _ = self.tx.send(Action::Input(data));
    }
    fn resize(&self, c: u16, r: u16) {
        if self.probe {
            eprintln!("grid {c}x{r}");
        }
        let _ = self.tx.send(Action::Resize(c, r));
    }
}

fn serve_lease(client: Client, id: String, epoch: u64, rx: mpsc::Receiver<Action>) -> Result<()> {
    let request = |method: &str, extra: Value| -> Result<Value> {
        let mut params = json!({"sessionId":id,"leaseEpoch":epoch});
        if let Some(fields) = extra.as_object() {
            params.as_object_mut().unwrap().extend(fields.clone())
        }
        Ok(block_on(client.request(method, params))?)
    };
    let interval = Duration::from_secs(10);
    let mut renew = Instant::now() + interval;
    loop {
        if Instant::now() >= renew {
            if let Err(e) = request("session.renew", json!({"visible":true})) {
                eprintln!("lease lost: {e}");
                break;
            }
            renew = Instant::now() + interval;
        }
        let action = match rx.recv_timeout(renew.saturating_duration_since(Instant::now())) {
            Ok(a) => a,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        };
        let result = match action {
            Action::Input(data) => request("terminal.input", json!({"data":data})),
            Action::Resize(cols, rows) => {
                request("terminal.resize", json!({"cols":cols,"rows":rows}))
            }
            Action::Exit => break,
        };
        if let Err(e) = result {
            eprintln!("terminal control: {e}")
        }
    }
    request("session.release", Value::Null)?;
    eprintln!("lease released");
    Ok(())
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let id = args
        .windows(2)
        .find(|w| w[0] == "--session")
        .context("pass --session ID")?[1]
        .clone();
    ensure!(
        std::env::var_os("THREADTERM_V3_PIPE").is_some()
            && std::env::var_os("THREADTERM_V3_DATA").is_some(),
        "set the explicit demo pipe and data directory"
    );
    let endpoint = Endpoint::from_env()?;
    let (tx, rx) = events::unbounded();
    drop(rx);
    let client = Client::connect(&endpoint, "gpui-terminal-demo", tx)?;
    let lease = block_on(client.request(
        "session.claim",
        json!({"sessionId":id,"clientId":client.principal}),
    ))?;
    let epoch = lease["leaseEpoch"]
        .as_u64()
        .context("missing lease epoch")?;
    let (tx, rx) = mpsc::channel();
    let control = client.clone();
    let lease_id = id.clone();
    let lease_thread = std::thread::spawn(move || serve_lease(control, lease_id, epoch, rx));
    let probe = args.iter().any(|a| a == "--probe");
    let probe_ime = args.iter().any(|a| a == "--probe-ime");
    let host = Arc::new(Host {
        tx: tx.clone(),
        probe,
    });
    let theme = if args.iter().any(|a| a == "--light") {
        TerminalTheme::Light
    } else {
        TerminalTheme::Dark
    };
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(880.), px(510.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("ThreadTerm Terminal".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (_window, _view) = gpui_kit::open_window(options, cx, move |w, cx| {
            let view = cx.new(|cx| TerminalView::new(id, client, endpoint, host, theme, w, cx));
            view.read(cx).focus_handle(cx).focus(w, cx);
            if probe_ime {
                ime_probe::arm(&view, w, cx);
            }
            if probe {
                let scheduled = std::rc::Rc::new(std::cell::Cell::new(false));
                w.observe(&view, cx, move |view, w, _| {
                    if scheduled.replace(true) {
                        return;
                    }
                    let scheduled = scheduled.clone();
                    w.on_next_frame(move |_, cx| {
                        scheduled.set(false);
                        let v = view.read(cx);
                        let cursor = v.output_cursor();
                        if let Some(message) = v.status_message() {
                            eprintln!("status {message}");
                        }
                        let flags: Vec<_> = v
                            .visible_lines()
                            .filter(|s| s.starts_with("TTQA-"))
                            .collect();
                        eprintln!("frame {:.6} {cursor} {}", stamp(), flags.join("|"))
                    });
                })
                .detach();
            }
            view
        })
        .expect("open terminal window");
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
    });
    let _ = tx.send(Action::Exit);
    lease_thread
        .join()
        .map_err(|_| anyhow::anyhow!("lease thread panicked"))?
}
