//! Pilune's own workspaces: which window belongs to which one, and which one each display shows.
//!
//! Only the bookkeeping lives here. `platform::desks` hides, shows and moves the real windows.

use serde::{Deserialize, Serialize};

use crate::data::{Ms, WindowId, Workspace};

pub const COUNT: usize = 9;
/// A window sent to another display needs time to get there. Until then it does not count as dragged back.
const MOVING: Ms = 1_500;

/// A window as it is on the desktop now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub id: WindowId,
    pub pid: u32,
    /// Position in the list given to [`Desks::displays`].
    pub display: usize,
    pub minimized: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Held {
    id: WindowId,
    pid: u32,
    desk: usize,
    /// Larger is more recent.
    used: u64,
    #[serde(skip)]
    minimized: bool,
    #[serde(skip)]
    display: usize,
    #[serde(skip)]
    moving: Option<Ms>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Display {
    /// Stays the same when displays are unplugged and plugged in again.
    key: String,
    shown: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Desks {
    displays: Vec<Display>,
    /// The display being worked on.
    front: usize,
    /// The display that last showed each workspace, by key.
    homes: [Option<String>; COUNT],
    windows: Vec<Held>,
    /// The workspace to go back to.
    recent: Option<usize>,
    clock: u64,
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
    /// The displays from left to right in Windows' order. Workspaces of an unplugged display go to the first one left.
    pub fn displays(&mut self, keys: &[String]) {
        if keys.is_empty() || keys.iter().eq(self.displays.iter().map(|d| &d.key)) {
            return;
        }
        let old = std::mem::take(&mut self.displays);
        let front = old.get(self.front).map(|d| d.key.clone());
        let mut taken: Vec<usize> = old.iter().filter(|d| keys.contains(&d.key)).map(|d| d.shown).collect();
        for key in keys {
            let kept = old.iter().find(|d| d.key == *key).map(|d| d.shown);
            // A new display takes back a workspace that was on it, else one that is free.
            let shown = kept
                .or_else(|| (0..COUNT).find(|&n| !taken.contains(&n) && self.homes[n].as_ref() == Some(key)))
                .or_else(|| (0..COUNT).find(|&n| !taken.contains(&n) && !self.windows.iter().any(|w| w.desk == n)))
                .or_else(|| (0..COUNT).find(|n| !taken.contains(n)));
            // More displays than workspaces: Pilune leaves the rest alone.
            let Some(shown) = shown else { break };
            if kept.is_none() {
                taken.push(shown);
            }
            self.homes[shown] = Some(key.clone());
            self.displays.push(Display { key: key.clone(), shown });
        }
        self.front = front.and_then(|k| self.displays.iter().position(|d| d.key == k)).unwrap_or(0);
    }

    fn shown_on(&self, desk: usize) -> Option<usize> {
        self.displays.iter().position(|d| d.shown == desk)
    }

    fn home(&self, desk: usize) -> usize {
        self.shown_on(desk)
            .or_else(|| self.displays.iter().position(|d| self.homes[desk].as_ref() == Some(&d.key)))
            .unwrap_or(0)
    }

    fn current(&self) -> usize {
        self.displays.get(self.front).map_or(0, |d| d.shown)
    }

    /// Take in the windows on the desktop. `alive` tells whether a window missing from the list still exists, for example
    /// on another virtual desktop.
    pub fn sync(&mut self, now: Ms, seen: &[Seen], alive: impl Fn(WindowId, u32) -> bool) {
        self.windows.retain(|w| seen.iter().any(|s| (s.id, s.pid) == (w.id, w.pid)) || alive(w.id, w.pid));
        for s in seen {
            let Some(shown) = self.displays.get(s.display).map(|d| d.shown) else {
                self.windows.retain(|w| w.id != s.id);
                continue;
            };
            let Some(i) = self.windows.iter().position(|w| w.id == s.id) else {
                self.clock += 1;
                self.windows.push(Held {
                    id: s.id, pid: s.pid, desk: shown, used: self.clock, minimized: s.minimized, display: s.display, moving: None,
                });
                continue;
            };
            let home = self.shown_on(self.windows[i].desk);
            let w = &mut self.windows[i];
            (w.minimized, w.display) = (s.minimized, s.display);
            if home == Some(s.display) || w.moving.is_some_and(|until| now >= until) {
                w.moving = None;
            }
            // Dragged to another display. A hidden or minimized window cannot be dragged.
            if home.is_some_and(|h| h != s.display) && !s.minimized && w.moving.is_none() {
                w.desk = shown;
            }
        }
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
            // An empty workspace opens where the user is.
            let empty = !self.windows.iter().any(|w| w.desk == desk);
            let on = if empty { self.front } else { self.home(desk) };
            self.displays[on].shown = desk;
            self.homes[desk] = Some(self.displays[on].key.clone());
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
        self.windows.iter().filter(|w| w.desk == desk && !w.minimized).max_by_key(|w| w.used).map(|w| w.id)
    }

    /// The window that should have the keyboard in the workspace being worked on.
    pub fn front(&self) -> Option<WindowId> {
        self.top(self.current())
    }

    /// Move a window to a workspace and go there with it.
    pub fn send(&mut self, now: Ms, id: WindowId, desk: usize) -> Then {
        let Some(i) = self.windows.iter().position(|w| w.id == id).filter(|_| desk < COUNT) else { return Then::default() };
        // Decide where an empty workspace opens before it has a window.
        if self.windows[i].desk != desk && !self.windows.iter().any(|w| w.desk == desk) && self.shown_on(desk).is_none() {
            self.homes[desk] = self.displays.get(self.front).map(|d| d.key.clone());
        }
        self.windows[i].desk = desk;
        self.clock += 1;
        self.windows[i].used = self.clock;
        self.focus(now, desk)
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

    pub fn holds(&self, id: WindowId) -> bool {
        self.windows.iter().any(|w| w.id == id)
    }

    /// The display this window was last seen on.
    pub fn display_of(&self, id: WindowId) -> Option<usize> {
        self.windows.iter().find(|w| w.id == id).map(|w| w.display)
    }

    /// Windows with their process that must not be on screen now.
    pub fn hidden(&self) -> Vec<(WindowId, u32)> {
        self.windows.iter().filter(|w| self.shown_on(w.desk).is_none()).map(|w| (w.id, w.pid)).collect()
    }

    /// Windows on screen that sit on another display than their workspace, with the display to move them to.
    pub fn astray(&self) -> Vec<(WindowId, usize)> {
        self.windows
            .iter()
            .filter(|w| !w.minimized)
            .filter_map(|w| Some((w.id, self.shown_on(w.desk)?, w.display)))
            .filter(|&(_, home, at)| home != at)
            .map(|(id, home, _)| (id, home))
            .collect()
    }

    /// All workspaces in order.
    pub fn list(&self) -> Vec<Workspace> {
        (0..COUNT)
            .map(|n| Workspace {
                name: (n + 1).to_string(),
                label: (n + 1).to_string(),
                focused: !self.displays.is_empty() && self.current() == n,
                shown: self.shown_on(n).is_some(),
                windows: self.windows.iter().filter(|w| w.desk == n).map(|w| w.id).collect(),
            })
            .collect()
    }

    /// Repair what a damaged file could break.
    pub fn checked(mut self) -> Self {
        self.windows.retain(|w| w.desk < COUNT);
        self.recent = self.recent.filter(|&n| n < COUNT);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn at(id: WindowId, display: usize) -> Seen {
        Seen { id, pid: 100, display, minimized: false }
    }

    fn keys(all: &[&str]) -> Vec<String> {
        all.iter().map(|k| (*k).to_owned()).collect()
    }

    fn desks(displays: &[&str], seen: &[Seen]) -> Desks {
        let mut d = Desks::default();
        d.displays(&keys(displays));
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
        d.displays(&keys(&["a"]));
        d.sync(0, &[at(1, 0), at(2, 0)], |_, _| false);
        assert_eq!((shown(&d), windows(&d, 2), hidden(&d)), (keys(&["1"]), vec![2], vec![2]));
        d.displays(&keys(&["a", "b"]));
        assert_eq!(shown(&d), ["1", "2"]);
        assert_eq!(d.astray(), [(2, 1)]);
    }

    #[test]
    fn only_a_closed_window_is_forgotten() {
        let mut d = desks(&["a"], &[at(1, 0), at(2, 0)]);
        d.sync(0, &[at(1, 0)], |id, _| id == 2);
        assert_eq!(windows(&d, 1), [1, 2], "on another virtual desktop");
        d.focus(0, 3);
        // Windows gave the number of a closed window to another process.
        d.sync(0, &[at(1, 0), Seen { pid: 7, ..at(2, 0) }], |_, _| false);
        assert_eq!((windows(&d, 1), windows(&d, 4)), (vec![1], vec![2]));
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
        again.displays(&keys(&["a"]));
        again.sync(0, &[at(1, 0), at(2, 0)], |_, _| false);
        assert_eq!((again.hidden(), again.list()), (d.hidden(), d.list()));

        let broken = r#"{"displays":[{"key":"a","shown":44}],"front":9,"recent":80,"windows":[{"id":1,"pid":2,"desk":12,"used":0}]}"#;
        let mut d = serde_json::from_str::<Desks>(broken).unwrap().checked();
        d.displays(&keys(&["a"]));
        d.sync(0, &[at(1, 0)], |_, _| false);
        assert_eq!((d.list().len(), d.back(0)), (COUNT, Then::default()));
    }

    #[test]
    fn more_displays_than_workspaces() {
        let names: Vec<String> = (0..11).map(|n| n.to_string()).collect();
        let mut d = Desks::default();
        d.displays(&names);
        d.sync(0, &[at(1, 10), at(2, 8)], |_, _| false);
        assert!(!d.holds(1) && d.holds(2), "windows on the extra displays are left alone");
    }
}
