//! Per-computer preferences for the native window and its Windows login shortcut.
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path};

const FILE_NAME: &str = "desktop-behavior.json";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Preferences {
    pub start_in_tray: bool,
    pub close_to_tray: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            start_in_tray: false,
            close_to_tray: true,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Preference {
    StartInTray,
    CloseToTray,
}

impl Preferences {
    pub(crate) fn load(root: Option<&Path>) -> Self {
        root.and_then(|root| fs::read(root.join(FILE_NAME)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub(crate) fn update(root: &Path, field: Preference, value: bool) -> anyhow::Result<Self> {
        fs::create_dir_all(root)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("desktop-behavior.lock"))?;
        lock.lock()?;
        let mut settings = match fs::read(root.join(FILE_NAME)) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(err) => return Err(err.into()),
        };
        match field {
            Preference::StartInTray => settings.start_in_tray = value,
            Preference::CloseToTray => settings.close_to_tray = value,
        }
        let mut file = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer(file.as_file_mut(), &settings)?;
        file.flush()?;
        file.persist(root.join(FILE_NAME))?;
        Ok(settings)
    }
}

#[cfg(windows)]
mod windows_login {
    use std::{
        fs,
        os::windows::ffi::{OsStrExt, OsStringExt},
        path::{Path, PathBuf},
    };
    use windows::{
        Win32::{
            Foundation::RPC_E_CHANGED_MODE,
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize, IPersistFile,
            },
            UI::Shell::{
                FOLDERID_Startup, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink,
            },
        },
        core::{Interface, PCWSTR, w},
    };

    fn shortcut_path() -> anyhow::Result<PathBuf> {
        // Windows can redirect the current user's Startup folder.
        let value = unsafe { SHGetKnownFolderPath(&FOLDERID_Startup, KF_FLAG_DEFAULT, None)? };
        let folder = unsafe { std::ffi::OsString::from_wide(value.as_wide()) };
        unsafe { CoTaskMemFree(Some(value.0.cast())) };
        Ok(PathBuf::from(folder).join("ThreadTerm Native.lnk"))
    }

    pub(crate) fn login_start_enabled() -> anyhow::Result<bool> {
        Ok(shortcut_path()?.try_exists()?)
    }

    fn write_shortcut(path: &Path, executable: &Path) -> anyhow::Result<()> {
        let wide = |p: &Path| {
            p.as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>()
        };
        let executable = wide(executable);
        let path = wide(path);
        // A GUI thread may already be initialized for another apartment. In
        // that case its existing apartment can create the ShellLink object.
        let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if init.is_err() && init != RPC_E_CHANGED_MODE {
            init.ok()?;
        }
        let result = (|| -> windows::core::Result<()> {
            unsafe {
                let shortcut: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                shortcut.SetPath(PCWSTR(executable.as_ptr()))?;
                shortcut.SetArguments(w!("--login-start"))?;
                let file: IPersistFile = shortcut.cast()?;
                file.Save(PCWSTR(path.as_ptr()), true)
            }
        })();
        if init.is_ok() {
            unsafe { CoUninitialize() };
        }
        Ok(result?)
    }

    pub(crate) fn set_login_start(enabled: bool) -> anyhow::Result<()> {
        let path = shortcut_path()?;
        if enabled {
            write_shortcut(&path, &std::env::current_exe()?)
        } else {
            match fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(err) => Err(err.into()),
            }
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn creates_a_shell_link_in_an_isolated_directory() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("test.lnk");
            super::write_shortcut(&path, &std::env::current_exe().unwrap()).unwrap();
            let bytes = std::fs::read(path).unwrap();
            // ShellLink stores this argument as UTF-16 so automatic and manual
            // launches can use different window visibility preferences.
            let login_argument: Vec<u8> = "--login-start"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            assert!(
                bytes
                    .windows(login_argument.len())
                    .any(|part| part == login_argument)
            );
        }
    }
}

#[cfg(windows)]
pub(crate) use windows_login::{login_start_enabled, set_login_start};

#[cfg(not(windows))]
pub(crate) fn login_start_enabled() -> anyhow::Result<bool> {
    Ok(false)
}

#[cfg(not(windows))]
pub(crate) fn set_login_start(_: bool) -> anyhow::Result<()> {
    anyhow::bail!("Windows login startup is unavailable")
}

#[cfg(test)]
mod tests {
    use super::{Preference, Preferences};
    #[test]
    fn window_preferences_keep_other_fields_and_default_to_visible_startup() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Preferences::load(Some(dir.path())), Preferences::default());
        Preferences::update(dir.path(), Preference::StartInTray, true).unwrap();
        let p = Preferences::update(dir.path(), Preference::CloseToTray, false).unwrap();
        assert!(p.start_in_tray);
        assert!(!p.close_to_tray);
        assert_eq!(Preferences::load(Some(dir.path())), p);
    }
}
