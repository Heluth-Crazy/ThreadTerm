//! Bounded asynchronous controller for explicitly requested managed tools.
//!
//! Archive verification and activation live in `managed`; this layer only owns
//! RPC validation, progress, caller-bound cancellation and lifecycle fencing.

use super::managed::{self, InstallProgress, ManagedTool};
use anyhow::{anyhow, Result};
use serde_json::{json, Map, Value};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Child,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_ARCHIVES: usize = 3;
const MAX_PATH_BYTES: usize = 32 * 1024;
const RUSTUP_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const RUSTUP_POLL: Duration = Duration::from_millis(50);
const MAX_RUSTUP_STDERR_BYTES: usize = 16 * 1024;

#[derive(Clone)]
struct Status {
    tool: &'static str,
    state: &'static str,
    received: Option<u64>,
    total: Option<u64>,
    message: Option<String>,
}

impl Status {
    fn idle(tool: &'static str) -> Self {
        Self {
            tool,
            state: "idle",
            received: None,
            total: None,
            message: None,
        }
    }

    fn value(&self) -> Value {
        let mut value = json!({"tool":self.tool,"state":self.state});
        if let Some(received) = self.received {
            value["received"] = json!(received);
        }
        if let Some(total) = self.total {
            value["total"] = json!(total);
        }
        if let Some(message) = &self.message {
            value["message"] = json!(message);
        }
        value
    }
}

struct ActiveOperation {
    owner: String,
    generation: u64,
    cancelling: Arc<AtomicBool>,
    status: Status,
    cancellable: bool,
}

/// A process-global language-tool store permits only one mutating operation.
/// State is intentionally small and never held while download, extraction,
/// rustup, or deletion work is running.
pub(super) struct Provisioning {
    data_dir: PathBuf,
    active: Mutex<Option<ActiveOperation>>,
    last: Mutex<HashMap<&'static str, Status>>,
    next_generation: AtomicU64,
    changed: AtomicBool,
    stopping: AtomicBool,
}

impl Provisioning {
    pub(super) fn new(data_dir: &Path) -> Arc<Self> {
        Arc::new(Self {
            data_dir: data_dir.to_path_buf(),
            active: Mutex::new(None),
            last: Mutex::new(HashMap::new()),
            next_generation: AtomicU64::new(0),
            changed: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
        })
    }

    /// Returns `None` for all navigation methods outside provisioning, so the
    /// manager retains ownership of the rest of the API surface.
    pub(super) fn dispatch(
        self: &Arc<Self>,
        principal: &str,
        method: &str,
        params: &Value,
    ) -> Result<Option<Value>> {
        let result = match method {
            "editorNavigation.install" => self.install(principal, params)?,
            "editorNavigation.installStatus" => self.status(params)?,
            "editorNavigation.cancelInstall" => self.cancel(principal, params)?,
            "editorNavigation.removeTool" => self.remove(principal, params)?,
            _ => return Ok(None),
        };
        Ok(Some(result))
    }

    pub(super) fn disconnect(&self, principal: &str) {
        if let Ok(active) = self.active.lock() {
            if let Some(operation) = active
                .as_ref()
                .filter(|operation| operation.owner == principal)
            {
                operation.cancelling.store(true, Ordering::SeqCst);
            }
        }
    }

    pub(super) fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        if let Ok(active) = self.active.lock() {
            if let Some(operation) = active.as_ref() {
                operation.cancelling.store(true, Ordering::SeqCst);
            }
        }
    }

    /// Indicates that a completed install/remove changed the fixed store.
    pub(super) fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::SeqCst)
    }

    fn install(self: &Arc<Self>, principal: &str, params: &Value) -> Result<Value> {
        if self.stopping.load(Ordering::SeqCst) {
            return Err(anyhow!("runtime_stopping"));
        }
        let object = exact_object(params, &["tool"], &["tool", "archivePaths"])?;
        let tool = tool(object)?;
        let archives = archive_paths(object, tool)?;
        let generation = self.begin(principal, tool, true, "downloading")?;
        let controller = Arc::clone(self);
        let owner = principal.to_owned();
        if thread::Builder::new()
            .name("navigation-tool-install".into())
            .spawn(move || controller.install_worker(owner, generation, tool, archives))
            .is_err()
        {
            self.clear(generation);
            return Err(anyhow!(
                "navigation_internal: unable to start language-tool installer"
            ));
        }
        self.current_status(public_tool_id(tool))
    }

    fn remove(self: &Arc<Self>, principal: &str, params: &Value) -> Result<Value> {
        if self.stopping.load(Ordering::SeqCst) {
            return Err(anyhow!("runtime_stopping"));
        }
        let object = exact_object(params, &["tool"], &["tool"])?;
        let tool = tool(object)?;
        let generation = self.begin(principal, tool, false, "installing")?;
        let controller = Arc::clone(self);
        let owner = principal.to_owned();
        if thread::Builder::new()
            .name("navigation-tool-remove".into())
            .spawn(move || controller.remove_worker(owner, generation, tool))
            .is_err()
        {
            self.clear(generation);
            return Err(anyhow!(
                "navigation_internal: unable to start language-tool removal"
            ));
        }
        self.current_status(public_tool_id(tool))
    }

    fn status(&self, params: &Value) -> Result<Value> {
        let object = exact_object(params, &["tool"], &["tool"])?;
        self.current_status(public_tool_id(tool(object)?))
    }

    fn cancel(&self, principal: &str, params: &Value) -> Result<Value> {
        let object = exact_object(params, &["tool"], &["tool"])?;
        let requested = tool(object)?;
        let mut active = self
            .active
            .lock()
            .map_err(|_| anyhow!("navigation_internal"))?;
        let Some(operation) = active.as_mut() else {
            return Ok(Status::idle(public_tool_id(requested)).value());
        };
        if operation.status.tool != public_tool_id(requested) {
            return Err(anyhow!("navigation_install_not_active"));
        }
        if operation.owner != principal {
            return Err(anyhow!("navigation_foreign_install"));
        }
        if !operation.cancellable {
            return Err(anyhow!("navigation_install_not_cancellable"));
        }
        operation.cancelling.store(true, Ordering::SeqCst);
        operation.status.state = "cancelled";
        Ok(operation.status.value())
    }

    fn begin(
        &self,
        principal: &str,
        tool: ManagedTool,
        cancellable: bool,
        state: &'static str,
    ) -> Result<u64> {
        let mut active = self
            .active
            .lock()
            .map_err(|_| anyhow!("navigation_internal"))?;
        if active.is_some() {
            return Err(anyhow!(
                "navigation_busy: language-tool operation is already in progress"
            ));
        }
        let generation = self
            .next_generation
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1)
            .max(1);
        *active = Some(ActiveOperation {
            owner: principal.to_owned(),
            generation,
            cancelling: Arc::new(AtomicBool::new(false)),
            status: Status {
                tool: public_tool_id(tool),
                state,
                received: None,
                total: None,
                message: None,
            },
            cancellable,
        });
        Ok(generation)
    }

    fn install_worker(
        self: Arc<Self>,
        _owner: String,
        generation: u64,
        tool: ManagedTool,
        archives: Vec<PathBuf>,
    ) {
        // Prefer the fixed user rustup installation when present.  It adds the
        // official rust-analyzer and rust-src components without downloading or
        // executing anything from the workspace; the managed archive remains
        // the fallback when rustup is absent.
        if tool == ManagedTool::Rust && archives.is_empty() {
            if let Some(spec) = managed::trusted_rustup_command() {
                self.rustup_worker(generation, spec);
                return;
            }
        }
        let cancelled = match self.cancel_flag(generation) {
            Some(value) => value,
            None => return,
        };
        let controller = Arc::clone(&self);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            managed::install(
                &self.data_dir,
                tool,
                &archives,
                &cancelled,
                move |progress| {
                    controller.progress(generation, progress);
                },
            )
        }))
        .unwrap_or_else(|_| {
            Err(anyhow!(
                "navigation_install_failed: installation stopped unexpectedly; try Repair"
            ))
        });
        self.complete(generation, tool, result.map(|_| ()), true, "ready");
    }

    fn rustup_worker(
        self: Arc<Self>,
        generation: u64,
        spec: crate::providers::common::CommandSpec,
    ) {
        let result = (|| -> Result<()> {
            fs::create_dir_all(&self.data_dir)?;
            let cwd = self.data_dir.to_string_lossy().into_owned();
            let (mut child, job) =
                crate::providers::common::spawn_managed_service(&spec, Some(&cwd), &[])
                    .map_err(|error| anyhow!("navigation_install_failed: {error}"))?;
            let stdout = child.stdout.take().ok_or_else(|| {
                anyhow!("navigation_install_failed: rustup stdout is unavailable")
            })?;
            let stderr = child.stderr.take().ok_or_else(|| {
                anyhow!("navigation_install_failed: rustup stderr is unavailable")
            })?;
            let stdout_reader = thread::Builder::new()
                .name("navigation-rustup-stdout".into())
                .spawn(move || drain_stream(stdout, false))
                .map_err(|_| anyhow!("navigation_internal: unable to drain rustup stdout"))?;
            let stderr_reader = thread::Builder::new()
                .name("navigation-rustup-stderr".into())
                .spawn(move || drain_stream(stderr, true))
                .map_err(|_| anyhow!("navigation_internal: unable to drain rustup stderr"))?;
            wait_rustup(&self, generation, &mut child, job)?;
            let _ = stdout_reader.join();
            // Rustup writes normal component progress to stderr; preserve a
            // bounded drain for pipe health but do not expose it on success.
            let _stderr = stderr_reader.join().unwrap_or_default();
            Ok(())
        })();
        self.complete(generation, ManagedTool::Rust, result, true, "ready");
    }

    fn remove_worker(self: Arc<Self>, _owner: String, generation: u64, tool: ManagedTool) {
        let result = match tool {
            ManagedTool::Java => managed::remove(&self.data_dir, ManagedTool::Java)
                .and_then(|_| managed::remove(&self.data_dir, ManagedTool::Jdtls))
                .and_then(|_| managed::remove(&self.data_dir, ManagedTool::Lombok)),
            ManagedTool::Rust => managed::remove(&self.data_dir, ManagedTool::Rust),
            // This controller never accepts component IDs directly.
            ManagedTool::Jdtls | ManagedTool::Lombok => Err(anyhow!("navigation_invalid_params")),
        };
        self.complete(generation, tool, result, true, "idle");
    }

    fn cancel_flag(&self, generation: u64) -> Option<Arc<AtomicBool>> {
        self.active.lock().ok().and_then(|active| {
            active
                .as_ref()
                .filter(|operation| operation.generation == generation)
                .map(|operation| Arc::clone(&operation.cancelling))
        })
    }

    fn clear(&self, generation: u64) {
        if let Ok(mut active) = self.active.lock() {
            if active
                .as_ref()
                .is_some_and(|operation| operation.generation == generation)
            {
                *active = None;
            }
        }
    }

    fn progress(&self, generation: u64, progress: InstallProgress) {
        let Ok(mut active) = self.active.lock() else {
            return;
        };
        let Some(operation) = active
            .as_mut()
            .filter(|operation| operation.generation == generation)
        else {
            return;
        };
        if operation.cancelling.load(Ordering::SeqCst) {
            return;
        }
        operation.status.state = match progress.stage {
            "downloading" => "downloading",
            "extracting" => "installing",
            "complete" => "ready",
            _ => "installing",
        };
        operation.status.received = (progress.stage == "downloading").then_some(progress.completed);
        operation.status.total = (progress.stage == "downloading")
            .then_some(progress.total)
            .flatten();
        operation.status.message = None;
    }

    fn complete(
        &self,
        generation: u64,
        tool: ManagedTool,
        result: Result<()>,
        marks_changed: bool,
        success_state: &'static str,
    ) {
        let Ok(mut active) = self.active.lock() else {
            return;
        };
        let Some(cancelled) = active
            .as_ref()
            .filter(|operation| operation.generation == generation)
            .map(|operation| operation.cancelling.load(Ordering::SeqCst))
        else {
            return;
        };
        let mut status = Status::idle(public_tool_id(tool));
        match result {
            Ok(()) if !cancelled => {
                status.state = success_state;
                if marks_changed {
                    self.changed.store(true, Ordering::SeqCst);
                }
            }
            Ok(()) => status.state = "cancelled",
            Err(_) if cancelled => status.state = "cancelled",
            Err(error) => {
                status.state = "failed";
                status.message = Some(bounded_message(&error.to_string()));
            }
        }
        *active = None;
        drop(active);
        if let Ok(mut last) = self.last.lock() {
            last.insert(public_tool_id(tool), status);
        }
    }

    fn current_status(&self, requested: &'static str) -> Result<Value> {
        let active = self
            .active
            .lock()
            .map_err(|_| anyhow!("navigation_internal"))?;
        if let Some(status) = active
            .as_ref()
            .filter(|operation| operation.status.tool == requested)
            .map(|operation| operation.status.value())
        {
            return Ok(status);
        }
        drop(active);
        Ok(self
            .last
            .lock()
            .map_err(|_| anyhow!("navigation_internal"))?
            .get(requested)
            .map(Status::value)
            .unwrap_or_else(|| Status::idle(requested).value()))
    }
}

fn tool(object: &Map<String, Value>) -> Result<ManagedTool> {
    match object.get("tool").and_then(Value::as_str) {
        Some("rust") => Ok(ManagedTool::Rust),
        Some("java") => Ok(ManagedTool::Java),
        _ => Err(anyhow!(
            "navigation_invalid_params: tool must be rust or java"
        )),
    }
}

fn public_tool_id(tool: ManagedTool) -> &'static str {
    match tool {
        ManagedTool::Rust => "rust",
        ManagedTool::Java | ManagedTool::Jdtls | ManagedTool::Lombok => "java",
    }
}

fn archive_paths(object: &Map<String, Value>, tool: ManagedTool) -> Result<Vec<PathBuf>> {
    let Some(paths) = object.get("archivePaths") else {
        return Ok(Vec::new());
    };
    let paths = paths
        .as_array()
        .ok_or_else(|| anyhow!("navigation_invalid_params: archivePaths must be an array"))?;
    // Java's fixed offline order is JRE, JDT LS, Lombok.  It remains an
    // all-or-nothing verified activation, never a caller-selected executable.
    let expected = if tool == ManagedTool::Rust { 1 } else { 3 };
    if paths.len() != expected || paths.len() > MAX_ARCHIVES {
        return Err(anyhow!(
            "navigation_invalid_params: offline archive count does not match selected tool"
        ));
    }
    paths
        .iter()
        .map(|value| {
            let value = value
                .as_str()
                .filter(|value| !value.is_empty() && value.len() <= MAX_PATH_BYTES)
                .ok_or_else(|| {
                    anyhow!("navigation_invalid_params: archive path must be a bounded string")
                })?;
            let path = PathBuf::from(value);
            if !path.is_absolute() {
                return Err(anyhow!(
                    "navigation_invalid_params: archive path must be absolute"
                ));
            }
            Ok(path)
        })
        .collect()
}

fn exact_object<'a>(
    params: &'a Value,
    required: &[&str],
    allowed: &[&str],
) -> Result<&'a Map<String, Value>> {
    let object = params
        .as_object()
        .ok_or_else(|| anyhow!("navigation_invalid_params: parameters must be an object"))?;
    if required.iter().any(|name| !object.contains_key(*name))
        || object.keys().any(|name| !allowed.contains(&name.as_str()))
    {
        return Err(anyhow!("navigation_invalid_params"));
    }
    Ok(object)
}

fn bounded_message(value: &str) -> String {
    value.chars().take(1_024).collect()
}

fn wait_rustup(
    provisioning: &Provisioning,
    generation: u64,
    child: &mut Child,
    job: crate::job::SessionJob,
) -> Result<()> {
    let deadline = Instant::now() + RUSTUP_TIMEOUT;
    loop {
        if provisioning
            .cancel_flag(generation)
            .map_or(true, |cancelled| cancelled.load(Ordering::SeqCst))
        {
            stop_owned_child(child, job);
            return Err(anyhow!("navigation_install_cancelled"));
        }
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => {
                return Err(anyhow!(
                    "navigation_install_failed: rustup exited with {status}"
                ))
            }
            None if Instant::now() >= deadline => {
                stop_owned_child(child, job);
                return Err(anyhow!("navigation_install_failed: rustup timed out"));
            }
            None => thread::sleep(RUSTUP_POLL),
        }
    }
}

/// Drop only this command's job and then reap its direct child.  The job owns
/// every descendant, so no broad process-name termination is needed.
fn stop_owned_child(child: &mut Child, job: crate::job::SessionJob) {
    drop(job);
    let _ = child.kill();
    let _ = child.wait();
}

fn drain_stream(mut reader: impl Read, capture: bool) -> String {
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 4096];
    while let Ok(read) = reader.read(&mut buffer) {
        if read == 0 {
            break;
        }
        if capture {
            bytes.extend_from_slice(&buffer[..read]);
            if bytes.len() > MAX_RUSTUP_STDERR_BYTES {
                bytes.drain(..bytes.len() - MAX_RUSTUP_STDERR_BYTES);
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_releases_admission_and_keeps_an_actionable_terminal_status() {
        let temp = tempfile::tempdir().unwrap();
        let controller = Provisioning::new(temp.path());
        let generation = controller
            .begin("owner", ManagedTool::Rust, true, "downloading")
            .unwrap();
        controller.complete(
            generation,
            ManagedTool::Rust,
            Err(anyhow!("download failed")),
            true,
            "ready",
        );
        assert_eq!(
            controller.current_status("rust").unwrap()["state"],
            "failed"
        );
        assert!(controller
            .begin("owner", ManagedTool::Rust, true, "downloading")
            .is_ok());
    }

    #[test]
    fn offline_archives_are_exact_count_absolute_and_tool_scoped() {
        let rust = serde_json::json!({"tool":"rust","archivePaths":["C:\\tool.gz"]});
        let java = serde_json::json!({"tool":"java","archivePaths":["C:\\jre.zip", "C:\\jdtls.tar.gz", "C:\\lombok.jar"]});
        assert_eq!(
            archive_paths(rust.as_object().unwrap(), ManagedTool::Rust)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            archive_paths(java.as_object().unwrap(), ManagedTool::Java)
                .unwrap()
                .len(),
            3
        );
        let invalid = serde_json::json!({"tool":"rust","archivePaths":["relative.gz"]});
        assert!(archive_paths(invalid.as_object().unwrap(), ManagedTool::Rust).is_err());
    }

    #[test]
    fn unknown_keys_and_non_product_tools_fail_closed() {
        assert!(exact_object(
            &serde_json::json!({"tool":"rust","extra":true}),
            &["tool"],
            &["tool"]
        )
        .is_err());
        assert!(tool(serde_json::json!({"tool":"jdtls"}).as_object().unwrap()).is_err());
    }

    #[test]
    fn rustup_stderr_drain_is_bounded_while_stdout_is_discarded() {
        let large = vec![b'x'; MAX_RUSTUP_STDERR_BYTES + 128];
        let captured = drain_stream(std::io::Cursor::new(large), true);
        assert_eq!(captured.len(), MAX_RUSTUP_STDERR_BYTES);
        assert!(drain_stream(std::io::Cursor::new(b"ignored"), false).is_empty());
    }
}
