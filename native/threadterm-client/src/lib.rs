//! An authenticated client of the ThreadTerm runtime's control pipe, for a native UI.
//!
//! The pipe I/O runs on a dedicated thread with its own small Tokio runtime; requests return executor-neutral futures
//! and events arrive on a `futures` channel, so the UI can await both on its own executor (GPUI's). The wire rules
//! follow `runtime/src/local_client.rs` and `desktop/src/runtime-client.ts`: 4-byte little-endian length frames of
//! JSON, an HMAC challenge/response keyed by `runtime.credential`, then `{v,id,method,params}` requests whose replies
//! carry the same `id`, interleaved with `{v,event,epoch,seq,data}` events.

pub mod browser;
pub mod output;
pub mod peer;
use anyhow::{Context as _, Result, anyhow, bail};
use futures::channel::{mpsc, oneshot};
use hmac::{Hmac, Mac};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering}},
    time::Duration,
};
pub use threadterm_protocol as protocol;
use threadterm_protocol::{PROTOCOL_VERSION, RuntimeEvent, SUPPORTED_CONTRACTS};

const MAX_FRAME: usize = 8 * 1024 * 1024;
type HmacSha256 = Hmac<Sha256>;

/// Where a runtime listens and the secret that proves this user may talk to it.
#[derive(Clone, Debug)]
pub struct Endpoint {
    pub pipe_base: String,
    pub data_dir: PathBuf,
}

impl Endpoint {
    /// The runtime the desktop app would use: `THREADTERM_V3_PIPE` and `THREADTERM_V3_DATA` when set, else the
    /// per-user pipe and the data root the app recorded (`%APPDATA%/ThreadTerm/runtime-data-root.json`), else
    /// `%LOCALAPPDATA%/ThreadTermV3`.
    pub fn from_env() -> Result<Self> {
        let pipe_base = match std::env::var("THREADTERM_V3_PIPE") {
            Ok(value) => value,
            Err(_) => format!(r"\\.\pipe\threadterm-v3-{}", user_hash()?),
        };
        if !pipe_base.starts_with(r"\\.\pipe\") {
            bail!("THREADTERM_V3_PIPE must be a Windows named-pipe path");
        }
        let data_dir = match std::env::var_os("THREADTERM_V3_DATA") {
            Some(path) => PathBuf::from(path),
            None => recorded_data_root().unwrap_or(default_data_dir()?),
        };
        Ok(Self { pipe_base, data_dir })
    }

    pub fn control_pipe(&self) -> String {
        format!("{}-control", self.pipe_base)
    }

    fn credential(&self) -> Result<String> {
        let path = self.data_dir.join("runtime.credential");
        let value = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        Ok(value.trim().to_owned())
    }
}

fn recorded_data_root() -> Option<PathBuf> {
    let app_data = std::env::var_os("APPDATA")?;
    let text = std::fs::read_to_string(Path::new(&app_data).join("ThreadTerm").join("runtime-data-root.json")).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let root = value.get("root")?.as_str()?;
    (!root.is_empty()).then(|| PathBuf::from(root))
}

fn default_data_dir() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .context("LOCALAPPDATA or APPDATA is required")?;
    Ok(PathBuf::from(base).join("ThreadTermV3"))
}

/// The first 16 hex digits of SHA-256 over the user's SID string (`config.rs::user_hash`).
fn user_hash() -> Result<String> {
    let digest = Sha256::digest(current_sid()?.as_bytes());
    Ok(hex::encode(digest)[..16].to_owned())
}

#[cfg(windows)]
fn current_sid() -> Result<String> {
    use std::{ffi::c_void, ptr};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree},
        Security::{Authorization::ConvertSidToStringSidW, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    unsafe {
        let mut token = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            bail!("opening process token: {}", std::io::Error::last_os_error());
        }
        let result = (|| {
            let mut length = 0;
            GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut length);
            if length == 0 {
                bail!("sizing token information: {}", std::io::Error::last_os_error());
            }
            let mut buffer = vec![0u8; length as usize];
            if GetTokenInformation(token, TokenUser, buffer.as_mut_ptr() as *mut c_void, length, &mut length) == 0 {
                bail!("reading token user: {}", std::io::Error::last_os_error());
            }
            let user = &*(buffer.as_ptr() as *const TOKEN_USER);
            let mut raw = ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut raw) == 0 {
                bail!("converting token SID: {}", std::io::Error::last_os_error());
            }
            let mut end = raw;
            while *end != 0 {
                end = end.add(1);
            }
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(raw, end.offset_from(raw) as usize));
            LocalFree(raw as _);
            Ok(sid)
        })();
        CloseHandle(token);
        result
    }
}

#[cfg(not(windows))]
fn current_sid() -> Result<String> {
    Ok(std::env::var("USER").unwrap_or_else(|_| "unknown".to_owned()))
}

/// The connection failed because no runtime listens on the pipe (as opposed to one that refused this client).
pub fn runtime_not_running(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
    })
}

/// Where the runtime executable is: `THREADTERM_V3_RUNTIME`, else `runtime/threadterm-v3-runtime.exe` beside this
/// program (the packaged layout, as the desktop app ships it).
pub fn runtime_executable() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("THREADTERM_V3_RUNTIME") {
        return Some(PathBuf::from(path)).filter(|path| path.is_file());
    }
    let beside = std::env::current_exe().ok()?.parent()?.join("runtime").join("threadterm-v3-runtime.exe");
    beside.is_file().then_some(beside)
}

/// Starts the runtime as the desktop app does (`runtime-client.ts::launchRuntimeIfNeeded`): a detached, windowless
/// daemon with the data directory in its environment and its stderr appended to `runtime.log` there.
pub fn launch_runtime(endpoint: &Endpoint, executable: &Path) -> Result<()> {
    std::fs::create_dir_all(&endpoint.data_dir)?;
    let log = std::fs::OpenOptions::new().create(true).append(true).open(endpoint.data_dir.join("runtime.log"))?;
    let mut command = std::process::Command::new(executable);
    // The Claude agent's worker runs on Node; the desktop app lent it Electron's. A packaged native app ships
    // `node.exe` beside the runtime; without it the runtime looks for `node` on PATH.
    if std::env::var_os("THREADTERM_CLAUDE_NODE").is_none()
        && let Some(node) = executable.parent().map(|dir| dir.join("node.exe")).filter(|path| path.is_file())
    {
        command.env("THREADTERM_CLAUDE_NODE", node);
    }
    command
        .env("THREADTERM_V3_DATA", &endpoint.data_dir)
        .env("THREADTERM_V3_PIPE", &endpoint.pipe_base)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(log);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
        // The daemon outlives this app; it must not inherit this app's own stdio (a parent reading our output would
        // otherwise wait for the runtime to exit). Its stdio is set explicitly above.
        for std_handle in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            unsafe {
                let handle = GetStdHandle(std_handle);
                if !handle.is_null() && handle as isize != -1 {
                    SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
                }
            }
        }
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    command.spawn().with_context(|| format!("starting {}", executable.display()))?;
    Ok(())
}

/// What the control connection delivers besides replies.
#[derive(Debug)]
pub enum Incoming {
    Event(RuntimeEvent),
    /// The connection ended; every pending request has failed with the same reason.
    Closed(String),
}

/// A runtime request that failed: the runtime's error code and message, or a transport failure.
#[derive(Debug, Clone)]
pub struct RequestError {
    pub code: Option<String>,
    pub message: String,
}

impl std::fmt::Display for RequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.code {
            Some(code) => write!(f, "{code}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for RequestError {}

struct Command {
    method: String,
    params: Value,
    reply: oneshot::Sender<Result<Value, RequestError>>,
}

enum ConnectionEvents {
    Control(mpsc::UnboundedSender<Incoming>),
    Browser(mpsc::UnboundedSender<browser::Incoming>),
}

impl ConnectionEvents {
    fn frame(&self, value: Value) -> Result<()> {
        match self {
            Self::Control(events) if value.get("event").is_some() => {
                let event = serde_json::from_value(value).context("runtime sent an invalid event")?;
                let _ = events.unbounded_send(Incoming::Event(event));
            }
            Self::Browser(events) => {
                let message = browser::Incoming::notification(value)?;
                let _ = events.unbounded_send(message);
            }
            Self::Control(_) => {}
        }
        Ok(())
    }

    fn closed(&self, reason: String) {
        match self {
            Self::Control(events) => { let _ = events.unbounded_send(Incoming::Closed(reason)); }
            Self::Browser(events) => { let _ = events.unbounded_send(browser::Incoming::Closed(reason)); }
        }
    }
}

/// A connected, authenticated control connection. Cheap to clone; the connection closes when every clone is dropped.
#[derive(Clone)]
pub struct Client {
    commands: tokio::sync::mpsc::UnboundedSender<Command>,
    pub epoch: String,
    pub principal: String,
    peer_output: Option<peer::OutputGroup>,
    alive: Arc<AtomicBool>,
}

static NEXT_CLIENT: AtomicU64 = AtomicU64::new(1);

impl Client {
    /// Opens and authenticates the control pipe, then serves it on a background thread. Returns once the handshake
    /// has finished, so a wrong contract or credential is reported here. Events (all of them; this client does not
    /// filter) go to `events`.
    pub fn connect(endpoint: &Endpoint, client_name: &str, events: mpsc::UnboundedSender<Incoming>) -> Result<Self> {
        let pipe = endpoint.control_pipe();
        let credential = endpoint.credential()?;
        Self::start(client_name, ConnectionEvents::Control(events), move |id| async move {
            let (stream, epoch) = open_and_authenticate(&pipe, &credential, &id).await?;
            Ok((Box::new(stream) as peer::Stream, epoch, id, None))
        })
    }

    pub fn connect_peer(profile: peer::Profile, client_name: &str, events: mpsc::UnboundedSender<Incoming>) -> Result<Self> {
        Self::start(client_name, ConnectionEvents::Control(events), move |_| async move {
            let id = uuid::Uuid::new_v4().to_string();
            let (stream, epoch, principal) = profile.authenticate("control", &id, None).await?;
            let group = peer::OutputGroup { profile, id, epoch: epoch.clone() };
            Ok((stream, epoch, principal, Some(group)))
        })
    }

    fn start<F, Fut>(client_name: &str, events: ConnectionEvents, connect: F) -> Result<Self>
    where
        F: FnOnce(String) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(peer::Stream, String, String, Option<peer::OutputGroup>)>>,
    {
        let client_id = format!(
            "{client_name}-{}-{}",
            std::process::id(),
            NEXT_CLIENT.fetch_add(1, Ordering::Relaxed)
        );

        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<Client>>();
        std::thread::Builder::new()
            .name("threadterm-runtime-client".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = ready_tx.send(Err(error.into()));
                        return;
                    }
                };
                runtime.block_on(async move {
                    match connect(client_id).await {
                        Ok((stream, epoch, principal, group)) => serve(stream, epoch, principal, group, events, ready_tx).await,
                        Err(error) => { let _ = ready_tx.send(Err(error)); }
                    }
                });
            })?;
        ready_rx.recv().context("runtime client thread ended during the handshake")?
    }

    pub fn is_connected(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Sends one request. The future resolves with the reply's `result`, or the runtime's error.
    pub fn request(&self, method: &str, params: Value) -> impl Future<Output = Result<Value, RequestError>> + Send + 'static {
        let (reply, receiver) = oneshot::channel();
        let sent = self.commands.send(Command { method: method.to_owned(), params, reply });
        async move {
            if sent.is_err() {
                return Err(RequestError { code: None, message: "runtime connection closed".into() });
            }
            receiver
                .await
                .unwrap_or_else(|_| Err(RequestError { code: None, message: "runtime connection closed".into() }))
        }
    }

    /// [`Self::request`] with the result parsed into `T`.
    pub fn call<T: DeserializeOwned>(&self, method: &str, params: Value) -> impl Future<Output = Result<T>> + Send + 'static {
        let reply = self.request(method, params);
        let method = method.to_owned();
        async move {
            let value = reply.await.map_err(|error| anyhow!("{method}: {error}"))?;
            serde_json::from_value(value).with_context(|| format!("parsing the {method} reply"))
        }
    }
}

async fn serve(
    stream: peer::Stream,
    epoch: String,
    principal: String,
    peer_output: Option<peer::OutputGroup>,
    events: ConnectionEvents,
    ready: std::sync::mpsc::Sender<Result<Client>>,
) {
    let peer = peer_output.is_some();
    let mut heartbeat = tokio::time::interval(Duration::from_secs(15));
    heartbeat.tick().await;
    let mut last_frame = tokio::time::Instant::now();
    let (commands_tx, mut commands) = tokio::sync::mpsc::unbounded_channel::<Command>();
    let alive = Arc::new(AtomicBool::new(true));
    let _ = ready.send(Ok(Client { commands: commands_tx, epoch, principal, peer_output, alive: alive.clone() }));
    let (mut reader, mut writer) = tokio::io::split(stream);
    // Frames are read in their own task: a partial read must never be cancelled by the select below.
    let (frames_tx, mut frames) = tokio::sync::mpsc::channel::<Result<Vec<u8>>>(256);
    tokio::spawn(async move {
        loop {
            let frame = read_frame(&mut reader).await;
            let failed = frame.is_err();
            if frames_tx.send(frame).await.is_err() || failed {
                return;
            }
        }
    });
    let mut pending: HashMap<String, oneshot::Sender<Result<Value, RequestError>>> = HashMap::new();
    let mut next_id = 0u64;
    let reason = loop {
        tokio::select! {
            _ = heartbeat.tick(), if peer => {
                if last_frame.elapsed() >= Duration::from_secs(45) { break "Computer heartbeat timed out".into(); }
                let ping = json!({"v":PROTOCOL_VERSION,"id":"heartbeat","method":"runtime.health","params":{}});
                if let Err(error) = write_json(&mut writer, &ping).await { break error.to_string(); }
            }
            frame = frames.recv() => {
                last_frame = tokio::time::Instant::now();
                let frame = match frame {
                    Some(Ok(frame)) => frame,
                    Some(Err(error)) => break error.to_string(),
                    None => break "runtime connection closed".to_owned(),
                };
                let value: Value = match serde_json::from_slice(&frame) {
                    Ok(value) => value,
                    Err(error) => break format!("runtime sent invalid JSON: {error}"),
                };
                if let Some(id) = value.get("id").and_then(Value::as_str) {
                    let Some(reply) = pending.remove(id) else { continue };
                    let outcome = match value.get("error") {
                        Some(error) => Err(RequestError {
                            code: error.get("code").and_then(Value::as_str).map(str::to_owned),
                            message: error.get("message").and_then(Value::as_str).unwrap_or("runtime request failed").to_owned(),
                        }),
                        None => Ok(value.get("result").cloned().unwrap_or(Value::Null)),
                    };
                    let _ = reply.send(outcome);
                } else if let Err(error) = events.frame(value) {
                    break format!("{error:#}");
                }
            }
            command = commands.recv() => {
                let Some(command) = command else { break "runtime connection closed".into() };
                next_id += 1;
                let id = format!("n{next_id}");
                let frame = json!({"v": PROTOCOL_VERSION, "id": id, "method": command.method, "params": command.params});
                if let Err(error) = write_json(&mut writer, &frame).await {
                    let _ = command.reply.send(Err(RequestError { code: None, message: error.to_string() }));
                    break error.to_string();
                }
                pending.insert(id, command.reply);
            }
        }
    };
    alive.store(false, Ordering::Release);
    for (_, reply) in pending.drain() {
        let _ = reply.send(Err(RequestError { code: None, message: reason.clone() }));
    }
    events.closed(reason);
}

#[cfg(windows)]
async fn open_and_authenticate(
    pipe: &str,
    credential: &str,
    client_id: &str,
) -> Result<(tokio::net::windows::named_pipe::NamedPipeClient, String)> {
    const ERROR_PIPE_BUSY: i32 = 231;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut stream = loop {
        match tokio::net::windows::named_pipe::ClientOptions::new().open(pipe) {
            Ok(stream) => break stream,
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) && std::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(error) => return Err(anyhow::Error::new(error).context(format!("connecting to {pipe}"))),
        }
    };
    let epoch = tokio::time::timeout(Duration::from_secs(10), authenticate(&mut stream, credential, client_id))
        .await
        .context("runtime handshake timed out")??;
    Ok((stream, epoch))
}

#[cfg(not(windows))]
async fn open_and_authenticate(_: &str, _: &str, _: &str) -> Result<(tokio::io::DuplexStream, String)> {
    bail!("the ThreadTerm runtime's local transport is Windows-only")
}

/// Answers the runtime's challenge and checks its proof. Returns the runtime epoch.
async fn authenticate<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    stream: &mut T,
    credential: &str,
    client_id: &str,
) -> Result<String> {
    let challenge = read_json(stream).await?;
    if challenge.get("kind").and_then(Value::as_str) != Some("challenge")
        || challenge.get("protocol").and_then(Value::as_u64) != Some(PROTOCOL_VERSION as u64)
    {
        bail!("the runtime sent an invalid challenge");
    }
    let contract = challenge.get("contract").and_then(Value::as_u64);
    let Some(contract) = contract.filter(|c| SUPPORTED_CONTRACTS.iter().any(|known| u64::from(*known) == *c)) else {
        bail!(
            "the runtime speaks contract {}, this client {SUPPORTED_CONTRACTS:?}",
            contract.map_or_else(|| "(none)".to_owned(), |value| value.to_string())
        );
    };
    let nonce = challenge.get("nonce").and_then(Value::as_str).context("runtime challenge nonce")?;
    let mut mac = HmacSha256::new_from_slice(credential.as_bytes())?;
    mac.update(format!("{PROTOCOL_VERSION}:{client_id}:{nonce}").as_bytes());
    let auth = json!({"kind": "auth", "clientId": client_id, "protocol": PROTOCOL_VERSION, "contract": contract,
        "nonce": nonce, "hmac": hex::encode(mac.finalize().into_bytes())});
    write_json(stream, &auth).await?;
    let reply = read_json(stream).await?;
    if reply.get("kind").and_then(Value::as_str) == Some("incompatible") {
        bail!("{}", reply.get("message").and_then(Value::as_str).unwrap_or("the runtime refused this client's contract"));
    }
    let proof = hex::decode(reply.get("hmac").and_then(Value::as_str).context("runtime proof")?)?;
    let mut server = HmacSha256::new_from_slice(credential.as_bytes())?;
    server.update(format!("server:{PROTOCOL_VERSION}:{client_id}:{nonce}").as_bytes());
    server.verify_slice(&proof).map_err(|_| anyhow!("the runtime's proof is wrong"))?;
    if reply.get("kind").and_then(Value::as_str) != Some("authenticated")
        || reply.get("principal").and_then(Value::as_str) != Some(client_id)
    {
        bail!("invalid runtime authentication reply");
    }
    Ok(reply.get("epoch").and_then(Value::as_str).unwrap_or_default().to_owned())
}

async fn read_json<T: tokio::io::AsyncRead + Unpin>(stream: &mut T) -> Result<Value> {
    Ok(serde_json::from_slice(&read_frame(stream).await?)?)
}

async fn write_json<T: tokio::io::AsyncWrite + Unpin>(stream: &mut T, value: &Value) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX_FRAME {
        bail!("frame exceeds 8 MiB");
    }
    stream.write_u32_le(bytes.len() as u32).await?;
    stream.write_all(&bytes).await?;
    stream.flush().await?;
    Ok(())
}

async fn read_frame<T: tokio::io::AsyncRead + Unpin>(stream: &mut T) -> Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let len = stream.read_u32_le().await? as usize;
    if len > MAX_FRAME {
        bail!("frame exceeds 8 MiB");
    }
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes).await?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays the runtime's side of `transport.rs::authenticate` over an in-memory pipe.
    async fn fake_runtime(mut stream: tokio::io::DuplexStream, credential: &str, contract: u32) -> Result<()> {
        let nonce = "nonce-1";
        write_json(&mut stream, &json!({"kind":"challenge","nonce":nonce,"protocol":1,"contract":contract})).await?;
        let reply = read_json(&mut stream).await?;
        let client_id = reply["clientId"].as_str().unwrap().to_owned();
        let mut mac = HmacSha256::new_from_slice(credential.as_bytes())?;
        mac.update(format!("1:{client_id}:{nonce}").as_bytes());
        mac.verify_slice(&hex::decode(reply["hmac"].as_str().unwrap())?).map_err(|_| anyhow!("client proof"))?;
        let mut server = HmacSha256::new_from_slice(credential.as_bytes())?;
        server.update(format!("server:1:{client_id}:{nonce}").as_bytes());
        write_json(&mut stream, &json!({"kind":"authenticated","principal":client_id,"epoch":"epoch-1",
            "hmac":hex::encode(server.finalize().into_bytes())})).await
    }

    #[tokio::test]
    async fn handshake_matches_the_runtime() {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let runtime = tokio::spawn(fake_runtime(server, "secret", 21));
        let mut client = client;
        let epoch = authenticate(&mut client, "secret", "native-test").await.unwrap();
        assert_eq!(epoch, "epoch-1");
        runtime.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_runtime_of_contract_22_is_answered_in_22() {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let runtime = tokio::spawn(async move {
            let mut server = server;
            write_json(&mut server, &json!({"kind":"challenge","nonce":"n","protocol":1,"contract":22})).await.unwrap();
            read_json(&mut server).await.unwrap()
        });
        let mut client = client;
        let _ = tokio::time::timeout(Duration::from_millis(200), authenticate(&mut client, "secret", "native-test")).await;
        assert_eq!(runtime.await.unwrap()["contract"], 22);
    }

    #[test]
    fn a_missing_pipe_reads_as_not_running() {
        let error = anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::NotFound)).context("connecting to x");
        assert!(runtime_not_running(&error));
        assert!(!runtime_not_running(&anyhow!("the runtime's proof is wrong")));
    }

    #[tokio::test]
    async fn another_contract_is_refused_before_the_proof() {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let _runtime = tokio::spawn(fake_runtime(server, "secret", 20));
        let mut client = client;
        let error = authenticate(&mut client, "secret", "native-test").await.unwrap_err();
        assert!(error.to_string().contains("contract"), "{error}");
    }
}
