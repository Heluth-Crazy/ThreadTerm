//! Private browser host connection. Its principal belongs to the local control
//! client, but execution and desktop acknowledgements have their own pipe.

use super::{Client, ConnectionEvents, Endpoint, RequestError, open_and_authenticate};
use anyhow::{Result, bail};
use futures::channel::mpsc::UnboundedSender;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::future::Future;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

impl Endpoint {
    pub fn browser_pipe(&self) -> String {
        format!("{}-browser", self.pipe_base)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Fence {
    pub operation_id: String,
    pub runtime_epoch: String,
    pub worker_generation: String,
    pub attachment_id: String,
    pub attachment_generation: u64,
    pub view_generation: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Registration {
    pub tab_id: String,
    pub source_tab_id: String,
    pub attachment_id: String,
    pub attachment_generation: u64,
    pub runtime_epoch: String,
    pub view_generation: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Execute {
    #[serde(flatten)]
    pub fence: Fence,
    pub caller_session_id: String,
    pub deadline_unix_ms: u64,
    pub tool: String,
    pub arguments: Value,
    pub targets: Vec<Registration>,
}

#[derive(Debug)]
pub enum Incoming {
    Execute(Execute),
    Cancel(Fence),
    Closed(String),
}

impl Incoming {
    pub(super) fn notification(value: Value) -> Result<Self> {
        let mut value = value;
        match value["method"].as_str() {
            Some("browser.execute") => Ok(Self::Execute(serde_json::from_value(
                value["params"].take(),
            )?)),
            Some("browser.cancel") => Ok(Self::Cancel(serde_json::from_value(
                value["params"].take(),
            )?)),
            _ => bail!("unexpected private browser notification"),
        }
    }
}

pub enum Method {
    Attach,
    RegisterTab,
    UnregisterTab,
    Detach,
    Dispatch,
    Reply,
}

impl Method {
    fn name(self) -> &'static str {
        match self {
            Self::Attach => "browser.attach",
            Self::RegisterTab => "browser.registerTab",
            Self::UnregisterTab => "browser.unregisterTab",
            Self::Detach => "browser.detach",
            Self::Dispatch => "browser.desktop.dispatch",
            Self::Reply => "browser.desktop.reply",
        }
    }
}

#[derive(Clone)]
pub struct BrowserClient {
    pipe: Client,
    control_alive: Arc<AtomicBool>,
}

impl BrowserClient {
    /// Run on a background executor. The control connection must remain live
    /// and the browser handshake must return its exact runtime epoch.
    pub fn connect(
        endpoint: &Endpoint,
        control: &Client,
        events: UnboundedSender<Incoming>,
    ) -> Result<Self> {
        if control.peer_output.is_some() || !control.is_connected() {
            bail!("local runtime control connection unavailable");
        }
        let pipe = endpoint.browser_pipe();
        let credential = endpoint.credential()?;
        let principal = control.principal.clone();
        let control_epoch = control.epoch.clone();
        let pipe = Client::start(
            "threadterm-browser",
            ConnectionEvents::Browser(events),
            move |_| async move {
                let (stream, epoch) = open_and_authenticate(&pipe, &credential, &principal).await?;
                if epoch != control_epoch {
                    bail!("runtime epoch changed during browser handshake");
                }
                Ok((
                    Box::new(stream) as super::peer::Stream,
                    epoch,
                    principal,
                    None,
                ))
            },
        )?;
        if !control.is_connected() {
            bail!("runtime control connection closed during browser handshake");
        }
        Ok(Self {
            pipe,
            control_alive: control.alive.clone(),
        })
    }

    pub fn is_connected(&self) -> bool {
        self.control_alive.load(Ordering::Acquire) && self.pipe.is_connected()
    }

    pub fn connection_fence(&self) -> impl Fn() -> bool + Send + Sync + 'static {
        let control = self.control_alive.clone();
        let browser = self.pipe.alive.clone();
        move || control.load(Ordering::Acquire) && browser.load(Ordering::Acquire)
    }

    pub fn request(
        &self,
        method: Method,
        params: Value,
    ) -> impl Future<Output = Result<Value, RequestError>> + Send + 'static {
        self.pipe.request(method.name(), params)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn browser_notifications_use_the_private_envelope() {
        let params = json!({
            "operationId": "epoch:1", "runtimeEpoch": "epoch", "workerGeneration": "worker",
            "attachmentId": "attachment", "attachmentGeneration": 4, "viewGeneration": 5,
            "callerSessionId": "chat", "deadlineUnixMs": 42, "tool": "browser_snapshot",
            "arguments": {}, "targets": []
        });
        let execute =
            Incoming::notification(json!({"method":"browser.execute","params":params})).unwrap();
        let Incoming::Execute(execute) = execute else {
            panic!("expected execute")
        };
        assert_eq!(execute.fence.view_generation, 5);
        assert_eq!(execute.caller_session_id, "chat");
        let cancel =
            Incoming::notification(json!({"method":"browser.cancel","params":params})).unwrap();
        assert!(matches!(cancel, Incoming::Cancel(fence) if fence == execute.fence));
        assert!(
            Incoming::notification(json!({"method":"browser.eval.execute","params":params}))
                .is_err()
        );
        assert!(
            Incoming::notification(json!({"event":"browser.execute","params":params})).is_err()
        );
    }
}
