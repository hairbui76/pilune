// SPDX-License-Identifier: GPL-3.0-only
//! Layout rules and default keys follow GlazeWM (GPL-3.0), rewritten for Pilune.
//! Pilune's own workspaces: which window belongs to which one, and which one each display shows.
//!
//! Only the bookkeeping lives here. `platform::desks` hides, shows and moves the real windows.
//!
//! With tiling on, each workspace also shares its screen between its windows, see [`crate::tiling`]. When a window tiles,
//! floats or fills the screen follows GlazeWM.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::data::{Ms, Rect, WindowId, Workspace};
use crate::tiling::{Axis, Dir, Moved, Slot, Tiling};

pub const COUNT: usize = 9;
/// A window sent to another display needs time to get there. Until then it does not count as dragged back.
const MOVING: Ms = 1_500;
/// A window asked to float or fill the screen has this long to do it. What it shows until then is still the old state.
const ASKED: Ms = 1_000;
/// Windows moves windows around by itself for a while after a display comes or goes. That is not the user dragging them.
const SETTLING: Ms = 3_000;
/// A key does not make a floating window smaller than this.
const SMALL: (i32, i32) = (250, 140);
/// A floating window this close to an edge goes all the way.
const SNAP: i32 = 15;

/// A window as it is on the desktop now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub id: WindowId,
    pub pid: u32,
    /// Position in the list given to [`Desks::displays`].
    pub display: usize,
    pub minimized: bool,
    pub zoomed: bool,
    /// The user cannot resize it.
    pub fixed: bool,
    /// The part one can see.
    pub rect: Rect,
    /// The user wants it to open floating.
    pub float: bool,
    /// The user wants it to open in this workspace.
    pub desk: Option<usize>,
    /// The smallest width and height it takes, 0 when unknown.
    pub least: (i32, i32),
}

/// Which windows a rule of the user is about.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Match {
    /// The program without `.exe`, in lower case.
    app: String,
    /// Part of the title in lower case. Empty fits all.
    title: String,
}

impl Match {
    /// `app` or `app: part of the title`.
    fn parse(text: &str) -> Option<Self> {
        let (app, title) = text.split_once(':').unwrap_or((text, ""));
        let app = app.trim().to_lowercase();
        let app = app.strip_suffix(".exe").unwrap_or(&app).to_owned();
        (!app.is_empty()).then(|| Self { app, title: title.trim().to_lowercase() })
    }

    fn fits(&self, app: &str, title: &str) -> bool {
        app == self.app && title.contains(&self.title)
    }
}

/// What the user wants for single apps, looked at when a window opens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppRules {
    float: Vec<Match>,
    ignore: Vec<Match>,
    desks: Vec<(Match, usize)>,
}

/// The outcome of [`AppRules`] for one window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fate {
    pub ignored: bool,
    pub float: bool,
    pub desk: Option<usize>,
}

impl AppRules {
    /// Lines that make no sense are left out. `desks` has the number of the workspace at the end, like `telegram: 3`.
    pub fn parse(float: &[String], ignore: &[String], desks: &[String]) -> Self {
        let all = |lines: &[String]| lines.iter().filter_map(|l| Match::parse(l)).collect();
        let desk = |line: &String| {
            let (what, number) = line.rsplit_once(':')?;
            let desk = number.trim().parse::<usize>().ok()?.checked_sub(1).filter(|&n| n < COUNT)?;
            Some((Match::parse(what)?, desk))
        };
        Self { float: all(float), ignore: all(ignore), desks: desks.iter().filter_map(desk).collect() }
    }

    /// `app` is the file name of the program without its ending.
    pub fn fate(&self, app: &str, title: &str) -> Fate {
        let (app, title) = (app.to_lowercase(), title.to_lowercase());
        let any = |all: &[Match]| all.iter().any(|m| m.fits(&app, &title));
        let desk = self.desks.iter().find(|d| d.0.fits(&app, &title)).map(|d| d.1);
        Fate { ignored: any(&self.ignore), float: any(&self.float), desk }
    }
}

/// A display as Windows has it now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub full: Rect,
    /// Without the bar.
    pub work: Rect,
    pub scale: f32,
}

/// What the user chose for tiling. Lengths are in pixels at 100%.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    pub gap: i32,
    pub edge: i32,
    pub edge_top: i32,
    /// No room at the edges around a single window.
    pub smart_edges: bool,
    /// New windows float.
    pub float_new: bool,
    /// A window that starts to float goes to the middle.
    pub center: bool,
    /// Full screen covers the bar too, where it else maximizes.
    pub cover: bool,
}

/// What to do with the window in use, or from there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Focus(Dir),
    Move(Dir),
    /// By a share of the room, in thousandths.
    Resize(Axis, i32),
    /// From now on tiles in this workspace go below each other instead of side by side, or the other way round.
    Turn,
    Float,
    Tile,
    Full,
    /// Between the tiled and the floating windows.
    Cycle,
    /// The next workspace that has windows.
    Next,
    Previous,
    /// Number the workspaces in use from 1 without a gap.
    Renumber,
    /// Take the whole workspace to the display on this side.
    Workspace(Dir),
    Minimize,
    Close,
    /// Put every window back in its place.
    Redraw,
    /// Take in a window that is left alone.
    Manage,
    Pause,
    /// Start or leave the mode in which keys without Alt resize the window.
    Resizing(bool),
    Terminal,
    /// Only change to this, where the three above go back when pressed again.
    Set(Shape),
    /// Move the window to this workspace, counted from 0, and stay here.
    Leave(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Tile,
    Float,
    Full,
}

/// What a key without Alt does while resizing. Any other key leaves that mode.
pub fn resize_key(vk: u16) -> Option<Tile> {
    let twin = match vk {
        0x25 => b'H',
        0x27 => b'L',
        0x26 => b'K',
        0x28 => b'J',
        _ => u8::try_from(vk).ok()?,
    };
    match twin {
        b'H' => Some(Tile::Resize(Axis::Row, -STEP)),
        b'L' => Some(Tile::Resize(Axis::Row, STEP)),
        b'K' => Some(Tile::Resize(Axis::Column, STEP)),
        b'J' => Some(Tile::Resize(Axis::Column, -STEP)),
        _ => None,
    }
}

/// In thousandths.
const STEP: i32 = 20;

/// Keys for tiling, with Alt or Ctrl+Alt: the key, whether Shift is held too, and what it does. The same as in GlazeWM,
/// but Alt with an arrow stays with the app, because browsers go back and forward with it, and Alt+Space opens the window menu.
pub const KEYS: [(u16, bool, Tile); 34] = {
    const fn key(c: u8) -> u16 {
        c as u16
    }
    [
        (key(b'H'), false, Tile::Focus(Dir::Left)),
        (key(b'L'), false, Tile::Focus(Dir::Right)),
        (key(b'K'), false, Tile::Focus(Dir::Up)),
        (key(b'J'), false, Tile::Focus(Dir::Down)),
        (key(b'H'), true, Tile::Move(Dir::Left)),
        (key(b'L'), true, Tile::Move(Dir::Right)),
        (key(b'K'), true, Tile::Move(Dir::Up)),
        (key(b'J'), true, Tile::Move(Dir::Down)),
        (0x25, true, Tile::Move(Dir::Left)),
        (0x27, true, Tile::Move(Dir::Right)),
        (0x26, true, Tile::Move(Dir::Up)),
        (0x28, true, Tile::Move(Dir::Down)),
        (key(b'U'), false, Tile::Resize(Axis::Row, -STEP)),
        (key(b'P'), false, Tile::Resize(Axis::Row, STEP)),
        (key(b'I'), false, Tile::Resize(Axis::Column, -STEP)),
        (key(b'O'), false, Tile::Resize(Axis::Column, STEP)),
        (key(b'V'), false, Tile::Turn),
        (key(b' '), true, Tile::Float),
        (key(b'T'), false, Tile::Tile),
        (key(b'F'), false, Tile::Full),
        (key(b'M'), false, Tile::Minimize),
        (key(b'Q'), true, Tile::Close),
        (key(b'S'), false, Tile::Next),
        (key(b'A'), false, Tile::Previous),
        (key(b'O'), true, Tile::Renumber),
        (key(b'A'), true, Tile::Workspace(Dir::Left)),
        (key(b'F'), true, Tile::Workspace(Dir::Right)),
        (key(b'D'), true, Tile::Workspace(Dir::Up)),
        (key(b'S'), true, Tile::Workspace(Dir::Down)),
        (key(b'P'), true, Tile::Pause),
        (key(b'W'), true, Tile::Redraw),
        (key(b'N'), true, Tile::Manage),
        (key(b'R'), false, Tile::Resizing(true)),
        (0x0D, true, Tile::Terminal),
    ]
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    #[default]
    Tile,
    Float,
    /// Maximized, or else over the whole display.
    Full { zoomed: bool },
}

impl Mode {
    fn full(self) -> bool {
        matches!(self, Mode::Full { .. })
    }
}

/// Where a window has to go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    At(Rect),
    Zoomed,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Held {
    id: WindowId,
    pid: u32,
    desk: usize,
    /// Larger is more recent.
    used: u64,
    #[serde(skip)]
    minimized: bool,
    /// Not on this desktop, for example on another virtual one. It keeps its workspace, but takes no room.
    #[serde(skip)]
    away: bool,
    #[serde(skip)]
    display: usize,
    #[serde(skip)]
    moving: Option<Ms>,
    /// Tiling has looked at it. The rest only counts from then on.
    known: bool,
    mode: Mode,
    /// The mode it goes back to.
    back: Mode,
    /// Its place among the tiles, while it is away from there.
    slot: Option<Slot>,
    /// Where it floats.
    #[serde(skip)]
    float: Rect,
    /// Asked to take on its mode or to float somewhere, up to this time.
    #[serde(skip)]
    asked: Option<Ms>,
    /// The mouse holds it.
    #[serde(skip)]
    lifted: bool,
    /// See [`Seen::least`].
    #[serde(skip)]
    least: (i32, i32),
}

impl Held {
    fn tiled(&self) -> bool {
        self.known && self.mode == Mode::Tile && !self.minimized && !self.away && !self.lifted
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Display {
    /// Stays the same when displays are unplugged and plugged in again.
    key: String,
    shown: usize,
    #[serde(skip)]
    desktop: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Desks {
    displays: Vec<Display>,
    /// The display being worked on.
    front: usize,
    /// The display that last showed each workspace, by key.
    homes: [Option<String>; COUNT],
    /// Unplugged displays with the workspace each showed last.
    gone: Vec<Display>,
    windows: Vec<Held>,
    /// The workspace to go back to.
    recent: Option<usize>,
    clock: u64,
    trees: [Tiling; COUNT],
    /// The direction new tiles go in each workspace. Only the user changes it. `None` until there is a tile.
    axes: [Option<Axis>; COUNT],
    /// `None` leaves every window where it is.
    #[serde(skip)]
    rules: Option<Rules>,
    #[serde(skip)]
    areas: Vec<Area>,
    /// See [`SETTLING`].
    #[serde(skip)]
    settled: Ms,
    /// See [`Desks::spread`].
    #[serde(skip)]
    spread: bool,
    /// Windows that come from a display without workspaces up to then lost theirs, see [`Desks::unplugged`].
    #[serde(skip)]
    unplugged: Ms,
    /// The display the user wants each empty workspace to open on.
    #[serde(skip)]
    bound: [Option<usize>; COUNT],
    /// Windows with their process on displays without workspaces. `None` before the first look.
    #[serde(skip)]
    outside: Option<HashSet<(WindowId, u32)>>,
    /// Those that came there since they were last asked for.
    #[serde(skip)]
    arrived: Vec<WindowId>,
    /// See [`Desks::hand`].
    #[serde(skip)]
    hand: Option<WindowId>,
    /// See [`Desks::opened`].
    #[serde(skip)]
    opened: Option<WindowId>,
    /// Workspaces whose tiles have to be checked against the size their windows need.
    #[serde(skip)]
    crowded: [bool; COUNT],
}

/// What a switch asks of the real windows, besides hiding and showing them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Then {
    /// Bring this window to the front.
    pub front: Option<WindowId>,
    /// The workspace has nothing to bring to the front, so the desktop takes the keyboard.
    pub desktop: bool,
}

impl Desks {
    /// The displays, in the order [`Seen::display`] counts them. Workspaces of an unplugged display go to the first one
    /// left, and return when it is plugged in again.
    pub fn displays(&mut self, now: Ms, keys: &[String]) {
        if keys.is_empty() || keys.iter().eq(self.displays.iter().map(|d| &d.key)) {
            return;
        }
        let before = self.displays.get(self.front).cloned();
        let old = std::mem::take(&mut self.displays);
        if !old.is_empty() {
            self.settled = now + SETTLING;
        }
        self.gone.retain(|g| !old.iter().any(|d| d.key == g.key));
        self.gone.extend(old.iter().filter(|d| !keys.contains(&d.key)).cloned());
        let mut shown: Vec<Option<usize>> = keys.iter().map(|k| old.iter().find(|d| d.key == *k).map(|d| d.shown)).collect();
        // One that is back takes what it showed last, else another workspace of its own, also from a display that shows it now.
        for (i, key) in keys.iter().enumerate().filter(|k| !old.iter().any(|d| d.key == *k.1)) {
            let own = |n: &usize| self.homes[*n].as_ref() == Some(key);
            let last = self.gone.iter().find(|g| g.key == *key).map(|g| g.shown).filter(own);
            let Some(n) = last.or_else(|| (0..COUNT).find(own)) else { continue };
            shown.iter_mut().filter(|s| **s == Some(n)).for_each(|s| *s = None);
            shown[i] = Some(n);
        }
        // Another display instead of all those before, such as with the lid closed: the user goes on in the same workspace.
        if let (Some(b), Some(first)) = (&before, shown.first_mut().filter(|n| n.is_none()))
            && !old.iter().any(|d| keys.contains(&d.key))
        {
            *first = Some(b.shown);
        }
        for i in 0..keys.len() {
            if shown[i].is_none() {
                shown[i] = self.spare(i, &keys[i], |n| shown.contains(&Some(n)));
            }
        }
        // More displays than workspaces: Pilune leaves the rest alone.
        self.displays = keys.iter().zip(shown).map_while(|(key, n)| Some(Display { key: key.clone(), shown: n?, desktop: false })).collect();
        self.gone.retain(|g| !keys.contains(&g.key) && self.homes.contains(&Some(g.key.clone())));
        for display in 0..self.displays.len() {
            self.settle(self.displays[display].shown, display);
        }
        let front = before.and_then(|b| {
            let shows = self.displays.iter().position(|d| d.shown == b.shown);
            shows.or_else(|| self.displays.iter().position(|d| d.key == b.key))
        });
        self.front = front.unwrap_or(0);
    }

    /// A workspace this display can show: its own that was used last, else an empty one, else any.
    fn spare(&self, display: usize, key: &str, taken: impl Fn(usize) -> bool) -> Option<usize> {
        let free = || (0..COUNT).filter(|&n| !taken(n));
        let used = |n: usize| self.windows.iter().filter(|w| w.desk == n).map(|w| w.used).max();
        free()
            .filter(|&n| self.homes[n].as_deref() == Some(key) && used(n).is_some())
            .max_by_key(|&n| used(n))
            .or_else(|| free().find(|&n| used(n).is_none() && self.bound[n] == Some(display)))
            .or_else(|| free().find(|&n| used(n).is_none() && self.bound[n].is_none()))
            .or_else(|| free().find(|&n| used(n).is_none()))
            .or_else(|| free().next())
    }

    /// The display for an empty workspace, when the user is on `here`.
    fn opens_on(&self, desk: usize, here: usize) -> usize {
        self.bound[desk].filter(|&d| d < self.displays.len()).unwrap_or(here)
    }

    pub fn bind(&mut self, bound: [Option<usize>; COUNT]) {
        self.bound = bound;
    }

    /// Windows without a workspace go evenly over all of them instead of into the one on screen: those found at the start, and
    /// those of a display without workspaces that is unplugged.
    pub fn spread(&mut self, on: bool) {
        self.spread = on;
    }

    /// Fewer displays than before, also when those left are the ones with workspaces.
    pub fn unplugged(&mut self, now: Ms) {
        self.unplugged = now + SETTLING;
    }

    /// A workspace for each of these new windows, from back to front: the one with the fewest windows on the same display. The
    /// front one chooses first and takes the workspace on screen when that is empty.
    fn even(&self, new: &[Seen]) -> HashMap<WindowId, usize> {
        let mut count: [usize; COUNT] = std::array::from_fn(|n| self.windows.iter().filter(|w| w.desk == n).count());
        // The display of a workspace. An empty one that is not on screen can go to any, unless the user bound it.
        let mut of: [Option<usize>; COUNT] = std::array::from_fn(|n| {
            if count[n] > 0 { Some(self.home(n)) } else { self.shown_on(n).or(self.bound[n].filter(|&d| d < self.displays.len())) }
        });
        let mut all = HashMap::new();
        for s in new.iter().rev() {
            let shown = self.displays[s.display].shown;
            let free = (0..COUNT).filter(|&n| of[n].is_none_or(|d| d == s.display));
            let Some(n) = free.min_by_key(|&n| (count[n], n != shown, n)) else { continue };
            count[n] += 1;
            of[n] = Some(s.display);
            all.insert(s.id, n);
        }
        all
    }

    /// This display shows the workspace now. One with windows still belongs to a display that is unplugged.
    fn settle(&mut self, desk: usize, display: usize) {
        let away = self.homes[desk].as_ref().is_some_and(|h| !self.displays.iter().any(|d| d.key == *h));
        if !away || !self.windows.iter().any(|w| w.desk == desk) {
            self.homes[desk] = Some(self.displays[display].key.clone());
        }
    }

    fn shown_on(&self, desk: usize) -> Option<usize> {
        self.displays.iter().position(|d| !d.desktop && d.shown == desk)
    }

    fn home(&self, desk: usize) -> usize {
        self.shown_on(desk)
            .or_else(|| self.displays.iter().position(|d| self.homes[desk].as_ref() == Some(&d.key)))
            .unwrap_or(0)
    }

    fn current(&self) -> usize {
        self.displays.get(self.front).map_or(0, |d| d.shown)
    }

    /// Take in the windows on the desktop. `alive` tells whether a window missing from the list can come back to its place,
    /// for example from another virtual desktop. One that was closed or went to the tray cannot.
    pub fn sync(&mut self, now: Ms, seen: &[Seen], alive: impl Fn(WindowId, u32) -> bool) {
        self.sync_inner(now, seen, alive, None);
    }

    /// Only the first observation assigns a group. Later syncs respect manual moves.
    pub fn sync_stage(&mut self, now: Ms, seen: &[Seen], alive: impl Fn(WindowId, u32) -> bool,
                      apps: &HashMap<(WindowId, u32), String>) {
        let first = self.outside.is_none();
        self.sync_inner(now, seen, alive, Some(apps));
        if first {
            // Choosing the front group on secondary screens must not move the keyboard there.
            let (front, recent) = (self.front, self.recent);
            for display in 0..self.displays.len() {
                if let Some(desk) = self.windows.iter().filter(|w| !w.away && !w.minimized && self.home(w.desk) == display)
                    .max_by_key(|w| w.used).map(|w| w.desk)
                {
                    self.focus(now, desk);
                }
            }
            (self.front, self.recent) = (front, recent);
        }
    }

    fn stage_desk(&self, s: &Seen, apps: &HashMap<(WindowId, u32), String>) -> Option<usize> {
        let app = apps.get(&(s.id, s.pid))?;
        let local = |n| self.home(n) == s.display;
        let same = self.windows.iter().filter(|w| !w.away && local(w.desk) && apps.get(&(w.id, w.pid)) == Some(app));
        if let Some(w) = same.max_by_key(|w| (self.shown_on(w.desk).is_some(), w.used)) {
            return Some(w.desk);
        }
        let used = |n| self.windows.iter().filter(|w| w.desk == n).map(|w| w.used).max();
        (0..COUNT).filter(|&n| {
            if used(n).is_some() { local(n) }
            else { self.shown_on(n).map_or_else(|| self.opens_on(n, s.display) == s.display, |d| d == s.display) }
        }).min_by_key(|&n| (used(n), self.displays[s.display].shown != n))
    }

    /// The desktop needs no spare number, even with all nine workspaces in use.
    pub fn desktop(&mut self, display: usize) -> Then {
        let Some(d) = self.displays.get_mut(display) else { return Then::default() };
        self.front = display;
        self.recent = Some(d.shown);
        d.desktop = true;
        Then { front: None, desktop: true }
    }

    /// One confirmed hidden representative per group, most recent first.
    pub fn cards(&self, eligible: impl Fn(WindowId) -> bool) -> Vec<(usize, WindowId, bool)> {
        let mut cards = Vec::new();
        for desk in 0..COUNT {
            if self.shown_on(desk).is_some() { continue; }
            if let Some(w) = self.windows.iter().filter(|w| w.desk == desk && !w.away && eligible(w.id))
                .max_by_key(|w| (!w.minimized, w.used))
            {
                cards.push((w.used, self.home(desk), w.id, w.minimized));
            }
        }
        cards.sort_unstable_by_key(|c| std::cmp::Reverse(c.0));
        cards.into_iter().map(|(_, d, id, small)| (d, id, small)).collect()
    }

    fn sync_inner(&mut self, now: Ms, seen: &[Seen], alive: impl Fn(WindowId, u32) -> bool,
                  stage: Option<&HashMap<(WindowId, u32), String>>) {
        let seen: Vec<Seen> = seen.iter().filter_map(|&s| self.seen_in_hand(s)).collect();
        self.windows.retain(|w| seen.iter().any(|s| (s.id, s.pid) == (w.id, w.pid)) || alive(w.id, w.pid));
        for w in &mut self.windows {
            w.away = !seen.iter().any(|s| s.id == w.id);
        }
        let first = self.outside.is_none();
        let mut outside = self.outside.take().unwrap_or_default();
        outside.retain(|&(id, pid)| alive(id, pid));
        let homeless = |s: &&Seen| {
            let lost = first || now < self.unplugged && outside.contains(&(s.id, s.pid));
            lost && s.display < self.displays.len() && s.desk.is_none_or(|n| n >= COUNT) && !self.windows.iter().any(|w| w.id == s.id)
        };
        let even = if self.spread && stage.is_none() {
            self.even(&seen.iter().filter(homeless).copied().collect::<Vec<_>>())
        } else {
            HashMap::new()
        };
        for s in &seen {
            let Some(shown) = self.displays.get(s.display).map(|d| d.shown) else {
                let tiles = match self.windows.iter().position(|w| w.id == s.id).map(|i| self.windows.remove(i)) {
                    // Not when Windows moves it because a display came or went.
                    Some(w) => {
                        let tile = w.mode == Mode::Tile || w.mode.full() && w.back == Mode::Tile;
                        w.known && tile && now >= self.settled && self.shown_on(w.desk).is_some()
                    }
                    None => !first && !outside.contains(&(s.id, s.pid)) && now >= self.settled && !s.fixed && !s.float && self.rules.is_some_and(|r| !r.float_new),
                };
                if tiles && self.rules.is_some() && !s.minimized {
                    self.arrived.push(s.id);
                }
                outside.insert((s.id, s.pid));
                continue;
            };
            let came = outside.remove(&(s.id, s.pid));
            let Some(i) = self.windows.iter().position(|w| w.id == s.id) else {
                self.clock += 1;
                let (used, minimized, display) = (self.clock, s.minimized, s.display);
                let desk = s.desk.filter(|&n| n < COUNT)
                    .or_else(|| stage.and_then(|apps| self.stage_desk(s, apps)))
                    .or_else(|| even.get(&s.id).copied()).unwrap_or(shown);
                // An empty workspace opens on its display, or on the one the window came up on.
                if self.shown_on(desk).is_none() && !self.windows.iter().any(|w| w.desk == desk) {
                    self.homes[desk] = Some(self.displays[self.opens_on(desk, s.display)].key.clone());
                }
                self.windows.push(Held { id: s.id, pid: s.pid, desk, used, minimized, display, least: s.least, ..Held::default() });
                self.look(now, self.windows.len() - 1, s);
                if !first && !came && !s.minimized && now >= self.settled {
                    self.opened = Some(s.id);
                }
                continue;
            };
            let home = self.shown_on(self.windows[i].desk);
            let w = &mut self.windows[i];
            (w.minimized, w.display) = (s.minimized, s.display);
            if w.least != s.least {
                w.least = s.least;
                self.crowded[w.desk] = true;
            }
            if home == Some(s.display) || w.moving.is_some_and(|until| now >= until) {
                w.moving = None;
            }
            // Dragged to another display. A hidden or minimized window cannot be dragged.
            if home.is_some_and(|h| h != s.display) && !s.minimized && w.moving.is_none() && !w.lifted && now >= self.settled {
                (w.desk, w.slot) = (shown, None);
                // The window goes on a cleared display, so its workspace shows again. Otherwise the window would be hidden.
                self.displays[s.display].desktop = false;
            }
            self.look(now, i, s);
        }
        self.outside = Some(outside);
        self.retile();
    }

    pub fn clear_opened(&mut self) { self.opened = None; }

    /// The window that opened last since the last call, to go to. As in GlazeWM it gets the keyboard, because Windows leaves it
    /// behind the others when the app that opened it was not in use. Not while another one covers the display.
    pub fn opened(&mut self, now: Ms, front: WindowId) -> Option<Then> {
        let id = self.opened.take().filter(|&id| id != front && self.holds(id))?;
        if self.windows.iter().any(|w| w.id == front && w.mode == Mode::Full { zoomed: false }) {
            return None;
        }
        Some(self.reveal(now, id).unwrap_or(Then { front: Some(id), desktop: false }))
    }

    /// The mouse holds this window. Until it lets go, the window counts as still where it was, on whatever display it is over.
    pub fn hand(&mut self, id: Option<WindowId>) {
        self.hand = id;
    }

    /// `None` for a window in hand that came from outside the workspaces.
    fn seen_in_hand(&self, s: Seen) -> Option<Seen> {
        if self.hand != Some(s.id) {
            return Some(s);
        }
        let w = self.windows.iter().find(|w| w.id == s.id)?;
        Some(Seen { display: self.shown_on(w.desk).unwrap_or(s.display), ..s })
    }

    /// Windows that would be tiled, but were just opened on or moved to a display without workspaces. As in GlazeWM they
    /// fill it once, see [`Desks::alone`], and are left alone from then on.
    pub fn arrived(&mut self) -> Vec<WindowId> {
        std::mem::take(&mut self.arrived)
    }

    /// The place of a window that has this area for itself.
    pub fn alone(&self, area: Area) -> Option<Rect> {
        Some(within(self.rules?, area, 1).0)
    }

    /// Take note of how a window looks, for tiling.
    fn look(&mut self, now: Ms, i: usize, s: &Seen) {
        let (Some(rules), Some(area)) = (self.rules, self.areas.get(s.display).copied()) else { return };
        let w = &mut self.windows[i];
        if s.minimized {
            return;
        }
        let covers = !s.zoomed && holds(s.rect, area.full);
        if !w.known {
            w.known = true;
            let max = (area.work.w - 10, area.work.h - 10);
            let r = Rect { w: s.rect.w.min(max.0), h: s.rect.h.min(max.1), ..s.rect };
            w.float = if rules.center { centered(r, area.work) } else { r };
            // A window that comes maximized is tiled.
            w.mode = match () {
                () if covers => Mode::Full { zoomed: false },
                () if s.fixed || s.float || rules.float_new => Mode::Float,
                () => Mode::Tile,
            };
            w.back = if s.fixed || s.float || rules.float_new { Mode::Float } else { Mode::Tile };
            if w.mode == Mode::Float {
                w.asked = Some(now + ASKED);
            }
            return;
        }
        let full = s.zoomed || covers;
        if let Some(until) = w.asked {
            if full != w.mode.full() && now < until {
                return;
            }
            w.asked = None;
        }
        if w.lifted {
            return;
        }
        // The app or the user did this without Pilune.
        match (full, w.mode) {
            (true, Mode::Full { .. }) => w.mode = Mode::Full { zoomed: s.zoomed },
            (true, before) => (w.back, w.mode) = (before, Mode::Full { zoomed: s.zoomed }),
            (false, Mode::Full { .. }) => w.mode = w.back,
            (false, Mode::Float) => w.float = s.rect,
            (false, Mode::Tile) => {}
        }
    }

    /// Displays in the order given to [`Desks::displays`].
    pub fn areas(&mut self, areas: Vec<Area>) {
        // At sign-in the windows are often there before the bar has taken its space, and then the tiles get smaller.
        if self.areas != areas {
            self.areas = areas;
            self.crowded = [true; COUNT];
        }
    }

    /// Turn tiling on with these rules, change them, or turn it off.
    pub fn rules(&mut self, rules: Option<Rules>) {
        // Wider gaps leave less room as well.
        if self.rules != rules {
            self.rules = rules;
            self.crowded = [true; COUNT];
        }
        if rules.is_none() {
            self.trees = Default::default();
            for w in &mut self.windows {
                (w.known, w.mode, w.back, w.slot, w.asked, w.lifted) = (false, Mode::Tile, Mode::Tile, None, None, false);
            }
        }
    }

    /// Make the trees hold exactly the windows that tile.
    fn retile(&mut self) {
        let Self { windows, trees, axes, .. } = self;
        for (n, tree) in trees.iter_mut().enumerate() {
            for id in tree.windows() {
                let held = windows.iter_mut().find(|w| w.id == id);
                if held.as_ref().is_some_and(|w| w.desk == n && w.tiled()) {
                    continue;
                }
                let slot = tree.remove(id);
                if let Some(w) = held {
                    w.slot = slot.filter(|_| w.desk == n);
                }
            }
        }
        let mut new: Vec<usize> = (0..windows.len()).filter(|&i| windows[i].tiled() && !trees[windows[i].desk].holds(windows[i].id)).collect();
        new.sort_by_key(|&i| windows[i].used);
        for i in new {
            let slot = windows[i].slot.take();
            let desk = windows[i].desk;
            let axis = *axes[desk].get_or_insert(trees[desk].axis());
            trees[desk].insert(windows[i].id, slot, axis, &used_in(windows));
            self.crowded[windows[i].desk] = true;
        }
        for desk in 0..COUNT {
            if std::mem::take(&mut self.crowded[desk])
                && let Some((room, gap)) = self.room(self.home(desk), self.trees[desk].windows().len())
            {
                let windows = &self.windows;
                self.trees[desk].make_room(room, gap, &|id| least_of(windows, id));
            }
        }
    }

    /// The place of each tile in a workspace. A window that does not get this small covers others, but stays on the display.
    fn tile_rects(&self, desk: usize) -> Vec<(WindowId, Rect)> {
        let tree = &self.trees[desk];
        let Some((room, gap)) = self.room(self.home(desk), tree.windows().len()) else { return vec![] };
        let mut all = tree.rects(room, gap);
        for (id, r) in &mut all {
            let least = least_of(&self.windows, *id);
            (r.w, r.h) = (r.w.max(least.0.min(room.w)), r.h.max(least.1.min(room.h)));
            (r.x, r.y) = (r.x.min(room.x + room.w - r.w), r.y.min(room.y + room.h - r.h));
        }
        all
    }

    /// The room for tiles on this display, and the gap between them.
    fn room(&self, display: usize, tiles: usize) -> Option<(Rect, i32)> {
        Some(within(self.rules?, *self.areas.get(display)?, tiles))
    }

    /// Where windows have to be. A window that is missing here may stay where it is.
    pub fn places(&self) -> Vec<(WindowId, Place)> {
        let mut all = vec![];
        for n in 0..COUNT {
            all.extend(self.tile_rects(n).into_iter().map(|(id, r)| (id, Place::At(r))));
        }
        for w in self.windows.iter().filter(|w| w.known && w.asked.is_some() && !w.minimized && !w.away && !w.lifted) {
            let place = match w.mode {
                Mode::Tile => continue,
                Mode::Float => Place::At(w.float),
                Mode::Full { zoomed: true } => Place::Zoomed,
                Mode::Full { zoomed: false } => match self.areas.get(self.home(w.desk)) {
                    Some(area) => Place::At(area.full),
                    None => continue,
                },
            };
            all.push((w.id, place));
        }
        all
    }

    /// Floating windows on screen, the last used one last. They belong in front of the tiles.
    pub fn floating(&self) -> Vec<WindowId> {
        let mut all: Vec<&Held> = self
            .windows
            .iter()
            .filter(|w| w.known && w.mode == Mode::Float && !w.minimized && !w.away && self.shown_on(w.desk).is_some())
            .collect();
        all.sort_by_key(|w| w.used);
        all.iter().map(|w| w.id).collect()
    }

    pub fn is_tiled(&self, id: WindowId) -> bool {
        self.windows.iter().any(|w| w.id == id && w.tiled())
    }

    /// Windows does not let Pilune move this one, so it gets no tile.
    pub fn refuses(&mut self, id: WindowId) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            (w.mode, w.back, w.asked) = (Mode::Float, Mode::Float, None);
        }
        self.retile();
    }

    /// The display next to this one.
    fn beside(&self, display: usize, dir: Dir) -> Option<usize> {
        let from = self.areas.get(display)?.full;
        let span = |r: Rect, axis| if axis == Axis::Row { (r.x, r.x + r.w) } else { (r.y, r.y + r.h) };
        let away = |r: Rect| {
            let (near, far) = (span(from, dir.axis()), span(r, dir.axis()));
            if dir.back() { near.0 - far.1 } else { far.0 - near.1 }
        };
        let level = |r: Rect| {
            let (a, b) = (span(from, dir.axis().other()), span(r, dir.axis().other()));
            a.0 < b.1 && b.0 < a.1
        };
        (0..self.areas.len().min(self.displays.len()))
            .filter(|&d| d != display && level(self.areas[d].full) && away(self.areas[d].full) >= 0)
            .min_by_key(|&d| away(self.areas[d].full))
    }

    /// Do what a key asks with this window, or with the workspace when it is not in use there.
    pub fn tile(&mut self, now: Ms, id: WindowId, what: Tile) -> Then {
        match what {
            Tile::Next | Tile::Previous => return self.step(now, what == Tile::Previous),
            Tile::Renumber => return self.renumber(now),
            Tile::Workspace(dir) => return self.carry(now, dir),
            Tile::Leave(desk) => return self.leave(now, id, desk.into()),
            _ if self.rules.is_none() => return Then::default(),
            _ => {}
        }
        let desk = self.current();
        let at = self.windows.iter().position(|w| w.id == id && w.desk == desk && !w.minimized && w.known);
        let mode = at.map(|i| self.windows[i].mode);
        let then = match (what, at) {
            (Tile::Focus(dir), _) => self.go(now, at, dir),
            (Tile::Turn, _) => {
                self.axes[desk] = Some(self.axis(desk).other());
                Then::default()
            }
            (Tile::Cycle, Some(_)) => {
                let want = if mode == Some(Mode::Tile) { Mode::Float } else { Mode::Tile };
                let next = self.windows.iter().filter(|w| w.desk == desk && w.known && !w.minimized && !w.away && w.mode == want);
                Then { front: next.max_by_key(|w| w.used).map(|w| w.id), desktop: false }
            }
            (Tile::Move(dir), Some(i)) => self.shift(now, i, dir),
            (Tile::Resize(axis, by), Some(i)) => {
                self.resize(now, i, axis, by as f32 / 1000.0);
                Then::default()
            }
            (Tile::Float, Some(i)) => self.set_mode(now, i, Mode::Float),
            (Tile::Tile, Some(i)) => self.set_mode(now, i, Mode::Tile),
            (Tile::Set(shape), Some(_)) => {
                let (same, key) = match shape {
                    Shape::Tile => (mode == Some(Mode::Tile), Tile::Tile),
                    Shape::Float => (mode == Some(Mode::Float), Tile::Float),
                    Shape::Full => (mode.is_some_and(Mode::full), Tile::Full),
                };
                return if same { Then::default() } else { self.tile(now, id, key) };
            }
            (Tile::Full, Some(i)) => {
                let cover = self.rules.is_some_and(|r| r.cover);
                self.set_mode(now, i, Mode::Full { zoomed: !cover })
            }
            _ => Then::default(),
        };
        if let Some(id) = then.front {
            self.used(id);
        }
        self.retile();
        then
    }

    /// Take the workspace in use to the next display in this direction. The display it leaves shows another one.
    fn carry(&mut self, now: Ms, dir: Dir) -> Then {
        let from = self.front;
        let Some(to) = self.beside(from, dir) else { return Then::default() };
        let desk = self.current();
        let Some(next) = self.spare(from, &self.displays[from].key, |n| self.shown_on(n).is_some()) else { return Then::default() };
        self.homes[desk] = Some(self.displays[to].key.clone());
        (self.displays[to].shown, self.displays[from].shown) = (desk, next);
        self.settle(next, from);
        self.front = to;
        self.focus(now, desk)
    }

    /// Number the workspaces from 1 without a gap, those of the first display first. Windows and tiles stay as they are.
    /// An empty workspace on screen gives way to the next one, or else to the one before.
    fn renumber(&mut self, now: Ms) -> Then {
        let mut then = Then::default();
        let full: Vec<usize> = (0..COUNT).filter(|&n| self.windows.iter().any(|w| w.desk == n)).collect();
        for display in 0..self.displays.len() {
            let shown = self.displays[display].shown;
            let here = |n: &usize| self.home(*n) == display;
            let next = full.iter().copied().filter(here).find(|&n| n > shown);
            let Some(next) = next.or_else(|| full.iter().copied().filter(here).rfind(|&n| n < shown)).filter(|_| !full.contains(&shown)) else {
                continue;
            };
            if display == self.front {
                let recent = self.recent;
                then = self.focus(now, next);
                self.recent = recent.filter(|&n| n != next);
            } else {
                self.displays[display].shown = next;
            }
        }
        let used = |n: usize| self.shown_on(n).is_some() || full.contains(&n);
        let mut order: Vec<usize> = (0..COUNT).filter(|&n| used(n)).collect();
        order.sort_by_key(|&n| self.home(n));
        let recent = self.recent.filter(|n| order.contains(n));
        order.extend((0..COUNT).filter(|&n| !used(n)));
        let mut to = [0; COUNT];
        for (new, &old) in order.iter().enumerate() {
            to[old] = new;
        }
        self.windows.iter_mut().for_each(|w| w.desk = to[w.desk]);
        self.displays.iter_mut().chain(&mut self.gone).for_each(|d| d.shown = to[d.shown]);
        self.recent = recent.map(|n| to[n]);
        let (mut trees, mut homes) = (std::mem::take(&mut self.trees), std::mem::take(&mut self.homes));
        let axes = std::mem::take(&mut self.axes);
        for (old, new) in to.into_iter().enumerate() {
            self.trees[new] = std::mem::take(&mut trees[old]);
            self.homes[new] = homes[old].take();
            self.axes[new] = axes[old];
        }
        then
    }

    /// The same key again goes back.
    fn set_mode(&mut self, now: Ms, i: usize, mode: Mode) -> Then {
        let w = &mut self.windows[i];
        let same = w.mode == mode || w.mode.full() && mode.full();
        let to = match (same, w.back) {
            (false, _) => mode,
            (true, back) if back != mode && !back.full() => back,
            (true, _) if mode == Mode::Tile => Mode::Float,
            (true, _) => Mode::Tile,
        };
        // Full screen in between does not count, or a window could never leave it.
        if !w.mode.full() {
            w.back = w.mode;
        }
        (w.mode, w.asked) = (to, Some(now + ASKED));
        Then::default()
    }

    fn resize(&mut self, now: Ms, i: usize, axis: Axis, by: f32) {
        let w = &mut self.windows[i];
        match w.mode {
            Mode::Tile => {
                let desk = w.desk;
                self.trees[desk].grow(w.id, axis, by);
                self.crowded[desk] = true;
                self.retile();
            }
            Mode::Float => {
                let Some(area) = self.areas.get(w.display) else { return };
                let (now_long, whole, small) = match axis {
                    Axis::Row => (&mut w.float.w, area.full.w, SMALL.0),
                    Axis::Column => (&mut w.float.h, area.full.h, SMALL.1),
                };
                let want = *now_long + (whole as f32 * by) as i32;
                *now_long = if want < *now_long { want.max(small.min(*now_long)) } else { want };
                w.asked = Some(now + ASKED);
            }
            Mode::Full { .. } => {}
        }
    }

    /// Go to the window in this direction, on the next display if there is none here.
    fn go(&mut self, now: Ms, at: Option<usize>, dir: Dir) -> Then {
        let desk = self.current();
        let here = at.map(|i| &self.windows[i]).and_then(|w| match w.mode {
            Mode::Tile => self.trees[desk].neighbor(w.id, dir, &used_in(&self.windows)),
            Mode::Float => {
                let all: Vec<WindowId> =
                    self.windows.iter().filter(|o| o.desk == desk && o.known && !o.minimized && !o.away && o.mode == Mode::Float).map(|o| o.id).collect();
                let i = all.iter().position(|&id| id == w.id).filter(|_| dir.axis() == Axis::Row && all.len() > 1)?;
                Some(all[if dir.back() { i + all.len() - 1 } else { i + 1 } % all.len()])
            }
            Mode::Full { .. } => None,
        });
        if here.is_some() {
            return Then { front: here, desktop: false };
        }
        if at.is_some_and(|i| self.windows[i].mode == Mode::Float) {
            return Then::default();
        }
        let Some(display) = self.beside(self.front, dir) else { return Then::default() };
        let desk = self.displays[display].shown;
        let then = self.focus(now, desk);
        let full = then.front.is_some_and(|id| self.windows.iter().any(|w| w.id == id && w.mode.full()));
        let near = self.trees[desk].enter(dir, &used_in(&self.windows)).filter(|_| !full);
        Then { front: near.or(then.front), ..then }
    }

    fn shift(&mut self, now: Ms, i: usize, dir: Dir) -> Then {
        let (id, desk, mode) = (self.windows[i].id, self.windows[i].desk, self.windows[i].mode);
        match mode {
            Mode::Tile => {
                let Self { windows, trees, .. } = self;
                if trees[desk].shift(id, dir, &used_in(windows)) != Moved::Edge {
                    return Then::default();
                }
            }
            Mode::Float => {
                let Some(area) = self.areas.get(self.windows[i].display).map(|a| a.work) else { return Then::default() };
                let w = &mut self.windows[i];
                if let Some(to) = pushed(w.float, area, dir) {
                    (w.float, w.asked) = (to, Some(now + ASKED));
                    return Then::default();
                }
            }
            Mode::Full { .. } => {}
        }
        let Some(display) = self.beside(self.home(desk), dir) else { return Then::default() };
        let to = self.displays[display].shown;
        self.trees[desk].remove(id);
        let work = self.areas[display].work;
        let w = &mut self.windows[i];
        (w.desk, w.slot) = (to, None);
        if mode == Mode::Tile {
            let axis = self.axis(to);
            self.trees[to].insert_from(id, dir, axis);
        } else {
            (w.float, w.asked) = (centered(w.float, work), Some(now + ASKED));
        }
        self.focus(now, to);
        Then { front: Some(id), desktop: false }
    }

    /// The next workspace that has windows or is on screen.
    fn step(&mut self, now: Ms, back: bool) -> Then {
        let here = self.current();
        let next = (1..COUNT)
            .map(|n| if back { (here + COUNT - n) % COUNT } else { (here + n) % COUNT })
            .find(|&n| self.shown_on(n).is_some() || self.windows.iter().any(|w| w.desk == n));
        next.map_or_else(Then::default, |n| self.focus(now, n))
    }

    /// The mouse takes a window out of its tile. `false` when it has none to leave.
    pub fn lift(&mut self, id: WindowId) -> bool {
        let Some(w) = self.windows.iter_mut().find(|w| w.id == id && w.known && w.mode != Mode::Float) else { return false };
        (w.mode, w.lifted, w.asked) = (Mode::Tile, true, None);
        self.retile();
        true
    }

    /// The mouse let go. The window goes to the tile under the pointer, unless it was let go to be maximized.
    pub fn drop_at(&mut self, now: Ms, id: WindowId, (x, y): (i32, i32), zoomed: bool) {
        let Some(i) = self.windows.iter().position(|w| w.id == id && w.lifted) else { return };
        self.windows[i].lifted = false;
        if zoomed {
            self.windows[i].mode = Mode::Full { zoomed: true };
            return self.retile();
        }
        let inside = |a: &Area| (a.full.x..a.full.x + a.full.w).contains(&x) && (a.full.y..a.full.y + a.full.h).contains(&y);
        let display = self.areas.iter().position(inside).filter(|&d| d < self.displays.len()).unwrap_or(self.home(self.windows[i].desk));
        let Some(d) = self.displays.get_mut(display) else { return self.retile() };
        d.desktop = false;
        let desk = d.shown;
        let w = &mut self.windows[i];
        (w.desk, w.slot) = (desk, None);
        w.moving = (w.display != display).then_some(now + MOVING);
        if let Some((room, gap)) = self.room(display, self.trees[desk].windows().len()) {
            let axis = self.axis(desk);
            self.trees[desk].drop_at(id, (x, y), axis, room, gap);
            self.crowded[desk] = true;
        }
        self.used(id);
        self.retile();
    }

    /// The mouse pulled a tile to this size.
    pub fn stretched(&mut self, id: WindowId, to: Rect) {
        let Some(w) = self.windows.iter().find(|w| w.id == id && w.tiled()) else { return };
        let desk = w.desk;
        let Some((room, gap)) = self.room(self.home(desk), self.trees[desk].windows().len()) else { return };
        let Some((_, was)) = self.tile_rects(desk).into_iter().find(|w| w.0 == id) else { return };
        let tree = &mut self.trees[desk];
        // Taken along by one pixel is not pulled.
        if (to.w - was.w).abs() > 2 {
            tree.set_length(id, Axis::Row, to.w, room, gap);
        }
        if (to.h - was.h).abs() > 2 {
            tree.set_length(id, Axis::Column, to.h, room, gap);
        }
        self.crowded[desk] = true;
        self.retile();
    }

    /// The user is working in this window.
    pub fn used(&mut self, id: WindowId) {
        let Some(i) = self.windows.iter().position(|w| w.id == id) else { return };
        self.clock += 1;
        self.windows[i].used = self.clock;
        if let Some(display) = self.shown_on(self.windows[i].desk) {
            if display != self.front {
                self.recent = Some(self.current());
            }
            self.front = display;
        }
    }

    pub fn focus(&mut self, now: Ms, desk: usize) -> Then {
        if desk >= COUNT || self.displays.is_empty() {
            return Then::default();
        }
        let before = self.current();
        if self.shown_on(desk).is_none() {
            // An empty workspace opens on its display, or where the user is.
            let empty = !self.windows.iter().any(|w| w.desk == desk);
            let on = if empty { self.opens_on(desk, self.front) } else { self.home(desk) };
            self.displays[on].desktop = false;
            self.displays[on].shown = desk;
            self.settle(desk, on);
        }
        self.front = self.home(desk);
        if before != desk {
            self.recent = Some(before);
        }
        for w in self.windows.iter_mut().filter(|w| w.desk == desk && w.display != self.front) {
            w.moving = Some(now + MOVING);
        }
        let front = self.top(desk);
        Then { front, desktop: front.is_none() }
    }

    /// The window last used in this workspace.
    fn top(&self, desk: usize) -> Option<WindowId> {
        self.windows.iter().filter(|w| w.desk == desk && !w.minimized && !w.away).max_by_key(|w| w.used).map(|w| w.id)
    }

    /// The direction new tiles go in this workspace.
    fn axis(&self, desk: usize) -> Axis {
        self.axes[desk].unwrap_or(self.trees[desk].axis())
    }

    /// The window that should have the keyboard in the workspace being worked on.
    pub fn front(&self) -> Option<WindowId> {
        self.displays.get(self.front).filter(|d| !d.desktop).and_then(|d| self.top(d.shown))
    }

    /// Move a window to a workspace and go there with it.
    pub fn send(&mut self, now: Ms, id: WindowId, desk: usize) -> Then {
        let Some(i) = self.windows.iter().position(|w| w.id == id).filter(|_| desk < COUNT) else { return Then::default() };
        // Decide where an empty workspace opens before it has a window.
        if self.windows[i].desk != desk && !self.windows.iter().any(|w| w.desk == desk) && self.shown_on(desk).is_none() {
            self.homes[desk] = self.displays.get(self.opens_on(desk, self.front)).map(|d| d.key.clone());
        }
        if self.windows[i].desk != desk {
            (self.windows[i].desk, self.windows[i].slot) = (desk, None);
        }
        // Before it counts as used last, so it opens next to the window that was.
        self.retile();
        self.clock += 1;
        self.windows[i].used = self.clock;
        self.focus(now, desk)
    }

    /// Move a window to a workspace that may be out of sight, and stay in this one.
    fn leave(&mut self, now: Ms, id: WindowId, desk: usize) -> Then {
        let here = self.current();
        let known = self.windows.iter().any(|w| w.id == id && w.desk == here);
        if !known || desk == here || desk >= COUNT {
            return Then::default();
        }
        // Go there and come back, so an empty workspace opens on the right display.
        let (front, recent) = (self.displays.clone(), self.recent);
        self.send(now, id, desk);
        // The displays go on showing what they did.
        for (now_shown, before) in self.displays.iter_mut().zip(front) {
            now_shown.shown = before.shown;
        }
        let then = self.focus(now, here);
        self.recent = recent;
        then
    }

    /// Go to a workspace. With `toggle`, picking the one in use goes back to the one before.
    pub fn pick(&mut self, now: Ms, desk: usize, toggle: bool) -> Then {
        if toggle && desk == self.current() && self.shown_on(desk).is_some() { self.back(now) } else { self.focus(now, desk) }
    }

    pub fn back(&mut self, now: Ms) -> Then {
        self.recent.map_or_else(Then::default, |desk| self.focus(now, desk))
    }

    /// Go to the workspace of this window. `None` when it is on screen already or not in any.
    pub fn reveal(&mut self, now: Ms, id: WindowId) -> Option<Then> {
        let desk = self.windows.iter().find(|w| w.id == id)?.desk;
        if self.shown_on(desk).is_some() {
            return None;
        }
        self.clock += 1;
        let clock = self.clock;
        self.windows.iter_mut().filter(|w| w.id == id).for_each(|w| w.used = clock);
        self.focus(now, desk);
        Some(Then { front: Some(id), desktop: false })
    }

    /// The display being worked on.
    pub fn display(&self) -> usize {
        self.front
    }

    pub fn holds(&self, id: WindowId) -> bool {
        self.windows.iter().any(|w| w.id == id)
    }

    /// The display this window was last seen on.
    pub fn display_of(&self, id: WindowId) -> Option<usize> {
        self.windows.iter().find(|w| w.id == id).map(|w| w.display)
    }

    /// It belongs to a workspace that is not on screen.
    pub fn is_elsewhere(&self, id: WindowId) -> bool {
        self.windows.iter().any(|w| w.id == id && self.shown_on(w.desk).is_none())
    }

    /// Windows with their process that must not be on screen now.
    pub fn hidden(&self) -> Vec<(WindowId, u32)> {
        self.windows.iter().filter(|w| self.shown_on(w.desk).is_none()).map(|w| (w.id, w.pid)).collect()
    }

    /// Windows on screen that sit on another display than their workspace, with the display to move them to.
    pub fn astray(&self) -> Vec<(WindowId, usize)> {
        self.windows
            .iter()
            .filter(|w| !w.minimized && !w.away && !w.tiled() && !w.lifted)
            .filter_map(|w| Some((w.id, self.shown_on(w.desk)?, w.display)))
            .filter(|&(_, home, at)| home != at)
            .map(|(id, home, _)| (id, home))
            .collect()
    }

    pub fn windows(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.windows.iter().map(|w| w.id)
    }

    /// All workspaces in order.
    pub fn list(&self) -> Vec<Workspace> {
        (0..COUNT)
            .map(|n| Workspace {
                name: (n + 1).to_string(),
                label: (n + 1).to_string(),
                focused: self.displays.get(self.front).is_some_and(|d| !d.desktop && d.shown == n),
                shown: self.shown_on(n).is_some(),
                monitor: Some(self.home(n)),
                axis: self.rules.map(|_| self.axis(n)),
                windows: self.windows.iter().filter(|w| w.desk == n && !w.away).map(|w| w.id).collect(),
            })
            .collect()
    }

    /// Forget the windows that are gone since the workspaces were saved.
    pub fn retain_windows(&mut self, valid: impl Fn(WindowId, u32) -> bool) {
        self.windows.retain(|w| valid(w.id, w.pid));
    }

    /// Repair what a damaged file could break.
    pub fn checked(mut self) -> Self {
        self.windows.retain(|w| w.desk < COUNT);
        self.trees = self.trees.map(Tiling::checked);
        self.recent = self.recent.filter(|&n| n < COUNT);
        self.gone.retain(|g| g.shown < COUNT);
        let shown: Vec<_> = self.displays.iter().map(|d| d.shown).collect();
        if shown.iter().enumerate().any(|(i, n)| *n >= COUNT || shown[..i].contains(n)) {
            self.displays.clear();
        }
        if self.front >= self.displays.len() {
            self.front = 0;
        }
        self
    }
}

fn within(rules: Rules, area: Area, tiles: usize) -> (Rect, i32) {
    let px = |n: i32| (n as f32 * area.scale).round() as i32;
    let (edge, top) = if rules.smart_edges && tiles < 2 { (0, 0) } else { (px(rules.edge), px(rules.edge_top)) };
    let r = area.work;
    let room = Rect { x: r.x + edge, y: r.y + top, w: (r.w - 2 * edge).max(1), h: (r.h - top - edge).max(1) };
    (room, px(rules.gap))
}

fn least_of(windows: &[Held], id: WindowId) -> (i32, i32) {
    windows.iter().find(|w| w.id == id).map_or((0, 0), |w| w.least)
}

fn used_in(windows: &[Held]) -> impl Fn(WindowId) -> u64 + '_ {
    |id| windows.iter().find(|w| w.id == id).map_or(0, |w| w.used)
}

fn holds(outer: Rect, inner: Rect) -> bool {
    outer.x <= inner.x && outer.y <= inner.y && outer.x + outer.w >= inner.x + inner.w && outer.y + outer.h >= inner.y + inner.h
}

fn centered(r: Rect, area: Rect) -> Rect {
    Rect { x: area.x + (area.w - r.w) / 2, y: area.y + (area.h - r.h) / 2, ..r }
}

/// A floating window one step further. `None` when it is at the edge.
fn pushed(r: Rect, area: Rect, dir: Dir) -> Option<Rect> {
    let (at, long, from, room) = match dir.axis() {
        Axis::Row => (r.x, r.w, area.x, area.w),
        Axis::Column => (r.y, r.h, area.y, area.h),
    };
    let (first, last) = (from, from + room - long);
    if at == if dir.back() { first } else { last } {
        return None;
    }
    // Small windows go in more steps.
    let steps = match long as f32 / room as f32 {
        x if x < 0.2 => 5,
        x if x < 0.4 => 4,
        x if x < 0.6 => 3,
        _ => 2,
    };
    let step = (room - long).max(0) / steps;
    let to = match dir.back() {
        // From outside the display it first comes in.
        true if at > last => last,
        false if at < first => first,
        true if at - step - SNAP < first => first,
        false if at + step + SNAP > last => last,
        true => at - step,
        false => at + step,
    };
    Some(if dir.axis() == Axis::Row { Rect { x: to, ..r } } else { Rect { y: to, ..r } })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(id: WindowId, display: usize) -> Seen {
        Seen { id, pid: 100, display, ..Seen::default() }
    }

    fn keys(all: &[&str]) -> Vec<String> {
        all.iter().map(|k| (*k).to_owned()).collect()
    }

    fn desks(displays: &[&str], seen: &[Seen]) -> Desks {
        let mut d = Desks::default();
        d.displays(0, &keys(displays));
        d.sync(0, seen, |_, _| false);
        d
    }

    fn windows(d: &Desks, n: usize) -> Vec<WindowId> {
        d.list()[n - 1].windows.clone()
    }

    fn shown(d: &Desks) -> Vec<String> {
        d.list().into_iter().filter(|w| w.shown).map(|w| w.name).collect()
    }

    fn hidden(d: &Desks) -> Vec<WindowId> {
        d.hidden().into_iter().map(|w| w.0).collect()
    }

    #[test]
    fn stage_groups_apps_and_respects_manual_moves_and_rules() {
        let mut d = Desks::default();
        d.displays(0, &keys(&["left", "right"]));
        let mut seen = vec![at(1, 0), at(2, 0), at(3, 0), at(4, 1)];
        let apps = [(1, "a"), (2, "b"), (3, "a"), (4, "a"), (5, "c"), (6, "a")]
            .map(|(id, app)| ((id, 100), app.to_owned())).into_iter().collect();
        d.sync_stage(0, &seen, |_, _| false, &apps);
        assert_eq!(hidden(&d), [2]);
        assert_eq!(d.display(), 0);
        assert_eq!(windows(&d, 1), [1, 3]);
        d.send(1, 3, 4);
        seen.push(Seen { desk: Some(6), float: true, ..at(5, 0) });
        seen.push(at(6, 0));
        d.sync_stage(2, &seen, |_, _| false, &apps);
        assert_eq!(windows(&d, 5), [3, 6]);
        assert_eq!(windows(&d, 7), [5]);
        assert!(d.desktop(0).desktop);
        assert_eq!(shown(&d), ["2"]);
        assert_eq!(d.cards(|id| id != 5).len(), 3);
        assert_eq!(d.reveal(3, 2).unwrap().front, Some(2));
        assert_eq!(d.cards(|_| true)[0].1, 6);
        assert!(!d.is_elsewhere(4));
    }

    #[test]
    fn a_window_moved_to_a_cleared_display_stays_on_screen() {
        let mut d = desks(&["a", "b"], &[at(1, 0), at(2, 1)]);
        d.desktop(1);
        assert_eq!(hidden(&d), [2]);
        d.sync(5_000, &[at(1, 1), at(2, 1)], |_, _| false);
        assert!(hidden(&d).is_empty());
        assert_eq!(windows(&d, 2), [1, 2]);

        // The same for a tile dropped there.
        let mut d = tiles(&["a", "b"], Rules::default());
        see(&mut d, 0, &[win(1), win(2)]);
        d.desktop(1);
        d.lift(1);
        d.drop_at(1, 1, (1500, 400), false);
        assert_eq!((windows(&d, 2), hidden(&d)), (vec![1], vec![]));
    }

    #[test]
    fn stage_full_capacity_desktop_mru_minimized_and_away() {
        let mut d = Desks::default();
        d.displays(0, &keys(&["main"]));
        let mut seen: Vec<_> = (1..=10).map(|id| at(id, 0)).collect();
        seen[1].minimized = true;
        let apps = seen.iter().map(|s| ((s.id, s.pid), s.id.to_string())).collect();
        d.sync_stage(0, &seen, |_, _| false, &apps);
        assert_eq!(windows(&d, 1), [1, 10]);
        assert_eq!(d.cards(|_| true).last(), Some(&(0, 2, true)));
        d.desktop(0);
        assert_eq!(d.front(), None);
        assert_eq!(d.cards(|_| true).len(), COUNT);
        assert!(d.list().iter().all(|w| !w.shown && !w.focused));
        d.sync_stage(1, &seen[2..], |_, _| true, &apps);
        assert_eq!(d.cards(|_| true).len(), COUNT - 1);
        assert_eq!(d.pick(2, 0, true).front, Some(10));
        assert_eq!(d.cards(|_| true)[0].1, 9);
    }

    #[test]
    fn each_display_starts_with_its_own_windows() {
        let d = desks(&["a", "b"], &[at(1, 0), at(2, 1), at(3, 0)]);
        assert_eq!((windows(&d, 1), windows(&d, 2)), (vec![1, 3], vec![2]));
        assert_eq!(shown(&d), ["1", "2"]);
        assert!(d.hidden().is_empty() && d.list()[0].focused);
    }

    #[test]
    fn switching_hides_the_old_workspace_and_returns_to_the_last_used_window() {
        let mut d = desks(&["a"], &[at(1, 0), at(2, 0)]);
        d.used(1);
        assert_eq!(d.focus(0, 2), Then { front: None, desktop: true });
        assert_eq!(hidden(&d), [1, 2]);
        d.sync(0, &[at(1, 0), at(2, 0), at(3, 0)], |_, _| false);
        assert_eq!(windows(&d, 3), [3], "a new window joins the workspace on screen");
        assert_eq!(d.back(0).front, Some(1));
        assert_eq!(hidden(&d), [3]);
        assert_eq!(d.back(0).front, Some(3), "back goes to and fro");
    }

    #[test]
    fn a_minimized_window_keeps_its_workspace_but_is_not_brought_up() {
        let mut d = desks(&["a"], &[at(1, 0), at(2, 0)]);
        d.used(2);
        d.sync(0, &[at(1, 0), Seen { minimized: true, ..at(2, 0) }], |_, _| false);
        d.focus(0, 4);
        assert_eq!(d.focus(0, 0).front, Some(1));
        assert_eq!(windows(&d, 1), [1, 2]);
    }

    #[test]
    fn sending_a_window_takes_the_user_along() {
        let mut d = desks(&["a"], &[at(1, 0), at(2, 0)]);
        assert_eq!(d.send(0, 1, 4).front, Some(1));
        assert_eq!((windows(&d, 1), windows(&d, 5)), (vec![2], vec![1]));
        assert_eq!((shown(&d), hidden(&d)), (keys(&["5"]), vec![2]));
        assert_eq!(d.send(0, 99, 2), Then::default(), "a window Pilune does not hold");
        assert_eq!(d.send(0, 1, 9), Then::default());
    }

    #[test]
    fn a_window_can_be_sent_away_alone() {
        let mut d = desks(&["a", "b"], &[at(1, 0), at(2, 0), at(3, 1)]);
        d.focus(0, 0);
        d.recent = Some(6);
        d.used(1);
        assert_eq!(d.tile(0, 1, Tile::Leave(4)).front, Some(2), "the user stays with what is left");
        assert_eq!((windows(&d, 1), windows(&d, 5)), (vec![2], vec![1]));
        assert_eq!((shown(&d), d.recent), (keys(&["1", "2"]), Some(6)));
        assert_eq!(d.tile(0, 2, Tile::Leave(4)), Then { front: None, desktop: true });
        assert_eq!(d.tile(0, 3, Tile::Leave(4)), Then::default(), "not a window of this workspace");
        assert_eq!(d.focus(0, 4).front, Some(2));
        assert_eq!(shown(&d), keys(&["2", "5"]), "it opens where the user was");
    }

    #[test]
    fn a_workspace_on_another_display_is_focused_there() {
        let mut d = desks(&["a", "b"], &[at(1, 0), at(2, 1)]);
        assert_eq!(d.focus(0, 1).front, Some(2));
        assert!(d.hidden().is_empty(), "both stay on screen");
        // An unused number opens on the display in use, which is now the second.
        d.focus(0, 6);
        assert_eq!((shown(&d), hidden(&d)), (keys(&["1", "7"]), vec![2]));
        // Workspace 2 has windows, so it returns to its own display even when called from the first.
        d.used(1);
        assert_eq!(d.focus(0, 1).front, Some(2));
        assert_eq!(shown(&d), ["1", "2"]);
    }

    #[test]
    fn dragging_to_another_display_changes_workspace_but_sending_there_does_not_bounce() {
        let mut d = desks(&["a", "b"], &[at(1, 0), at(2, 1)]);
        d.sync(0, &[at(1, 1), at(2, 1)], |_, _| false);
        assert_eq!(windows(&d, 2), [1, 2]);

        // Sent back to the first display. It is still on the second until Windows has moved it.
        d.send(10, 1, 0);
        assert_eq!(d.astray(), [(1, 0)]);
        d.sync(20, &[at(1, 1), at(2, 1)], |_, _| false);
        assert_eq!(windows(&d, 1), [1]);
        d.sync(30, &[at(1, 0), at(2, 1)], |_, _| false);
        assert!(d.astray().is_empty());
        // It arrived, so the next move is the user's.
        d.sync(40, &[at(1, 1), at(2, 1)], |_, _| false);
        assert_eq!(windows(&d, 2), [1, 2]);

        // A window that refuses to move ends up where it stays.
        d.send(100, 1, 0);
        d.sync(100 + MOVING, &[at(1, 1), at(2, 1)], |_, _| false);
        assert_eq!(windows(&d, 2), [1, 2]);
    }

    #[test]
    fn unplugging_a_display_loses_no_window_and_plugging_it_in_brings_its_workspace_back() {
        let mut d = desks(&["a", "b"], &[at(1, 0), at(2, 1)]);
        d.focus(0, 1);
        d.displays(0, &keys(&["a"]));
        d.sync(0, &[at(1, 0), at(2, 0)], |_, _| false);
        assert_eq!((shown(&d), windows(&d, 2), hidden(&d)), (keys(&["1"]), vec![2], vec![2]));
        d.displays(0, &keys(&["a", "b"]));
        assert_eq!(shown(&d), ["1", "2"]);
        assert_eq!(d.astray(), [(2, 1)]);
    }

    #[test]
    fn a_display_that_comes_back_gets_its_workspaces_back() {
        let there = [at(1, 0), at(2, 1), at(3, 1)];
        let mut d = desks(&["a", "b"], &there);
        d.used(3);
        d.send(0, 3, 4);
        assert_eq!(shown(&d), ["1", "5"]);
        d.displays(10_000, &keys(&["a"]));
        // Windows put all windows on the display that is left, and the user goes on there.
        let one = [at(1, 0), at(2, 0), at(3, 0)];
        d.sync(10_100, &one, |_, _| false);
        d.focus(20_000, 1);
        d.focus(20_000, 4);
        assert_eq!(shown(&d), ["5"]);
        d.displays(30_000, &keys(&["a", "b"]));
        assert_eq!((shown(&d), d.list()[4].monitor), (keys(&["1", "5"]), Some(1)));
        assert_eq!(d.front(), Some(3), "the user stays in the same window");
        // They are on their way, and Windows moves another one by mistake.
        d.sync(30_100, &[at(1, 1), at(2, 0), at(3, 0)], |_, _| false);
        assert_eq!([1, 2, 5].map(|n| windows(&d, n)), [vec![1], vec![2], vec![3]]);
        d.sync(40_000, &there, |_, _| false);
        assert_eq!([1, 2, 5].map(|n| windows(&d, n)), [vec![1], vec![2], vec![3]]);
        d.focus(40_000, 1);
        assert_eq!(shown(&d), ["1", "2"], "it opens on its own display again");
        d.sync(50_000, &[at(1, 1), at(2, 1), at(3, 1)], |_, _| false);
        assert_eq!(windows(&d, 2), [1, 2], "now it is the user who drags");
    }

    #[test]
    fn another_display_alone_goes_on_with_the_same_workspace() {
        let mut d = desks(&["laptop"], &[at(1, 0), at(2, 0)]);
        d.send(0, 2, 2);
        d.displays(10_000, &keys(&["screen"]));
        d.sync(10_100, &[at(1, 0), at(2, 0)], |_, _| false);
        assert_eq!((shown(&d), d.front(), hidden(&d)), (keys(&["3"]), Some(2), vec![1]));
        d.displays(20_000, &keys(&["laptop"]));
        assert_eq!((shown(&d), d.front()), (keys(&["3"]), Some(2)));
    }

    #[test]
    fn an_empty_workspace_opens_on_the_display_the_user_chose() {
        let mut d = desks(&["a", "b"], &[at(1, 0), at(2, 0)]);
        let mut bound = [None; COUNT];
        (bound[4], bound[5], bound[6]) = (Some(1), Some(1), Some(7));
        d.bind(bound);
        d.focus(0, 4);
        assert_eq!((d.display(), shown(&d)), (1, keys(&["1", "5"])));
        d.focus(0, 6);
        assert_eq!((d.display(), shown(&d)), (1, keys(&["1", "7"])), "there is no eighth display");
        d.focus(0, 0);
        assert_eq!(d.send(0, 2, 5), Then { front: Some(2), desktop: false });
        assert_eq!((d.display(), shown(&d)), (1, keys(&["1", "6"])));
    }

    #[test]
    fn a_workspace_moves_to_the_display_beside_with_its_windows() {
        let mut d = tiles(&["a", "b"], Rules::default());
        let right = |id| Seen { display: 1, rect: Rect { x: 1100, y: 100, w: 400, h: 300 }, ..win(id) };
        let all = [win(1), win(2), right(3)];
        see(&mut d, 0, &all);
        d.send(0, 2, 4);
        see(&mut d, 5_000, &all);
        assert_eq!(d.tile(5_000, 2, Tile::Workspace(Dir::Left)), Then::default(), "no display there");
        assert_eq!(d.tile(5_000, 2, Tile::Workspace(Dir::Right)).front, Some(2));
        assert_eq!((shown(&d), hidden(&d)), (keys(&["1", "5"]), vec![3]));
        assert_eq!((place(&d, 1), place(&d, 2)), (column(0, 1000), column(1000, 1000)));
        assert_eq!(d.list()[4].monitor, Some(1));
        // The only workspace of a display leaves an empty one behind.
        d.focus(5_000, 0);
        d.tile(5_000, 1, Tile::Workspace(Dir::Right));
        assert_eq!((shown(&d), d.front()), (keys(&["1", "3"]), Some(1)));
    }

    #[test]
    fn only_a_closed_window_is_forgotten() {
        let mut d = desks(&["a"], &[at(1, 0), at(2, 0)]);
        d.sync(0, &[at(1, 0)], |id, _| id == 2);
        assert_eq!(windows(&d, 1), [1], "on another virtual desktop");
        d.focus(0, 2);
        d.sync(0, &[at(1, 0), at(2, 0)], |_, _| false);
        assert_eq!(windows(&d, 1), [1, 2], "back where it was");
        d.focus(0, 3);
        // Windows gave the number of a closed window to another process.
        d.sync(0, &[at(1, 0), Seen { pid: 7, ..at(2, 0) }], |_, _| false);
        assert_eq!((windows(&d, 1), windows(&d, 4)), (vec![1], vec![2]));
    }

    #[test]
    fn windows_without_a_workspace_go_evenly_over_all_of_them() {
        let counts = |d: &Desks| (1..=COUNT).map(|n| windows(d, n).len()).collect::<Vec<_>>();
        let start = |shown: &[&str], seen: &[Seen], spread: bool| {
            let mut d = Desks::default();
            d.spread(spread);
            d.displays(0, &keys(shown));
            d.sync(0, seen, |_, _| true);
            d
        };
        // From back to front, so 6 is the window in use. It stays on screen.
        let six: Vec<Seen> = (1..=6).map(|id| at(id, 0)).collect();
        assert_eq!(counts(&start(&["a"], &six, false))[..2], [6, 0], "only when the user wants it");
        let d = start(&["a"], &six, true);
        assert_eq!(counts(&d), [1, 1, 1, 1, 1, 1, 0, 0, 0]);
        assert_eq!((windows(&d, 1), shown(&d)), (vec![6], vec!["1".to_owned()]));
        let many: Vec<Seen> = (1..=20).map(|id| at(id, 0)).collect();
        assert!(counts(&start(&["a"], &many, true)).iter().all(|n| (2..=3).contains(n)));

        // A new window opens where the user is.
        let mut d = d;
        d.sync(1, &[&six[..], &[at(7, 0)]].concat(), |_, _| true);
        assert_eq!(windows(&d, 1), [6, 7]);

        // Each display keeps its windows, and a rule goes first.
        let d = start(&["a", "b"], &[at(1, 0), at(2, 1), at(3, 1), at(4, 0), Seen { desk: Some(8), ..at(5, 0) }], true);
        for (id, display) in [(1, 0), (4, 0), (2, 1), (3, 1)] {
            let desk = (0..COUNT).find(|&n| windows(&d, n + 1).contains(&id)).unwrap();
            assert_eq!((d.home(desk), windows(&d, desk + 1).len()), (display, 1), "{id}");
        }
        assert_eq!(windows(&d, 9), [5]);

        // 8 and 9 are on a display without workspaces. Unplugged, they go where there is room, but not when they are dragged.
        let out = usize::MAX;
        let both = |display| [&six[..], &[at(8, display), at(9, display)]].concat();
        let mut d = start(&["a"], &both(out), true);
        let mut dragged = d.clone();
        d.unplugged(5_000);
        d.sync(5_100, &both(0), |_, _| true);
        assert_eq!(counts(&d), [1, 1, 1, 1, 1, 1, 1, 1, 0]);
        dragged.sync(5_100, &both(0), |_, _| true);
        assert_eq!(windows(&dragged, 1).len(), 3);
    }

    #[test]
    fn revealing_goes_to_the_window_and_leaves_a_visible_one_alone() {
        let mut d = desks(&["a"], &[at(1, 0), at(2, 0)]);
        assert_eq!(d.reveal(0, 1), None);
        d.focus(0, 2);
        assert_eq!(d.reveal(0, 1).unwrap().front, Some(1));
        assert_eq!(shown(&d), ["1"]);
        assert_eq!(d.reveal(0, 99), None);
    }

    #[test]
    fn a_restart_puts_everything_back_and_a_damaged_file_is_harmless() {
        let mut d = desks(&["a"], &[at(1, 0), at(2, 0)]);
        d.send(0, 2, 2);
        let text = serde_json::to_string(&d).unwrap();
        let mut again: Desks = serde_json::from_str::<Desks>(&text).unwrap().checked();
        again.displays(0, &keys(&["a"]));
        again.sync(0, &[at(1, 0), at(2, 0)], |_, _| false);
        assert_eq!((again.hidden(), again.list()), (d.hidden(), d.list()));

        let broken = r#"{"displays":[{"key":"a","shown":44}],"front":9,"recent":80,"windows":[{"id":1,"pid":2,"desk":12,"used":0}]}"#;
        let mut d = serde_json::from_str::<Desks>(broken).unwrap().checked();
        d.displays(0, &keys(&["a"]));
        d.sync(0, &[at(1, 0)], |_, _| false);
        assert_eq!((d.list().len(), d.back(0)), (COUNT, Then::default()));
    }

    #[test]
    fn more_displays_than_workspaces() {
        let names: Vec<String> = (0..11).map(|n| n.to_string()).collect();
        let mut d = Desks::default();
        d.displays(0, &names);
        d.sync(0, &[at(1, 10), at(2, 8)], |_, _| false);
        assert!(!d.holds(1) && d.holds(2), "windows on the extra displays are left alone");
    }

    #[test]
    fn a_workspace_keeps_its_direction_until_the_user_turns_it() {
        assert_eq!(desks(&["a"], &[at(1, 0)]).list()[0].axis, None, "no tiling");
        let mut d = tiles(&["a"], Rules::default());
        see(&mut d, 0, &[win(1), win(2)]);
        let axis = |d: &Desks, n: usize| d.list()[n].axis;
        assert_eq!(axis(&d, 0), Some(Axis::Row));
        // The keyboard may be on another display.
        d.tile(0, 99, Tile::Turn);
        let down = Some(Axis::Column);
        assert_eq!((axis(&d, 0), place(&d, 1), place(&d, 2)), (down, column(0, 500), column(500, 500)), "what is there stays");
        // Whichever window is in use, the new one goes below it.
        d.used(1);
        see(&mut d, 1, &[win(1), win(2), win(3)]);
        assert_eq!((axis(&d, 0), place(&d, 3)), (down, Some(Place::At(Rect { x: 0, y: 420, w: 500, h: 380 }))));
        // Moving, dragging, closing and opening do not turn it.
        d.tile(2, 3, Tile::Move(Dir::Right));
        assert_eq!(axis(&d, 0), down);
        d.lift(2);
        d.drop_at(3, 2, (5, 700), false);
        assert_eq!(axis(&d, 0), down);
        d.sync(4, &[], |_, _| false);
        see(&mut d, 5, &[win(4), win(5)]);
        assert_eq!((axis(&d, 0), place(&d, 4), place(&d, 5)), (down, Some(Place::At(Rect { y: 40, h: 380, ..LEFT })), Some(Place::At(Rect { y: 420, h: 380, ..LEFT }))));
        assert_eq!(axis(&d, 4), Some(Axis::Row), "each workspace has its own");
        // It goes along with the workspace's number and over a restart.
        d.focus(6, 4);
        d.tile(6, 0, Tile::Turn);
        see(&mut d, 7, &[win(4), win(5), win(6)]);
        d.tile(8, 6, Tile::Renumber);
        let back = serde_json::from_str::<Desks>(&serde_json::to_string(&d).unwrap()).unwrap().checked();
        assert_eq!((back.axis(0), back.axis(1), back.axis(2)), (Axis::Column, Axis::Column, Axis::Row));
    }

    #[test]
    fn a_window_fills_a_display_without_workspaces_once() {
        // Only display 0 has workspaces.
        let out = usize::MAX;
        let mut d = tiles(&["a"], Rules { edge: 10, edge_top: 20, ..Rules::default() });
        let start = [at(1, 0), at(2, 0), at(3, out), Seen { float: true, ..at(4, 0) }];
        d.sync(0, &start, |_, _| true);
        assert!(d.arrived().is_empty(), "what is there at the start stays as it is");
        d.sync(1, &[at(1, out), at(2, 0), at(3, out), Seen { float: true, ..at(4, out) }], |_, _| true);
        assert_eq!(d.arrived(), [1], "a floating one keeps its size");
        assert!(!d.holds(1));
        d.sync(2, &[at(1, out), at(2, 0), at(3, out)], |_, _| true);
        assert!(d.arrived().is_empty(), "after that it is the user's");
        // Opened there, back and out again.
        d.sync(3, &[at(1, 0), at(2, 0), at(3, out), at(5, out), Seen { fixed: true, ..at(6, out) }], |_, _| true);
        assert_eq!((d.arrived(), d.holds(1)), (vec![5], true));
        d.sync(4, &[at(1, out), at(2, 0)], |_, _| true);
        assert_eq!(d.arrived(), [1]);
        let area = Area { full: Rect { x: 1000, ..LEFT }, work: Rect { x: 1000, y: 40, w: 1000, h: 760 }, scale: 1.0 };
        assert_eq!(d.alone(area), Some(Rect { x: 1010, y: 60, w: 980, h: 730 }));
        // Windows moves them itself when displays change.
        d.displays(5, &keys(&["b"]));
        d.sync(5, &[at(2, out)], |_, _| true);
        assert!(d.arrived().is_empty());
        d.rules(None);
        d.sync(5 + SETTLING, &[at(7, out)], |_, _| true);
        assert!(d.arrived().is_empty(), "nothing without tiling");
    }

    #[test]
    fn a_window_in_hand_changes_display_when_the_mouse_lets_go() {
        let out = usize::MAX;
        let mut d = tiles(&["a"], Rules::default());
        d.sync(0, &[at(1, 0), at(2, 0)], |_, _| true);
        d.hand(Some(1));
        assert!(d.lift(1));
        d.sync(1, &[at(1, out), at(2, 0)], |_, _| true);
        assert_eq!((d.holds(1), d.arrived()), (true, vec![]), "it only passes over the other display");
        d.sync(2, &[at(1, 0), at(2, 0)], |_, _| true);
        assert!(!d.is_tiled(1), "still in hand");
        d.hand(None);
        d.drop_at(3, 1, (10, 60), false);
        d.sync(3, &[at(1, out), at(2, 0)], |_, _| true);
        assert_eq!((d.holds(1), d.arrived()), (false, vec![1]));
        // And back. The tiles do not make room before it is there.
        let before = d.places();
        d.hand(Some(1));
        d.sync(4, &[at(1, 0), at(2, 0)], |_, _| true);
        assert_eq!((d.holds(1), d.places()), (false, before));
        d.hand(None);
        d.sync(5, &[at(1, 0), at(2, 0)], |_, _| true);
        assert!(d.is_tiled(1));
        // One that opens in hand, like a tab pulled out of a browser.
        d.hand(Some(3));
        d.sync(6, &[at(1, 0), at(2, 0), at(3, 0)], |_, _| true);
        assert!(!d.holds(3));
    }

    #[test]
    fn a_window_that_opens_behind_gets_the_keyboard_once() {
        let mut d = tiles(&["a"], Rules::default());
        let to = |id| Some(Then { front: Some(id), desktop: false });
        d.sync(0, &[at(1, 0), at(2, usize::MAX)], |_, _| true);
        assert_eq!(d.opened(0, 0), None, "it was there at the start");
        d.sync(1, &[at(1, 0), at(2, 0), Seen { minimized: true, ..at(3, 0) }], |_, _| true);
        assert_eq!(d.opened(1, 1), None, "one only came over, the other is minimized");
        d.sync(2, &[at(1, 0), at(4, 0)], |_, _| true);
        assert_eq!((d.opened(2, 1), d.opened(2, 1)), (to(4), None));
        d.sync(3, &[at(1, 0), at(5, 0)], |_, _| true);
        assert_eq!(d.opened(3, 5), None, "Windows did it already");
        // A rule sends it to a workspace that is not on screen.
        d.sync(4, &[at(1, 0), Seen { desk: Some(3), ..at(6, 0) }], |_, _| true);
        assert!(d.is_elsewhere(6) && !d.is_elsewhere(1) && !d.is_elsewhere(99));
        assert_eq!((d.opened(4, 1), d.list()[3].shown), (to(6), true));
        assert!(!d.is_elsewhere(6) && d.is_elsewhere(1));
        // A film or a game stays in front.
        d.sync(5, &[Seen { rect: LEFT, ..at(6, 0) }], |_, _| true);
        d.sync(6, &[Seen { rect: LEFT, ..at(6, 0) }, at(7, 0)], |_, _| true);
        assert_eq!(d.opened(6, 6), None);
    }

    #[test]
    fn windows_that_stay_large_are_stacked_and_never_leave_the_display() {
        let mut d = tiles(&["a"], Rules::default());
        let big = |id| Seen { least: (430, 300), ..at(id, 0) };
        let wide = |d: &Desks| d.places().iter().all(|(_, p)| matches!(p, Place::At(r) if r.w >= 430 && r.h >= 300 && r.x + r.w <= 1000 && r.y + r.h <= 800));
        d.sync(0, &[big(1), big(2)], |_, _| true);
        d.sync(1, &[big(1), big(2), big(3), big(4)], |_, _| true);
        assert!(wide(&d), "{:?}", d.places());
        let spots: HashSet<_> = d.places().iter().map(|(_, p)| match p { Place::At(r) => (r.x, r.y), Place::Zoomed => (0, 0) }).collect();
        assert_eq!(spots.len(), 4, "none covers another");
        // Neither the keys nor the mouse make one smaller than it gets.
        let apart = |d: &Desks| {
            let all: Vec<Rect> = d.places().iter().filter_map(|(_, p)| match p { Place::At(r) => Some(*r), Place::Zoomed => None }).collect();
            all.iter().enumerate().all(|(i, a)| all[..i].iter().all(|b| a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y))
        };
        for axis in [Axis::Row, Axis::Column] {
            for by in [-900, 900] {
                d.tile(1, 1, Tile::Resize(axis, by));
                assert!(wide(&d) && apart(&d), "{:?}", d.places());
            }
        }
        d.stretched(1, Rect { x: 0, y: 0, w: 950, h: 100 });
        assert!(wide(&d) && apart(&d), "{:?}", d.places());
        // An app only tells later.
        let mut d = tiles(&["a"], Rules::default());
        d.sync(0, &[at(1, 0), at(2, 0), at(3, 0)], |_, _| true);
        d.sync(1, &[big(1), big(2), big(3)], |_, _| true);
        assert!(wide(&d), "{:?}", d.places());
        // No room for them in any way.
        let huge = |id| Seen { least: (900, 700), ..at(id, 0) };
        d.sync(2, &[huge(1), huge(2), huge(3)], |_, _| true);
        assert!(d.places().iter().all(|(_, p)| matches!(p, Place::At(r) if r.x >= 0 && r.x + r.w <= 1000 && r.y >= 0 && r.y + r.h <= 800)));
    }

    /// At sign-in Pilune finds every window at once, before the bar has its space and before busy apps tell how small they get.
    #[test]
    fn windows_found_at_start_do_not_cover_each_other() {
        const FULL: Rect = Rect { x: 0, y: 0, w: 1920, h: 1200 };
        const LEAST: [(i32, i32); 5] = [(817, 101), (817, 101), (690, 851), (584, 742), (434, 402)];
        let apart = |d: &Desks| {
            let all: Vec<Rect> = d.places().iter().filter_map(|(_, p)| match p { Place::At(r) => Some(*r), Place::Zoomed => None }).collect();
            all.len() == 5
                && all.iter().enumerate().all(|(i, a)| all[..i].iter().all(|b| a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y))
        };
        // Lehmer codes give each of the 120 orders once.
        for code in 0..120usize {
            let (mut left, mut rest, mut order) = ((1..=5).collect::<Vec<WindowId>>(), code, vec![]);
            for n in (1..=5).rev() {
                order.push(left.remove(rest % n));
                rest /= n;
            }
            for late in 0..=5 {
                let mut d = Desks::default();
                d.displays(0, &keys(&["a"]));
                d.areas(vec![Area { full: FULL, work: FULL, scale: 1.25 }]);
                d.rules(Some(Rules::default()));
                let seen = |known: usize| -> Vec<Seen> {
                    order.iter().enumerate().map(|(i, &id)| Seen { least: if i < known { LEAST[id as usize - 1] } else { (0, 0) }, ..at(id, 0) }).collect()
                };
                d.sync(0, &seen(5 - late), |_, _| true);
                d.areas(vec![Area { full: FULL, work: Rect { y: 49, h: 1151, ..FULL }, scale: 1.25 }]);
                for known in 5 - late..=5 {
                    d.sync(1, &seen(known), |_, _| true);
                }
                assert!(apart(&d), "{order:?} {late} late {:?}", d.places());
            }
        }
    }

    const LEFT: Rect = Rect { x: 0, y: 0, w: 1000, h: 800 };

    /// Tiling on displays of 1000 x 800 next to each other, with a bar of 40 on top.
    fn tiles(displays: &[&str], rules: Rules) -> Desks {
        let mut d = Desks::default();
        d.displays(0, &keys(displays));
        let area = |i: usize| {
            let full = Rect { x: i as i32 * 1000, ..LEFT };
            Area { full, work: Rect { y: 40, h: 760, ..full }, scale: 1.0 }
        };
        d.areas((0..displays.len()).map(area).collect());
        d.rules(Some(rules));
        d
    }

    fn win(id: WindowId) -> Seen {
        Seen { rect: Rect { x: 100, y: 100, w: 400, h: 300 }, ..at(id, 0) }
    }

    fn see(d: &mut Desks, now: Ms, seen: &[Seen]) {
        d.sync(now, seen, |_, _| false);
    }

    fn place(d: &Desks, id: WindowId) -> Option<Place> {
        d.places().into_iter().find(|p| p.0 == id).map(|p| p.1)
    }

    fn column(x: i32, w: i32) -> Option<Place> {
        Some(Place::At(Rect { x, y: 40, w, h: 760 }))
    }

    #[test]
    fn tiled_windows_share_the_work_area_with_gaps() {
        let mut d = tiles(&["a"], Rules { gap: 10, edge: 5, edge_top: 1, ..Rules::default() });
        see(&mut d, 0, &[win(1), win(2)]);
        assert_eq!(place(&d, 1), Some(Place::At(Rect { x: 5, y: 41, w: 490, h: 754 })));
        assert_eq!(place(&d, 2), Some(Place::At(Rect { x: 505, y: 41, w: 490, h: 754 })));
        d.areas[0].scale = 2.0;
        assert_eq!(place(&d, 1), Some(Place::At(Rect { x: 10, y: 42, w: 480, h: 748 })));
        d.rules(Some(Rules { edge: 5, edge_top: 5, smart_edges: true, ..Rules::default() }));
        see(&mut d, 0, &[win(1)]);
        assert_eq!(place(&d, 1), column(0, 1000), "alone it fills the area");
        d.rules(None);
        assert!(d.places().is_empty());
    }

    #[test]
    fn new_windows_tile_unless_they_cannot() {
        let mut d = tiles(&["a"], Rules { center: true, ..Rules::default() });
        let fixed = Seen { fixed: true, ..win(2) };
        let film = Seen { rect: LEFT, ..win(3) };
        let zoomed = Seen { zoomed: true, rect: Rect { x: -8, y: 32, w: 1016, h: 776 }, ..win(4) };
        see(&mut d, 0, &[win(1), fixed, film, zoomed]);
        assert_eq!((place(&d, 1), place(&d, 4)), (column(0, 500), column(500, 500)));
        assert_eq!(place(&d, 2), Some(Place::At(Rect { x: 300, y: 270, w: 400, h: 300 })), "in the middle once");
        assert_eq!(place(&d, 3), None, "a film in full screen is left alone");
        see(&mut d, 10, &[win(1), fixed, film, win(4)]);
        assert_eq!(place(&d, 2), None, "then the user may move it");
        assert_eq!(d.floating(), [2]);
    }

    #[test]
    fn an_app_that_fills_the_screen_by_itself_gets_its_tile_back() {
        for full in [Seen { rect: LEFT, ..win(1) }, Seen { zoomed: true, ..win(1) }] {
            let mut d = tiles(&["a"], Rules::default());
            see(&mut d, 0, &[win(1), win(2)]);
            d.tile(0, 1, Tile::Resize(Axis::Row, 100));
            see(&mut d, 1, &[full, win(2)]);
            assert_eq!((place(&d, 1), place(&d, 2)), (None, column(0, 1000)));
            see(&mut d, 2, &[win(1), win(2)]);
            assert_eq!((place(&d, 1), place(&d, 2)), (column(0, 600), column(600, 400)));
        }
    }

    #[test]
    fn a_key_for_full_screen_is_not_undone_while_the_window_still_changes() {
        let mut d = tiles(&["a"], Rules::default());
        see(&mut d, 0, &[win(1), win(2)]);
        let zoomed = Seen { zoomed: true, ..win(1) };
        d.tile(0, 1, Tile::Full);
        assert_eq!(place(&d, 1), Some(Place::Zoomed));
        see(&mut d, 100, &[win(1), win(2)]);
        assert_eq!(place(&d, 1), Some(Place::Zoomed), "not there yet");
        see(&mut d, 200, &[zoomed, win(2)]);
        assert_eq!(place(&d, 1), None);
        d.tile(300, 1, Tile::Full);
        see(&mut d, 400, &[zoomed, win(2)]);
        assert_eq!(place(&d, 1), column(0, 500), "still maximized, but on its way back");
        see(&mut d, 500, &[win(1), win(2)]);
        assert_eq!(place(&d, 1), column(0, 500));
        // An app that refuses keeps its tile.
        d.tile(600, 1, Tile::Full);
        see(&mut d, 5_000, &[win(1), win(2)]);
        assert_eq!(place(&d, 1), column(0, 500));
    }

    #[test]
    fn floating_and_back_keeps_the_tile_and_its_size() {
        let mut d = tiles(&["a"], Rules { center: true, ..Rules::default() });
        see(&mut d, 0, &[win(1), win(2)]);
        d.tile(0, 1, Tile::Resize(Axis::Row, 100));
        d.tile(0, 1, Tile::Float);
        let middle = Rect { x: 300, y: 270, w: 400, h: 300 };
        assert_eq!((place(&d, 1), place(&d, 2)), (Some(Place::At(middle)), column(0, 1000)));
        d.tile(0, 1, Tile::Resize(Axis::Row, -500));
        assert_eq!(place(&d, 1), Some(Place::At(Rect { w: 250, ..middle })));
        d.tile(0, 1, Tile::Float);
        assert_eq!(place(&d, 1), column(0, 600));
        d.tile(0, 1, Tile::Tile);
        assert!(!d.is_tiled(1), "the tile key turns tiling off for a tile");
        d.tile(0, 1, Tile::Full);
        d.tile(0, 1, Tile::Full);
        assert!(!d.is_tiled(1), "it floated before full screen");
        d.tile(0, 1, Tile::Tile);
        assert!(d.is_tiled(1));
    }

    #[test]
    fn a_minimized_window_leaves_its_tile_and_returns_to_it() {
        let mut d = tiles(&["a"], Rules::default());
        see(&mut d, 0, &[win(1), win(2), win(3)]);
        let small = Seen { minimized: true, rect: Rect::default(), ..win(2) };
        see(&mut d, 1, &[win(1), small, win(3)]);
        assert_eq!((place(&d, 2), place(&d, 3)), (None, column(500, 500)));
        see(&mut d, 2, &[win(1), win(2), win(3)]);
        assert_eq!(place(&d, 2), column(333, 334));
    }

    #[test]
    fn a_window_that_leaves_the_desktop_leaves_its_tile() {
        let mut d = tiles(&["a"], Rules::default());
        see(&mut d, 0, &[win(1), win(2)]);
        assert_eq!((place(&d, 1), place(&d, 2)), (column(0, 500), column(500, 500)));
        // On another virtual desktop. It comes back to the same place.
        d.sync(10, &[win(2)], |_, _| true);
        assert_eq!((place(&d, 1), place(&d, 2)), (None, column(0, 1000)));
        assert_eq!((windows(&d, 1), d.front()), (vec![2], Some(2)));
        see(&mut d, 20, &[win(1), win(2)]);
        assert_eq!((place(&d, 1), place(&d, 2)), (column(0, 500), column(500, 500)));
        // Closed to the tray. When it shows up again it is a new window for the workspace in use.
        see(&mut d, 30, &[win(2)]);
        assert_eq!((place(&d, 1), place(&d, 2)), (None, column(0, 1000)));
        d.focus(30, 4);
        see(&mut d, 40, &[win(1), win(2)]);
        assert_eq!((windows(&d, 1), windows(&d, 5), place(&d, 1)), (vec![2], vec![1], column(0, 1000)));
    }

    #[test]
    fn rules_name_an_app_and_part_of_its_title() {
        let lines = |all: &[&str]| all.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let rules = AppRules::parse(
            &lines(&["Calc.exe", "chrome: DevTools", " "]),
            &lines(&["ditto"]),
            &lines(&["telegram: 3", "chrome: Gmail: 9", "word: 0", "excel: 10", "nonsense"]),
        );
        let float = Fate { float: true, ..Fate::default() };
        assert_eq!((rules.fate("CALC", "Calculator"), rules.fate("calculator", "")), (float, Fate::default()));
        assert_eq!((rules.fate("chrome", "devtools - page"), rules.fate("chrome", "Page")), (float, Fate::default()));
        assert!(rules.fate("Ditto", "").ignored);
        assert_eq!((rules.fate("Telegram", "x").desk, rules.fate("chrome", "Inbox - Gmail").desk), (Some(2), Some(8)));
        assert_eq!((rules.fate("word", "").desk, rules.fate("excel", "").desk), (None, None));
    }

    #[test]
    fn a_new_window_opens_floating_or_elsewhere_when_the_user_wants_it() {
        let mut d = tiles(&["a", "b"], Rules { center: true, ..Rules::default() });
        let there = Seen { desk: Some(4), ..win(2) };
        see(&mut d, 0, &[win(1), there, Seen { float: true, ..win(3) }]);
        assert_eq!((windows(&d, 1), windows(&d, 5), hidden(&d)), (vec![1, 3], vec![2], vec![2]));
        assert_eq!((place(&d, 1), d.floating()), (column(0, 1000), vec![3]));
        d.tile(0, 3, Tile::Tile);
        assert_eq!(place(&d, 1), column(0, 500), "a key still tiles it");
        assert_eq!(d.reveal(0, 2).unwrap().front, Some(2));
        // Moved away by the user, it stays there.
        d.send(0, 2, 0);
        see(&mut d, 5_000, &[win(1), there, win(3)]);
        assert_eq!(windows(&d, 1), [1, 2, 3]);
    }

    #[test]
    fn a_window_taken_along_leaves_no_hole_and_opens_next_to_the_last_used() {
        let mut d = tiles(&["a"], Rules::default());
        see(&mut d, 0, &[win(1), win(2)]);
        d.focus(0, 1);
        see(&mut d, 1, &[win(1), win(2), win(3), win(4)]);
        d.used(3);
        d.focus(1, 0);
        d.send(1, 1, 1);
        assert_eq!(place(&d, 2), column(0, 1000));
        assert_eq!((place(&d, 3), place(&d, 1), place(&d, 4)), (column(0, 333), column(333, 334), column(667, 333)));
        assert_eq!(hidden(&d), [2]);
    }

    #[test]
    fn focus_and_moves_cross_to_the_next_display() {
        let mut d = tiles(&["a", "b"], Rules::default());
        let right = |id| Seen { display: 1, rect: Rect { x: 1100, y: 100, w: 400, h: 300 }, ..win(id) };
        see(&mut d, 0, &[win(1), win(2), right(3), right(4)]);
        d.used(1);
        assert_eq!(d.tile(0, 1, Tile::Focus(Dir::Right)).front, Some(2));
        assert_eq!(d.tile(0, 2, Tile::Focus(Dir::Right)).front, Some(3), "the near side of the next display");
        assert_eq!(d.tile(0, 3, Tile::Focus(Dir::Left)).front, Some(2));
        assert_eq!(d.tile(0, 2, Tile::Focus(Dir::Up)), Then::default());
        assert_eq!(d.tile(0, 2, Tile::Move(Dir::Left)), Then::default());
        assert_eq!(place(&d, 2), column(0, 500));
        d.tile(0, 2, Tile::Move(Dir::Right));
        assert_eq!(d.tile(0, 2, Tile::Move(Dir::Right)).front, Some(2));
        assert_eq!((windows(&d, 1), windows(&d, 2)), (vec![1], vec![2, 3, 4]));
        assert_eq!((place(&d, 1), place(&d, 2)), (column(0, 1000), column(1000, 333)));
        assert!(d.astray().is_empty(), "its tile brings it there");
        see(&mut d, 10, &[win(1), win(2), right(3), right(4)]);
        assert_eq!(windows(&d, 2), [2, 3, 4], "on its way");
    }

    #[test]
    fn setting_a_shape_twice_changes_nothing() {
        let mut d = tiles(&["a"], Rules::default());
        see(&mut d, 0, &[win(1), win(2)]);
        for _ in 0..2 {
            d.tile(0, 1, Tile::Set(Shape::Float));
            assert!(!d.is_tiled(1));
        }
        for _ in 0..2 {
            d.tile(0, 1, Tile::Set(Shape::Tile));
            assert!(d.is_tiled(1));
        }
    }

    #[test]
    fn floating_windows_move_in_steps_and_stop_at_the_edge() {
        let area = Rect { x: 0, y: 40, w: 1000, h: 760 };
        let r = Rect { x: 300, y: 270, w: 400, h: 300 };
        assert_eq!(pushed(r, area, Dir::Left), Some(Rect { x: 100, ..r }));
        assert_eq!(pushed(Rect { x: 100, ..r }, area, Dir::Left), Some(Rect { x: 0, ..r }));
        assert_eq!(pushed(Rect { x: 0, ..r }, area, Dir::Left), None);
        assert_eq!(pushed(r, area, Dir::Down), Some(Rect { y: 385, ..r }));
        assert_eq!(pushed(Rect { x: 900, ..r }, area, Dir::Left), Some(Rect { x: 600, ..r }), "first back onto the display");
    }

    #[test]
    fn dragging_takes_a_tile_out_and_drops_it_under_the_pointer() {
        let mut d = tiles(&["a", "b"], Rules::default());
        see(&mut d, 0, &[win(1), win(2), win(3)]);
        assert!(d.lift(1));
        assert_eq!((place(&d, 1), place(&d, 2)), (None, column(0, 500)));
        see(&mut d, 1, &[win(1), win(2), win(3)]);
        assert_eq!(place(&d, 1), None, "the hand holds it");
        d.drop_at(2, 1, (990, 400), false);
        assert_eq!(place(&d, 1), column(667, 333));
        d.lift(1);
        d.drop_at(3, 1, (1500, 400), false);
        assert_eq!((windows(&d, 2), place(&d, 1)), (vec![1], column(1000, 1000)));
        see(&mut d, 4, &[win(1), win(2), win(3)]);
        assert_eq!(windows(&d, 2), [1], "its place follows a moment later");
        d.lift(2);
        d.drop_at(5, 2, (500, 0), true);
        assert_eq!((place(&d, 2), place(&d, 3)), (None, column(0, 1000)));
        d.stretched(3, Rect { w: 10, ..LEFT });
        assert_eq!(place(&d, 3), column(0, 1000), "nothing to share with");
    }

    #[test]
    fn pulling_an_edge_resizes_the_tile() {
        let mut d = tiles(&["a"], Rules::default());
        see(&mut d, 0, &[win(1), win(2)]);
        d.stretched(1, Rect { x: 0, y: 40, w: 700, h: 500 });
        assert_eq!((place(&d, 1), place(&d, 2)), (column(0, 700), column(700, 300)));
    }

    #[test]
    fn next_and_previous_skip_empty_workspaces() {
        let mut d = desks(&["a"], &[at(1, 0)]);
        d.send(0, 1, 4);
        see(&mut d, 0, &[at(1, 0)]);
        d.focus(0, 1);
        see(&mut d, 0, &[at(1, 0), at(2, 0)]);
        d.tile(0, 0, Tile::Next);
        assert_eq!(shown(&d), ["5"]);
        d.tile(0, 0, Tile::Next);
        assert_eq!(shown(&d), ["2"], "around the end");
        d.tile(0, 0, Tile::Previous);
        assert_eq!(shown(&d), ["5"]);
        d.pick(0, 4, false);
        assert_eq!(shown(&d), ["5"]);
        d.pick(0, 4, true);
        assert_eq!(shown(&d), ["2"], "the same number again goes back");
    }

    #[test]
    fn renumbering_closes_the_gaps_and_moves_nothing() {
        let mut d = tiles(&["a", "b"], Rules::default());
        let far = Seen { display: 1, rect: Rect { x: 1100, y: 100, w: 400, h: 300 }, ..win(4) };
        let all = [win(1), win(2), win(3), far];
        see(&mut d, 0, &all);
        d.send(0, 1, 3);
        d.send(0, 2, 6);
        d.send(0, 3, 6);
        see(&mut d, 5_000, &all);
        let (hidden, front) = (hidden(&d), d.front());
        let mut places = d.places();
        d.tile(5_000, 3, Tile::Renumber);
        let mut now = d.places();
        let hidden_now = self::hidden(&d);
        places.sort_by_key(|p| p.0);
        now.sort_by_key(|p| p.0);
        assert_eq!((now, hidden_now, d.front()), (places, hidden, front));
        assert_eq!([1, 2, 3, 4].map(|n| windows(&d, n)), [vec![1], vec![2, 3], vec![4], vec![]], "display by display");
        assert_eq!(shown(&d), ["2", "3"]);
        d.back(5_000);
        assert_eq!(shown(&d), ["1", "3"], "the workspace before is still the same one");
    }

    #[test]
    fn renumbering_leaves_an_empty_workspace_for_the_one_that_takes_its_number() {
        let mut d = desks(&["a"], &[at(1, 0), at(2, 0), at(3, 0)]);
        d.send(0, 2, 2);
        d.send(0, 3, 4);
        d.focus(0, 1);
        assert_eq!(d.tile(0, 0, Tile::Renumber).front, Some(2), "3 becomes the new 2");
        assert_eq!((shown(&d), windows(&d, 1), windows(&d, 2), windows(&d, 3)), (vec!["2".to_owned()], vec![1], vec![2], vec![3]));
        d.focus(0, 8);
        assert_eq!(d.tile(0, 0, Tile::Renumber).front, Some(3), "at the end the one before");
        assert_eq!(shown(&d), ["3"]);
        assert_eq!(d.tile(0, 0, Tile::Renumber), Then::default());
        let mut empty = desks(&["a"], &[]);
        empty.focus(0, 4);
        empty.tile(0, 0, Tile::Renumber);
        assert_eq!(shown(&empty), ["1"]);
    }

    #[test]
    fn a_window_windows_does_not_let_go_gets_no_tile() {
        let mut d = tiles(&["a"], Rules::default());
        see(&mut d, 0, &[win(1), win(2)]);
        d.refuses(1);
        assert_eq!((place(&d, 1), place(&d, 2)), (None, column(0, 1000)));
        see(&mut d, 1, &[win(1), win(2)]);
        assert_eq!(place(&d, 1), None);
    }

    #[test]
    fn tiles_survive_a_restart() {
        let mut d = tiles(&["a"], Rules::default());
        see(&mut d, 0, &[win(1), win(2), win(3)]);
        d.tile(0, 3, Tile::Turn);
        d.tile(0, 1, Tile::Resize(Axis::Row, 200));
        d.tile(0, 2, Tile::Float);
        see(&mut d, 5_000, &[win(1), win(2), win(3)]);
        let mut back = serde_json::from_str::<Desks>(&serde_json::to_string(&d).unwrap()).unwrap().checked();
        back.areas(d.areas.clone());
        back.rules(d.rules);
        see(&mut back, 0, &[win(1), win(2), win(3)]);
        assert_eq!(back.places(), d.places());
        assert_eq!(back.floating(), [2]);
    }
}
