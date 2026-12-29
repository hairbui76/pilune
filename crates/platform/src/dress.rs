//! How the windows in the workspaces look: the color of the thin frame, the corners, the title bar and how much shows through.
//!
//! The effects are those of GlazeWM (<https://github.com/glzr-io/glazewm>, GPL-3.0).

use std::mem::size_of;

use pilune_core::config::WindowCorners;
use pilune_core::data::WindowId;
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_DONOTROUND, DWMWCP_ROUND,
    DWMWCP_ROUNDSMALL, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, IsHungAppWindow, LWA_ALPHA, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    WINDOW_LONG_PTR_INDEX, WS_DLGFRAME, WS_EX_LAYERED,
};

/// What Pilune changed on a window. The default is a window as its app made it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Dress {
    /// Blue first, as Windows wants it.
    pub color: Option<u32>,
    pub corners: WindowCorners,
    /// 255 hides nothing behind it. `None` leaves the window as it is.
    pub alpha: Option<u8>,
    pub no_title: bool,
}

/// What it takes to undo a [`Dress`] after a crash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Changed {
    pub id: WindowId,
    pub pid: u32,
    pub alpha: bool,
    pub no_title: bool,
}

impl Dress {
    pub fn changed(&self, id: WindowId, pid: u32) -> Changed {
        Changed { id, pid, alpha: self.alpha.is_some(), no_title: self.no_title }
    }
}

impl Changed {
    pub fn undo(&self) {
        let was = Dress { color: Some(0), corners: WindowCorners::Square, alpha: self.alpha.then_some(0), no_title: self.no_title };
        put(HWND(self.id as _), was, Dress::default());
    }
}

fn long(h: HWND, which: WINDOW_LONG_PTR_INDEX) -> isize {
    // SAFETY: Only reads. A closed window gives 0.
    unsafe { GetWindowLongPtrW(h, which) }
}

/// The app does not draw its own transparency, so Pilune can.
pub(crate) fn can_fade(h: HWND) -> bool {
    long(h, GWL_EXSTYLE) & WS_EX_LAYERED.0 as isize == 0
}

pub(crate) fn has_title(h: HWND) -> bool {
    long(h, GWL_STYLE) & WS_DLGFRAME.0 as isize != 0
}

/// Change what differs. Windows with administrator rights may refuse, and older versions of Windows know no colors.
pub(crate) fn put(h: HWND, was: Dress, now: Dress) {
    if was.color != now.color {
        let _ = attribute(h, DWMWA_BORDER_COLOR, now.color.unwrap_or(DWMWA_COLOR_DEFAULT));
    }
    if was.corners != now.corners {
        let corners = match now.corners {
            WindowCorners::Auto => DWMWCP_DEFAULT,
            WindowCorners::Square => DWMWCP_DONOTROUND,
            WindowCorners::Round => DWMWCP_ROUND,
            WindowCorners::Small => DWMWCP_ROUNDSMALL,
        };
        let _ = attribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, corners.0 as u32);
    }
    // SAFETY: Only asks. The style of an app that hangs is left alone, because changing it waits for the app.
    if was.alpha == now.alpha && was.no_title == now.no_title || unsafe { IsHungAppWindow(h) }.as_bool() {
        return;
    }
    if was.alpha != now.alpha {
        style(h, GWL_EXSTYLE, WS_EX_LAYERED.0 as isize, now.alpha.is_some());
        if let Some(alpha) = now.alpha {
            // SAFETY: Sets one number. A closed window gives an error.
            let _ = unsafe { SetLayeredWindowAttributes(h, COLORREF::default(), alpha, LWA_ALPHA) };
        }
    }
    if was.no_title != now.no_title {
        style(h, GWL_STYLE, WS_DLGFRAME.0 as isize, !now.no_title);
        let flags = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        // SAFETY: Only has the frame measured again, without waiting for the app.
        let _ = unsafe { SetWindowPos(h, None, 0, 0, 0, 0, flags) };
    }
}

fn style(h: HWND, which: WINDOW_LONG_PTR_INDEX, bit: isize, on: bool) {
    let old = long(h, which);
    let new = if on { old | bit } else { old & !bit };
    if old != 0 && new != old {
        // SAFETY: Flips one bit of the style. A closed window gives an error.
        unsafe { SetWindowLongPtrW(h, which, new) };
    }
}

pub(crate) fn attribute(h: HWND, what: DWMWINDOWATTRIBUTE, value: u32) -> windows::core::Result<()> {
    // SAFETY: Windows copies the four bytes. A closed window gives an error.
    unsafe { DwmSetWindowAttribute(h, what, (&raw const value).cast(), size_of::<u32>() as u32) }
}
