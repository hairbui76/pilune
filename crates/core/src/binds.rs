// SPDX-License-Identifier: GPL-3.0-only
//! Command names follow GlazeWM (GPL-3.0), rewritten for Pilune.
//! Keys of the user's own for windows and workspaces, with commands written as in GlazeWM.
//!
//! One line is one key: `alt+g: toggle-floating`. Several commands have a semicolon between them, and `shell-exec` takes
//! the rest of the line. `none` leaves a key to the app in front. `open-search` is Pilune's own: the search of Start.

use crate::desks::{COUNT, Shape, Tile};
use crate::msg::Hot;
use crate::snap::{Shortcut, parse_shortcut};
use crate::tiling::{Axis, Dir};

/// The helper for apps with administrator rights gets the keys in one small message, so there is an end to them.
pub const MAX: usize = 64;

/// What the keyboard hook has to know about a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Own {
    pub key: Shortcut,
    /// Leave it to the app.
    pub pass: bool,
    /// Go on while it is held down.
    pub held: bool,
    /// Works while tiling is paused too.
    pub always: bool,
}

/// By line. A type of its own, because long arrays have no default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owns(pub [Option<Own>; MAX]);

impl Default for Owns {
    fn default() -> Self {
        Self::NONE
    }
}

impl Owns {
    pub const NONE: Self = Self([None; MAX]);

    pub fn of(binds: &[Bind]) -> Self {
        Self::configured(binds, true)
    }

    pub fn configured(binds: &[Bind], tiling: bool) -> Self {
        Self(std::array::from_fn(|i| {
            let bind = binds.get(i)?;
            let needs_tiles = bind.acts.iter().any(|act| matches!(act, Act::Hot(Hot::Tile(_))));
            (tiling || !needs_tiles).then(|| bind.own())
        }))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Hot(Hot),
    Run { line: String, hidden: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bind {
    pub key: Shortcut,
    /// Empty leaves the key to the app.
    pub acts: Vec<Act>,
}

impl Bind {
    pub fn parse(line: &str) -> Option<Self> {
        let (key, what) = line.split_once(':')?;
        let key = parse_shortcut(key)?;
        let acts = if what.trim() == "none" { vec![] } else { commands(what)? };
        Some(Self { key, acts })
    }

    pub fn own(&self) -> Own {
        let resizes = |a: &Act| matches!(a, Act::Hot(Hot::Tile(Tile::Resize(..))));
        Own {
            key: self.key,
            pass: self.acts.is_empty(),
            held: !self.acts.is_empty() && self.acts.iter().all(resizes),
            always: self.acts.iter().any(|a| matches!(a, Act::Hot(Hot::Tile(Tile::Pause) | Hot::Search))),
        }
    }
}

/// Lines that make no sense are left out.
pub fn parse(lines: &[String]) -> Vec<Bind> {
    lines.iter().filter_map(|l| Bind::parse(l)).take(MAX).collect()
}

/// `None` when there is a command Pilune does not have.
fn commands(text: &str) -> Option<Vec<Act>> {
    let mut all = vec![];
    let mut rest = text.trim();
    while !rest.is_empty() {
        if let Some(line) = shell(rest) {
            all.push(line?);
            break;
        }
        let (one, more) = rest.split_once(';').unwrap_or((rest, ""));
        all.push(Act::Hot(command(one)?));
        rest = more.trim();
    }
    // Pilune has one key for this pair.
    let both = all.windows(2).position(|w| match (&w[0], &w[1]) {
        (Act::Hot(Hot::Tile(Tile::Leave(n))), Act::Hot(Hot::Workspace(m))) => usize::from(*n) == *m,
        _ => false,
    });
    if let Some(i) = both
        && let Act::Hot(Hot::Workspace(n)) = all.remove(i + 1)
    {
        all[i] = Act::Hot(Hot::ToWorkspace(n));
    }
    (!all.is_empty()).then_some(all)
}

/// `shell-exec`, or `None` when it is another command.
fn shell(text: &str) -> Option<Option<Act>> {
    let rest = text.strip_prefix("shell-exec")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim();
    let hide = rest.strip_prefix("--hide-window").filter(|r| r.starts_with(char::is_whitespace));
    let line = hide.unwrap_or(rest).trim();
    Some((!line.is_empty()).then(|| Act::Run { line: line.into(), hidden: hide.is_some() }))
}

fn command(text: &str) -> Option<Hot> {
    // `--direction=left` is the same as `--direction left`.
    let text = text.replace('=', " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let (&name, rest) = words.split_first()?;
    let tile = |t| Some(Hot::Tile(t));
    // What Settings has for all windows needs no word here.
    let plain = rest.iter().all(|w| matches!(*w, "--centered" | "--maximized" | "true"));
    match (name, rest) {
        ("focus", ["--direction", d]) => tile(Tile::Focus(dir(d)?)),
        ("focus", ["--workspace", n]) => Some(Hot::Workspace(desk(n)?)),
        ("focus", ["--recent-workspace"]) => Some(Hot::LastWorkspace),
        ("focus", ["--next-active-workspace"]) => tile(Tile::Next),
        ("focus", ["--prev-active-workspace"]) => tile(Tile::Previous),
        ("move", ["--direction", d]) => tile(Tile::Move(dir(d)?)),
        ("move", ["--workspace", n]) => tile(Tile::Leave(desk(n)? as u8)),
        ("move-workspace", ["--direction", d]) => tile(Tile::Workspace(dir(d)?)),
        ("resize", ["--width", by]) => tile(Tile::Resize(Axis::Row, share(by)?)),
        ("resize", ["--height", by]) => tile(Tile::Resize(Axis::Column, share(by)?)),
        ("toggle-floating", _) if plain => tile(Tile::Float),
        ("toggle-fullscreen", _) if plain => tile(Tile::Full),
        ("set-floating", _) if plain => tile(Tile::Set(Shape::Float)),
        ("set-fullscreen", _) if plain => tile(Tile::Set(Shape::Full)),
        ("open-search", []) => Some(Hot::Search),
        ("wm-enable-binding-mode", ["--name", "resize"]) => tile(Tile::Resizing(true)),
        ("wm-disable-binding-mode", ["--name", "resize"]) => tile(Tile::Resizing(false)),
        (_, []) => tile(match name {
            "toggle-tiling" => Tile::Tile,
            "set-tiling" => Tile::Set(Shape::Tile),
            "toggle-minimized" | "set-minimized" => Tile::Minimize,
            "toggle-tiling-direction" => Tile::Turn,
            "close" => Tile::Close,
            "manage" => Tile::Manage,
            "wm-cycle-focus" => Tile::Cycle,
            "wm-rearrange-workspaces" => Tile::Renumber,
            "wm-redraw" => Tile::Redraw,
            "wm-toggle-pause" => Tile::Pause,
            _ => return None,
        }),
        _ => None,
    }
}

fn dir(word: &str) -> Option<Dir> {
    match word {
        "left" => Some(Dir::Left),
        "right" => Some(Dir::Right),
        "up" => Some(Dir::Up),
        "down" => Some(Dir::Down),
        _ => None,
    }
}

fn desk(word: &str) -> Option<usize> {
    word.parse::<usize>().ok()?.checked_sub(1).filter(|&n| n < COUNT)
}

/// `+2%` in thousandths.
fn share(word: &str) -> Option<i32> {
    let percent = word.strip_suffix('%')?.parse::<i32>().ok()?;
    (percent != 0 && percent.abs() <= 100).then_some(percent * 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acts(line: &str) -> Option<Vec<Act>> {
        Bind::parse(line).map(|b| b.acts)
    }

    fn hot(line: &str) -> Option<Hot> {
        match acts(line)?.as_slice() {
            [Act::Hot(h)] => Some(*h),
            _ => None,
        }
    }

    #[test]
    fn commands_read_as_in_glazewm() {
        assert_eq!(hot("alt+left: focus --direction left"), Some(Hot::Tile(Tile::Focus(Dir::Left))));
        assert_eq!(hot("alt+y: resize --width -5%"), Some(Hot::Tile(Tile::Resize(Axis::Row, -50))));
        assert_eq!(hot("alt+y: toggle-floating --centered=true"), Some(Hot::Tile(Tile::Float)));
        assert_eq!(hot("alt+y: move --workspace 3"), Some(Hot::Tile(Tile::Leave(2))));
        assert_eq!(hot("alt+y: move --workspace 3; focus --workspace 3"), Some(Hot::ToWorkspace(2)), "as Alt+Shift+3");
        assert_eq!(hot("alt+space: open-search"), Some(Hot::Search));
        let two = acts("alt+y: set-tiling; wm-redraw").unwrap();
        assert_eq!(two, [Act::Hot(Hot::Tile(Tile::Set(Shape::Tile))), Act::Hot(Hot::Tile(Tile::Redraw))]);
        for bad in [
            "alt+y", "alt+y:", "y: close", "alt+y: wm-exit", "alt+y: focus --workspace 10", "alt+y: resize --width 20px",
            "alt+y: focus --direction", "alt+y: close now", "alt+y: close; dance", "alt+y: shell-exec", "alt+y: shell-executor a",
        ] {
            assert_eq!(acts(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_program_gets_the_rest_of_the_line() {
        let run = |line: &str, hidden| Act::Run { line: line.into(), hidden };
        assert_eq!(acts("alt+e: shell-exec wt -d C:\\x; new-tab"), Some(vec![run("wt -d C:\\x; new-tab", false)]));
        let both = acts("alt+e: focus --workspace 2; shell-exec --hide-window a.bat").unwrap();
        assert_eq!(both, [Act::Hot(Hot::Workspace(1)), run("a.bat", true)]);
    }

    #[test]
    fn disabled_tiling_leaves_gaps_in_own_keys() {
        let binds = parse(&[
            "alt+y: toggle-floating".into(),
            "alt+x: focus --workspace 2".into(),
            "alt+j: focus --workspace 2; set-tiling".into(),
        ]);
        let slots = Owns::configured(&binds, false).0;
        assert!(slots[0].is_none() && slots[2].is_none());
        assert_eq!(slots[1], Some(binds[1].own()));
        assert_eq!(Owns::configured(&binds, true), Owns::of(&binds));
    }

    #[test]
    fn the_hook_learns_what_kind_of_key_it_is() {
        let own = |line: &str| Bind::parse(line).map(|b| b.own()).map(|o| (o.pass, o.held, o.always));
        assert_eq!(own("alt+f: none"), Some((true, false, false)));
        assert_eq!(own("alt+u: resize --width -2%"), Some((false, true, false)));
        assert_eq!(own("alt+u: resize --width -2%; close"), Some((false, false, false)));
        assert_eq!(own("alt+z: wm-toggle-pause"), Some((false, false, true)));
        assert_eq!(own("alt+space: open-search"), Some((false, false, true)), "it has nothing to do with tiles");
        let lines: Vec<String> = (0..70).map(|_| "alt+f: none".into()).collect();
        assert_eq!(parse(&lines).len(), MAX);
    }
}
