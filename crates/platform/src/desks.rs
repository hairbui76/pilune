//! Pilune's own workspaces on the real desktop. [`pilune_core::desks`] decides, this hides, shows and moves the windows.
//!
//! One thread does it all: it hears about windows from Windows, takes commands and shows everything again when it ends.
//! It rests while GlazeWM runs, so the two never hide the same window.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use pilune_core::data::{WindowId, Workspace, WorkspaceRest};
use pilune_core::desks::{Desks, Seen, Then};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, GetCurrentThreadId, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, EnumWindows,
    GA_ROOTOWNER, GetAncestor, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    KillTimer, MSG, OBJID_WINDOW, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetTimer, WINEVENT_OUTOFCONTEXT, WM_APP,
    WM_TIMER,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::screens::Screen;
use crate::{apps, arrange, cloak, raise, screens};

/// Held while Pilune's workspaces are on. The keyboard hook asks for it, also from the helper with administrator rights.
const ACTIVE: PCWSTR = w!("Local\\Pilune.Workspaces");
/// GlazeWM holds this from its first moment, long before it answers on its socket.
const GLAZE: PCWSTR = w!("Global\\325d0ed7-7f60-4925-8d1b-aa287b26b218");
const TICK_MS: u32 = 500;
/// Events come in bursts.
const SETTLE_MS: u32 = 40;
/// GlazeWM may only be restarting.
const GLAZE_GONE: Duration = Duration::from_secs(10);
/// After a window closes, Windows picks the next one itself, even from another workspace.
const CLOSED: Duration = Duration::from_millis(150);
/// A window hidden right after it was shown may still take the keyboard this much later.
const QUICK: Duration = Duration::from_millis(500);
/// A window that keeps coming back is left on screen.
const STRIKES: u8 = 3;
const WM_WAKE: u32 = WM_APP + 1;

/// The workspaces, or why Pilune's own are off.
pub type Now = Result<Vec<Workspace>, WorkspaceRest>;

enum Cmd {
    Focus(usize),
    Send(usize),
    Back,
    Reveal(WindowId),
}

/// What the file holds: enough to show every window again and to put it back in its workspace.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Journal {
    desks: Desks,
    /// Every window that may be hidden, with its process.
    hidden: Vec<(WindowId, u32)>,
}

impl Journal {
    fn read(path: &Path) -> Self {
        fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn write(&self, path: &Path) -> std::io::Result<()> {
        // Written next to it first, so a crash never leaves half a file.
        let new = path.with_extension("new");
        fs::write(&new, serde_json::to_vec(self)?)?;
        fs::rename(new, path)
    }
}

pub fn journal_path(local: &Path) -> PathBuf {
    local.join("workspaces.json")
}

/// Show every window a Pilune that has ended left hidden. The workspaces stay in the file for the next start.
pub fn restore(path: &Path) {
    let mut journal = Journal::read(path);
    if journal.hidden.is_empty() {
        return;
    }
    // A window that cannot be shown now stays listed, so the next start tries again.
    journal.hidden.retain(|&(id, pid)| owner(id) == Some(pid) && cloak::is_hidden(id) && cloak::set(id, false).is_err());
    cloak::disconnect();
    let _ = journal.write(path);
}

fn mutex_exists(name: PCWSTR) -> bool {
    // SAFETY: The name is a constant that ends in NUL, and the handle is closed at once.
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, name) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            // It exists, but belongs to an app with administrator rights.
            Err(e) => e.code() == windows::Win32::Foundation::E_ACCESSDENIED,
        }
    }
}

/// Pilune's workspaces are on now.
pub fn active() -> bool {
    mutex_exists(ACTIVE)
}

fn glaze_runs() -> bool {
    mutex_exists(GLAZE)
}

struct Active(HANDLE);

impl Active {
    fn hold() -> Option<Self> {
        // SAFETY: The name is a constant that ends in NUL. `Drop` closes the handle.
        unsafe { CreateMutexW(None, false, ACTIVE) }.ok().map(Self)
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        // SAFETY: The handle is ours and closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub struct Engine {
    tx: Option<Sender<Cmd>>,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    /// `emit` gets the workspaces, or why there are none.
    pub fn start(
        journal: PathBuf,
        log: impl Fn(&str) + Send + 'static,
        emit: impl Fn(Now) + Send + 'static,
    ) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (ready, id) = mpsc::channel();
        let thread = thread::Builder::new().name("workspaces".into()).spawn(move || {
            screens::ensure_dpi_aware();
            let mut msg = MSG::default();
            // SAFETY: Makes this thread's message queue, so nothing posted from now on is lost.
            unsafe {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                let _ = ready.send(GetCurrentThreadId());
            }
            State::new(journal, Box::new(log), Box::new(emit)).run(&rx);
            cloak::disconnect();
        })?;
        let thread_id = id.recv().map_err(|_| std::io::ErrorKind::BrokenPipe)?;
        Ok(Self { tx: Some(tx), thread_id, thread: Some(thread) })
    }

    fn tell(&self, cmd: Cmd) {
        if self.tx.as_ref().is_some_and(|tx| tx.send(cmd).is_ok()) {
            self.wake();
        }
    }

    fn wake(&self) {
        // SAFETY: Posts a number to our own thread. If it has ended, Windows refuses.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_WAKE, WPARAM(0), LPARAM(0));
        }
    }

    pub fn focus(&self, desk: usize) {
        self.tell(Cmd::Focus(desk));
    }

    /// Move the window in use to this workspace.
    pub fn send(&self, desk: usize) {
        self.tell(Cmd::Send(desk));
    }

    pub fn back(&self) {
        self.tell(Cmd::Back);
    }

    /// Go to the workspace of a hidden window and bring it up. `false` when Pilune does not hide this window.
    pub fn reveal(&self, id: WindowId) -> bool {
        let ours = cloak::is_ours(id);
        if ours {
            self.tell(Cmd::Reveal(id));
        }
        ours
    }
}

impl Drop for Engine {
    /// Waits until every window is back on screen.
    fn drop(&mut self) {
        self.tx = None;
        self.wake();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

thread_local! {
    /// Events since the last look. Windows calls back on the thread that set the hook.
    static EVENTS: RefCell<Vec<(u32, WindowId, u32)>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, event: u32, h: HWND, object: i32, child: i32, _: u32, time: u32) {
    if object == OBJID_WINDOW.0 && child == CHILDID_SELF as i32 && !h.is_invalid() {
        let first = EVENTS.with_borrow_mut(|e| {
            e.push((event, h.0 as WindowId, time));
            e.len() == 1
        });
        if first {
            // Windows calls this from inside `GetMessageW`, which then goes on waiting.
            // SAFETY: Posts a number to this very thread.
            unsafe {
                let _ = PostThreadMessageW(GetCurrentThreadId(), WM_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

struct Hooks(Vec<HWINEVENTHOOK>);

impl Hooks {
    fn install() -> Self {
        let ranges = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_UNCLOAKED, EVENT_OBJECT_UNCLOAKED),
        ];
        // SAFETY: The callback is static and runs in this thread's message loop, nothing is loaded into other apps.
        Self(ranges.iter().map(|&(a, b)| unsafe { SetWinEventHook(a, b, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT) }).collect())
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        for h in self.0.drain(..) {
            // SAFETY: Set on this thread and removed once.
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
    }
}

fn hwnd(id: WindowId) -> HWND {
    HWND(id as *mut c_void)
}

fn owner(id: WindowId) -> Option<u32> {
    let mut pid = 0;
    // SAFETY: Only reads. A closed window gives 0.
    unsafe { GetWindowThreadProcessId(hwnd(id), Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// The main window a dialog belongs to, or the window itself.
fn root(id: WindowId) -> WindowId {
    // SAFETY: Only reads. A closed window gives an empty handle.
    let r = unsafe { GetAncestor(hwnd(id), GA_ROOTOWNER) };
    if r.is_invalid() { id } else { r.0 as WindowId }
}

fn foreground() -> WindowId {
    // SAFETY: Only reads.
    unsafe { GetForegroundWindow() }.0 as WindowId
}

/// Each main window with all visible windows that belong to it, itself included.
fn families() -> HashMap<WindowId, Vec<WindowId>> {
    unsafe extern "system" fn add(h: HWND, all: LPARAM) -> BOOL {
        // SAFETY: Points to the map below for the length of the call.
        let all = unsafe { &mut *(all.0 as *mut HashMap<WindowId, Vec<WindowId>>) };
        // SAFETY: Only reads.
        if unsafe { IsWindowVisible(h) }.as_bool() {
            let id = h.0 as WindowId;
            all.entry(root(id)).or_default().push(id);
        }
        BOOL(1)
    }
    let mut all = HashMap::new();
    // SAFETY: `EnumWindows` ends before `all` goes away.
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM((&raw mut all) as isize));
    }
    all
}

type Emit = Box<dyn Fn(Now)>;

struct State {
    path: PathBuf,
    log: Box<dyn Fn(&str)>,
    emit: Emit,
    desks: Desks,
    screens: Vec<Screen>,
    /// `None` while GlazeWM runs or hiding does not work.
    active: Option<Active>,
    broken: bool,
    glaze_seen: Option<Instant>,
    began: Instant,
    closed: Option<Instant>,
    /// Time of the last switch in Windows' own milliseconds. An older event is about the workspace before it.
    switched: u32,
    strikes: HashMap<WindowId, u8>,
    /// Hidden right after they were shown, see [`QUICK`].
    quick: HashMap<WindowId, Instant>,
    #[cfg(test)]
    only: Vec<WindowId>,
    last: Option<Now>,
    settle: usize,
}

impl State {
    fn new(path: PathBuf, log: Box<dyn Fn(&str)>, emit: Emit) -> Self {
        // Left over from a crash that nothing cleaned up.
        restore(&path);
        let desks = Journal::read(&path).desks.checked();
        Self {
            path,
            log,
            emit,
            desks,
            screens: vec![],
            active: None,
            broken: false,
            glaze_seen: None,
            began: Instant::now(),
            closed: None,
            switched: 0,
            strikes: HashMap::new(),
            quick: HashMap::new(),
            #[cfg(test)]
            only: vec![],
            last: None,
            settle: 0,
        }
    }

    fn now(&self) -> u64 {
        self.began.elapsed().as_millis() as u64
    }

    fn run(mut self, rx: &Receiver<Cmd>) {
        let _hooks = Hooks::install();
        // SAFETY: Thread timers without a window, removed below.
        let tick = unsafe { SetTimer(None, 0, TICK_MS, None) };
        self.check_glaze();
        let mut msg = MSG::default();
        // SAFETY: The loop of this thread's own queue.
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            if msg.message == WM_TIMER && msg.wParam.0 == tick {
                self.tick();
            } else {
                self.message(&msg);
            }
            loop {
                match rx.try_recv() {
                    Ok(cmd) => self.command(cmd),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        // SAFETY: Removes the timer set above.
                        unsafe {
                            let _ = KillTimer(None, tick);
                        }
                        self.stop_settling();
                        self.show_all();
                        return;
                    }
                }
            }
            self.events();
        }
        self.show_all();
    }

    fn message(&mut self, msg: &MSG) {
        if msg.message == WM_TIMER && msg.wParam.0 == self.settle {
            self.stop_settling();
            self.sync();
        } else {
            // SAFETY: A message this thread just took.
            unsafe { DispatchMessageW(msg) };
        }
    }

    fn later(&mut self) {
        if self.settle == 0 {
            // SAFETY: Thread timer without a window.
            self.settle = unsafe { SetTimer(None, 0, SETTLE_MS, None) };
        }
    }

    fn stop_settling(&mut self) {
        let id = std::mem::take(&mut self.settle);
        if id != 0 {
            // SAFETY: Set by `later`.
            unsafe {
                let _ = KillTimer(None, id);
            }
        }
    }

    fn tick(&mut self) {
        self.check_glaze();
        if self.active.is_none() {
            return;
        }
        // Win+Shift+arrow moves a window without an event of its own.
        let id = root(foreground());
        let moved = self.desks.holds(id) && self.display_of(id).is_some_and(|d| self.desks.display_of(id) != Some(d));
        if moved || !self.desks.astray().is_empty() || self.displays_changed() {
            self.later();
        }
    }

    fn check_glaze(&mut self) {
        if self.broken {
            return;
        }
        if glaze_runs() {
            self.glaze_seen = Some(Instant::now());
            if self.active.take().is_some() {
                self.show_all();
            }
            self.tell(Err(WorkspaceRest::Glazewm));
        } else if self.active.is_none() && self.glaze_seen.is_none_or(|at| at.elapsed() >= GLAZE_GONE) {
            self.active = Active::hold();
            self.strikes.clear();
            self.sync();
            // Put back after a restart, but the user may have gone on in a window from another workspace.
            let id = foreground();
            if cloak::is_ours(id) {
                let now = self.now();
                let then = self.desks.reveal(now, root(id)).unwrap_or_default();
                self.switch(then);
            }
        }
    }

    fn display_of(&self, id: WindowId) -> Option<usize> {
        // SAFETY: Only looks up the display.
        let m = unsafe { MonitorFromWindow(hwnd(id), MONITOR_DEFAULTTONEAREST) }.0 as isize;
        self.screens.iter().position(|s| s.handle == m)
    }

    fn displays_changed(&self) -> bool {
        screens::handles().is_some_and(|now| now.len() != self.screens.len() || self.screens.iter().any(|s| !now.contains(&s.handle)))
    }

    /// Look at the real windows and make them match.
    fn sync(&mut self) {
        if self.active.is_none() {
            return;
        }
        if self.screens.is_empty() || self.displays_changed() {
            match screens::screens() {
                Ok(list) if !list.is_empty() => self.screens = list,
                // Between two display setups there may be none.
                _ => return self.later(),
            }
        }
        self.desks.displays(&self.screens.iter().map(|s| s.key.clone()).collect::<Vec<_>>());
        for id in cloak::ours() {
            if owner(id).is_none() {
                cloak::forget(id);
            } else if !cloak::is_hidden(id) {
                // Explorer restarted, or the app came back by itself.
                cloak::forget(id);
                *self.strikes.entry(root(id)).or_default() += 1;
            }
        }
        // SAFETY: Only reads.
        let own = unsafe { GetCurrentProcessId() };
        let mut seen: Vec<Seen> = vec![];
        for h in apps::enumerate_app_windows(&[]) {
            let id = root(h.0 as WindowId);
            let Some(pid) = owner(id).filter(|&p| p != own) else { continue };
            if seen.iter().any(|s| s.id == id) {
                continue;
            }
            #[cfg(test)]
            if !self.only.contains(&id) {
                continue;
            }
            let Some(display) = self.display_of(h.0 as WindowId) else { continue };
            // SAFETY: Only reads.
            let minimized = unsafe { IsIconic(h) }.as_bool();
            seen.push(Seen { id, pid, display, minimized });
        }
        // The list runs from front to back, and what comes in last counts as last used.
        seen.reverse();
        let now = self.now();
        // SAFETY: Only reads.
        self.desks.sync(now, &seen, |id, pid| unsafe { IsWindow(Some(hwnd(id))) }.as_bool() && owner(id) == Some(pid));
        self.apply(Then::default());
    }

    fn command(&mut self, cmd: Cmd) {
        if self.active.is_none() {
            return;
        }
        // A window opened a moment ago has to be known before the switch.
        self.sync();
        let now = self.now();
        let then = match cmd {
            Cmd::Focus(n) => self.desks.focus(now, n),
            Cmd::Send(n) => self.desks.send(now, root(foreground()), n),
            Cmd::Back => self.desks.back(now),
            Cmd::Reveal(id) => match self.desks.reveal(now, root(id)) {
                Some(then) => then,
                None => Then { front: Some(id), desktop: false },
            },
        };
        self.switch(then);
    }

    fn switch(&mut self, then: Then) {
        if then == Then::default() {
            return;
        }
        // SAFETY: Only reads the clock events are stamped with.
        self.switched = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
        self.strikes.clear();
        self.apply(then);
    }

    /// Show what belongs on screen, bring up the window to work in, then hide the rest. In this order the screen is never empty.
    fn apply(&mut self, then: Then) {
        let families = families();
        let away: Vec<WindowId> =
            self.desks.hidden().into_iter().map(|w| w.0).filter(|id| self.strikes.get(id).is_none_or(|&n| n < STRIKES)).collect();
        let hide: Vec<WindowId> = away.iter().filter_map(|id| families.get(id)).flatten().copied().collect();
        let keep: HashSet<WindowId> = hide.iter().copied().collect();
        let ours = cloak::ours();
        let show: Vec<WindowId> = ours.iter().copied().filter(|id| !keep.contains(id)).collect();
        let (wait, hide): (Vec<WindowId>, Vec<WindowId>) =
            hide.into_iter().filter(|id| !ours.contains(id)).partition(|&id| cloak::is_landing(id));
        let hide: Vec<WindowId> = hide.into_iter().filter(|&id| !cloak::is_hidden(id)).collect();
        if !wait.is_empty() {
            self.later();
        }

        if (!show.is_empty() || !hide.is_empty() || !matches!(self.last, Some(Ok(_)))) && !self.save(ours.iter().chain(&hide)) {
            // Never hide a window that a crash would lose.
            return self.give_up("cannot write the workspace file");
        }
        for id in show {
            if let Err(e) = cloak::set(id, false) {
                (self.log)(&format!("show {id:#x}: {e}"));
            }
        }
        self.bring_home();
        if let Some(id) = then.front {
            raise::ask(id, true);
        } else if then.desktop {
            raise::desktop();
        } else if hide.contains(&foreground()) {
            self.refocus();
        }
        self.quick.retain(|_, at| at.elapsed() < QUICK);
        let mut failed = None;
        for &id in &hide {
            if cloak::is_coming(id) {
                self.quick.insert(root(id), Instant::now());
            }
            if let Err(e) = cloak::set(id, true) {
                // A dialog may follow its main window without being asked.
                if !cloak::is_hidden(id) {
                    self.strikes.insert(root(id), STRIKES);
                    failed = Some(e);
                }
            }
        }
        if let Some(e) = failed {
            (self.log)(&format!("hide: {e}"));
            if cloak::ours().is_empty() && hide.len() > 1 {
                return self.give_up("Windows no longer hides windows for Pilune");
            }
        }
        self.tell(Ok(self.desks.list()));
    }

    /// The keyboard goes to the workspace on screen.
    fn refocus(&self) {
        match self.desks.front() {
            Some(id) => raise::ask(id, true),
            None => raise::desktop(),
        }
    }

    fn give_up(&mut self, why: &str) {
        (self.log)(why);
        self.broken = true;
        self.active = None;
        self.show_all();
        self.tell(Err(WorkspaceRest::Broken));
    }

    fn save<'a>(&self, hidden: impl Iterator<Item = &'a WindowId>) -> bool {
        let hidden = hidden.filter_map(|&id| Some((id, owner(id)?))).collect();
        Journal { desks: self.desks.clone(), hidden }.write(&self.path).is_ok()
    }

    /// Move windows that sit on another display than their workspace.
    fn bring_home(&self) {
        let list = self.desks.astray();
        if list.is_empty() {
            return;
        }
        let screens: arrange::Screens = self.screens.iter().map(|s| (s.info.rect, s.info.scale)).collect();
        // It waits for apps to follow a change of scale.
        let _ = thread::Builder::new().name("workspace-move".into()).spawn(move || arrange::to_displays(&list, &screens));
    }

    fn show_all(&mut self) {
        for id in cloak::ours() {
            if owner(id).is_none() {
                cloak::forget(id);
            } else if let Err(e) = cloak::set(id, false) {
                (self.log)(&format!("show {id:#x}: {e}"));
            }
        }
        self.save(cloak::ours().iter());
    }

    fn tell(&mut self, now: Now) {
        if self.last.as_ref() != Some(&now) {
            self.last = Some(now.clone());
            (self.emit)(now);
        }
    }

    fn events(&mut self) {
        let events = EVENTS.take();
        if self.active.is_none() {
            return;
        }
        for (event, id, time) in events {
            match event {
                EVENT_SYSTEM_FOREGROUND => self.fronted(id, time),
                EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE | EVENT_SYSTEM_MINIMIZESTART => {
                    if self.desks.holds(id) {
                        self.closed = Some(Instant::now());
                        self.later();
                    }
                }
                EVENT_OBJECT_SHOW => {
                    // Most of these are menus, tooltips and controls inside a window.
                    // SAFETY: Only reads.
                    if unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd(id)) }.is_err() || self.desks.holds(root(id)) {
                        self.later();
                    }
                }
                _ => self.later(),
            }
        }
    }

    /// Another window came to the front.
    fn fronted(&mut self, id: WindowId, time: u32) {
        // It may be gone again, or be from before the last switch.
        if id != foreground() || (time.wrapping_sub(self.switched) as i32) < 0 {
            return;
        }
        let main = root(id);
        if !self.desks.holds(main) {
            return self.later();
        }
        if !cloak::is_ours(id) && !cloak::is_ours(main) {
            self.desks.used(main);
            return self.tell(Ok(self.desks.list()));
        }
        // It took the keyboard for the switch before the last one.
        if self.quick.get(&main).is_some_and(|at| at.elapsed() < QUICK) {
            return self.refocus();
        }
        let then = if self.closed.is_some_and(|at| at.elapsed() < CLOSED) {
            let front = self.desks.front();
            Then { front, desktop: front.is_none() }
        } else {
            let now = self.now();
            self.desks.reveal(now, main).unwrap_or_default()
        };
        self.switch(then);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, FindWindowExW, PM_REMOVE, PeekMessageW, PostQuitMessage, SW_SHOWNOACTIVATE, ShowWindow, WINDOW_EX_STYLE, WM_CLOSE, WS_OVERLAPPEDWINDOW, WS_POPUPWINDOW,
        PostMessageW,
    };

    #[test]
    fn a_damaged_or_missing_file_restores_nothing_and_stays_readable() {
        let dir = std::env::temp_dir().join(format!("pilune-desks-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = journal_path(&dir);
        restore(&path);
        assert!(!path.exists());
        fs::write(&path, b"{ half").unwrap();
        restore(&path);
        assert!(Journal::read(&path).hidden.is_empty());
        // A window number that no longer exists, or belongs to another process now, is dropped.
        Journal { desks: Desks::default(), hidden: vec![(1, 4)] }.write(&path).unwrap();
        restore(&path);
        assert!(Journal::read(&path).hidden.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    fn wait(what: &str, done: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < end, "{what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// The window, or the app inside it when Windows draws the frame, runs this program.
    fn runs(id: WindowId, exe: &str) -> bool {
        let is = |id| {
            let path = owner(id).filter(|&pid| pid != std::process::id()).and_then(apps::query_exe_and_start);
            path.is_some_and(|(path, _)| path.rsplit('\\').next().is_some_and(|name| name.eq_ignore_ascii_case(exe)))
        };
        let mut child = None;
        is(id)
            || std::iter::from_fn(|| {
                // SAFETY: Only reads the list of child windows. Fails when there are no more.
                child = unsafe { FindWindowExW(Some(hwnd(id)), child, None, None) }.ok();
                child
            })
            .any(|h| is(h.0 as WindowId))
    }

    /// Only a window of this program counts, because the test closes it. The windows of the person stay out of it.
    fn open(app: &str, exe: &str) -> WindowId {
        let before: Vec<_> = apps::enumerate_app_windows(&[]).into_iter().map(|h| h.0 as WindowId).collect();
        let mut child = std::process::Command::new(app).spawn().unwrap();
        thread::spawn(move || child.wait());
        let find = || {
            let all = apps::enumerate_app_windows(&[]).into_iter().map(|h| h.0 as WindowId);
            all.filter(|id| !before.contains(id)).find(|&id| runs(id, exe))
        };
        wait(exe, || find().is_some());
        thread::sleep(Duration::from_millis(500));
        let id = find().unwrap();
        println!("{exe}: window {id:#x}, process {:?}", owner(id));
        id
    }

    fn close(id: WindowId) {
        // SAFETY: Asks our own Character Map or Calculator to close.
        unsafe { PostMessageW(Some(hwnd(id)), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap() };
    }

    /// Closes what the test opened, also when it fails.
    struct Opened(Vec<WindowId>);

    impl Drop for Opened {
        fn drop(&mut self) {
            for &id in &self.0 {
                let _ = cloak::set(id, false);
                close(id);
            }
        }
    }

    const RESTORE: &str = "PILUNE_TEST_RESTORE";

    /// The guard restores on its main thread and then has to go away, or its exe stays locked.
    #[test]
    #[ignore = "real desktop"]
    fn a_process_that_restored_windows_ends() {
        // The process started below. With one test thread it runs on the main thread, like the guard.
        if let Some(path) = std::env::var_os(RESTORE) {
            return restore(Path::new(&path));
        }
        let dir = std::env::temp_dir().join(format!("pilune-guard-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = journal_path(&dir);
        let id = open("charmap.exe", "charmap.exe");
        let _opened = Opened(vec![id]);
        cloak::set(id, true).unwrap();
        Journal { desks: Desks::default(), hidden: vec![(id, owner(id).unwrap())] }.write(&path).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["a_process_that_restored_windows_ends", "--include-ignored", "--test-threads=1"])
            .env(RESTORE, &path)
            .spawn()
            .unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let mut ended = None;
        while ended.is_none() && Instant::now() < end {
            thread::sleep(Duration::from_millis(20));
            ended = child.try_wait().unwrap();
        }
        if ended.is_none() {
            let _ = child.kill();
        }
        // It has ended, or cannot end at all. Waiting for that one would hang the test too.
        thread::spawn(move || child.wait());
        fs::remove_dir_all(dir).unwrap();
        assert!(ended.is_some_and(|s| s.success()), "{ended:?}");
        wait("shown by the other process", || !cloak::is_hidden(id));
    }

    /// Runs the engine on this thread for a while.
    fn pump(s: &mut State, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            let mut msg = MSG::default();
            // SAFETY: Takes messages of this thread.
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                s.message(&msg);
                s.events();
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Like the test below. The engine only gets to see these two windows.
    #[test]
    #[ignore = "real desktop"]
    fn a_quick_switch_away_and_back_ends_where_the_person_went() {
        let dir = std::env::temp_dir().join(format!("pilune-quick-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut ours = Opened(vec![]);
        ours.0.push(open("charmap.exe", "charmap.exe"));
        ours.0.push(open("calc.exe", "CalculatorApp.exe"));
        let _hooks = Hooks::install();
        let mut s = State::new(journal_path(&dir), Box::new(|e| println!("log: {e}")), Box::new(|_| {}));
        s.only.clone_from(&ours.0);
        s.active = Active::hold();
        s.sync();
        let now = s.now();
        let then = s.desks.send(now, ours.0[1], 1);
        s.switch(then);
        pump(&mut s, 800);
        let mut wrong = vec![];
        for gap in [0, 5, 15, 30, 60, 90, 120, 160, 250, 400] {
            for (there, home) in [(1, 0), (0, 1)] {
                s.command(Cmd::Focus(home));
                pump(&mut s, 1200);
                s.command(Cmd::Focus(there));
                pump(&mut s, gap);
                s.command(Cmd::Focus(home));
                pump(&mut s, 1200);
                let hidden = [cloak::is_hidden(ours.0[0]), cloak::is_hidden(ours.0[1])];
                let front = s.desks.front();
                let ok = hidden == [home == 1, home == 0] && front == Some(ours.0[home]);
                println!("gap {gap} home {home}: hidden {hidden:?} front {front:?} keyboard {:#x} ok {ok}", foreground());
                if !ok {
                    wrong.push((gap, home));
                }
            }
        }
        s.active = None;
        s.show_all();
        drop(ours);
        fs::remove_dir_all(dir).unwrap();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// Needs a real Windows 11 desktop. Opens and closes its own Character Map and Calculator, no other window is touched.
    #[test]
    #[ignore = "real desktop"]
    fn hides_and_restores_real_windows() {
        let dir = std::env::temp_dir().join(format!("pilune-cloak-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = journal_path(&dir);

        let (tx, rx) = mpsc::channel();
        let ui = thread::spawn(move || {
            // SAFETY: Windows of this thread, gone when it ends.
            unsafe {
                let make = |style, parent: Option<HWND>| {
                    let h = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("Pilune test"), style, 200, 200, 400, 300, parent, None, None, None).unwrap();
                    let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                    h
                };
                let main = make(WS_OVERLAPPEDWINDOW, None);
                let dialog = make(WS_POPUPWINDOW, Some(main));
                tx.send((main.0 as WindowId, dialog.0 as WindowId, GetCurrentThreadId())).unwrap();
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    if msg.message == WM_WAKE {
                        PostQuitMessage(0);
                    }
                    DispatchMessageW(&msg);
                }
            }
        });
        let (main, dialog, tid) = rx.recv().unwrap();
        thread::sleep(Duration::from_millis(500));
        assert_eq!(root(dialog), main);
        let at = Instant::now();
        let hid = cloak::set(main, true);
        println!("main: {hid:?} in {:?}, hidden {}, dialog follows {}", at.elapsed(), cloak::is_hidden(main), cloak::is_hidden(dialog));
        let own = cloak::set(dialog, true);
        println!("dialog by itself: {own:?}, hidden {}", cloak::is_hidden(dialog));
        cloak::set(main, false).unwrap();
        let _ = cloak::set(dialog, false);
        wait("shown again", || !cloak::is_hidden(main) && !cloak::is_hidden(dialog));

        for (app, exe) in [("charmap.exe", "charmap.exe"), ("calc.exe", "CalculatorApp.exe")] {
            let id = open(app, exe);
            let _opened = Opened(vec![id]);
            let pid = owner(id).unwrap();
            let at = Instant::now();
            let hid = cloak::set(id, true);
            println!("{app}: {hid:?} in {:?}, hidden {}", at.elapsed(), cloak::is_hidden(id));
            assert!(cloak::is_hidden(id));
            assert!(apps::enumerate_app_windows(&[]).iter().any(|h| h.0 as WindowId == id), "still listed for Alt+Tab");
            // What the guard does after a crash: it knows only the file.
            cloak::forget(id);
            Journal { desks: Desks::default(), hidden: vec![(id, pid)] }.write(&path).unwrap();
            restore(&path);
            assert!(cloak::is_coming(id));
            wait("shown after a crash", || !cloak::is_hidden(id));
        }
        // SAFETY: Ends the loop above.
        unsafe { PostThreadMessageW(tid, WM_WAKE, WPARAM(0), LPARAM(0)).unwrap() };
        ui.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}
