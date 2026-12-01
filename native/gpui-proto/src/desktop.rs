//! Windows desktop integration the Electron main process provided (`desktop/src/main.ts`): the tray icon and its menu,
//! notifications, global shortcuts and the single-instance rule. Plain Win32 on a message-only window that lives on
//! the UI thread, so GPUI's message loop drives it; its events reach the app through a channel.
//!
//! Notifications are tray balloons, which Windows 10 and 11 show as toast notifications; a click arrives as
//! `NIN_BALLOONUSERCLICK`. That needs no WinRT and no app identity registration.

use std::sync::{Mutex, OnceLock};

use futures::channel::mpsc::UnboundedSender;

#[derive(Debug, Clone)]
pub enum DesktopEvent {
    /// Tray click, 显示 ThreadTerm, or a second launch of the app.
    Show,
    Quit,
    /// A registered global shortcut (its id).
    Shortcut(i32),
    /// The last notification was clicked; it was about this session, if any.
    NotificationClicked(Option<String>),
}

static EVENTS: OnceLock<Mutex<Option<UnboundedSender<DesktopEvent>>>> = OnceLock::new();
static LAST_NOTICE: Mutex<Option<String>> = Mutex::new(None);

fn emit(event: DesktopEvent) {
    if let Some(sender) = EVENTS.get().and_then(|lock| lock.lock().ok()).and_then(|guard| guard.clone()) {
        let _ = sender.unbounded_send(event);
    }
}

/// `Electron accelerator` → (modifiers, virtual key), e.g. `CommandOrControl+Shift+Space`.
pub fn parse_accelerator(text: &str) -> Option<(u32, u32)> {
    const MOD_ALT: u32 = 0x1;
    const MOD_CONTROL: u32 = 0x2;
    const MOD_SHIFT: u32 = 0x4;
    const MOD_WIN: u32 = 0x8;
    let mut modifiers = 0;
    let mut key = None;
    for part in text.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "commandorcontrol" | "cmdorctrl" | "control" | "ctrl" | "command" | "cmd" => modifiers |= MOD_CONTROL,
            "alt" | "option" => modifiers |= MOD_ALT,
            "shift" => modifiers |= MOD_SHIFT,
            "super" | "meta" | "win" => modifiers |= MOD_WIN,
            other => {
                key = Some(match other {
                    "space" => 0x20,
                    "enter" | "return" => 0x0d,
                    "tab" => 0x09,
                    "esc" | "escape" => 0x1b,
                    "up" => 0x26,
                    "down" => 0x28,
                    "left" => 0x25,
                    "right" => 0x27,
                    "`" => 0xc0,
                    k if k.len() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric()) => k.to_ascii_uppercase().as_bytes()[0] as u32,
                    k if k.starts_with('f') && k[1..].parse::<u32>().is_ok_and(|n| (1..=24).contains(&n)) => 0x70 + k[1..].parse::<u32>().unwrap() - 1,
                    _ => return None,
                })
            }
        }
    }
    Some((modifiers, key?))
}

#[cfg(windows)]
mod imp {
    use super::{DesktopEvent, EVENTS, LAST_NOTICE, emit};
    use std::ptr::{null, null_mut};
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_NOSOUND, NIIF_RESPECT_QUIET_TIME, NIM_ADD, NIM_DELETE, NIM_MODIFY,
        NIM_SETVERSION, NIN_BALLOONUSERCLICK, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, FindWindowExW,
        GetCursorPos, GetSystemMetrics, HICON, HWND_MESSAGE, LR_DEFAULTCOLOR, MF_SEPARATOR, MF_STRING, PostMessageW, RegisterClassW,
        SM_CXSMICON, SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP, WM_CONTEXTMENU, WM_HOTKEY,
        WM_LBUTTONUP, WNDCLASSW,
    };

    const CLASS: &str = "ThreadTermGpuiDesktop";
    const TRAY_MESSAGE: u32 = WM_APP + 1;
    const SHOW_MESSAGE: u32 = WM_APP + 2;
    const ICON: &[u8] = include_bytes!("../assets/threadterm.ico");

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    fn copy_into(target: &mut [u16], text: &str) {
        let units: Vec<u16> = text.encode_utf16().take(target.len() - 1).collect();
        target[..units.len()].copy_from_slice(&units);
        target[units.len()] = 0;
    }

    /// The icon entry nearest the small-icon size, from the bundled `.ico` (its entries are PNGs).
    fn tray_icon() -> HICON {
        let want = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
        let count = u16::from_le_bytes([ICON[4], ICON[5]]) as usize;
        let mut best: Option<(u32, usize, usize)> = None;
        for i in 0..count {
            let entry = &ICON[6 + 16 * i..22 + 16 * i];
            let width = if entry[0] == 0 { 256 } else { entry[0] as u32 };
            let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
            let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
            let better = best.is_none_or(|(w, _, _)| (width >= want && (w < want || width < w)) || (w < want && width > w));
            if better {
                best = Some((width, offset, size));
            }
        }
        let Some((width, offset, size)) = best else { return null_mut() };
        let data = &ICON[offset..offset + size];
        unsafe { CreateIconFromResourceEx(data.as_ptr(), size as u32, 1, 0x0003_0000, width as i32, width as i32, LR_DEFAULTCOLOR) }
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            TRAY_MESSAGE => {
                // NOTIFYICON_VERSION_4: the event is in the low word of lParam.
                match (lparam & 0xffff) as u32 {
                    WM_LBUTTONUP => emit(DesktopEvent::Show),
                    WM_CONTEXTMENU => unsafe { menu(hwnd) },
                    NIN_BALLOONUSERCLICK => emit(DesktopEvent::NotificationClicked(LAST_NOTICE.lock().ok().and_then(|n| n.clone()))),
                    _ => {}
                }
                0
            }
            SHOW_MESSAGE => {
                emit(DesktopEvent::Show);
                0
            }
            WM_HOTKEY => {
                emit(DesktopEvent::Shortcut(wparam as i32));
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    unsafe fn menu(hwnd: HWND) {
        unsafe {
            let menu = CreatePopupMenu();
            let zh = super::ZH.load(std::sync::atomic::Ordering::Relaxed);
            let show = wide(if zh { "显示 ThreadTerm" } else { "Show ThreadTerm" });
            let quit = wide(if zh { "退出" } else { "Quit" });
            AppendMenuW(menu, MF_STRING, 1, show.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, 2, quit.as_ptr());
            let mut point = POINT { x: 0, y: 0 };
            GetCursorPos(&mut point);
            // The menu closes when the user clicks elsewhere only if this window is in front.
            SetForegroundWindow(hwnd);
            let command = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, point.x, point.y, 0, hwnd, null());
            DestroyMenu(menu);
            match command {
                1 => emit(DesktopEvent::Show),
                2 => emit(DesktopEvent::Quit),
                _ => {}
            }
        }
    }

    pub struct Desktop {
        hwnd: HWND,
        shortcuts: Vec<i32>,
        pub tray_available: bool, // ux-w4: Explorer can decline a tray icon.
    }

    impl Drop for Desktop {
        fn drop(&mut self) {
            unsafe {
                let mut data: NOTIFYICONDATAW = std::mem::zeroed();
                data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
                data.hWnd = self.hwnd;
                data.uID = 1;
                Shell_NotifyIconW(NIM_DELETE, &data);
            }
        }
    }

    /// True when this is the only instance. Otherwise the running one is asked to show its window.
    pub fn first_instance(key: &str, show_existing: bool) -> bool { // ux-w4
        unsafe {
            let name = wide(&format!("Local\\ThreadTerm-GPUI-{key}"));
            let mutex = CreateMutexW(null(), 1, name.as_ptr());
            if !mutex.is_null() && GetLastError() != 183 {
                // ERROR_ALREADY_EXISTS is 183; the handle stays open for the life of the process.
                return true;
            }
            let class = wide(CLASS);
            let other = FindWindowExW(HWND_MESSAGE, null_mut(), class.as_ptr(), null());
            if show_existing && !other.is_null() {
                PostMessageW(other, SHOW_MESSAGE, 0, 0);
            }
            false
        }
    }

    impl Desktop {
        pub fn start(events: futures::channel::mpsc::UnboundedSender<DesktopEvent>) -> Option<Self> {
            *EVENTS.get_or_init(|| Mutex::new(None)).lock().ok()? = Some(events);
            unsafe {
                let instance = GetModuleHandleW(null());
                let class = wide(CLASS);
                let mut wc: WNDCLASSW = std::mem::zeroed();
                wc.lpfnWndProc = Some(proc);
                wc.hInstance = instance;
                wc.lpszClassName = class.as_ptr();
                RegisterClassW(&wc);
                let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), instance, null());
                if hwnd.is_null() {
                    return None;
                }
                let mut data: NOTIFYICONDATAW = std::mem::zeroed();
                data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
                data.hWnd = hwnd;
                data.uID = 1;
                data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
                data.uCallbackMessage = TRAY_MESSAGE;
                data.hIcon = tray_icon();
                copy_into(&mut data.szTip, "ThreadTerm");
                let tray_available = Shell_NotifyIconW(NIM_ADD, &data) != 0;
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                Shell_NotifyIconW(NIM_SETVERSION, &data);
                Some(Self { hwnd, shortcuts: Vec::new(), tray_available })
            }
        }

        /// A notification (`title`, `body`); clicking it reports `session`.
        pub fn notify(&self, title: &str, body: &str, silent: bool, session: Option<String>) -> bool {
            if let Ok(mut last) = LAST_NOTICE.lock() {
                *last = session;
            }
            unsafe {
                let mut data: NOTIFYICONDATAW = std::mem::zeroed();
                data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
                data.hWnd = self.hwnd;
                data.uID = 1;
                data.uFlags = NIF_INFO;
                copy_into(&mut data.szInfoTitle, title);
                copy_into(&mut data.szInfo, body);
                data.dwInfoFlags = NIIF_INFO | NIIF_RESPECT_QUIET_TIME | if silent { NIIF_NOSOUND } else { 0 };
                Shell_NotifyIconW(NIM_MODIFY, &data) != 0
            }
        }

        /// Registers `accelerator` as shortcut `id`; false when it is invalid or another app holds it.
        pub fn register_shortcut(&mut self, id: i32, accelerator: &str) -> bool {
            let Some((modifiers, key)) = super::parse_accelerator(accelerator) else { return false };
            const MOD_NOREPEAT: u32 = 0x4000;
            let ok = unsafe { RegisterHotKey(self.hwnd, id, modifiers | MOD_NOREPEAT, key) } != 0;
            if ok {
                self.shortcuts.push(id);
            }
            ok
        }

        pub fn shortcut_available(&self, accelerator: &str) -> bool {
            let Some((modifiers, key)) = super::parse_accelerator(accelerator) else { return false };
            const PROBE: i32 = 3;
            unsafe {
                if RegisterHotKey(self.hwnd, PROBE, modifiers | 0x4000, key) == 0 { return false; }
                UnregisterHotKey(self.hwnd, PROBE);
            }
            true
        }

        pub fn unregister_shortcuts(&mut self) {
            for id in self.shortcuts.drain(..) {
                unsafe {
                    UnregisterHotKey(self.hwnd, id);
                }
            }
        }
    }
}

#[cfg(windows)]
pub use imp::{Desktop, first_instance};

/// The tray menu's language.
pub static ZH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Taskbar overlays belong to the main HWND. The resources share the desktop app's status colors.
#[cfg(windows)]
pub(crate) fn set_taskbar_badge(window: &gpui_kit::Window, resource: u16, zh: bool) -> bool {
    use raw_window_handle::{HasWindowHandle,RawWindowHandle};
    use windows::Win32::{Foundation::HWND, System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
        UI::{Shell::{ITaskbarList3,TaskbarList},WindowsAndMessaging::HICON}};
    use windows::core::PCWSTR;
    use windows_sys::Win32::{System::LibraryLoader::GetModuleHandleW,UI::WindowsAndMessaging::{LoadImageW,IMAGE_ICON,LR_SHARED}};
    let Ok(handle)=HasWindowHandle::window_handle(window) else{return false};
    let RawWindowHandle::Win32(handle)=handle.as_raw() else{return false};
    let description=match (resource,zh) { (2,true)=>"有任务在运行",(2,false)=>"Tasks are running",(3,true)=>"有任务需要你处理",(3,false)=>"A task needs you",_=>"" };
    let description:Vec<u16>=description.encode_utf16().chain(Some(0)).collect();
    // GPUI initialized COM on this UI thread. LoadImage returns a module-owned shared icon.
    unsafe {
        let Ok(list)=CoCreateInstance::<_,ITaskbarList3>(&TaskbarList,None,CLSCTX_INPROC_SERVER) else{return false};
        if list.HrInit().is_err(){return false;}
        let icon=if resource==0 {std::ptr::null_mut()} else {
            let handle=LoadImageW(GetModuleHandleW(std::ptr::null()),resource as usize as *const u16,IMAGE_ICON,16,16,LR_SHARED);
            if handle.is_null(){return false;}handle
        };
        list.SetOverlayIcon(HWND(handle.hwnd.get() as *mut _),HICON(icon),PCWSTR(description.as_ptr())).is_ok()
    }
}

/// Shows, raises and focuses a top-level window (also one hidden to the tray).
#[cfg(windows)]
pub fn show_window(window: &gpui_kit::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow};
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
    let hwnd = handle.hwnd.get() as windows_sys::Win32::Foundation::HWND;
    unsafe {
        ShowWindow(hwnd, if IsIconic(hwnd) != 0 { SW_RESTORE } else { SW_SHOW });
        SetForegroundWindow(hwnd);
    }
}

/// Hides a top-level window (closing the main window keeps the app in the tray, as the desktop app does).
#[cfg(windows)]
pub fn hide_window(window: &gpui_kit::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
    unsafe {
        ShowWindow(handle.hwnd.get() as windows_sys::Win32::Foundation::HWND, SW_HIDE);
    }
}

/// Whether the user is looking at this window (visible, not minimized, in front).
#[cfg(windows)]
pub fn window_in_front(window: &gpui_kit::Window) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, IsWindowVisible};
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return false };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return false };
    let hwnd = handle.hwnd.get() as windows_sys::Win32::Foundation::HWND;
    unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 && GetForegroundWindow() == hwnd }
}

#[cfg(test)]
mod tests {
    use super::parse_accelerator;

    #[test]
    fn electron_accelerators_map_to_hotkeys() {
        assert_eq!(parse_accelerator("CommandOrControl+Shift+Space"), Some((0x2 | 0x4, 0x20)));
        assert_eq!(parse_accelerator("CmdOrCtrl+Shift+O"), Some((0x6, b'O' as u32)));
        assert_eq!(parse_accelerator("Alt+F4"), Some((0x1, 0x73)));
        assert_eq!(parse_accelerator("Shift+Nonsense"), None);
    }
}
