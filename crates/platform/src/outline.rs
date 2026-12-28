//! A colored frame around another app's window. The one Windows draws is always a single pixel wide.
//!
//! It is made of four thin windows that nobody can click, so a large window costs little memory, and moving it only moves
//! them. They live on the thread that shows them, which has to handle messages.

use std::ffi::c_void;

use pilune_core::color::Color;
use pilune_core::data::Rect;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GW_HWNDPREV, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOP,
    HWND_TOPMOST, RegisterClassW, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos, ShowWindow,
    ULW_ALPHA, UpdateLayeredWindow, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};
use windows::core::w;

/// How round Windows 11 makes its corners, at 100%.
const CORNER: f32 = 8.0;

/// The frame: its outer edge, how thick it is and how round.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ring {
    outer: Rect,
    thick: i32,
    radius: f32,
}

impl Ring {
    /// Around a window whose edge is at `window`. It covers the line Windows draws and lies outside of it, but where `room`
    /// ends it goes inside instead. `None` when there is no space for it.
    fn new(window: Rect, room: Rect, thick: i32, corner: f32) -> Option<Self> {
        let out = |space: i32| (thick - 1).min(space).max(0);
        let left = out(window.x - room.x);
        let top = out(window.y - room.y);
        let right = out(room.x + room.w - window.x - window.w);
        let bottom = out(room.y + room.h - window.y - window.h);
        let outer = Rect { x: window.x - left, y: window.y - top, w: window.w + left + right, h: window.h + top + bottom };
        let radius = if corner > 0.0 { corner + (thick - 1) as f32 } else { 0.0 };
        let ring = Self { outer, thick, radius };
        (outer.w > 2 * ring.end() && outer.h > 2 * ring.end()).then_some(ring)
    }

    /// How far the corners reach.
    fn end(self) -> i32 {
        (self.radius.ceil() as i32).max(self.thick)
    }

    /// Top and bottom with the corners, then left and right.
    fn parts(self) -> [Rect; 4] {
        let (o, end) = (self.outer, self.end());
        let side = Rect { y: o.y + end, w: self.thick, h: o.h - 2 * end, ..o };
        [Rect { h: end, ..o }, Rect { y: o.y + o.h - end, h: end, ..o }, side, Rect { x: o.x + o.w - self.thick, ..side }]
    }

    /// How much of the pixel here belongs to the frame, from 0 to 1. `x` and `y` count from the outer corner.
    fn cover(self, x: i32, y: i32) -> f32 {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        // Distance to the edge of a rounded box this far inside, negative within it.
        let edge = |inset: f32| {
            let (w, h) = (self.outer.w as f32 / 2.0, self.outer.h as f32 / 2.0);
            let radius = (self.radius - inset).max(0.0);
            let dx = (x - w).abs() - (w - inset - radius);
            let dy = (y - h).abs() - (h - inset - radius);
            dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
        };
        let inside = |inset: f32| (0.5 - edge(inset)).clamp(0.0, 1.0);
        (inside(0.0) - inside(self.thick as f32)).max(0.0)
    }

    /// The picture of one part, blue first, with the color already multiplied by its opacity.
    fn pixels(self, part: Rect, color: Color) -> Vec<u32> {
        let (left, top) = (part.x - self.outer.x, part.y - self.outer.y);
        let at = |x, y| {
            let a = self.cover(left + x, top + y);
            let c = |v: u8| u32::from((f32::from(v) * a).round() as u8);
            u32::from((a * 255.0).round() as u8) << 24 | c(color.r) << 16 | c(color.g) << 8 | c(color.b)
        };
        (0..part.h).flat_map(|y| (0..part.w).map(move |x| (x, y))).map(|(x, y)| at(x, y)).collect()
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Hands over exactly what Windows sent.
    unsafe { DefWindowProcW(h, msg, w, l) }
}

struct Parts {
    all: [HWND; 4],
    /// Windows 11, which rounds the corners of windows.
    round: bool,
}

impl Parts {
    fn make() -> Option<Self> {
        let class = WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: w!("Pilune.Outline"), ..Default::default() };
        let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let mut all = [HWND::default(); 4];
        // SAFETY: The class has a static procedure. Registering it again fails and changes nothing.
        unsafe { RegisterClassW(&class) };
        for i in 0..4 {
            // SAFETY: Makes a hidden window on this thread. `Drop` or the line below destroys it.
            match unsafe { CreateWindowExW(style, class.lpszClassName, None, WS_POPUP, 0, 0, 0, 0, None, None, None, None) } {
                Ok(h) => all[i] = h,
                Err(_) => {
                    destroy(&all[..i]);
                    return None;
                }
            }
        }
        let square = DWMWCP_DONOTROUND;
        // SAFETY: Windows copies the four bytes. Windows 10 does not know this and refuses.
        let round = unsafe { DwmSetWindowAttribute(all[0], DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const square).cast(), 4) }.is_ok();
        Some(Self { all, round })
    }
}

fn destroy(all: &[HWND]) {
    for h in all {
        // SAFETY: Made on this thread by `Parts::make`.
        unsafe {
            let _ = DestroyWindow(*h);
        }
    }
}

impl Drop for Parts {
    fn drop(&mut self) {
        destroy(&self.all);
    }
}

/// Put this picture on a layered window at this place.
fn draw(h: HWND, at: Rect, pixels: &[u32]) -> bool {
    assert_eq!(pixels.len(), (at.w * at.h) as usize);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: at.w,
            biHeight: -at.h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: The bitmap has room for exactly `at.w * at.h` pixels, checked above. It and the DC are freed before returning.
    unsafe {
        let dc = CreateCompatibleDC(None);
        let done = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).is_ok_and(|bitmap| {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast(), pixels.len());
            let old = SelectObject(dc, bitmap.into());
            let (to, size, from) = (POINT { x: at.x, y: at.y }, SIZE { cx: at.w, cy: at.h }, POINT::default());
            let blend =
                BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
            let done = UpdateLayeredWindow(h, None, Some(&to), Some(&size), Some(dc), Some(&from), COLORREF(0), Some(&blend), ULW_ALPHA).is_ok();
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            done
        });
        let _ = DeleteDC(dc);
        done
    }
}

fn topmost(h: HWND) -> bool {
    // SAFETY: Only reads.
    unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
}

/// What the frame goes around.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Around {
    pub window: HWND,
    /// Its visible edge.
    pub at: Rect,
    /// The frame stays in here.
    pub room: Rect,
    pub scale: f32,
}

#[derive(Default)]
pub(crate) struct Outline {
    parts: Option<Parts>,
    shown: Option<(Ring, Color)>,
}

impl Outline {
    pub fn is_part(&self, h: HWND) -> bool {
        self.parts.as_ref().is_some_and(|p| p.all.contains(&h))
    }

    /// Show the frame around this window, right in front of it. `thick` is in pixels at 100%.
    pub fn show(&mut self, around: Around, color: Color, thick: u16) {
        if self.parts.is_none() {
            self.parts = Parts::make();
        }
        let Some(parts) = &self.parts else { return };
        let corner = if parts.round { CORNER * around.scale } else { 0.0 };
        let thick = (f32::from(thick) * around.scale).round() as i32;
        let Some(ring) = Ring::new(around.at, around.room, thick, corner) else { return self.hide() };
        let was = self.shown.replace((ring, color));
        if was != Some((ring, color)) {
            let same = was.is_some_and(|(r, c)| c == color && Ring { outer: ring.outer, ..r } == ring && (r.outer.w, r.outer.h) == (ring.outer.w, ring.outer.h));
            for (h, at) in parts.all.into_iter().zip(ring.parts()) {
                if same {
                    // SAFETY: Moves a window of this thread.
                    unsafe {
                        let _ = SetWindowPos(h, None, at.x, at.y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                } else if !draw(h, at, &ring.pixels(at, color)) {
                    return self.hide();
                }
            }
        }
        if was.is_none() || !in_front(&parts.all, around.window) {
            raise(&parts.all, around.window);
        }
    }

    /// Show it for a moment. `true` when it is in place in front of the window.
    #[cfg(test)]
    pub fn try_out(&mut self, around: Around, color: Color) -> bool {
        self.show(around, color, 3);
        let parts = self.parts.as_ref().unwrap();
        let ring = self.shown.unwrap().0;
        let placed = parts.all.iter().zip(ring.parts()).all(|(h, at)| {
            let mut r = windows::Win32::Foundation::RECT::default();
            // SAFETY: Only reads into `r`.
            unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(*h, &mut r) }.unwrap();
            (r.left, r.top, r.right - r.left, r.bottom - r.top) == (at.x, at.y, at.w, at.h)
        });
        println!("frame {ring:?} placed {placed} in front {}", in_front(&parts.all, around.window));
        let done = placed && in_front(&parts.all, around.window);
        self.hide();
        done
    }

    pub fn hide(&mut self) {
        if self.shown.take().is_some() {
            for h in self.parts.iter().flat_map(|p| p.all) {
                // SAFETY: A window of this thread.
                unsafe {
                    let _ = ShowWindow(h, SW_HIDE);
                }
            }
        }
    }
}

/// The parts lie right in front of this window.
fn in_front(parts: &[HWND; 4], window: HWND) -> bool {
    let mut at = window;
    parts.iter().rev().all(|part| {
        // SAFETY: Only reads. In front of the first window there is none.
        at = unsafe { GetWindow(at, GW_HWNDPREV) }.unwrap_or_default();
        at == *part
    })
}

fn raise(parts: &[HWND; 4], window: HWND) {
    let above = topmost(window);
    let same = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    // SAFETY: Only reads.
    let mut next = unsafe { GetWindow(window, GW_HWNDPREV) }.unwrap_or_default();
    while parts.contains(&next) {
        // SAFETY: Only reads.
        next = unsafe { GetWindow(next, GW_HWNDPREV) }.unwrap_or_default();
    }
    let mut after = match () {
        // Behind a window that stays on top it would stay on top as well.
        () if next.is_invalid() || topmost(next) != above => if above { HWND_TOPMOST } else { HWND_TOP },
        () => next,
    };
    for &part in parts {
        // SAFETY: Changes the order of windows of this thread.
        unsafe {
            if topmost(part) != above {
                let _ = SetWindowPos(part, Some(if above { HWND_TOPMOST } else { HWND_NOTOPMOST }), 0, 0, 0, 0, same);
            }
            let _ = SetWindowPos(part, Some(after), 0, 0, 0, 0, same | SWP_SHOWWINDOW);
        }
        after = part;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Rect = Rect { x: 100, y: 50, w: 400, h: 300 };
    const ROOM: Rect = Rect { x: 0, y: 49, w: 1000, h: 800 };

    #[test]
    fn it_lies_outside_the_window_and_turns_inward_where_the_room_ends() {
        let ring = Ring::new(WINDOW, ROOM, 3, 8.0).unwrap();
        assert_eq!(ring.outer, Rect { x: 98, y: 49, w: 404, h: 303 }, "one pixel is free above");
        assert_eq!(ring.radius, 10.0);
        assert_eq!(Ring::new(WINDOW, WINDOW, 3, 0.0).unwrap().outer, WINDOW);
        assert_eq!(Ring::new(Rect { w: 10, ..WINDOW }, ROOM, 3, 8.0), None);
    }

    #[test]
    fn the_parts_cover_the_frame_once() {
        let ring = Ring::new(WINDOW, ROOM, 3, 8.0).unwrap();
        let parts = ring.parts();
        let holds = |p: &Rect, x, y| (p.x..p.x + p.w).contains(&x) && (p.y..p.y + p.h).contains(&y);
        let o = ring.outer;
        for y in o.y..o.y + o.h {
            for x in o.x..o.x + o.w {
                let count = parts.iter().filter(|p| holds(p, x, y)).count();
                assert!(count == 1 || count == 0 && ring.cover(x - o.x, y - o.y) == 0.0, "{x} {y}: {count}");
            }
        }
    }

    #[test]
    fn it_is_solid_with_round_corners() {
        let ring = Ring::new(WINDOW, ROOM, 3, 8.0).unwrap();
        let row: Vec<f32> = (0..5).map(|x| ring.cover(x, 150)).collect();
        assert_eq!(row, [1.0, 1.0, 1.0, 0.0, 0.0]);
        assert_eq!(ring.cover(0, 0), 0.0, "outside the round corner");
        assert_eq!(ring.cover(0, 0), ring.cover(ring.outer.w - 1, ring.outer.h - 1));
        assert!((0..10).any(|x| (0.1..0.9).contains(&ring.cover(x, 1))), "smooth edge");
        let square = Ring::new(WINDOW, ROOM, 3, 0.0).unwrap();
        assert_eq!((square.cover(0, 0), square.cover(3, 3)), (1.0, 0.0));
    }

    #[test]
    fn colors_are_multiplied_by_opacity() {
        let ring = Ring::new(WINDOW, ROOM, 3, 8.0).unwrap();
        let side = ring.parts()[2];
        let all = ring.pixels(side, Color::rgb(0xf54927));
        assert_eq!(all.len(), (side.w * side.h) as usize);
        assert!(all.iter().all(|&p| p == 0xfff5_4927));
        assert!(ring.pixels(ring.parts()[0], Color::rgb(0xffffff)).iter().all(|p| p >> 24 == p & 0xff));
    }
}
