//! Windows that belong to no workspace: they stay on screen, wherever the user goes, and get no tile. The user can add more.
//!
//! The list starts from GlazeWM's sample configuration (<https://github.com/glzr-io/glazewm>, GPL-3.0).

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowTextW};

use pilune_core::data::WindowId;
use pilune_core::desks::{AppRules, Fate};

/// `exe` is the file name without its ending.
fn listed(exe: &str, class: &str, title: &str) -> bool {
    let is = |name: &str| exe.eq_ignore_ascii_case(name);
    // "Picture in picture", "Picture-in-Picture", and so on.
    let floating_video = || {
        let title: Vec<char> = title.to_lowercase().chars().collect();
        let part = |at: usize, text: &str| text.chars().enumerate().all(|(i, c)| title.get(at + i) == Some(&c));
        (0..title.len()).any(|i| part(i, "picture") && part(i + 8, "in") && part(i + 11, "picture"))
    };
    is("zebar")
        || is("yasb")
        // The touch keyboard with the emoji panel, Click to Do, and other parts of Windows without a frame.
        || is("TextInputHost")
        || is("ClickToDo")
        || class == "Windows.UI.Core.CoreWindow"
        || (class.starts_with("Chrome_WidgetWin_1") || class.contains("MozillaDialogClass")) && floating_video()
        || is("PowerToys") && (class.contains("HwndWrapper[PowerToys.PowerAccent") || title.contains(" - Peek"))
        || title == "Command Palette" && class == "WinUIDesktopWin32WindowClass"
        || is("Lively") && class.contains("HwndWrapper")
        // Everything Office opens that is not a document.
        || is("EXCEL") && !class.contains("XLMAIN")
        || is("WINWORD") && !class.contains("OpusApp")
        || is("POWERPNT") && !class.contains("PPTFrameClass")
}

/// What to do with a window that just opened.
pub(crate) fn fate(id: WindowId, pid: u32, rules: &AppRules) -> Fate {
    let h = HWND(id as _);
    let text = |read: fn(HWND, &mut [u16]) -> i32| {
        let mut buf = [0; 256];
        let len = read(h, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..len])
    };
    // SAFETY: Both only write into the buffer they get. For another app's window Windows keeps the title itself.
    let (class, title) = unsafe { (text(|h, b| GetClassNameW(h, b)), text(|h, b| GetWindowTextW(h, b))) };
    let path = crate::apps::query_exe_and_start(pid).map(|p| p.0).unwrap_or_default();
    let file = path.rsplit('\\').next().unwrap_or_default();
    let exe = file.rsplit_once('.').map_or(file, |f| f.0);
    let fate = rules.fate(exe, &title);
    Fate { ignored: fate.ignored || listed(exe, &class, &title), ..fate }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_helpers_are_left_alone_and_their_apps_are_not() {
        assert!(listed("chrome", "Chrome_WidgetWin_1", "Picture in picture"));
        assert!(listed("firefox", "MozillaDialogClass", "Picture-in-Picture"));
        assert!(!listed("chrome", "Chrome_WidgetWin_1", "Pictures of cats - Google Chrome"));
        assert!(listed("excel", "bosa_sdm_XL9", "Format Cells") && !listed("EXCEL", "XLMAIN", "Book1 - Excel"));
        assert!(listed("PowerToys", "WinUIDesktopWin32WindowClass", "photo.png - Peek"));
        assert!(!listed("PowerToys", "WinUIDesktopWin32WindowClass", "PowerToys Settings"));
        assert!(listed("textinputhost", "", "") && listed("explorer", "Windows.UI.Core.CoreWindow", "Search"));
        assert!(!listed("CalculatorApp", "ApplicationFrameWindow", "Calculator"));
        assert!(!listed("notepad", "Notepad", "") && !listed("", "", ""));
    }
}
