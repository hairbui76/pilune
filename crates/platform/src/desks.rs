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

use pilune_core::color::Color;
use pilune_core::config::{WindowCorners, CursorJump};
use pilune_core::data::{Rect, WindowId, Workspace, WorkspaceRest};
use pilune_core::desks::{AppRules, Area, Desks, Fate, Place, Rules, Seen, Then, Tile};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, GetCurrentThreadId, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_SHOW,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
    EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, EnumWindows, GA_ROOTOWNER, GUI_INMOVESIZE, GUITHREADINFO, GW_OWNER, GWL_EXSTYLE, GWL_STYLE,
    GetAncestor, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetMessageW, GetWindow, GetWindowLongPtrW, GetWindowThreadProcessId,
    HWND_TOP, IsIconic, IsWindow, IsWindowVisible, KillTimer, MSG, OBJID_WINDOW, PM_NOREMOVE, PeekMessageW, PostMessageW,
    PostThreadMessageW, SW_MAXIMIZE, SetCursorPos, WindowFromPoint, SW_SHOWNOACTIVATE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetTimer,
    SetWindowPos, WINEVENT_OUTOFCONTEXT, WM_APP, WM_CLOSE, WM_TIMER, WS_EX_APPWINDOW, WS_THICKFRAME,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::dress::{self, Changed, Dress};
use crate::outline::{Around, Outline};
use crate::screens::Screen;
use crate::{apps, arrange, cloak, ignore, raise, screens};

/// Held while Pilune's workspaces are on. The keyboard hook asks for it, also from the helper with administrator rights.
const ACTIVE: PCWSTR = w!("Local\\Pilune.Workspaces");
/// Held while the user has paused tiling and its keys.
const PAUSED: PCWSTR = w!("Local\\Pilune.Workspaces.Paused");
/// Held while keys without Alt resize the window.
const RESIZING: PCWSTR = w!("Local\\Pilune.Workspaces.Resizing");
/// GlazeWM holds this from its first moment, long before it answers on its socket.
const GLAZE: PCWSTR = w!("Global\\325d0ed7-7f60-4925-8d1b-aa287b26b218");
const TICK_MS: u32 = 500;
const HOVER_MS: u32 = 80;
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
/// For this long after a switch the window just left may still have the keyboard.
const LEFT_MS: u32 = 300;
/// An app gets this long to take the place it was given.
const SETTLED: Duration = Duration::from_millis(150);
/// A window that will not take its place is asked this often, then left as it is for a while.
const TRIES: u8 = 4;
/// How long an app may take to tell its smallest size.
const LEAST_MS: u32 = 40;
const REST: Duration = Duration::from_secs(10);
/// The mouse has to pull a tile this far to take it out.
const PULL: i32 = 10;
const WM_WAKE: u32 = WM_APP + 1;

/// The workspaces, or why Pilune's own are off.
pub type Now = Result<Vec<Workspace>, WorkspaceRest>;

/// What the user can change while the workspaces run.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// Only the primary display has workspaces.
    pub primary_only: bool,
    /// The display each empty workspace opens on.
    pub bound: [Option<usize>; pilune_core::desks::COUNT],
    /// Picking the workspace in use goes back to the one before.
    pub toggle: bool,
    /// `None` leaves windows where they are.
    pub rules: Option<Rules>,
    /// Colors for the frame of the window in use and of the others. `None` leaves it to Windows.
    pub borders: [Option<Color>; 2],
    /// How thick the frame of the window in use is, in pixels at 100%. Windows itself draws one pixel.
    pub border_width: u16,
    /// How solid the window in use and the others are.
    pub alphas: [u8; 2],
    pub corners: WindowCorners,
    pub no_titles: bool,
    pub jump: CursorJump,
    /// The window under the mouse gets the keyboard.
    pub follow: bool,
    pub apps: AppRules,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            primary_only: false,
            bound: Default::default(),
            toggle: false,
            rules: None,
            borders: [None; 2],
            border_width: 0,
            alphas: [255; 2],
            corners: WindowCorners::Auto,
            no_titles: false,
            jump: CursorJump::Off,
            follow: false,
            apps: AppRules::default(),
        }
    }
}

enum Cmd {
    Tile(Tile),
    Options(Box<Options>),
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
    /// Every window that may look different because of Pilune.
    painted: Vec<Changed>,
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

/// Show every window a Pilune that has ended left hidden, and give the windows their own look back. The workspaces stay in the file for the next start.
pub fn restore(path: &Path) {
    let mut journal = Journal::read(path);
    if journal.hidden.is_empty() && journal.painted.is_empty() {
        return;
    }
    journal.painted.drain(..).filter(|c| owner(c.id) == Some(c.pid)).for_each(|c| c.undo());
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

pub fn paused() -> bool {
    mutex_exists(PAUSED)
}

pub fn resizing() -> bool {
    mutex_exists(RESIZING)
}

fn glaze_runs() -> bool {
    mutex_exists(GLAZE)
}

struct Active(HANDLE);

impl Active {
    fn hold(name: PCWSTR) -> Option<Self> {
        // SAFETY: The name is a constant that ends in NUL. `Drop` closes the handle.
        unsafe { CreateMutexW(None, false, name) }.ok().map(Self)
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
        options: Options,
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
            State::new(journal, options, Box::new(log), Box::new(emit)).run(&rx);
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

    pub fn tile(&self, what: Tile) {
        self.tell(Cmd::Tile(what));
    }

    pub fn options(&self, options: Options) {
        self.tell(Cmd::Options(options.into()));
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
            // A moving window sends many of these.
            if event == EVENT_OBJECT_LOCATIONCHANGE && e.last().is_some_and(|l| (l.0, l.1) == (event, h.0 as WindowId)) {
                return false;
            }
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
            (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_UNCLOAKED, EVENT_OBJECT_UNCLOAKED),
        ];
        Self::on(&ranges)
    }

    /// Where windows are matters only for tiles, and there are many of these events.
    fn places() -> Self {
        Self::on(&[(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE)])
    }

    fn on(ranges: &[(u32, u32)]) -> Self {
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

/// The window to measure and move. Some apps own their main window with one nobody sees.
fn face(id: WindowId, seen: HWND) -> HWND {
    // SAFETY: Only reads.
    if unsafe { IsWindowVisible(hwnd(id)) }.as_bool() { hwnd(id) } else { seen }
}

/// The mouse or the keyboard is moving this window now.
fn in_hand(id: WindowId) -> bool {
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: Only reads. `info` has the size it says.
    unsafe {
        let thread = GetWindowThreadProcessId(hwnd(id), None);
        thread != 0 && GetGUIThreadInfo(thread, &mut info).is_ok() && info.flags.contains(GUI_INMOVESIZE)
    }
}

fn near(a: Rect, b: Rect) -> bool {
    // Windows rounds the edge it draws.
    [a.x - b.x, a.y - b.y, a.w - b.w, a.h - b.h].iter().all(|d| d.abs() <= 1)
}

type Emit = Box<dyn Fn(Now)>;

/// A window was told to go somewhere.
struct Told {
    place: Place,
    tries: u8,
    at: Instant,
}

struct Drag {
    id: WindowId,
    from: Rect,
    zoomed: bool,
    /// Out of its tile.
    lifted: bool,
}

struct State {
    path: PathBuf,
    log: Box<dyn Fn(&str)>,
    emit: Emit,
    desks: Desks,
    options: Options,
    screens: Vec<Screen>,
    /// The window to move for each main window, when that is another one.
    faces: HashMap<WindowId, HWND>,
    /// Looked up once for each window.
    fates: HashMap<(WindowId, u32), Fate>,
    told: HashMap<WindowId, Told>,
    /// On their way to filling a display without workspaces.
    fill: HashSet<WindowId>,
    painted: HashMap<WindowId, Dress>,
    /// Timer and last place of the mouse, while the keyboard follows it.
    hover: usize,
    mouse: (POINT, WindowId),
    /// The window the mouse was moved to, until the keyboard went there.
    moved_to: Option<WindowId>,
    outline: Outline,
    drag: Option<Drag>,
    /// A window the mouse just brought in from outside the workspaces, with the pointer and if it is maximized.
    landing: Option<(WindowId, (i32, i32), bool)>,
    /// The last window in use that was seen on the primary display without a workspace.
    entered: Option<WindowId>,
    /// Came to the front with the time of that, but had no keyboard yet.
    late: Option<(WindowId, u32)>,
    /// The display each window was on when it told its smallest size, and that size.
    leasts: HashMap<WindowId, (usize, (i32, i32))>,
    paused: Option<Active>,
    /// The window being resized with the keys.
    resizing: Option<(WindowId, Active)>,
    /// While tiling is on.
    places: Option<Hooks>,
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
    fn new(path: PathBuf, options: Options, log: Box<dyn Fn(&str)>, emit: Emit) -> Self {
        // Left over from a crash that nothing cleaned up.
        restore(&path);
        let mut desks = Journal::read(&path).desks.checked();
        desks.rules(options.rules);
        desks.bind(options.bound);
        Self {
            path,
            log,
            emit,
            desks,
            screens: vec![],
            faces: HashMap::new(),
            fates: HashMap::new(),
            told: HashMap::new(),
            fill: HashSet::new(),
            painted: HashMap::new(),
            hover: 0,
            mouse: Default::default(),
            moved_to: None,
            outline: Outline::default(),
            drag: None,
            landing: None,
            entered: None,
            late: None,
            leasts: HashMap::new(),
            paused: None,
            resizing: None,
            places: options.rules.map(|_| Hooks::places()),
            options,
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
        self.watch_mouse();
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
        } else if msg.message == WM_TIMER && self.hover != 0 && msg.wParam.0 == self.hover {
            if self.active.is_some() {
                self.hover();
            }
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
        if self.drag.as_ref().is_some_and(|d| !in_hand(d.id)) {
            // Its end went unheard.
            self.let_go();
        }
        // Win+Shift+arrow moves a window without an event of its own.
        let id = root(foreground());
        let moved = self.desks.holds(id) && self.display_of(id).is_some_and(|d| self.desks.display_of(id) != Some(d));
        let entered = self.options.primary_only && !self.desks.holds(id) && self.display_of(id) == Some(0);
        // Settings and windows left alone stay outside, so one look is enough.
        let entered = entered && self.entered.replace(id) != Some(id);
        if !entered && self.display_of(id) != Some(0) {
            self.entered = None;
        }
        if moved || entered || !self.desks.astray().is_empty() || self.displays_changed() {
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
                (self.drag, self.paused, self.resizing) = (None, None, None);
                self.show_all();
            }
            self.tell(Err(WorkspaceRest::Glazewm));
        } else if self.active.is_none() && self.glaze_seen.is_none_or(|at| at.elapsed() >= GLAZE_GONE) {
            self.active = Active::hold(ACTIVE);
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
            || self.screens.iter().any(|s| screens::work_of(s.handle).is_some_and(|now| now != (s.info.rect, s.work)))
    }

    /// The displays that have workspaces. The primary one comes first.
    fn used_screens(&self) -> &[Screen] {
        if self.options.primary_only { &self.screens[..self.screens.len().min(1)] } else { &self.screens }
    }

    /// Look at the real windows and make them match.
    fn sync(&mut self) {
        if self.active.is_none() {
            return;
        }
        if self.screens.is_empty() || self.displays_changed() {
            match screens::screens() {
                Ok(list) if !list.is_empty() => {
                    self.screens = list;
                    // Every tile has a new place, also one that did not follow before.
                    self.told.clear();
                }
                // Between two display setups there may be none.
                _ => return self.later(),
            }
        }
        let keys: Vec<_> = self.used_screens().iter().map(|s| s.key.clone()).collect();
        self.desks.displays(self.now(), &keys);
        let area = |s: &Screen| Area { full: s.info.rect, work: s.work, scale: s.info.scale };
        self.desks.areas(self.used_screens().iter().map(area).collect());
        if let Some((id, time)) = self.late.take()
            && id == foreground()
        {
            self.fronted(id, time);
        }
        // An app that brings its window to the front, as for a link, makes Windows show it.
        // After one closes, Windows itself picks the next and does not care about workspaces.
        let picked = self.closed.is_some_and(|at| at.elapsed() < QUICK);
        let mut called = false;
        // SAFETY: Only reads the clock events are stamped with.
        let since = unsafe { windows::Win32::System::SystemInformation::GetTickCount() }.wrapping_sub(self.switched);
        for id in cloak::ours() {
            if owner(id).is_none() {
                cloak::forget(id);
            } else if !cloak::is_hidden(id) {
                let main = root(id);
                if main == root(foreground()) && self.desks.is_elsewhere(main) && since > LEFT_MS && !picked && !self.is_quick(main) {
                    called = true;
                    cloak::forget(id);
                    continue;
                }
                // Explorer restarted, or the app came back by itself.
                cloak::forget(id);
                *self.strikes.entry(root(id)).or_default() += 1;
            }
        }
        self.desks.hand(self.drag.as_ref().map(|d| d.id));
        // SAFETY: Only reads.
        let own = unsafe { GetCurrentProcessId() };
        let mut seen: Vec<Seen> = vec![];
        let before = std::mem::take(&mut self.faces);
        for h in apps::enumerate_app_windows(&[]) {
            let id = root(h.0 as WindowId);
            let Some(pid) = owner(id).filter(|&p| p != own || cfg!(test)) else { continue };
            if seen.iter().any(|s| s.id == id) {
                continue;
            }
            #[cfg(test)]
            if !self.only.contains(&id) {
                continue;
            }
            let fate = *self.fates.entry((id, pid)).or_insert_with(|| ignore::fate(id, pid, &self.options.apps));
            if fate.ignored {
                continue;
            }
            let Some(display) = self.display_of(h.0 as WindowId) else { continue };
            // A display without workspaces has no number the desks know.
            let display = if display < self.used_screens().len() { display } else { usize::MAX };
            let face = face(id, h);
            if face != hwnd(id) {
                self.faces.insert(id, face);
            }
            // SAFETY: Only reads.
            let (minimized, style) = unsafe { (IsIconic(face).as_bool(), GetWindowLongPtrW(face, GWL_STYLE) as u32) };
            let rect = arrange::visible(face).unwrap_or_default();
            seen.push(Seen { id, pid, display, minimized, zoomed: arrange::zoomed(face), fixed: style & WS_THICKFRAME.0 == 0, rect, float: fate.float, desk: fate.desk, least: self.least(id, face, display, minimized) });
        }
        // The list runs from front to back, and what comes in last counts as last used.
        seen.reverse();
        let now = self.now();
        // SAFETY: Only reads.
        let alive = |id, pid| unsafe { IsWindow(Some(hwnd(id))) }.as_bool() && owner(id) == Some(pid);
        // Many apps only hide their window when it is closed, and go on in the tray.
        // SAFETY: Only reads.
        let visible = |id| unsafe { IsWindowVisible(before.get(&id).copied().unwrap_or(hwnd(id))) }.as_bool();
        self.fates.retain(|&(id, pid), _| alive(id, pid));
        self.leasts.retain(|id, _| owner(*id).is_some());
        let fates = &self.fates;
        let front = root(foreground());
        let known = self.desks.holds(front);
        self.desks.sync(now, &seen, |id, pid| alive(id, pid) && visible(id) && fates.get(&(id, pid)).is_none_or(|f| !f.ignored));
        self.fill.extend(self.desks.arrived());
        if let Some((id, at, zoomed)) = self.landing.take()
            && self.desks.lift(id)
        {
            self.desks.drop_at(now, id, at, zoomed);
        }
        for (id, face) in before {
            if self.desks.holds(id) {
                self.faces.entry(id).or_insert(face);
            }
        }
        // A rule opened it in another workspace. The user just opened it, so go there.
        // A known one may only still have the keyboard from the workspace just left.
        let elsewhere = if known && !called { None } else { self.desks.reveal(now, front) };
        match elsewhere.or_else(|| self.desks.opened(now, front)) {
            Some(then) => self.switch(then),
            None => self.apply(Then::default()),
        }
    }

    fn command(&mut self, cmd: Cmd) {
        if self.active.is_none() {
            if let Cmd::Options(options) = cmd {
                self.set_options(*options);
            }
            return;
        }
        // A window opened a moment ago has to be known before the switch.
        self.sync();
        let now = self.now();
        let then = match cmd {
            Cmd::Tile(what) => return self.tile(what),
            Cmd::Options(options) => return self.set_options(*options),
            Cmd::Focus(n) => self.desks.pick(now, n, self.options.toggle),
            Cmd::Send(n) => self.desks.send(now, root(foreground()), n),
            Cmd::Back => self.desks.back(now),
            Cmd::Reveal(id) => match self.desks.reveal(now, root(id)) {
                Some(then) => then,
                None => Then { front: Some(id), desktop: false },
            },
        };
        self.switch(then);
    }

    fn set_options(&mut self, options: Options) {
        self.places = options.rules.map(|_| self.places.take().unwrap_or_else(Hooks::places));
        if self.options.apps != options.apps {
            self.fates.clear();
        }
        self.desks.rules(options.rules);
        self.desks.bind(options.bound);
        self.options = options;
        (self.drag, self.paused, self.resizing) = (None, None, None);
        self.told.clear();
        self.watch_mouse();
        self.sync();
    }

    fn tile(&mut self, what: Tile) {
        let front = foreground();
        let id = root(front);
        // SAFETY: Only reads.
        let own = owner(id) == Some(unsafe { GetCurrentProcessId() });
        match what {
            Tile::Pause => {
                self.paused = if self.paused.is_some() { None } else { Active::hold(PAUSED) };
                (self.drag, self.resizing) = (None, None);
                self.told.clear();
                self.sync();
            }
            Tile::Close if self.desks.holds(id) && !own => {
                // SAFETY: Only asks, as a click on the X does. A dialog in front closes by itself.
                unsafe {
                    let _ = PostMessageW(Some(hwnd(front)), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            Tile::Minimize if self.desks.holds(id) => apps::minimize(self.face(id).0 as WindowId),
            Tile::Close | Tile::Minimize => {}
            Tile::Resizing(on) => {
                let start = on && self.resizing.is_none() && self.options.rules.is_some() && self.desks.holds(id);
                self.resizing = Active::hold(RESIZING).filter(|_| start).map(|a| (id, a));
            }
            Tile::Redraw => {
                self.told.clear();
                self.sync();
            }
            Tile::Manage => {
                if let Some(pid) = owner(id).filter(|_| !own) {
                    self.fates.insert((id, pid), Fate::default());
                }
                self.sync();
            }
            _ => {
                let now = self.now();
                // A new wish counts, also for a window that did not follow the last one.
                self.told.clear();
                match self.desks.tile(now, id, what) {
                    then if then == Then::default() => self.apply(then),
                    then => self.switch(then),
                }
            }
        }
    }

    fn face(&self, id: WindowId) -> HWND {
        self.faces.get(&id).copied().unwrap_or(hwnd(id))
    }

    /// The workspaces with the windows other parts of Pilune know.
    fn list(&self) -> Vec<Workspace> {
        let mut all = self.desks.list();
        for id in all.iter_mut().flat_map(|w| &mut w.windows) {
            *id = self.face(*id).0 as WindowId;
        }
        all
    }

    /// The place of a window that fills a display without workspaces. `None` when it is not there or already covers it.
    fn whole(&self, id: WindowId) -> Option<Rect> {
        let h = self.face(id);
        if self.desks.holds(id) || owner(id).is_none() || arrange::zoomed(h) {
            return None;
        }
        let display = self.display_of(h.0 as WindowId).filter(|&d| d >= self.used_screens().len())?;
        let (screen, now) = (&self.screens[display], arrange::visible(h)?);
        let full = screen.info.rect;
        if now.w >= full.w && now.h >= full.h {
            return None;
        }
        self.desks.alone(Area { full, work: screen.work, scale: screen.info.scale })
    }

    /// The size this window needs at least. Each is asked once per display, because its scale matters.
    fn least(&mut self, id: WindowId, face: HWND, display: usize, minimized: bool) -> (i32, i32) {
        let known = self.leasts.get(&id).copied();
        if let Some((_, least)) = known.filter(|k| k.0 == display || minimized) {
            return least;
        }
        if minimized || display == usize::MAX || self.options.rules.is_none() {
            return (0, 0);
        }
        let least = arrange::least(face, LEAST_MS).unwrap_or_default();
        self.leasts.insert(id, (display, least));
        least
    }

    /// It did not get as small as its tile. An app may have been too busy to say so, or only shows it by staying large.
    fn too_large(&mut self, id: WindowId, h: HWND, tile: Rect, last: bool) {
        let (Some(now), Some((_, known))) = (arrange::visible(h), self.leasts.get(&id).copied()) else { return };
        if now.w <= tile.w + 1 && now.h <= tile.h + 1 {
            return;
        }
        let Some(told) = arrange::least(h, 2 * LEAST_MS) else { return };
        let needs = |told: i32, now: i32, tile: i32| if last && now > tile + 1 { now } else { told.min(now) };
        let least = (needs(told.0, now.w, tile.w).max(known.0), needs(told.1, now.h, tile.h).max(known.1));
        if let Some(k) = self.leasts.get_mut(&id) {
            k.1 = least;
        }
    }

    /// Bring every tile to its place, also in workspaces that are hidden, so a switch shows them in place.
    fn place(&mut self) {
        if self.paused.is_some() {
            self.fill.clear();
            return;
        }
        let mut places = self.desks.places();
        for id in self.fill.clone() {
            // Its size counts from where the mouse lets go of it. That brings a look of its own.
            if in_hand(self.face(id).0 as WindowId) {
                continue;
            }
            match self.whole(id) {
                Some(r) => places.push((id, Place::At(r))),
                None => {
                    self.fill.remove(&id);
                }
            }
        }
        self.told.retain(|id, _| places.iter().any(|p| p.0 == *id));
        for (id, place) in places {
            let h = self.face(id);
            if self.drag.as_ref().is_some_and(|d| d.id == id) || owner(id).is_none() {
                continue;
            }
            let zoomed = arrange::zoomed(h);
            let there = match place {
                Place::At(r) => !zoomed && arrange::visible(h).is_some_and(|now| near(now, r)),
                Place::Zoomed => zoomed,
            };
            if there {
                self.fill.remove(&id);
                continue;
            }
            // Moving it now would fight with the mouse. Letting go brings another look.
            if in_hand(h.0 as WindowId) {
                continue;
            }
            let told = self.told.get(&id).filter(|t| t.place == place);
            let tries = match told {
                Some(t) if t.at.elapsed() < SETTLED => {
                    self.later();
                    continue;
                }
                Some(t) if t.tries >= TRIES && (t.at.elapsed() < REST || self.fill.contains(&id)) => {
                    self.fill.remove(&id);
                    continue;
                }
                Some(t) if t.tries >= TRIES => 0,
                Some(t) => t.tries,
                None => 0,
            };
            if let Place::At(r) = place
                && !zoomed
                && tries > 0
            {
                self.too_large(id, h, r, tries + 1 == TRIES);
            }
            self.told.insert(id, Told { place, tries: tries + 1, at: Instant::now() });
            self.later();
            match place {
                Place::Zoomed => arrange::show(h, SW_MAXIMIZE),
                // Its edges differ while it is maximized, so it is measured again after this.
                Place::At(_) if zoomed => arrange::show(h, SW_SHOWNOACTIVATE),
                Place::At(r) => {
                    let Some(to) = arrange::fit(h, r) else { continue };
                    if !arrange::set(h, to) && windows::core::Error::from_thread().code() == E_ACCESSDENIED {
                        // It runs with administrator rights.
                        self.desks.refuses(id);
                        self.fill.remove(&id);
                    }
                }
            }
        }
    }

    /// Give the windows their look. Those that left the workspaces get their own back.
    fn paint(&mut self) {
        let mut want = HashMap::new();
        let o = &self.options;
        let fades = o.alphas != [255; 2];
        if self.active.is_some() && (o.borders != [None; 2] || fades || o.corners != WindowCorners::Auto || o.no_titles) {
            let front = root(foreground());
            for id in self.desks.windows() {
                let i = usize::from(id != front);
                let h = self.face(id);
                let was = self.painted.get(&(h.0 as WindowId)).copied().unwrap_or_default();
                let dress = Dress {
                    color: o.borders[i].map(|c| u32::from_le_bytes([c.r, c.g, c.b, 0])),
                    corners: o.corners,
                    alpha: (fades && (was.alpha.is_some() || dress::can_fade(h))).then_some(o.alphas[i]),
                    no_title: o.no_titles && (was.no_title || dress::has_title(h)),
                };
                if dress != Dress::default() {
                    want.insert(h.0 as WindowId, dress);
                }
            }
        }
        for (id, was) in self.painted.iter().filter(|(id, _)| !want.contains_key(id)) {
            dress::put(hwnd(*id), *was, Dress::default());
        }
        let before = std::mem::replace(&mut self.painted, want);
        let is_new = |(id, now): (&WindowId, &Dress)| before.get(id).is_none_or(|was| was.changed(0, 0) != now.changed(0, 0));
        if self.painted.iter().any(is_new) {
            // First on file, so the next start can undo it even when this one is stopped.
            self.save(cloak::ours().iter());
        }
        let mut measure = false;
        for (id, now) in &self.painted {
            let was = before.get(id).copied().unwrap_or_default();
            measure |= was.no_title != now.no_title;
            dress::put(hwnd(*id), was, *now);
        }
        if measure {
            // A frame without a title has other edges.
            self.told.clear();
            self.later();
        }
        self.outline();
    }

    /// The window that gets the frame when this one is in use: a window of the workspaces, its dialog in front of it, or one
    /// of Pilune's own such as Settings. Not the bar, menus or windows left alone.
    fn framed(&self, front: WindowId) -> Option<HWND> {
        let h = hwnd(front);
        // `root` stops at a dialog that is no popup, although it has an owner.
        // SAFETY: Only reads. Windows does not let owners form a circle.
        let owner_of = |&id: &WindowId| unsafe { GetWindow(hwnd(id), GW_OWNER) }.ok().filter(|o| !o.is_invalid()).map(|o| root(o.0 as WindowId));
        if let Some(id) = std::iter::successors(Some(root(front)), owner_of).find(|&id| self.desks.holds(id)) {
            let face = self.face(id);
            return Some(if h != face && dress::has_title(h) { h } else { face });
        }
        // SAFETY: Only reads.
        let (own, style) = unsafe { (GetCurrentProcessId(), GetWindowLongPtrW(h, GWL_EXSTYLE) as u32) };
        (owner(front) == Some(own) && style & WS_EX_APPWINDOW.0 != 0).then_some(h)
    }

    /// Draw the thick frame around the window in use, as long as it is on screen and does not fill it.
    fn outline(&mut self) {
        let around = || {
            let color = self.options.borders[0].filter(|_| self.active.is_some())?;
            let front = foreground();
            let h = self.framed(front)?;
            // Windows itself draws a single pixel, but only around the windows Pilune dresses.
            if self.options.border_width < 2 && h == self.face(root(front)) && self.desks.holds(root(front)) {
                return None;
            }
            // SAFETY: Only reads.
            let gone = unsafe { IsIconic(h).as_bool() || !IsWindowVisible(h).as_bool() };
            if gone || cloak::is_hidden(h.0 as WindowId) || arrange::zoomed(h) {
                return None;
            }
            let screen = &self.screens[self.display_of(h.0 as WindowId)?];
            let (at, full) = (arrange::visible(h)?, screen.info.rect);
            if at.w >= full.w && at.h >= full.h {
                return None;
            }
            Some((Around { window: h, at, room: screen.work, scale: screen.info.scale }, color))
        };
        match around() {
            Some((around, color)) => self.outline.show(around, color, self.options.border_width.max(1)),
            None => self.outline.hide(),
        }
    }

    /// Floating windows stay in front of the tiles.
    fn lift_floating(&self) {
        for id in self.desks.floating() {
            // SAFETY: Only changes the order of windows. An app that hangs does not hold this up.
            unsafe {
                let _ = SetWindowPos(self.face(id), Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
            }
        }
    }

    fn grab(&mut self, id: WindowId) {
        if self.options.rules.is_none() || self.paused.is_some() {
            return;
        }
        let main = root(id);
        let h = self.face(main);
        if h.0 as WindowId != id {
            return;
        }
        // Also one from outside the workspaces, because it may come in.
        if let Some(from) = arrange::visible(h) {
            self.drag = Some(Drag { id: main, from, zoomed: arrange::zoomed(h), lifted: false });
        }
    }

    /// The window in hand moved or changed size.
    fn pull(&mut self) {
        let Some(d) = &self.drag else { return };
        let Some(now) = arrange::visible(self.face(d.id)).filter(|_| !d.lifted) else { return };
        // Windows makes a maximized window small again when it is pulled off.
        let moved = d.zoomed && !arrange::zoomed(self.face(d.id))
            || (now.w, now.h) == (d.from.w, d.from.h) && (now.x - d.from.x).abs().max((now.y - d.from.y).abs()) >= PULL;
        if !moved {
            return;
        }
        let id = d.id;
        let lifted = self.desks.lift(id);
        if let Some(d) = &mut self.drag {
            d.lifted = lifted;
        }
        if lifted {
            self.apply(Then::default());
        }
    }

    fn let_go(&mut self) {
        let Some(d) = self.drag.take() else { return };
        let h = self.face(d.id);
        self.told.remove(&d.id);
        let outside = !self.desks.holds(d.id);
        if d.lifted || outside {
            let mut at = POINT::default();
            // SAFETY: Only writes the point. On a locked screen it stays where the window is.
            if unsafe { GetCursorPos(&mut at) }.is_err()
                && let Some(r) = arrange::visible(h)
            {
                at = POINT { x: r.x + r.w / 2, y: r.y + r.h / 2 };
            }
            let (now, at, zoomed) = (self.now(), (at.x, at.y), arrange::zoomed(h));
            if outside {
                self.landing = Some((d.id, at, zoomed));
            } else {
                self.desks.drop_at(now, d.id, at, zoomed);
            }
        } else if let Some(r) = arrange::visible(h).filter(|r| (r.w, r.h) != (d.from.w, d.from.h) && !arrange::zoomed(h)) {
            self.desks.stretched(d.id, r);
        }
        self.sync();
    }

    fn switch(&mut self, then: Then) {
        if then == Then::default() {
            return;
        }
        // SAFETY: Only reads the clock events are stamped with.
        self.switched = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
        self.strikes.clear();
        self.apply(then);
        self.jump(then.front);
    }

    /// Take the mouse pointer along to where the user goes.
    fn jump(&self, to: Option<WindowId>) {
        let Some(screen) = self.screens.get(self.desks.display()) else { return };
        let mut at = POINT::default();
        // SAFETY: Only writes the point. On a locked screen there is none.
        if self.options.jump == CursorJump::Off || unsafe { GetCursorPos(&mut at) }.is_err() {
            return;
        }
        let inside = |r: Rect| (r.x..r.x + r.w).contains(&at.x) && (r.y..r.y + r.h).contains(&at.y);
        let window = to.filter(|_| self.options.jump == CursorJump::Window).and_then(|id| {
            // Its tile, because the window may still be on its way.
            let tile = self.desks.places().into_iter().find_map(|(w, place)| match place {
                Place::At(r) if w == id => Some(r),
                _ => None,
            });
            tile.or_else(|| arrange::visible(self.face(id)))
        });
        let r = window.unwrap_or(screen.info.rect);
        if !inside(r) {
            // SAFETY: Only moves the pointer.
            let _ = unsafe { SetCursorPos(r.x + r.w / 2, r.y + r.h / 2) };
        }
    }

    /// Look where the mouse is a few times a second, as long as the user wants the keyboard to follow it.
    fn watch_mouse(&mut self) {
        // SAFETY: Thread timers without a window. The one removed was set here.
        unsafe {
            if self.options.follow && self.hover == 0 {
                self.hover = SetTimer(None, 0, HOVER_MS, None);
            } else if !self.options.follow && self.hover != 0 {
                let _ = KillTimer(None, std::mem::take(&mut self.hover));
            }
        }
    }

    /// The keyboard goes to the window the mouse was moved to and rests on.
    fn hover(&mut self) {
        let mut at = POINT::default();
        // SAFETY: Only reads the pointer, the buttons and the window below.
        let (window, pressed) = unsafe {
            if GetCursorPos(&mut at).is_err() {
                return;
            }
            let pressed = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|k| GetAsyncKeyState(k.0.into()) < 0);
            (root(WindowFromPoint(at).0 as WindowId), pressed)
        };
        let (last, over) = std::mem::replace(&mut self.mouse, (at, window));
        // It rests for one round on a window it came to. Menus, Start and windows left alone keep the keyboard.
        let rests = over == window && self.moved_to == Some(window);
        if (last.x, last.y) != (at.x, at.y) {
            self.moved_to = Some(window);
        }
        if !rests || pressed || self.paused.is_some() || self.drag.is_some() {
            return;
        }
        self.moved_to = None;
        let front = root(foreground());
        if window != front && self.desks.holds(window) && self.desks.holds(front) {
            raise::ask(self.face(window).0 as WindowId, true);
        }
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
        self.place();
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
        self.paint();
        self.tell(Ok(self.list()));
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
        let with_owner = |&id: &WindowId| Some((id, owner(id)?));
        let hidden = hidden.filter_map(with_owner).collect();
        Journal { desks: self.desks.clone(), hidden, painted: self.painted.iter().filter_map(|(&id, d)| Some(d.changed(id, owner(id)?))).collect() }.write(&self.path).is_ok()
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
        self.outline.hide();
        for (id, was) in self.painted.drain() {
            dress::put(hwnd(id), was, Dress::default());
        }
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
        let mut events = EVENTS.take();
        events.retain(|e| !self.outline.is_part(hwnd(e.1)));
        if self.active.is_none() || events.is_empty() {
            return;
        }
        // Keys pressed in another window are meant for that one.
        if self.resizing.as_ref().is_some_and(|r| r.0 != root(foreground())) {
            self.resizing = None;
        }
        for (event, id, time) in events {
            match event {
                EVENT_SYSTEM_FOREGROUND => self.fronted(id, time),
                EVENT_SYSTEM_MOVESIZESTART => self.grab(id),
                EVENT_SYSTEM_MOVESIZEEND if self.drag.is_some() => self.let_go(),
                EVENT_OBJECT_LOCATIONCHANGE => {
                    if self.drag.as_ref().is_some_and(|d| self.face(d.id) == hwnd(id)) {
                        self.pull();
                    } else if self.desks.holds(root(id)) {
                        self.later();
                    }
                }
                EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE | EVENT_SYSTEM_MINIMIZESTART => {
                    if self.desks.holds(id) || self.faces.values().any(|&f| f == hwnd(id)) {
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
        // At once, so the frame sticks to a window that is dragged or closed.
        self.outline();
    }

    fn is_quick(&self, main: WindowId) -> bool {
        self.quick.get(&main).is_some_and(|at| at.elapsed() < QUICK)
    }

    /// Another window came to the front.
    fn fronted(&mut self, id: WindowId, time: u32) {
        // It may be gone again, or be from before the last switch.
        let front = foreground();
        if front == 0 && self.desks.is_elsewhere(root(id)) {
            // Windows is still handing over the keyboard.
            self.late = Some((id, time));
            return self.later();
        }
        if id != front || (time.wrapping_sub(self.switched) as i32) < 0 {
            return;
        }
        let main = root(id);
        if !self.desks.holds(main) {
            return self.later();
        }
        // One that is being hidden right now does not count as called.
        let called = self.desks.is_elsewhere(main) && !cloak::is_coming(main);
        if !cloak::is_ours(id) && !cloak::is_ours(main) && !called {
            self.desks.used(main);
            if self.desks.is_tiled(main) {
                self.lift_floating();
            }
            self.paint();
            return self.tell(Ok(self.list()));
        }
        // It took the keyboard for the switch before the last one.
        if self.is_quick(main) {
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
        CreateWindowExW, FindWindowExW, PM_REMOVE, PeekMessageW, PostQuitMessage, SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow, WINDOW_EX_STYLE, WM_CLOSE, WS_CAPTION, WS_OVERLAPPEDWINDOW, WS_POPUPWINDOW,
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
        Journal { desks: Desks::default(), hidden: vec![(1, 4)], painted: vec![Changed { id: 1, pid: 4, alpha: true, no_title: true }] }.write(&path).unwrap();
        restore(&path);
        let left = Journal::read(&path);
        assert!(left.hidden.is_empty() && left.painted.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_frame_goes_to_dialogs_and_to_windows_of_pilune_too() {
        let dir = std::env::temp_dir().join(format!("pilune-framed-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut s = State::new(journal_path(&dir), Options::default(), Box::new(|_| {}), Box::new(|_| {}));
        let make = |ex, style, parent: Option<HWND>| {
            // SAFETY: A window of this thread that is never shown, destroyed below.
            unsafe { CreateWindowExW(ex, w!("STATIC"), w!("Pilune test"), style, 0, 0, 400, 300, parent, None, None, None) }.unwrap()
        };
        let main = make(WINDOW_EX_STYLE(0), WS_OVERLAPPEDWINDOW, None);
        let dialog = make(WINDOW_EX_STYLE(0), WS_POPUPWINDOW | WS_CAPTION, Some(main));
        let no_popup = make(WINDOW_EX_STYLE(0), WS_OVERLAPPEDWINDOW, Some(main));
        let menu = make(WINDOW_EX_STYLE(0), WS_POPUPWINDOW, Some(main));
        let settings = make(WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW, None);
        let framed = |s: &State, h: HWND| s.framed(h.0 as WindowId);
        assert_eq!((framed(&s, settings), framed(&s, main)), (Some(settings), None));
        s.desks.displays(0, &["a".into()]);
        s.desks.sync(0, &[Seen { id: main.0 as WindowId, pid: std::process::id(), ..Seen::default() }], |_, _| true);
        assert_eq!([main, dialog, no_popup, menu].map(|h| framed(&s, h)), [Some(main), Some(dialog), Some(no_popup), Some(main)]);
        for h in [settings, main] {
            // SAFETY: Made above on this thread. The windows it owns go with it.
            unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(h) }.unwrap();
        }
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

    /// The guard restores on its main thread and then has to go away, or its exe stays locked.
    #[test]
    #[ignore = "real desktop, needs `cargo build --example restore`"]
    fn a_process_that_restored_windows_ends() {
        let dir = std::env::temp_dir().join(format!("pilune-guard-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = journal_path(&dir);
        let id = open("charmap.exe", "charmap.exe");
        let _opened = Opened(vec![id]);
        cloak::set(id, true).unwrap();
        Journal { desks: Desks::default(), hidden: vec![(id, owner(id).unwrap())], painted: vec![] }.write(&path).unwrap();
        let program = std::env::current_exe().unwrap().ancestors().map(|d| d.join("examples/restore.exe")).find(|p| p.is_file()).unwrap();
        let mut child = std::process::Command::new(program).arg(&path).spawn().unwrap();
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

    /// Windows with a frame on a thread of their own, as other apps have. Nobody sees them and clicks go through.
    /// GlazeWM and the Pilune in use leave them alone: with this title and class they are taken for a floating video.
    fn frames(count: i32) -> (Vec<WindowId>, u32, JoinHandle<()>) {
        use windows::Win32::UI::WindowsAndMessaging::{
            DefWindowProcW, GetClientRect, LWA_ALPHA, MINMAXINFO, RegisterClassW, SetLayeredWindowAttributes, WM_GETMINMAXINFO, WNDCLASSW,
            WS_EX_LAYERED, WS_EX_TRANSPARENT,
        };
        unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> windows::Win32::Foundation::LRESULT {
            // SAFETY: Windows hands over a valid record with this message.
            unsafe {
                if msg == WM_GETMINMAXINFO {
                    (*(l.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: 200, y: 150 };
                    return Default::default();
                }
                let _ = GetClientRect(h, &mut Default::default());
                DefWindowProcW(h, msg, w, l)
            }
        }
        let (tx, rx) = mpsc::channel();
        let ui = thread::spawn(move || {
            // SAFETY: Windows of this thread, gone when it ends.
            unsafe {
                let class = WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: w!("Chrome_WidgetWin_1.Pilune.Test"), ..Default::default() };
                RegisterClassW(&class);
                let all: Vec<WindowId> = (0..count)
                    .map(|i| {
                        let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT;
                        let at = 150 + 40 * i;
                        let h = CreateWindowExW(ex, w!("Chrome_WidgetWin_1.Pilune.Test"), w!("Picture in picture"), WS_OVERLAPPEDWINDOW, at, at, 500, 400, None, None, None, None).unwrap();
                        SetLayeredWindowAttributes(h, Default::default(), 0, LWA_ALPHA).unwrap();
                        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                        h.0 as WindowId
                    })
                    .collect();
                tx.send((all, GetCurrentThreadId())).unwrap();
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    if msg.message == WM_WAKE {
                        PostQuitMessage(0);
                    }
                    DispatchMessageW(&msg);
                }
            }
        });
        let (all, thread) = rx.recv().unwrap();
        (all, thread, ui)
    }

    /// Opens its own windows, which cannot be seen. No other window is touched. One of them takes the keyboard for a moment.
    #[test]
    #[ignore = "real desktop"]
    fn tiles_real_windows() {
        let dir = std::env::temp_dir().join(format!("pilune-tiles-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        screens::ensure_dpi_aware();
        let (all, thread, ui) = frames(3);
        let rules = Rules { gap: 8, edge: 6, edge_top: 2, center: true, ..Rules::default() };
        let _hooks = Hooks::install();
        let options = Options { rules: Some(rules), ..Options::default() };
        let mut s = State::new(journal_path(&dir), options, Box::new(|e| println!("log: {e}")), Box::new(|_| {}));
        s.only.clone_from(&all);
        // Their name keeps the Pilune in use away. This engine takes them.
        s.fates = all.iter().map(|&id| ((id, std::process::id()), Fate::default())).collect();
        // Not the real name, so the Pilune in use does not take the keys.
        s.active = Active::hold(w!("Local\\Pilune.Workspaces.Test"));
        s.sync();
        let mut wrong = vec![];
        let mut check = |s: &mut State, what: &str| {
            let at = Instant::now();
            let ok = |s: &State| {
                s.desks.places().iter().all(|&(id, place)| match place {
                    Place::At(r) => arrange::visible(hwnd(id)).is_some_and(|now| near(now, r)),
                    Place::Zoomed => arrange::zoomed(hwnd(id)),
                })
            };
            while !ok(s) && at.elapsed() < Duration::from_secs(2) {
                pump(s, 20);
            }
            let took = at.elapsed();
            // It has to stay that way.
            pump(s, 400);
            let list: Vec<_> = s.desks.places().into_iter().map(|(id, p)| (p, arrange::visible(hwnd(id)))).collect();
            println!("{what}: {} in {took:?} {list:?}", ok(s));
            if !ok(s) {
                wrong.push(what.to_owned());
            }
        };
        check(&mut s, "three side by side");
        assert_eq!(s.desks.places().len(), 3);
        let step = |s: &mut State, id, what| {
            let now = s.now();
            let then = s.desks.tile(now, id, what);
            println!("{what:?} {then:?}");
            // The keyboard belongs to the person at this PC.
            s.apply(Then::default());
        };
        use pilune_core::tiling::{Axis, Dir};
        step(&mut s, all[0], Tile::Resize(Axis::Row, 100));
        check(&mut s, "wider");
        step(&mut s, all[2], Tile::Move(Dir::Down));
        check(&mut s, "one below");
        step(&mut s, all[1], Tile::Float);
        check(&mut s, "floating");
        step(&mut s, all[1], Tile::Float);
        check(&mut s, "back in its tile");
        // SAFETY: Its own window, moved as an app does by itself.
        unsafe { SetWindowPos(hwnd(all[0]), None, 300, 300, 640, 480, SWP_NOACTIVATE).unwrap() };
        check(&mut s, "after the app moved itself");
        for (show, what, places) in [
            (windows::Win32::UI::WindowsAndMessaging::SW_SHOWMINNOACTIVE, "minimized", 2),
            (SW_SHOWNOACTIVATE, "restored", 3),
        ] {
            arrange::show(hwnd(all[0]), show);
            pump(&mut s, 300);
            check(&mut s, what);
            if s.desks.places().len() != places {
                wrong_count(&s, what);
            }
        }
        // An app that goes to the tray hides its window and keeps it.
        for (show, what, places) in [(SW_HIDE, "closed to the tray", 2), (SW_SHOWNOACTIVATE, "back from the tray", 3)] {
            arrange::show(hwnd(all[0]), show);
            pump(&mut s, 300);
            check(&mut s, what);
            let listed = s.list().iter().map(|w| w.windows.len()).sum::<usize>();
            assert_eq!((s.desks.places().len(), listed), (places, places), "{what}");
        }
        fn wrong_count(s: &State, what: &str) {
            panic!("{what}: {:?}", s.desks.places());
        }
        s.set_options(Options { rules: Some(Rules { gap: 0, edge: 0, edge_top: 0, ..rules }), ..s.options.clone() });
        check(&mut s, "without gaps");
        // Windows does not tell the color, only whether it took it.
        dress::attribute(hwnd(all[0]), windows::Win32::Graphics::Dwm::DWMWA_BORDER_COLOR, 0x0000_ff00).unwrap();
        let color = Color::rgb(0xf54927);
        // The same for both, because the one back from the tray may have the keyboard.
        s.set_options(Options { borders: [Some(color); 2], ..s.options.clone() });
        assert_eq!(s.painted, all.iter().map(|&id| (id, Dress { color: Some(0x0027_49f5), ..Dress::default() })).collect());
        assert_eq!(Journal::read(&s.path).painted.len(), all.len(), "a start after a crash gives the color back");
        s.set_options(Options { borders: [None; 2], ..s.options.clone() });
        assert!(s.painted.is_empty());
        s.set_options(Options { no_titles: true, corners: WindowCorners::Square, ..s.options.clone() });
        assert!(all.iter().all(|&id| !dress::has_title(hwnd(id))) && Journal::read(&s.path).painted.iter().all(|c| c.no_title));
        check(&mut s, "without title bars");
        s.set_options(Options { no_titles: false, corners: WindowCorners::Auto, ..s.options.clone() });
        assert!(all.iter().all(|&id| dress::has_title(hwnd(id))) && s.painted.is_empty());
        check(&mut s, "with title bars again");
        // One that fades by itself is left alone, so take one that does not.
        let h = hwnd(all[0]);
        let faded = Dress { alpha: Some(128), ..Dress::default() };
        dress::put(h, faded, Dress::default());
        assert!(dress::can_fade(h));
        dress::put(h, Dress::default(), Dress { alpha: Some(0), ..faded });
        assert!(!dress::can_fade(h));
        // The keyboard stays where it is, so the thick frame is tried by itself.
        let around = Around {
            window: hwnd(all[0]),
            at: arrange::visible(hwnd(all[0])).unwrap(),
            room: s.screens[0].work,
            scale: s.screens[0].info.scale,
        };
        assert!(s.outline.try_out(around, color), "right in front of the window");
        // Not smaller than the window can be, so none covers another.
        step(&mut s, all[2], Tile::Resize(Axis::Column, -900));
        pump(&mut s, 2_000);
        check(&mut s, "as small as it gets");

        s.active = None;
        s.show_all();
        // SAFETY: Ends the loop of the windows.
        unsafe { PostThreadMessageW(thread, WM_WAKE, WPARAM(0), LPARAM(0)).unwrap() };
        ui.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(wrong.is_empty(), "{wrong:?}");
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

    /// Opens its own windows, which cannot be seen, and gives them the keyboard for a while. No other window is moved.
    #[test]
    #[ignore = "real desktop"]
    fn a_quick_switch_away_and_back_ends_where_the_person_went() {
        let dir = std::env::temp_dir().join(format!("pilune-quick-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let before = foreground();
        let (ours, thread, ui) = frames(2);
        let _hooks = Hooks::install();
        let mut s = State::new(journal_path(&dir), Options::default(), Box::new(|e| println!("log: {e}")), Box::new(|_| {}));
        s.only.clone_from(&ours);
        s.fates = ours.iter().map(|&id| ((id, std::process::id()), Fate::default())).collect();
        s.active = Active::hold(w!("Local\\Pilune.Workspaces.Test"));
        s.sync();
        let now = s.now();
        // Each display shows a workspace of its own, so take one that none of them shows.
        let far = pilune_core::desks::COUNT - 1;
        let then = s.desks.send(now, ours[1], far);
        s.switch(then);
        pump(&mut s, 800);
        let mut wrong = vec![];
        for gap in [0, 5, 15, 30, 60, 90, 120, 160, 250, 400] {
            for (there, home) in [(1, 0), (0, 1)] {
                let desk = [0, far];
                s.command(Cmd::Focus(desk[home]));
                pump(&mut s, 1200);
                s.command(Cmd::Focus(desk[there]));
                // The window just left may still have the keyboard. That must not lead back to it.
                s.sync();
                if s.desks.front() != Some(ours[there]) {
                    wrong.push((gap, there));
                }
                pump(&mut s, gap);
                s.command(Cmd::Focus(desk[home]));
                pump(&mut s, 1200);
                let hidden = [cloak::is_hidden(ours[0]), cloak::is_hidden(ours[1])];
                let front = s.desks.front();
                let ok = hidden == [home == 1, home == 0] && front == Some(ours[home]);
                println!("gap {gap} home {home}: hidden {hidden:?} front {front:?} keyboard {:#x} ok {ok}", foreground());
                if !ok {
                    wrong.push((gap, home));
                }
            }
        }
        s.active = None;
        s.show_all();
        // SAFETY: Ends the loop of the windows, then gives the keyboard back.
        unsafe {
            PostThreadMessageW(thread, WM_WAKE, WPARAM(0), LPARAM(0)).unwrap();
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd(before));
        }
        ui.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// Opens its own windows, which cannot be seen, and gives them the keyboard for a while. No other window is moved.
    #[test]
    #[ignore = "real desktop"]
    fn a_window_brought_up_by_its_app_takes_the_person_to_its_workspace() {
        let dir = std::env::temp_dir().join(format!("pilune-called-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let before = foreground();
        let (ours, thread, ui) = frames(2);
        let _hooks = Hooks::install();
        let options = Options { rules: Some(Rules::default()), ..Options::default() };
        let mut s = State::new(journal_path(&dir), options, Box::new(|e| println!("log: {e}")), Box::new(|_| {}));
        s.only.clone_from(&ours);
        s.fates = ours.iter().map(|&id| ((id, std::process::id()), Fate::default())).collect();
        s.active = Active::hold(w!("Local\\Pilune.Workspaces.Test"));
        s.sync();
        let now = s.now();
        let far = pilune_core::desks::COUNT - 1;
        let then = s.desks.send(now, ours[1], far);
        s.switch(then);
        pump(&mut s, 800);
        let mut wrong = vec![];
        // `seen`: Windows shows the window before the engine hears that it is in front, and before the look at all windows.
        for (round, seen) in [false, true, false, true, false, true].into_iter().enumerate() {
            for i in [0, 1] {
                s.command(Cmd::Focus([0, far][i]));
                pump(&mut s, 1200);
                let other = ours[1 - i];
                assert_eq!((foreground(), cloak::is_hidden(other)), (ours[i], true));
                // SAFETY: Its own window, while this process has the keyboard.
                let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd(other)) };
                if seen {
                    cloak::set(other, false).unwrap();
                    cloak::set_ours(other);
                    thread::sleep(Duration::from_millis(100));
                    s.sync();
                }
                pump(&mut s, 1000);
                let hidden = [cloak::is_hidden(other), cloak::is_hidden(ours[i])];
                let ok = foreground() == other && hidden == [false, true] && !s.desks.is_elsewhere(other);
                println!("round {round} from {i} seen {seen}: hidden {hidden:?} ok {ok}");
                if !ok {
                    wrong.push((round, i, seen));
                }
            }
        }
        s.active = None;
        s.show_all();
        // SAFETY: Ends the loop of the windows, then gives the keyboard back.
        unsafe {
            PostThreadMessageW(thread, WM_WAKE, WPARAM(0), LPARAM(0)).unwrap();
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd(before));
        }
        ui.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// Needs two displays. Opens and closes its own windows, no other window is touched and the keyboard stays where it is.
    #[test]
    #[ignore = "real desktop with two displays"]
    fn a_real_window_fills_a_display_without_workspaces() {
        let dir = std::env::temp_dir().join(format!("pilune-fill-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        screens::ensure_dpi_aware();
        let (all, thread, ui) = frames(2);
        let _hooks = Hooks::install();
        let rules = Rules { gap: 8, edge: 6, edge_top: 2, ..Rules::default() };
        let options = Options { rules: Some(rules), primary_only: true, ..Options::default() };
        let mut s = State::new(journal_path(&dir), options, Box::new(|e| println!("log: {e}")), Box::new(|_| {}));
        s.only.clone_from(&all);
        s.fates = all.iter().map(|&id| ((id, std::process::id()), Fate::default())).collect();
        s.active = Active::hold(w!("Local\\Pilune.Workspaces.Test"));
        s.sync();
        pump(&mut s, 600);
        assert!(s.desks.holds(all[0]) && s.desks.holds(all[1]) && s.screens.len() > 1);
        let mut wrong = vec![];
        let h = hwnd(all[0]);
        let home = arrange::visible(h).unwrap();
        let put = |r: Rect| arrange::set(h, arrange::fit(h, r).unwrap());
        for display in 1..s.screens.len() {
            let screen = &s.screens[display];
            let work = screen.work;
            let want = s.desks.alone(Area { full: screen.info.rect, work, scale: screen.info.scale }).unwrap();
            put(Rect { x: work.x + 90, y: work.y + 70, w: 500, h: 400 });
            pump(&mut s, 1500);
            let now = arrange::visible(h);
            println!("display {display}: {now:?}, wanted {want:?}");
            if s.desks.holds(all[0]) || !now.is_some_and(|r| near(r, want)) {
                wrong.push(format!("fill {display}"));
            }
            // From then on it is the user's.
            let small = Rect { x: work.x + 200, y: work.y + 100, w: 600, h: 500 };
            put(small);
            s.sync();
            pump(&mut s, 800);
            if !arrange::visible(h).is_some_and(|r| near(r, small)) {
                wrong.push(format!("free {display}"));
            }
            put(Rect { w: 400, h: 300, ..home });
            s.sync();
            pump(&mut s, 1500);
            if !s.desks.is_tiled(all[0]) || !s.fill.is_empty() {
                wrong.push(format!("back {display}"));
            }
        }
        s.active = None;
        s.show_all();
        // SAFETY: Ends the loop of the windows.
        unsafe { PostThreadMessageW(thread, WM_WAKE, WPARAM(0), LPARAM(0)) }.unwrap();
        ui.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// Needs a second display. Opens its own windows, which cannot be seen. No other window is moved.
    #[test]
    #[ignore = "real desktop"]
    fn a_window_in_hand_is_left_alone_on_every_display() {
        let dir = std::env::temp_dir().join(format!("pilune-hand-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        screens::ensure_dpi_aware();
        let (all, thread, ui) = frames(2);
        let _hooks = Hooks::install();
        let options = Options { rules: Some(Rules::default()), primary_only: true, ..Options::default() };
        let mut s = State::new(journal_path(&dir), options, Box::new(|e| println!("log: {e}")), Box::new(|_| {}));
        s.only.clone_from(&all);
        s.fates = all.iter().map(|&id| ((id, std::process::id()), Fate::default())).collect();
        s.active = Active::hold(w!("Local\\Pilune.Workspaces.Test"));
        s.sync();
        pump(&mut s, 600);
        assert!(s.desks.is_tiled(all[0]) && s.screens.len() > 1);
        let h = hwnd(all[0]);
        let mut wrong = vec![];
        // The mouse puts it there and nothing else moves it.
        let mut carry = |s: &mut State, display: usize, what: &str| {
            let work = s.screens[display].work;
            for step in 0..5 {
                let to = Rect { x: work.x + 100 + 20 * step, y: work.y + 80, w: 500, h: 400 };
                // Its borders change with the scale of the display, so the first time over it only comes close.
                for _ in 0..2 {
                    arrange::set(h, arrange::fit(h, to).unwrap());
                    pump(s, 60);
                }
                // Not through the timer, which sees that no mouse holds it.
                s.sync();
                pump(s, 60);
                if !arrange::visible(h).is_some_and(|r| near(r, to)) {
                    wrong.push(format!("{what} {step}: {:?}, not {to:?}", arrange::visible(h)));
                }
            }
        };
        s.grab(all[0]);
        assert!(s.drag.is_some());
        carry(&mut s, 0, "out of its tile");
        carry(&mut s, 1, "over the other display");
        carry(&mut s, 0, "back in one go");
        carry(&mut s, 1, "over it again");
        s.let_go();
        pump(&mut s, 1200);
        assert!(!s.desks.holds(all[0]), "it went to the other display");
        s.grab(all[0]);
        assert!(s.drag.is_some());
        carry(&mut s, 0, "in from the other display");
        s.let_go();
        pump(&mut s, 1200);
        let (tiled, place) = (s.desks.is_tiled(all[0]), s.desks.places().into_iter().find(|p| p.0 == all[0]));
        let there = matches!(place, Some((_, Place::At(r))) if arrange::visible(h).is_some_and(|now| near(now, r)));
        println!("tiled {tiled}, in its place {there}");
        s.active = None;
        s.show_all();
        // SAFETY: Ends the loop of the windows.
        unsafe { PostThreadMessageW(thread, WM_WAKE, WPARAM(0), LPARAM(0)) }.unwrap();
        ui.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(wrong.is_empty() && tiled && there, "{wrong:#?}");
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
            Journal { desks: Desks::default(), hidden: vec![(id, pid)], painted: vec![] }.write(&path).unwrap();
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
