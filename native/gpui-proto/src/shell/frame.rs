use gpui_kit::{App, Window};

pub(super) fn paint_radius(window: &Window) -> f32 {
    // Windows clips the composed scene, including fills that touch the frame.
    if cfg!(windows) || window.is_maximized() || window.is_fullscreen() {
        0.
    } else {
        threadterm_mac::radius::WINDOW
    }
}

/// Windows 10 draws a square one-pixel frame border around the window (DWM, outside the composed scene). The
/// compositor rounds only the content, so the corners still read square on screen (owner 12-02: 「整体App的圆角怎么没
/// 了」, since c3cb107a dropped the window region). While the compositor rounds the content (`client_corner_radius` is
/// non-zero only on Windows 10, restored and not snapped), a rounded window region also cuts that border at the corners.
/// Windows 11 rounds the frame itself and keeps no region.
pub(super) fn sync_corners(window: &mut Window, cx: &mut App) {
    #[cfg(windows)]
    windows_frame::sync(window, cx);
    #[cfg(not(windows))]
    let _ = (window, cx);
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
    use super::{App, Window};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::cell::Cell;
    use std::mem::size_of;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Gdi::{
        CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, RGN_OR, SetWindowRgn,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowInfo, PostMessageW, WINDOWINFO, WM_CLOSE,
    };

    fn handle(window: &Window) -> Option<HWND> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
            _ => None,
        }
    }

    pub(super) fn post_close(window: &Window) -> bool {
        handle(window).is_some_and(|hwnd| unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0 })
    }

    /// Window-relative geometry of the region, in device pixels.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(super) struct Frame {
        pub width: i32,
        pub height: i32,
        pub left: i32,
        pub right: i32,
        pub bottom: i32,
        pub radius: i32,
    }

    pub(super) fn sync(window: &mut Window, cx: &mut App) {
        let Some(hwnd) = handle(window) else { return };
        let mut info = WINDOWINFO {
            cbSize: size_of::<WINDOWINFO>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe { GetWindowInfo(hwnd, &mut info) } == 0 {
            return;
        }
        let (client, outer) = (info.rcClient, info.rcWindow);
        let radius = (window.client_corner_radius().as_f32() * window.scale_factor()).round() as i32;
        let frame = Frame {
            width: outer.right - outer.left,
            height: outer.bottom - outer.top,
            left: client.left - outer.left,
            right: client.right - outer.left,
            bottom: client.bottom - outer.top,
            radius,
        };
        // `None`: no region was ever set, so a square window needs no call at all.
        let last = window.use_keyed_state("windows-frame-region", cx, |_, _| Cell::new(None::<Frame>));
        let last = last.read(cx);
        let unchanged = match last.get() {
            Some(previous) => previous == frame,
            None => frame.radius == 0,
        };
        if unchanged {
            return;
        }
        last.set(Some(frame));
        // SetWindowRgn sends window-position messages; never inside a draw.
        window.defer(cx, move |window, _| {
            if let Some(hwnd) = handle(window) {
                apply(hwnd, frame);
            }
        });
    }

    /// The rectangles that make up the region: the rounded client area (drawn by `CreateRoundRectRgn`) plus the
    /// invisible resize margins beside the straight edges, so the window still resizes from outside its edge.
    pub(super) fn margins(frame: Frame) -> Vec<(i32, i32, i32, i32)> {
        [
            (0, frame.radius, frame.left, frame.bottom - frame.radius),
            (frame.right, frame.radius, frame.width, frame.bottom - frame.radius),
            (frame.left + frame.radius, frame.bottom, frame.right - frame.radius, frame.height),
        ]
        .into_iter()
        .filter(|(left, top, right, bottom)| left < right && top < bottom)
        .collect()
    }

    fn apply(hwnd: HWND, frame: Frame) {
        unsafe {
            if frame.radius <= 0 {
                SetWindowRgn(hwnd, null_mut(), 1);
                return;
            }
            let diameter = frame.radius * 2;
            let rounded = CreateRoundRectRgn(frame.left, 0, frame.right + 1, frame.bottom + 1, diameter, diameter);
            if rounded.is_null() {
                return;
            }
            for (left, top, right, bottom) in margins(frame) {
                let margin = CreateRectRgn(left, top, right, bottom);
                if !margin.is_null() {
                    CombineRgn(rounded, rounded, margin, RGN_OR);
                    DeleteObject(margin);
                }
            }
            // On success the system owns the region.
            if SetWindowRgn(hwnd, rounded, 1) == 0 {
                DeleteObject(rounded);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn resize_margins_stay_beside_the_straight_edges() {
            // A restored 1420×880 client inside Windows 10's 8 px invisible frame (no top frame), radius 10.
            let frame = Frame { width: 1436, height: 888, left: 8, right: 1428, bottom: 880, radius: 10 };
            assert_eq!(
                margins(frame),
                vec![(0, 10, 8, 870), (1428, 10, 1436, 870), (18, 880, 1418, 888)]
            );
            // A frame too small for its corners keeps no empty strips.
            let tiny = Frame { width: 36, height: 28, left: 8, right: 28, bottom: 20, radius: 10 };
            assert!(margins(tiny).iter().all(|(l, t, r, b)| l < r && t < b));
        }
    }
}
