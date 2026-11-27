use super::*;
use std::{
    collections::HashSet,
    fs::File,
    sync::{Arc, Mutex},
    thread,
};

const BROWSER_LIMIT: usize = 916 * 1024;

fn request(value: &Value) -> Result<&str> {
    let row = value.as_object().ok_or("invalid")?;
    if row.len() != 4
        || value["v"] != 1
        || !value["params"].is_object()
        || !matches!(
            value["method"].as_str(),
            Some(
                "browser.attach"
                    | "browser.registerTab"
                    | "browser.unregisterTab"
                    | "browser.detach"
                    | "browser.desktop.dispatch"
                    | "browser.desktop.reply"
                    | "browser.desktop.evalPrepared"
                    | "browser.desktop.evalInvalidated"
            )
        )
    {
        return Err("unsupported");
    }
    value["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256)
        .ok_or("invalid")
}

fn incoming(frame: &Value, pending: &mut HashSet<String>) -> bool {
    let Some(row) = frame.as_object() else {
        return false;
    };
    if row.len() == 2 && frame["params"].is_object() {
        return matches!(
            frame["method"].as_str(),
            Some(
                "browser.execute"
                    | "browser.cancel"
                    | "browser.eval.prepare"
                    | "browser.eval.execute"
            )
        );
    }
    row.len() == 3
        && frame["v"] == 1
        && (row.contains_key("result") ^ row.contains_key("error"))
        && frame["id"].as_str().is_some_and(|id| pending.remove(id))
}

fn open(base: &str, channel: &str) -> Result<File> {
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("{base}-{channel}"))
        .map_err(|_| "runtime_offline")
}

// Each native port owns a fresh process and two authenticated pipe handles.
// Exiting on either EOF closes the other handles even if their reads are blocked.
// The worker reconnects with a new port and drops all grants on disconnect.
#[cfg(windows)]
pub(super) fn run(input: &mut impl Read) -> Result<()> {
    let (base, data) = settings()?;
    let mut control = open(&base, "control")?;
    let key = fs::read_to_string(data.join("runtime.credential")).map_err(|_| "handshake")?;
    let principal = format!("chrome-browser-{}", std::process::id());
    let epoch = authenticate(&mut control, key.trim(), &principal)?;
    rpc(
        &mut control,
        "filter",
        "runtime.events.filter",
        json!({"preset":"none"}),
    )?;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::windows::named_pipe::ClientOptions;
    async fn read(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> Result<Value> {
        let size = stream.read_u32_le().await.map_err(|_| "disconnected")? as usize;
        if size == 0 || size > BROWSER_LIMIT {
            return Err("message_size");
        }
        let mut bytes = vec![0; size];
        stream
            .read_exact(&mut bytes)
            .await
            .map_err(|_| "disconnected")?;
        serde_json::from_slice(&bytes).map_err(|_| "invalid")
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_io()
        .build()
        .map_err(|_| "configuration")?;
    let (mut reader, mut writer) = runtime.block_on(async {
        let mut pipe = ClientOptions::new()
            .open(format!("{base}-browser"))
            .map_err(|_| "runtime_offline")?;
        let auth = auth_request(&read(&mut pipe).await?, key.trim(), &principal)?;
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &auth, false, BROWSER_LIMIT)?;
        pipe.write_all(&bytes).await.map_err(|_| "disconnected")?;
        let reply = read(&mut pipe).await?;
        if verify_auth(
            &reply,
            key.trim(),
            &principal,
            auth["nonce"].as_str().ok_or("handshake")?,
        )? != epoch
        {
            return Err("handshake");
        }
        Ok(tokio::io::split(pipe))
    })?;
    let pending = Arc::new(Mutex::new(HashSet::new()));
    let waiting = Arc::clone(&pending);
    write_frame(
        &mut io::stdout().lock(),
        &json!({"ready":true}),
        true,
        NATIVE_OUT,
    )?;
    thread::spawn(move || {
        while read_frame(&mut control, false, PIPE_MAX).is_ok() {}
        std::process::exit(0);
    });
    runtime.spawn(async move {
        while let Ok(frame) = read(&mut reader).await {
            if !incoming(&frame, &mut waiting.lock().unwrap())
                || write_frame(&mut io::stdout().lock(), &frame, true, NATIVE_OUT).is_err()
            {
                break;
            }
        }
        std::process::exit(0);
    });
    loop {
        let frame = read_frame(input, true, BROWSER_LIMIT)?;
        let id = request(&frame)?;
        {
            let mut waiting = pending.lock().unwrap();
            if waiting.len() >= 64 || !waiting.insert(id.to_owned()) {
                return Err("invalid");
            }
        }
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &frame, false, BROWSER_LIMIT)?;
        runtime
            .block_on(writer.write_all(&bytes))
            .map_err(|_| "disconnected")?;
    }
}

#[cfg(not(windows))]
pub(super) fn run(_: &mut impl Read) -> Result<()> {
    Err("configuration")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_both_directions_and_correlate_replies_once() {
        let mut frame = json!({"v":1,"id":"one","method":"browser.attach","params":{}});
        assert_eq!(request(&frame), Ok("one"));
        frame["method"] = json!("runtime.snapshot");
        assert!(request(&frame).is_err());
        let mut pending = HashSet::from(["one".into()]);
        assert!(!incoming(
            &json!({"method":"runtime.shutdown","params":{}}),
            &mut pending
        ));
        assert!(incoming(
            &json!({"method":"browser.cancel","params":{}}),
            &mut pending
        ));
        let reply = json!({"v":1,"id":"one","result":{}});
        assert!(incoming(&reply, &mut pending));
        assert!(!incoming(&reply, &mut pending));
    }
}
