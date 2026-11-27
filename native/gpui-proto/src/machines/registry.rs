use crate::store::operation_id;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use threadterm_client::{
    Endpoint,
    peer::{Enrollment, Profile, endpoint, normalize_pin},
};

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub color: String,
    pub endpoint: String,
    pub pin: String,
    encrypted_credential: String,
}
pub fn validate_label(name: &str, color: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty()
            && name.encode_utf16().count() <= 80
            && !name.chars().any(char::is_control),
        "Choose a computer name (1–80 characters)"
    );
    ensure!(
        color.len() == 7
            && color.starts_with('#')
            && color[1..].bytes().all(|b| b.is_ascii_hexdigit()),
        "Choose a color in #RRGGBB format"
    );
    Ok(())
}
impl Machine {
    pub fn profile(&self, local: Endpoint) -> Profile {
        let encrypted = self.encrypted_credential.clone();
        Profile {
            address: self.endpoint.clone(),
            pin: self.pin.clone(),
            local,
            credential: Arc::new(move || {
                String::from_utf8(crypt(&STANDARD.decode(&encrypted)?, false)?)
                    .context("Invalid stored credential")
            }),
        }
    }
    pub fn tint(&self) -> gpui_kit::Hsla {
        gpui_kit::rgb(u32::from_str_radix(&self.color[1..], 16).unwrap_or(0x3fb8a6)).into()
    }
}

#[cfg(windows)]
fn crypt(bytes: &[u8], protect: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into()?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // DPAPI allocates output for the current user. Copy it before releasing the allocation.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error()).context("Windows credential storage");
        }
        let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}
#[cfg(not(windows))]
fn crypt(_: &[u8], _: bool) -> Result<Vec<u8>> {
    anyhow::bail!("Computer credentials require Windows DPAPI")
}

pub struct Registry {
    path: PathBuf,
    pub entries: Vec<Machine>,
}
impl Registry {
    pub fn open() -> Result<Self> {
        let root = std::env::var_os("THREADTERM_NATIVE_DATA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("ThreadTermNative"))
            })
            .context("Native data folder unavailable")?;
        Self::load(root.join("machines.json"))
    }
    pub fn check_encryption(&self) -> Result<()> {
        crypt(b"ThreadTerm native enrollment", true).map(|_| ())
    }
    fn read(path: &Path) -> Result<Vec<Machine>> {
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut rows: Vec<Machine> = serde_json::from_slice(&bytes)?;
        let mut ids = HashSet::new();
        for row in &mut rows {
            validate_label(&row.name, &row.color)?;
            ensure!(
                uuid::Uuid::parse_str(&row.id).is_ok()
                    && ids.insert(row.id.clone())
                    && !STANDARD.decode(&row.encrypted_credential)?.is_empty(),
                "Invalid computer registry"
            );
            endpoint(&row.endpoint)?;
            row.pin = normalize_pin(&row.pin)?;
        }
        Ok(rows)
    }
    fn load(path: PathBuf) -> Result<Self> {
        let entries = match Self::read(&path) {
            Ok(entries) => entries,
            Err(e) => {
                fs::rename(
                    &path,
                    path.with_extension(format!("invalid-{}.json", operation_id())),
                )
                .context("Preserving unreadable registry")?;
                eprintln!("Preserved unreadable computer registry: {e}");
                Vec::new()
            }
        };
        Ok(Self { path, entries })
    }
    fn change<T>(&mut self, update: impl FnOnce(&mut Vec<Machine>) -> T) -> Result<T> {
        let parent = self.path.parent().context("Invalid registry path")?;
        fs::create_dir_all(parent)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(parent.join("machines.lock"))?;
        lock.lock()?;
        let mut next = Self::read(&self.path)?;
        let result = update(&mut next);
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(file.as_file_mut(), &next)?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(&self.path)?;
        self.entries = next;
        Ok(result)
    }
    pub fn add(
        &mut self,
        name: String,
        color: String,
        enrollment: Enrollment,
        changed: &HashSet<String>,
    ) -> Result<Option<String>> {
        validate_label(&name, &color)?;
        let url = endpoint(&enrollment.endpoint)?;
        let machine = Machine {
            id: operation_id(),
            name: name.trim().into(),
            color,
            endpoint: url.to_string(),
            pin: normalize_pin(&enrollment.pin)?,
            encrypted_credential: STANDARD.encode(crypt(enrollment.token.as_bytes(), true)?),
        };
        self.change(|entries| {
            if let Some(old) = entries.iter_mut().find(|m| {
                changed.contains(&m.id)
                    && endpoint(&m.endpoint).is_ok_and(|u| {
                        u == url
                            || (url.scheme() == "iroh"
                                && u.scheme() == "iroh"
                                && u.host() == url.host())
                    })
            }) {
                old.endpoint = machine.endpoint;
                old.pin = machine.pin;
                old.encrypted_credential = machine.encrypted_credential;
                Some(old.id.clone())
            } else {
                entries.push(machine);
                None
            }
        })
    }
    pub fn remove(&mut self, id: &str) -> Result<()> {
        self.change(|rows| rows.retain(|r| r.id != id))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_file_preserved_and_labels_checked() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("machines.json");
        fs::write(&path, "broken").unwrap();
        assert!(Registry::load(path.clone()).unwrap().entries.is_empty());
        assert!(!path.exists());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        assert!(validate_label("  ", "#123456").is_err());
        assert!(validate_label("PC", "#12345x").is_err());
    }
    #[cfg(windows)]
    #[test]
    fn repair_keeps_label_and_id_when_relay_changes() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Registry::load(dir.path().join("machines.json")).unwrap();
        let enroll = |relay, pin: &str| Enrollment {
            endpoint: format!("iroh://{}?relay=https://{relay}.example", "a".repeat(64)),
            pin: pin.repeat(32),
            token: "isolated-test-token".into(),
        };
        registry
            .add(
                "Office".into(),
                "#123456".into(),
                enroll("one", "11"),
                &HashSet::new(),
            )
            .unwrap();
        let id = registry.entries[0].id.clone();
        let replaced = registry
            .add(
                "New".into(),
                "#abcdef".into(),
                enroll("two", "22"),
                &HashSet::from([id.clone()]),
            )
            .unwrap();
        assert_eq!(replaced, Some(id));
        assert_eq!(registry.entries.len(), 1);
        let machine = &registry.entries[0];
        assert_eq!((&*machine.name, &*machine.color), ("Office", "#123456"));
        assert_eq!(machine.pin, "22".repeat(32));
    }
    #[cfg(windows)]
    #[test]
    fn dpapi_round_trip_and_removal() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("machines.json");
        let token = "test credential never stored in plaintext";
        let mut db = Registry::load(path.clone()).unwrap();
        db.add(
            "Office".into(),
            "#aabbcc".into(),
            Enrollment {
                endpoint: "https://localhost:42".into(),
                pin: "ab".repeat(32),
                token: token.into(),
            },
            &HashSet::new(),
        )
        .unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains(token));
        let mut db = Registry::load(path.clone()).unwrap();
        let row = db.entries[0].clone();
        assert_eq!(
            crypt(&STANDARD.decode(row.encrypted_credential).unwrap(), false).unwrap(),
            token.as_bytes()
        );
        db.remove(&row.id).unwrap();
        assert!(Registry::read(&path).unwrap().is_empty());
    }
}
