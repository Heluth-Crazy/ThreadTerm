use gpui_kit::Window;

pub(super) fn paint_radius(window: &Window) -> f32 {
    // Windows clips the composed scene, including fills that touch the frame.
    if cfg!(windows) || window.is_maximized() || window.is_fullscreen() {
        0.
    } else {
        threadterm_mac::radius::WINDOW
    }
}

pub(super) fn close_window(window: &mut Window) {
    #[cfg(windows)]
    if windows_frame::post_close(window) {
        return;
    }
    window.remove_window();
}

#[cfg(windows)]
mod windows_frame {
    use super::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

    fn handle(window: &Window) -> Option<HWND> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
            _ => None,
        }
    }

    pub(super) fn post_close(window: &Window) -> bool {
        handle(window).is_some_and(|hwnd| unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0 })
    }
}
