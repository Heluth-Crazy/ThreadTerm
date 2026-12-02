//! Desktop peer TLS, enrollment and authenticated control/output groups.
use super::{Client, Endpoint, PROTOCOL_VERSION, SUPPORTED_CONTRACTS, read_json, write_json};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use futures::channel::{mpsc, oneshot};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use rustls::{
    ClientConfig, DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{ring, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;
use url::Url;

pub(crate) trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}
pub(crate) type Stream = Box<dyn Duplex>;

pub fn normalize_pin(pin: &str) -> Result<String> {
    let value = pin.replace(':', "");
    ensure!(
        value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit()),
        "Invalid certificate fingerprint"
    );
    Ok(value.to_ascii_uppercase())
}
pub fn check_code(pin: &str) -> Result<String> {
    let pin = normalize_pin(pin)?;
    Ok(format!("{} {} {}", &pin[..4], &pin[4..8], &pin[8..12]))
}
fn valid_relay(text: &str) -> bool {
    text.len() <= 2048
        && Url::parse(text).is_ok_and(|url| url.scheme() == "https" && url.has_host())
}
pub fn endpoint(text: &str) -> Result<Url> {
    let url = Url::parse(text)?;
    ensure!(
        url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && matches!(url.path(), "" | "/"),
        "Invalid computer endpoint"
    );
    match url.scheme() {
        "https" if url.query().is_none() => (),
        "iroh" => {
            let key = url.host_str().unwrap_or_default();
            let fields: Vec<_> = url.query_pairs().collect();
            let relay_ok = match fields.as_slice() {
                [] => true,
                [(key, value)] => key == "relay" && valid_relay(value),
                _ => false,
            };
            ensure!(
                key.len() == 64
                    && key
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
                    && url.port().is_none()
                    && relay_ok,
                "Invalid iroh endpoint"
            );
        }
        _ => bail!("Invalid computer endpoint"),
    }
    Ok(url)
}
fn optional_field<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Iroh {
    endpoint_id: String,
    #[serde(default, deserialize_with = "optional_field")]
    relay_url: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Descriptor {
    v: u8,
    server_url: String,
    pairing_id: String,
    code: String,
    tls_fingerprint: String,
    #[serde(default, deserialize_with = "optional_field")]
    expires_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "optional_field")]
    iroh: Option<Iroh>,
}

impl Descriptor {
    fn parse(text: &str) -> Result<(Self, Url)> {
        ensure!(text.len() <= 16384, "Pairing text too long");
        let url = Url::parse(text.trim()).context("Invalid ThreadTerm pairing text")?;
        let mut fields = url.query_pairs();
        let (key, data) = fields.next().context("Missing pairing data")?;
        ensure!(
            url.scheme() == "threadterm"
                && url.host_str() == Some("pair")
                && url.path().is_empty()
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
                && key == "data"
                && fields.next().is_none(),
            "Invalid ThreadTerm pairing text"
        );
        let d: Self = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(data.as_bytes())?)?;
        ensure!(
            d.pairing_id.len() == 36 && uuid::Uuid::parse_str(&d.pairing_id).is_ok(),
            "Invalid pairing id"
        );
        let code: String = d
            .code
            .chars()
            .filter(|c| *c != '-' && !c.is_whitespace())
            .collect();
        ensure!(
            code.len() == 32 && code.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid pairing code"
        );
        normalize_pin(&d.tls_fingerprint)?;
        ensure!(
            d.expires_at.is_none_or(|t| t > Utc::now()),
            "Pairing offer expired"
        );
        let address = endpoint(&d.server_url)?;
        let address = match (d.v, &d.iroh) {
            (1, None) => address,
            (2, Some(i)) => {
                ensure!(
                    i.endpoint_id.len() == 64
                        && i.endpoint_id
                            .bytes()
                            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
                    "Invalid iroh key"
                );
                let mut url = Url::parse(&format!("iroh://{}", i.endpoint_id))?;
                if let Some(relay) = &i.relay_url {
                    url.query_pairs_mut().append_pair("relay", relay);
                }
                endpoint(url.as_str())?
            }
            _ => bail!("Invalid pairing descriptor version"),
        };
        Ok((d, address))
    }
}

#[derive(Debug)]
struct Pin([u8; 32]);
impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if Sha256::digest(cert.as_ref()).as_slice() != self.0 {
            return Err(rustls::Error::General(
                "pin-mismatch: computer identity changed; pair again".into(),
            ));
        }
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        s: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            m,
            c,
            s,
            &ring::default_provider().signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        s: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            m,
            c,
            s,
            &ring::default_provider().signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

async fn dial(url: &Url, local: &Endpoint) -> Result<Stream> {
    if url.scheme() == "https" {
        let host = url
            .host_str()
            .context("Missing computer address")?
            .trim_matches(['[', ']']);
        return Ok(Box::new(
            tokio::net::TcpStream::connect((host, url.port_or_known_default().unwrap_or(443)))
                .await?,
        ));
    }
    #[cfg(windows)]
    {
        let local = local.clone();
        let admin = tokio::task::spawn_blocking(move || {
            Client::connect(&local, "native-iroh-dial", mpsc::unbounded().0)
        })
        .await??;
        let mut params = json!({"endpointId":url.host_str()});
        if let Some((_, relay)) = url.query_pairs().next() {
            params["relayUrl"] = json!(relay);
        }
        let result = admin.request("device.peer.dial", params).await?;
        let pipe = result["pipe"].as_str().context("Missing dial pipe")?;
        ensure!(
            pipe.starts_with(r"\\.\pipe\threadterm-dial-"),
            "Invalid local dial pipe"
        );
        let mut stream = tokio::net::windows::named_pipe::ClientOptions::new().open(pipe)?;
        stream
            .write_all(
                result["token"]
                    .as_str()
                    .context("Missing dial token")?
                    .as_bytes(),
            )
            .await?;
        Ok(Box::new(stream))
    }
    #[cfg(not(windows))]
    {
        let _ = local;
        bail!("iroh requires the local Windows runtime")
    }
}
async fn pinned(url: &Url, pin: &str, alpn: &[u8], local: &Endpoint) -> Result<Stream> {
    let mut digest = [0; 32];
    hex::decode_to_slice(normalize_pin(pin)?, &mut digest)?;
    let mut config = ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pin(digest)))
        .with_no_client_auth();
    config.alpn_protocols = vec![alpn.to_vec()];
    // The iroh node key is 64 hex digits, longer than a DNS label. The inner TLS
    // connection verifies the pinned leaf and never resolves this SNI through DNS.
    let name = if url.scheme() == "iroh" {
        "localhost"
    } else {
        url.host_str()
            .context("Missing host")?
            .trim_matches(['[', ']'])
    };
    let name = ServerName::try_from(name.to_owned())?;
    timeout(
        Duration::from_secs(if url.scheme() == "iroh" { 30 } else { 10 }),
        async {
            let raw = dial(url, local).await?;
            let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
                .connect(name, raw)
                .await?;
            ensure!(
                tls.get_ref().1.alpn_protocol() == Some(alpn),
                "alpn-mismatch: incompatible computer protocol"
            );
            Ok(Box::new(tls) as Stream)
        },
    )
    .await
    .context("Computer connection timed out")?
}

#[derive(Clone)]
pub struct Profile {
    pub address: String,
    pub pin: String,
    pub local: Endpoint,
    pub credential: Arc<dyn Fn() -> Result<String> + Send + Sync>,
}
#[derive(Clone)]
pub(crate) struct OutputGroup {
    pub profile: Profile,
    pub id: String,
    pub epoch: String,
}
impl Profile {
    pub(crate) async fn authenticate(
        &self,
        channel: &str,
        id: &str,
        epoch: Option<&str>,
    ) -> Result<(Stream, String, String)> {
        let mut stream = pinned(
            &endpoint(&self.address)?,
            &self.pin,
            b"threadterm-peer/1",
            &self.local,
        )
        .await?;
        timeout(Duration::from_secs(10), async {
            let challenge = read_json(&mut stream).await?;
            let contract = challenge["contract"]
                .as_u64()
                .context("Missing peer contract")?;
            ensure!(challenge["kind"] == "challenge", "Missing peer challenge");
            ensure!(
                challenge["protocol"] == PROTOCOL_VERSION
                    && SUPPORTED_CONTRACTS
                        .iter()
                        .any(|v| u64::from(*v) == contract),
                "Incompatible computer contract {contract}"
            );
            let nonce = challenge["nonce"].as_str().context("Missing nonce")?;
            let credential = (self.credential)()?;
            let auth = json!({
                "kind": "auth", "protocol": PROTOCOL_VERSION, "contract": contract,
                "nonce": nonce, "channel": channel, "clientId": id,
                "epoch": epoch, "credential": credential
            });
            write_json(&mut stream, &auth).await?;
            let reply = read_json(&mut stream).await?;
            let principal = reply["principal"]
                .as_str()
                .context("Computer authentication refused")?;
            let received = reply["epoch"].as_str().context("Missing peer epoch")?;
            ensure!(
                reply["kind"] == "authenticated"
                    && reply["protocol"] == PROTOCOL_VERSION
                    && reply["contract"] == contract
                    && principal.ends_with(&format!(":{id}"))
                    && epoch.is_none_or(|e| e == received),
                "Invalid peer authentication"
            );
            Ok((stream, received.to_owned(), principal.to_owned()))
        })
        .await
        .context("Computer authentication timed out")?
    }
}

pub struct Enrollment {
    pub endpoint: String,
    pub pin: String,
    pub token: String,
}
type Confirm = (String, oneshot::Sender<Result<Enrollment>>);
pub struct Checked {
    pub address: String,
    pub code: String,
    confirm: oneshot::Sender<Confirm>,
}
impl Checked {
    pub fn validate_text(text: &str) -> Result<()> {
        Descriptor::parse(text).map(|_| ())
    }

    /// Keep the checked socket on its I/O runtime. Dropping this handle cancels the offer.
    pub async fn prepare(text: String, local: Endpoint) -> Result<Self> {
        let (d, url) = Descriptor::parse(&text)?;
        let (ready, rx) = oneshot::channel();
        std::thread::Builder::new()
            .name("native-pair".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = ready.send(Err(e.into()));
                        return;
                    }
                };
                rt.block_on(async move {
                    let stream = match pinned(&url, &d.tls_fingerprint, b"http/1.1", &local).await {
                        Ok(s) => s,
                        Err(e) => {
                            let _ = ready.send(Err(e));
                            return Ok(());
                        }
                    };
                    let (confirm, wait) = oneshot::channel::<Confirm>();
                    let code = check_code(&d.tls_fingerprint)?;
                    if ready
                        .send(Ok(Self {
                            address: url.to_string(),
                            code,
                            confirm,
                        }))
                        .is_ok()
                        && let Ok(Ok((name, reply))) = timeout(Duration::from_secs(60), wait).await
                    {
                        let result = timeout(Duration::from_secs(10), pair(stream, &d, &name))
                            .await
                            .context("Pairing timed out")
                            .and_then(|r| r)
                            .map(|token| Enrollment {
                                endpoint: url.to_string(),
                                pin: d.tls_fingerprint,
                                token,
                            });
                        let _ = reply.send(result);
                    }
                    Ok::<(), anyhow::Error>(())
                })
                .ok();
            })?;
        rx.await.context("Pairing cancelled")?
    }
    pub async fn confirm(self, name: String) -> Result<Enrollment> {
        let (tx, rx) = oneshot::channel();
        self.confirm
            .send((name, tx))
            .map_err(|_| anyhow!("Pairing check expired. Check the offer again."))?;
        rx.await.context("Pairing cancelled")?
    }
}
async fn pair(stream: Stream, d: &Descriptor, name: &str) -> Result<String> {
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(stream)).await?;
    tokio::spawn(connection);
    let body =
        serde_json::to_vec(&json!({"pairingId":d.pairing_id,"code":d.code,"deviceName":name}))?;
    let host = endpoint(&d.server_url)?;
    let request = hyper::Request::post("/v1/pair")
        .header("Host", host.authority())
        .header("Content-Type", "application/json")
        .header("Connection", "close")
        .body(Full::new(Bytes::from(body)))?;
    let reply = sender.send_request(request).await?;
    ensure!(
        reply.status() == 200,
        "Pairing refused. The offer may have expired or been used."
    );
    let bytes = Limited::new(reply.into_body(), 65536)
        .collect()
        .await
        .map_err(|_| anyhow!("Invalid pairing response"))?
        .to_bytes();
    let value: Value = serde_json::from_slice(&bytes)?;
    ensure!(
        value["device"]["profile"] == "desktop",
        "Invalid pairing profile"
    );
    Ok(value["token"]
        .as_str()
        .filter(|s| s.len() >= 32)
        .context("Missing computer credential")?
        .to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_text_validation_rejects_empty_and_invalid_text_without_connecting() {
        assert!(Checked::validate_text("").is_err());
        assert!(Checked::validate_text("not pairing text").is_err());
        assert!(Checked::validate_text("threadterm://pair?data=AA").is_err());
        let descriptor = json!({"v":1,"serverUrl":"https://localhost:42","pairingId":"24837155-fa99-45a5-8f4e-281932cbcc39","code":"ab".repeat(16),"tlsFingerprint":"ef".repeat(32)});
        assert!(Checked::validate_text(&offer(&descriptor)).is_ok());
    }

    fn offer(d: &Value) -> String {
        format!(
            "threadterm://pair?data={}",
            URL_SAFE_NO_PAD.encode(d.to_string())
        )
    }
    #[test]
    fn fingerprints_and_endpoints() {
        let pin = "ab:cd:ef:01:23:45:".to_owned() + &"aa".repeat(26);
        assert_eq!(check_code(&pin).unwrap(), "ABCD EF01 2345");
        assert!(normalize_pin("1234").is_err());
        assert!(endpoint("https://[::1]:4387").is_ok());
        for bad in [
            "http://host",
            "https://u@host",
            "https://host/path",
            "https://host?x",
            "iroh://bad",
        ] {
            assert!(endpoint(bad).is_err());
        }
        let key = "a".repeat(64);
        endpoint(&format!("iroh://{key}?relay=https%3A%2F%2Frelay.example")).unwrap();
        assert!(endpoint(&format!("iroh://{key}?relay=http://bad")).is_err());
    }
    #[test]
    fn peer_verifier_rejects_changed_leaf() {
        let cert = CertificateDer::from(b"test leaf".as_slice());
        let pin = Pin(Sha256::digest(cert.as_ref()).into());
        let name = ServerName::try_from("localhost").unwrap();
        assert!(
            pin.verify_server_cert(&cert, &[], &name, &[], UnixTime::now())
                .is_ok()
        );
        let changed = CertificateDer::from(b"changed leaf".as_slice());
        assert!(
            pin.verify_server_cert(&changed, &[], &name, &[], UnixTime::now())
                .unwrap_err()
                .to_string()
                .contains("pin-mismatch")
        );
    }
    #[test]
    fn descriptor_versions_and_expiry() {
        let mut d = json!({"v":1,"serverUrl":"https://localhost:42","pairingId":"24837155-fa99-45a5-8f4e-281932cbcc39","code":"ab".repeat(16),"tlsFingerprint":"ef".repeat(32)});
        assert_eq!(Descriptor::parse(&offer(&d)).unwrap().1.scheme(), "https");
        assert!(Descriptor::parse(&(offer(&d) + "&data=AA")).is_err());
        d["iroh"] = Value::Null;
        assert!(Descriptor::parse(&offer(&d)).is_err());
        d.as_object_mut().unwrap().remove("iroh");
        d["v"] = json!(2);
        assert!(Descriptor::parse(&offer(&d)).is_err());
        d["iroh"] = json!({"endpointId":"a".repeat(64)});
        assert_eq!(Descriptor::parse(&offer(&d)).unwrap().1.scheme(), "iroh");
        d["expiresAt"] = json!("2000-01-01T00:00:00Z");
        assert!(Descriptor::parse(&offer(&d)).is_err());
    }
}
