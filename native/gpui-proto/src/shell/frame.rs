use gpui_kit::{App, Window};
use threadterm_mac::radius;

pub(super) fn sync(window: &mut Window, cx: &mut App) -> f32 {
    #[cfg(windows)]
    {
        windows_frame::sync(window, cx)
    }
    #[cfg(not(windows))]
    {
        let _ = cx;
        if window.is_maximized() || window.is_fullscreen() {
            0.
        } else {
            radius::WINDOW
        }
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
    use super::*;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::cell::Cell;
    use std::mem::size_of;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, GetMonitorInfoW,
        MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, RGN_OR, SetWindowRgn,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowInfo, PostMessageW, WINDOWINFO, WM_CLOSE,
    };

    #[derive(Clone, Copy, Eq, PartialEq)]
    struct Frame {
        width: i32,
        height: i32,
        left: i32,
        right: i32,
        bottom: i32,
        radius: i32,
    }

    fn handle(window: &Window) -> Option<HWND> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
            _ => None,
        }
    }

    // Snap extends through the work area's edges, including half and quarter layouts.
    fn snapped(client: RECT, work: RECT, tolerance: i32) -> bool {
        let near = |a, b| i32::abs_diff(a, b) <= tolerance as u32;
        let w = client.right - client.left;
        let h = client.bottom - client.top;
        let mw = work.right - work.left;
        let mh = work.bottom - work.top;
        let touches_side = near(client.left, work.left) || near(client.right, work.right);
        let touches_end = near(client.top, work.top) || near(client.bottom, work.bottom);
        touches_side
            && touches_end
            && (near(h, mh) || near(h, mh / 2) || near(h, mh / 3) || near(h, mh * 2 / 3))
            && (near(w, mw) || near(w, mw / 2) || near(w, mw / 3) || near(w, mw * 2 / 3))
    }

    pub(super) fn sync(window: &mut Window, cx: &mut App) -> f32 {
        let Some(hwnd) = handle(window) else {
            return 0.;
        };
        let mut info = WINDOWINFO {
            cbSize: size_of::<WINDOWINFO>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe { GetWindowInfo(hwnd, &mut info) } == 0 {
            return 0.;
        }
        let client = info.rcClient;
        let outer = info.rcWindow;
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        let on_monitor = unsafe {
            GetMonitorInfoW(
                MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            ) != 0
        };
        let scale = window.scale_factor();
        let logical_radius = if window.is_maximized()
            || window.is_fullscreen()
            || (on_monitor && snapped(client, monitor.rcWork, (scale * 10.).ceil() as i32))
        {
            0.
        } else {
            radius::WINDOW
        };
        let frame = Frame {
            width: outer.right - outer.left,
            height: outer.bottom - outer.top,
            left: client.left - outer.left,
            right: client.right - outer.left,
            bottom: client.bottom - outer.top,
            radius: (logical_radius * scale).round() as i32,
        };
        let last = window.use_keyed_state("mac-main-window-frame", cx, |_, _| Cell::new(None));
        let last = last.read(cx);
        if last.get() != Some(frame) {
            last.set(Some(frame));
            window.defer(cx, move |window, _| {
                if let Some(hwnd) = handle(window) {
                    apply(hwnd, frame);
                }
            });
        }
        logical_radius
    }

    fn apply(hwnd: HWND, frame: Frame) {
        unsafe {
            if frame.radius == 0 {
                SetWindowRgn(hwnd, null_mut(), 1);
                return;
            }
            let diameter = frame.radius * 2;
            let rounded = CreateRoundRectRgn(
                frame.left,
                0,
                frame.right + 1,
                frame.bottom + 1,
                diameter,
                diameter,
            );
            if rounded.is_null() {
                return;
            }
            // Keep the invisible Win32 resize margins away from the rounded tips.
            for (left, top, right, bottom) in [
                (0, frame.radius, frame.left, frame.bottom - frame.radius),
                (
                    frame.right,
                    frame.radius,
                    frame.width,
                    frame.bottom - frame.radius,
                ),
                (
                    frame.left + frame.radius,
                    frame.bottom,
                    frame.right - frame.radius,
                    frame.height,
                ),
            ] {
                if left < right && top < bottom {
                    let margin = CreateRectRgn(left, top, right, bottom);
                    if !margin.is_null() {
                        CombineRgn(rounded, rounded, margin, RGN_OR);
                        DeleteObject(margin);
                    }
                }
            }
            if SetWindowRgn(hwnd, rounded, 1) == 0 {
                DeleteObject(rounded);
            }
        }
    }

    pub(super) fn post_close(window: &Window) -> bool {
        handle(window).is_some_and(|hwnd| unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0 })
    }
}
