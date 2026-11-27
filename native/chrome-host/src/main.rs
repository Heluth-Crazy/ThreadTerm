mod relay;
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::PathBuf,
};

type Result<T> = std::result::Result<T, &'static str>;
const NATIVE_IN: usize = 1100 * 1024;
const NATIVE_OUT: usize = 1024 * 1024;
const PIPE_MAX: usize = 8 * 1024 * 1024;

fn read_frame(stream: &mut impl Read, native: bool, limit: usize) -> Result<Value> {
    let mut header = [0; 4];
    stream.read_exact(&mut header).map_err(|_| "disconnected")?;
    let length = if native {
        u32::from_ne_bytes(header)
    } else {
        u32::from_le_bytes(header)
    } as usize;
    if length == 0 || length > limit {
        return Err("message_size");
    }
    let mut data = vec![0; length];
    stream.read_exact(&mut data).map_err(|_| "disconnected")?;
    serde_json::from_slice(&data).map_err(|_| "invalid")
}

fn write_frame(stream: &mut impl Write, value: &Value, native: bool, limit: usize) -> Result<()> {
    let data = serde_json::to_vec(value).map_err(|_| "invalid")?;
    if data.len() > limit {
        return Err("message_size");
    }
    let size = data.len() as u32;
    let header = if native {
        size.to_ne_bytes()
    } else {
        size.to_le_bytes()
    };
    stream
        .write_all(&header)
        .and_then(|_| stream.write_all(&data))
        .and_then(|_| stream.flush())
        .map_err(|_| "disconnected")
}

fn mac(key: &str, message: &str) -> Hmac<Sha256> {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("HMAC accepts any key size");
    mac.update(message.as_bytes());
    mac
}

fn contract() -> Value {
    serde_json::from_str::<Value>(include_str!("../../../protocol/contract.json"))
        .expect("protocol contract")["contract"]
        .clone()
}

fn authenticate(stream: &mut (impl Read + Write), key: &str, client: &str) -> Result<String> {
    let challenge = read_frame(stream, false, PIPE_MAX).map_err(|_| "handshake")?;
    let auth = auth_request(&challenge, key, client)?;
    write_frame(stream, &auth, false, PIPE_MAX)?;
    let reply = read_frame(stream, false, PIPE_MAX).map_err(|_| "handshake")?;
    verify_auth(
        &reply,
        key,
        client,
        auth["nonce"].as_str().ok_or("handshake")?,
    )
}

fn auth_request(challenge: &Value, key: &str, client: &str) -> Result<Value> {
    if challenge["kind"] != "challenge" || challenge["protocol"] != 1 {
        return Err("handshake");
    }
    if challenge["contract"] != contract() {
        return Err("contract");
    }
    let nonce = challenge["nonce"]
        .as_str()
        .filter(|nonce| !nonce.is_empty() && nonce.len() <= 512)
        .ok_or("handshake")?;
    let proof = hex::encode(
        mac(key, &format!("1:{client}:{nonce}"))
            .finalize()
            .into_bytes(),
    );
    Ok(
        json!({"kind":"auth","protocol":1,"contract":contract(),"nonce":nonce,"clientId":client,"hmac":proof}),
    )
}

fn verify_auth(reply: &Value, key: &str, client: &str, nonce: &str) -> Result<String> {
    let proof = hex::decode(reply["hmac"].as_str().ok_or("handshake")?).map_err(|_| "handshake")?;
    if reply["kind"] != "authenticated"
        || reply["principal"] != client
        || reply["contract"] != contract()
    {
        return Err("handshake");
    }
    mac(key, &format!("server:1:{client}:{nonce}"))
        .verify_slice(&proof)
        .map_err(|_| "handshake")?;
    reply["epoch"]
        .as_str()
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .ok_or("handshake")
}

fn rpc(stream: &mut (impl Read + Write), id: &str, method: &str, params: Value) -> Result<Value> {
    write_frame(
        stream,
        &json!({"v":1,"id":id,"method":method,"params":params}),
        false,
        PIPE_MAX,
    )?;
    loop {
        let reply = read_frame(stream, false, PIPE_MAX)?;
        if reply["id"] != id {
            continue;
        }
        if let Some(error) = reply.get("error") {
            return Err(
                if ["code", "message"].iter().any(|key| {
                    error[key]
                        .as_str()
                        .unwrap_or("")
                        .contains("session_not_found")
                }) {
                    "session_gone"
                } else {
                    "rejected"
                },
            );
        }
        return reply.get("result").cloned().ok_or("invalid");
    }
}

fn default_pipe() -> Result<String> {
    let system = PathBuf::from(env::var_os("SystemRoot").ok_or("configuration")?)
        .join("System32/whoami.exe");
    let mut command = std::process::Command::new(system);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .map_err(|_| "configuration")?;
    let csv = String::from_utf8_lossy(&output.stdout);
    let sid = csv
        .trim()
        .rsplit(',')
        .next()
        .unwrap_or("")
        .trim_matches('"');
    if !output.status.success()
        || !sid.starts_with("S-1-")
        || !sid[2..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'-')
    {
        return Err("configuration");
    }
    Ok(format!(
        r"\\.\pipe\threadterm-v3-{}",
        &hex::encode(Sha256::digest(sid.as_bytes()))[..16]
    ))
}

fn settings() -> Result<(String, PathBuf)> {
    let path = env::current_exe()
        .map_err(|_| "configuration")?
        .with_file_name("host-config.json");
    let config: Value = match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "configuration")?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Value::Null,
        Err(_) => return Err("configuration"),
    };
    if !config.is_null() && !(config["pipeBase"].is_string() && config["dataDir"].is_string()) {
        return Err("configuration");
    }
    let pipe = env::var("THREADTERM_V3_PIPE")
        .ok()
        .or_else(|| config["pipeBase"].as_str().map(str::to_owned))
        .map(Ok)
        .unwrap_or_else(default_pipe)?;
    let data = env::var_os("THREADTERM_V3_DATA")
        .map(PathBuf::from)
        .or_else(|| config["dataDir"].as_str().map(PathBuf::from))
        .or_else(|| {
            env::var_os("LOCALAPPDATA").map(|path| PathBuf::from(path).join("ThreadTermV3"))
        })
        .ok_or("configuration")?;
    if !pipe.starts_with(r"\\.\pipe\") || !data.is_absolute() {
        return Err("configuration");
    }
    Ok((pipe, data))
}

fn command(message: &Value) -> Result<&str> {
    match message["command"].as_str() {
        Some(name @ ("status" | "listSessions" | "shareTargets" | "addComment")) => Ok(name),
        _ => Err("unsupported"),
    }
}

fn handle(message: Value) -> Result<Value> {
    let name = command(&message)?;
    let (pipe, data) = settings()?;
    let mut stream = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("{pipe}-control"))
        .map_err(|_| "runtime_offline")?;
    let key = fs::read_to_string(data.join("runtime.credential")).map_err(|_| "handshake")?;
    authenticate(
        &mut stream,
        key.trim(),
        &format!("chrome-{}", std::process::id()),
    )?;
    rpc(
        &mut stream,
        "filter",
        "runtime.events.filter",
        json!({"preset":"none"}),
    )?;
    match name {
        "status" => Ok(json!({"ready":true})),
        "shareTargets" => {
            let snapshot = rpc(&mut stream, "targets", "runtime.snapshot", json!({}))?;
            let workspaces = snapshot["workspaces"].as_array().ok_or("invalid")?.iter()
                .filter(|w| w["projectId"].is_string())
                .map(|w| {
                    let project = snapshot["projects"].as_array().and_then(|rows| rows.iter().find(|p| p["id"] == w["projectId"]));
                    json!({"id":w["id"], "name":w["name"], "revision":w["revision"], "projectId":w["projectId"],
                        "project":project.map(|p| &p["name"]), "projectRoot":project.map(|p| &p["path"]), "root":w["worktreePath"].as_str().or_else(|| project.and_then(|p| p["path"].as_str()))})
                }).collect::<Vec<_>>();
            let sessions = snapshot["sessions"].as_array().ok_or("invalid")?.iter()
                .filter(|s| s["mode"] == "chat" && s["readOnly"] != true && s["delegation"].is_null()
                    && s["codeReview"].is_null() && !matches!(s["provider"].as_str(), Some("opencode" | "pi"))
                    && (s["status"] != "exited" || s["released"] == true))
                .map(|s| json!({"id":s["id"], "title":s["title"], "projectId":s["projectId"], "root":s["worktreePath"]})).collect::<Vec<_>>();
            Ok(json!({"workspaces":workspaces,"sessions":sessions}))
        }
        "listSessions" => {
            let snapshot = rpc(&mut stream, "list", "runtime.snapshot", json!({}))?;
            let mut sessions = snapshot["sessions"].as_array().ok_or("invalid")?.iter()
                // As `ChatView.tsx::isEnded`: an exited chat that was only released can still be continued.
                .filter(|s|s["mode"]=="chat" && s["readOnly"]!=true && (s["status"]!="exited" || s["released"]==true))
                .map(|s|json!({"id":s["id"],"title":s["title"].as_str().unwrap_or("").chars().take(200).collect::<String>(),"updatedAt":s["updatedAt"]})).collect::<Vec<_>>();
            sessions.sort_by(|left, right| {
                right["updatedAt"].as_str().cmp(&left["updatedAt"].as_str())
            });
            Ok(json!({"sessions":sessions}))
        }
        "addComment" => rpc(
            &mut stream,
            "add",
            "pageComments.add",
            json!({"sessionId":message["sessionId"],"id":message["id"],"body":message["body"],"pick":message["pick"],"png":message["png"]}),
        ),
        _ => Err("unsupported"),
    }
}

fn main() {
    let mut input = io::stdin().lock();
    let response = match read_frame(&mut input, true, NATIVE_IN).and_then(|message| {
        if message == json!({"command":"connectBrowser"}) {
            relay::run(&mut input).map(|_| Value::Null)
        } else {
            handle(message)
        }
    }) {
        Ok(result) => json!({"ok":true,"result":result}),
        Err(code) => json!({"ok":false,"code":code}),
    };
    let mut out = io::stdout().lock();
    if write_frame(&mut out, &response, true, NATIVE_OUT) == Err("message_size") {
        let _ = write_frame(
            &mut out,
            &json!({"ok":false,"code":"message_size"}),
            true,
            NATIVE_OUT,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    #[derive(Default)]
    struct Duplex {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }
    impl Read for Duplex {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.input.read(buffer)
        }
    }
    impl Write for Duplex {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            self.output.write(buffer)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn framed_json_is_bounded_and_allowlisted() {
        let value = json!({"command":"status","label":"中文"});
        let mut wire = Vec::new();
        write_frame(&mut wire, &value, true, 1024).unwrap();
        assert_eq!(read_frame(&mut &wire[..], true, 1024).unwrap(), value);
        assert!(read_frame(&mut &wire[..], true, 3).is_err());
        assert!(read_frame(&mut &wire[..5], true, 1024).is_err());
        assert!(command(&json!({"command":"runtime.shutdown"})).is_err());
        assert!(command(&value).is_ok());
    }
    #[test]
    fn verifies_both_proofs_and_contract() {
        for (version, proof, expected) in [
            (
                contract(),
                hex::encode(mac("key", "server:1:client:nonce").finalize().into_bytes()),
                Ok(String::from("epoch")),
            ),
            (contract(), "00".repeat(32), Err("handshake")),
            (json!(0), String::new(), Err("contract")),
        ] {
            let mut bytes = Vec::new();
            write_frame(
                &mut bytes,
                &json!({"kind":"challenge","protocol":1,"contract":version,"nonce":"nonce"}),
                false,
                PIPE_MAX,
            )
            .unwrap();
            write_frame(
                &mut bytes,
                &json!({"kind":"authenticated","principal":"client","hmac":proof,"epoch":"epoch","contract":contract()}),
                false,
                PIPE_MAX,
            )
            .unwrap();
            let mut stream = Duplex {
                input: Cursor::new(bytes),
                ..Default::default()
            };
            assert_eq!(authenticate(&mut stream, "key", "client"), expected);
            if expected.is_ok() {
                let auth = read_frame(&mut &stream.output[..], false, PIPE_MAX).unwrap();
                assert_eq!(
                    auth["hmac"],
                    hex::encode(mac("key", "1:client:nonce").finalize().into_bytes())
                );
            }
        }
    }
}
