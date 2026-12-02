//! Fixed, host-owned page reads for the browser agent.
//!
//! The provider never supplies JavaScript.  The only page program below is
//! evaluated by the WebView2 DevTools protocol in a fresh isolated world.  A
//! caller fences every asynchronous stage with the current document and grant
//! generations, so an old callback cannot publish data after a navigation or
//! revoke.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub const MAX_OUTLINE_NODES: usize = 128;
pub const MAX_TEXT_BYTES: usize = 12 * 1024;
pub const MAX_SNAPSHOT_BYTES: usize = 48 * 1024;

/// A page identity supplied by `Browser`.  It deliberately includes the
/// top-level document generation rather than URL alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentKey {
    pub source_session_id: String,
    pub tab_id: String,
    pub document_generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fence {
    pub page: DocumentKey,
    pub grant_generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadRequest {
    Snapshot,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotRef {
    pub reference: String,
    pub role: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub refs: Vec<SnapshotRef>,
    pub outline: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadReply {
    Snapshot(Snapshot),
    Rejected(&'static str),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screenshot {
    pub png_data_url: String,
}

fn encode_screenshot(png: &[u8]) -> Result<Screenshot, String> {
    use base64::Engine as _;
    use image::{GenericImageView as _, ImageFormat};
    use std::io::Cursor;
    let mut image = image::load_from_memory_with_format(png, ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    let (width, height) = image.dimensions();
    if width > 1600 || height > 1600 {
        image = image.resize(1600, 1600, image::imageops::FilterType::Triangle);
    }
    for _ in 0..8 {
        let mut encoded = Cursor::new(Vec::new());
        image
            .write_to(&mut encoded, ImageFormat::Png)
            .map_err(|error| error.to_string())?;
        let bytes = encoded.into_inner();
        if bytes.len() <= 512 * 1024 {
            return Ok(Screenshot {
                png_data_url: format!(
                    "data:image/png;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(bytes)
                ),
            });
        }
        let (width, height) = image.dimensions();
        if width < 32 || height < 32 {
            break;
        }
        image = image.resize(
            (width * 3 / 4).max(1),
            (height * 3 / 4).max(1),
            image::imageops::FilterType::Triangle,
        );
    }
    Err("Browser screenshot exceeds 512 KiB after resizing".into())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleMessage {
    pub level: String,
    pub text: String,
}

/// Extracts only the default JavaScript context of the granted top-level
/// frame. Frames, workers, extension worlds and isolated worlds fail closed.
pub fn top_level_default_context(event: &Value, top_frame_id: &str) -> Option<i64> {
    let context = event.get("context")?;
    (context
        .pointer("/auxData/isDefault")
        .and_then(Value::as_bool)
        == Some(true)
        && context.pointer("/auxData/frameId").and_then(Value::as_str) == Some(top_frame_id))
    .then(|| context.get("id").and_then(Value::as_i64))
    .flatten()
}

/// Native owner for CDP `Runtime.consoleAPICalled` callbacks. The Browser
/// installs a receiver for the known default context of the granted top frame.
/// `reset` runs synchronously at navigation start and revoke, so an old
/// document cannot lend its log records to the new page.
#[derive(Clone, Debug, Default)]
pub struct ConsoleBuffer {
    fence: Option<Fence>,
    messages: Vec<ConsoleMessage>,
}

impl ConsoleBuffer {
    pub fn install(&mut self, fence: Fence) {
        self.fence = Some(fence);
        self.messages.clear();
    }

    pub fn reset(&mut self) {
        self.fence = None;
        self.messages.clear();
    }

    pub fn record(&mut self, fence: &Fence, message: ConsoleMessage) -> bool {
        if self.fence.as_ref() != Some(fence) {
            return false;
        }
        if message.text.is_empty() {
            return false;
        }
        if self.messages.len() == 48 {
            self.messages.remove(0);
        }
        self.messages.push(ConsoleMessage {
            level: message.level,
            text: clip(message.text, 768),
        });
        true
    }

    pub fn messages(&self, level: Option<&str>) -> Vec<ConsoleMessage> {
        self.messages
            .iter()
            .filter(|message| level.is_none_or(|expected| expected == message.level))
            .cloned()
            .collect()
    }
}

/// A fixed CDP request.  This is public for deterministic unit tests and for
/// platforms that provide their own WebView2 adapter.
#[derive(Clone, Debug, PartialEq)]
pub struct DevToolsCommand {
    pub method: &'static str,
    pub parameters: Value,
}

/// Builds only the fixed protocol sequence.  `start` below performs that
/// sequence on Windows; this form keeps the acceptance and response parsing
/// testable without WebView2.
pub fn read_commands(
    request: ReadRequest,
    frame_id: Option<&str>,
    context_id: Option<i64>,
) -> DevToolsCommand {
    match (request, frame_id, context_id) {
        (_, None, _) => DevToolsCommand {
            method: "Page.getFrameTree",
            parameters: json!({}),
        },
        (_, Some(frame_id), None) => DevToolsCommand {
            method: "Page.createIsolatedWorld",
            parameters: json!({
                "frameId": frame_id,
                "worldName": "threadterm-agent-read",
                "grantUniveralAccess": false,
            }),
        },
        (ReadRequest::Snapshot, Some(_), Some(context_id)) => DevToolsCommand {
            method: "Runtime.evaluate",
            parameters: json!({
                "contextId": context_id,
                "expression": SNAPSHOT_PROGRAM,
                "returnByValue": true,
                "awaitPromise": true,
                "userGesture": false,
            }),
        },
    }
}

pub fn parse_snapshot(result: &Value) -> Result<Snapshot, String> {
    let value = result
        .pointer("/result/value")
        .and_then(Value::as_str)
        .ok_or_else(|| "WebView2 did not return a snapshot value".to_owned())?;
    if value.len() > MAX_SNAPSHOT_BYTES {
        return Err("Browser snapshot exceeds its 48 KiB limit".into());
    }
    let raw: RawSnapshot =
        serde_json::from_str(value).map_err(|_| "Invalid page snapshot".to_owned())?;
    let mut refs = Vec::with_capacity(raw.refs.len().min(MAX_OUTLINE_NODES));
    for item in raw.refs.into_iter().take(MAX_OUTLINE_NODES) {
        let reference = clip(item.reference, 64);
        if !reference.starts_with('r') || reference.len() < 2 {
            continue;
        }
        refs.push(SnapshotRef {
            reference,
            role: clip(item.role, 48),
            name: clip(item.name, 192),
        });
    }
    Ok(Snapshot {
        refs,
        outline: clip(raw.outline, MAX_TEXT_BYTES),
    })
}

#[derive(Deserialize)]
struct RawSnapshot {
    refs: Vec<RawRef>,
    outline: String,
}

#[derive(Deserialize)]
struct RawRef {
    #[serde(rename = "ref")]
    reference: String,
    role: String,
    name: String,
}

fn clip(mut text: String, max: usize) -> String {
    if text.len() <= max {
        return text;
    }
    let mut boundary = max;
    while !text.is_char_boundary(boundary) {
        boundary -= 1;
    }
    text.truncate(boundary);
    text
}

// Deliberately a constant.  No string from the broker is ever interpolated
// into this program.  It runs in a CDP isolated world, does not install IPC,
// and exposes only a bounded accessibility-like outline.
const SNAPSHOT_PROGRAM: &str = r#"(() => {
  const cap = 128, textCap = 12288;
  const clean = value => String(value || '').replace(/\s+/g, ' ').trim().slice(0, 192);
  const role = node => clean(node.getAttribute('role')) || ({A:'link',BUTTON:'button',INPUT:node.type === 'password' ? 'password' : (node.type || 'input'),SELECT:'select',TEXTAREA:'textbox',IMG:'image',H1:'heading',H2:'heading',H3:'heading'})[node.tagName] || node.tagName.toLowerCase();
  const name = node => node.type === 'password' ? '[password field]' : node.type === 'file' ? '[file picker]' : clean(node.getAttribute('aria-label') || node.getAttribute('alt') || node.innerText || node.textContent);
  const selectable = node => !node.disabled && node.getClientRects().length && (node.matches('a,button,input,select,textarea,[role]') || node.tabIndex >= 0);
  const nodes = [], summary = [];
  const walker = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_ELEMENT);
  for (let node = walker.nextNode(), scanned = 0; node && scanned < 8192; node = walker.nextNode(), scanned++) {
    if (nodes.length < cap && selectable(node)) nodes.push(node);
    if (summary.length < 48 && node.matches('h1,h2,h3,h4,p,li') && node.getClientRects().length) {
      const text = clean(node.textContent);
      if (text) summary.push(text);
    }
  }
  const refs = nodes.map((node, index) => ({ref:'r' + (index + 1), role:role(node), name:name(node)}));
  const outline = [...summary, ...refs.map(item => item.ref + ' ' + item.role + ' ' + item.name)].join('\n').slice(0, textCap);
  return JSON.stringify({refs, outline});
})()"#;

#[cfg(windows)]
pub fn start(
    webview: &wry::WebView,
    fence: Fence,
    is_current: impl Fn(&Fence) -> bool + Send + Sync + 'static,
    request: ReadRequest,
    callback: impl FnOnce(ReadReply) + Send + 'static,
) -> Result<(), String> {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;
    use webview2_windows::core::Interface as _;
    use wry::WebViewExtWindows as _;

    let core = webview
        .webview()
        .cast::<ICoreWebView2>()
        .map_err(|error| format!("WebView2 is unavailable: {error}"))?;
    let current = Arc::new(is_current);
    let complete = Arc::new(Mutex::new(Some(
        Box::new(callback) as Box<dyn FnOnce(ReadReply) + Send>
    )));

    fn finish(
        current: &Arc<dyn Fn(&Fence) -> bool + Send + Sync>,
        fence: &Fence,
        complete: &Arc<Mutex<Option<Box<dyn FnOnce(ReadReply) + Send>>>>,
        reply: ReadReply,
    ) {
        if current(fence) {
            if let Some(callback) = complete.lock().expect("executor callback lock").take() {
                callback(reply);
            }
        }
    }

    fn call(
        core: ICoreWebView2,
        command: DevToolsCommand,
        fence: Fence,
        current: Arc<dyn Fn(&Fence) -> bool + Send + Sync>,
        complete: Arc<Mutex<Option<Box<dyn FnOnce(ReadReply) + Send>>>>,
        request: ReadRequest,
    ) -> Result<(), String> {
        use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
        use webview2_windows::core::{HSTRING, PCWSTR};
        let method = HSTRING::from(command.method);
        let parameters = HSTRING::from(command.parameters.to_string());
        let next_core = core.clone();
        let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
            move |status, response| {
                if !current(&fence) {
                    return Ok(());
                }
                if status.is_err() {
                    finish(
                        &current,
                        &fence,
                        &complete,
                        ReadReply::Failed("WebView2 DevTools request failed".into()),
                    );
                    return Ok(());
                }
                let parsed: Value = serde_json::from_str(&response).unwrap_or(Value::Null);
                let next = match command.method {
                    "Page.getFrameTree" => parsed
                        .pointer("/frameTree/frame/id")
                        .and_then(Value::as_str)
                        .map(|id| read_commands(request, Some(id), None)),
                    "Page.createIsolatedWorld" => parsed
                        .get("executionContextId")
                        .and_then(Value::as_i64)
                        .map(|id| read_commands(request, Some("top"), Some(id))),
                    "Runtime.evaluate" => {
                        finish(
                            &current,
                            &fence,
                            &complete,
                            parse_snapshot(&parsed)
                                .map(ReadReply::Snapshot)
                                .unwrap_or_else(ReadReply::Failed),
                        );
                        None
                    }
                    _ => None,
                };
                if let Some(next) = next {
                    if let Err(error) = call(
                        next_core.clone(),
                        next,
                        fence.clone(),
                        current.clone(),
                        complete.clone(),
                        request,
                    ) {
                        finish(&current, &fence, &complete, ReadReply::Failed(error));
                    }
                } else if command.method != "Runtime.evaluate" {
                    finish(
                        &current,
                        &fence,
                        &complete,
                        ReadReply::Failed(
                            "WebView2 returned an incomplete DevTools response".into(),
                        ),
                    );
                }
                Ok(())
            },
        ));
        unsafe {
            core.CallDevToolsProtocolMethod(
                PCWSTR(method.as_ptr()),
                PCWSTR(parameters.as_ptr()),
                &handler,
            )
        }
        .map_err(|error| format!("Could not start WebView2 DevTools request: {error}"))
    }

    call(
        core,
        read_commands(request, None, None),
        fence,
        current,
        complete,
        request,
    )
}

/// Capture a page preview without retaining the Wry `WebView` after this
/// function returns. The callback gets no bytes after the page or grant fence
/// changes.
#[cfg(windows)]
pub fn capture_screenshot(
    webview: &wry::WebView,
    fence: Fence,
    is_current: impl Fn(&Fence) -> bool + Send + Sync + 'static,
    callback: impl FnOnce(Result<Screenshot, String>) + Send + 'static,
) -> Result<(), String> {
    use webview2_com::{
        CapturePreviewCompletedHandler,
        Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
    };
    use webview2_windows::Win32::{
        Foundation::HGLOBAL,
        System::{
            Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream},
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
        },
    };
    use wry::WebViewExtWindows as _;

    let stream = unsafe { CreateStreamOnHGlobal(HGLOBAL::default(), true) }
        .map_err(|error| format!("Could not create screenshot stream: {error}"))?;
    let current = Arc::new(is_current);
    let completed = Arc::new(Mutex::new(Some(
        Box::new(callback) as Box<dyn FnOnce(Result<Screenshot, String>) + Send>
    )));
    let callback_stream = stream.clone();
    let callback_fence = fence.clone();
    let handler = CapturePreviewCompletedHandler::create(Box::new(move |status| {
        if !current(&callback_fence) {
            return Ok(());
        }
        let result = status.map_err(|error| error.to_string()).and_then(|_| {
            let global = unsafe { GetHGlobalFromStream(&callback_stream) }
                .map_err(|error| error.to_string())?;
            let size = unsafe { GlobalSize(global) };
            if size == 0 || size > 16 * 1024 * 1024 {
                return Err("Browser screenshot is empty or exceeds 16 MiB".into());
            }
            let pointer = unsafe { GlobalLock(global) }.cast::<u8>();
            if pointer.is_null() {
                return Err("Could not read browser screenshot".into());
            }
            let bytes = unsafe { std::slice::from_raw_parts(pointer, size).to_vec() };
            let _ = unsafe { GlobalUnlock(global) };
            encode_screenshot(&bytes)
        });
        if let Some(callback) = completed.lock().expect("screenshot callback lock").take() {
            callback(result);
        }
        Ok(())
    }));
    unsafe {
        webview.webview().CapturePreview(
            COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
            &stream,
            &handler,
        )
    }
    .map_err(|error| format!("Could not begin browser screenshot: {error}"))
}

#[cfg(windows)]
type Core = webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;
#[cfg(windows)]
type EventReceiver =
    webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2DevToolsProtocolEventReceiver;

/// Receivers are removed on the STA, including when a late registration is
/// discarded by its owner before the next GPUI update.
#[cfg(windows)]
pub struct ConsoleRegistration {
    core: Core,
    contexts: (EventReceiver, i64),
    messages: (EventReceiver, i64),
}

#[cfg(windows)]
impl Drop for ConsoleRegistration {
    fn drop(&mut self) {
        let _ = unsafe {
            self.contexts
                .0
                .remove_DevToolsProtocolEventReceived(self.contexts.1)
        };
        let _ = unsafe {
            self.messages
                .0
                .remove_DevToolsProtocolEventReceived(self.messages.1)
        };
        let _ = devtools(&self.core, "Runtime.disable", "{}", |_, _| Ok(()));
    }
}

#[cfg(windows)]
fn devtools(
    core: &Core,
    method: &str,
    params: &str,
    callback: impl FnOnce(
        webview2_windows::core::Result<()>,
        String,
    ) -> webview2_windows::core::Result<()>
    + 'static,
) -> webview2_windows::core::Result<()> {
    use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
    use webview2_windows::core::{HSTRING, PCWSTR};
    let method = HSTRING::from(method);
    let params = HSTRING::from(params);
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(callback));
    unsafe {
        core.CallDevToolsProtocolMethod(PCWSTR(method.as_ptr()), PCWSTR(params.as_ptr()), &handler)
    }
}

#[cfg(windows)]
fn subscribe_cdp(
    core: &Core,
    name: &str,
    mut callback: impl FnMut(Value) + 'static,
) -> webview2_windows::core::Result<(EventReceiver, i64)> {
    use webview2_com::{DevToolsProtocolEventReceivedEventHandler, take_pwstr};
    use webview2_windows::core::{HSTRING, PCWSTR, PWSTR};
    let name = HSTRING::from(name);
    let receiver = unsafe { core.GetDevToolsProtocolEventReceiver(PCWSTR(name.as_ptr())) }?;
    let handler = DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
        if let Some(args) = args {
            let mut raw = PWSTR::null();
            if unsafe { args.ParameterObjectAsJson(&mut raw) }.is_ok() {
                let text = take_pwstr(raw);
                if text.len() <= 64 * 1024
                    && let Ok(value) = serde_json::from_str(&text)
                {
                    callback(value);
                }
            }
        }
        Ok(())
    }));
    let mut token = 0;
    unsafe { receiver.add_DevToolsProtocolEventReceived(&handler, &mut token) }?;
    Ok((receiver, token))
}

#[cfg(windows)]
fn subscribe_console(
    core: Core,
    frame: String,
    fence: Fence,
    current: impl Fn(&Fence) -> bool + 'static,
    on_event: impl Fn(Fence, ConsoleMessage) + 'static,
) -> webview2_windows::core::Result<ConsoleRegistration> {
    use std::{cell::Cell, rc::Rc};
    let context = Rc::new(Cell::new(None));
    let current = Rc::new(current);
    let contexts = {
        let context = context.clone();
        let current = current.clone();
        let fence = fence.clone();
        subscribe_cdp(&core, "Runtime.executionContextCreated", move |event| {
            if current(&fence)
                && let Some(id) = top_level_default_context(&event, &frame)
            {
                context.set(Some(id));
            }
        })?
    };
    let messages = subscribe_cdp(&core, "Runtime.consoleAPICalled", move |event| {
        if !current(&fence)
            || context.get().is_none()
            || event["executionContextId"].as_i64() != context.get()
        {
            return;
        }
        let level = match event["type"].as_str() {
            Some("error" | "warning" | "info" | "debug") => event["type"].as_str().unwrap_or("log"),
            Some("warn") => "warning",
            _ => "log",
        };
        let text = event["args"]
            .as_array()
            .into_iter()
            .flatten()
            .take(16)
            .filter_map(|arg| {
                arg["value"]
                    .as_str()
                    .or_else(|| arg["description"].as_str())
            })
            .take(16)
            .collect::<Vec<_>>()
            .join(" ");
        on_event(
            fence.clone(),
            ConsoleMessage {
                level: level.into(),
                text,
            },
        );
    });
    let messages = match messages {
        Ok(messages) => messages,
        Err(error) => {
            let _ = unsafe { contexts.0.remove_DevToolsProtocolEventReceived(contexts.1) };
            return Err(error);
        }
    };
    let registration = ConsoleRegistration {
        core,
        contexts,
        messages,
    };
    devtools(&registration.core, "Runtime.enable", "{}", |_, _| Ok(()))?;
    Ok(registration)
}

/// Watches console events from the default context of the granted top-level
/// frame. Workers, iframes and isolated worlds cannot contribute records.
#[cfg(windows)]
pub fn install_console(
    webview: &wry::WebView,
    fence: Fence,
    is_current: impl Fn(&Fence) -> bool + 'static,
    on_event: impl Fn(Fence, ConsoleMessage) + 'static,
    callback: impl FnOnce(Result<ConsoleRegistration, String>) + 'static,
) -> Result<(), String> {
    use wry::WebViewExtWindows as _;
    let core = webview.webview();
    let callback_core = core.clone();
    devtools(&core, "Page.getFrameTree", "{}", move |status, response| {
        if !is_current(&fence) {
            return Ok(());
        }
        let frame = status
            .ok()
            .and_then(|_| serde_json::from_str::<Value>(&response).ok())
            .and_then(|value| {
                value
                    .pointer("/frameTree/frame/id")?
                    .as_str()
                    .map(str::to_owned)
            });
        let result = frame
            .ok_or_else(|| "WebView2 did not report the current top frame".to_owned())
            .and_then(|frame| {
                subscribe_console(callback_core, frame, fence, is_current, on_event)
                    .map_err(|error| error.to_string())
            });
        callback(result);
        Ok(())
    })
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_plan_uses_an_isolated_world_and_a_fixed_program() {
        let first = read_commands(ReadRequest::Snapshot, None, None);
        let world = read_commands(ReadRequest::Snapshot, Some("frame"), None);
        let evaluate = read_commands(ReadRequest::Snapshot, Some("frame"), Some(7));
        assert_eq!(first.method, "Page.getFrameTree");
        assert_eq!(world.method, "Page.createIsolatedWorld");
        assert_eq!(evaluate.method, "Runtime.evaluate");
        assert_eq!(evaluate.parameters["contextId"], 7);
        assert!(
            !evaluate.parameters["expression"]
                .as_str()
                .unwrap()
                .contains("window.ipc")
        );
    }

    #[test]
    fn snapshot_is_bounded_and_does_not_leak_password_values() {
        let refs: Vec<Value> = (0..(MAX_OUTLINE_NODES + 2))
            .map(|index| json!({"ref":format!("r{index}"),"role":"input","name":"x".repeat(193)}))
            .collect();
        let raw = json!({"result":{"value":json!({"refs":refs,"outline":"x".repeat(MAX_TEXT_BYTES + 2)}).to_string()}});
        let parsed = parse_snapshot(&raw).unwrap();
        assert_eq!(parsed.refs.len(), MAX_OUTLINE_NODES);
        assert!(parsed.refs.iter().all(|item| item.name.len() <= 192));
        assert_eq!(parsed.outline.len(), MAX_TEXT_BYTES);
        assert!(SNAPSHOT_PROGRAM.contains("[password field]"));
        assert!(SNAPSHOT_PROGRAM.contains("[file picker]"));
    }

    #[test]
    fn invalid_cdp_result_is_refused() {
        assert!(parse_snapshot(&json!({"result":{"value":"not json"}})).is_err());
    }

    #[test]
    fn oversized_cdp_snapshot_is_refused_before_deserialization() {
        let value = "x".repeat(MAX_SNAPSHOT_BYTES + 1);
        assert!(parse_snapshot(&json!({"result":{"result":{"value":value}}})).is_err());
    }

    #[test]
    fn console_events_are_scoped_to_the_installed_document() {
        let fence = Fence {
            page: DocumentKey {
                source_session_id: "a".into(),
                tab_id: "tab".into(),
                document_generation: 3,
            },
            grant_generation: 7,
        };
        let mut console = ConsoleBuffer::default();
        console.install(fence.clone());
        assert!(console.record(
            &fence,
            ConsoleMessage {
                level: "warning".into(),
                text: "current".into()
            }
        ));
        let stale = Fence {
            page: DocumentKey {
                document_generation: 4,
                ..fence.page.clone()
            },
            ..fence.clone()
        };
        assert!(!console.record(
            &stale,
            ConsoleMessage {
                level: "error".into(),
                text: "stale".into()
            }
        ));
        assert_eq!(
            console.messages(None),
            vec![ConsoleMessage {
                level: "warning".into(),
                text: "current".into()
            }]
        );
        console.reset();
        assert!(console.messages(None).is_empty());
    }

    #[test]
    fn context_tracking_rejects_a_frame_or_an_isolated_world() {
        assert_eq!(
            top_level_default_context(
                &json!({"context":{"id":8,"auxData":{"isDefault":true,"frameId":"top"}}}),
                "top"
            ),
            Some(8)
        );
        assert_eq!(
            top_level_default_context(
                &json!({"context":{"id":9,"auxData":{"isDefault":true,"frameId":"child"}}}),
                "top"
            ),
            None
        );
        assert_eq!(
            top_level_default_context(
                &json!({"context":{"id":10,"auxData":{"isDefault":false,"frameId":"top"}}}),
                "top"
            ),
            None
        );
    }
}
