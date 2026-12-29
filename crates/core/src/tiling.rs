//! How the windows of one workspace share the screen.
//!
//! The rules come from GlazeWM (<https://github.com/glzr-io/glazewm>, GPL-3.0, Copyright (C) its contributors), from
//! `packages/wm/src/commands/container`, `commands/window` and `events/handle_window_moved_or_resized_end.rs`. They are
//! written anew for a plain tree without shared pointers. The most recently used window comes from outside, as a number per
//! window, where GlazeWM keeps an order in every container.

use serde::{Deserialize, Serialize};

use crate::data::{Rect, WindowId};

/// The smallest share of its row or column a tile can have.
const MIN: f32 = 0.01;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    /// Side by side.
    #[default]
    Row,
    /// One above the other.
    Column,
}

impl Axis {
    pub fn other(self) -> Self {
        match self {
            Axis::Row => Axis::Column,
            Axis::Column => Axis::Row,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

impl Dir {
    pub fn axis(self) -> Axis {
        match self {
            Dir::Left | Dir::Right => Axis::Row,
            Dir::Up | Dir::Down => Axis::Column,
        }
    }

    pub fn back(self) -> bool {
        matches!(self, Dir::Left | Dir::Up)
    }

    pub fn other(self) -> Self {
        match self {
            Dir::Left => Dir::Right,
            Dir::Right => Dir::Left,
            Dir::Up => Dir::Down,
            Dir::Down => Dir::Up,
        }
    }

    /// The side of a window the pointer is closest to. The window is cut in four by an X.
    fn of(rect: Rect, x: i32, y: i32) -> Self {
        let (dx, dy) = (x - (rect.x + rect.w / 2), y - (rect.y + rect.h / 2));
        match (dx.abs() > dy.abs(), dx > 0, dy > 0) {
            (true, true, _) => Dir::Right,
            (true, false, _) => Dir::Left,
            (false, _, true) => Dir::Down,
            (false, _, false) => Dir::Up,
        }
    }
}

/// A row or column. The one at the top always exists, even without tiles.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Split {
    /// Never used twice in one tree, so a [`Slot`] cannot mean another split later.
    key: u32,
    axis: Axis,
    tiles: Vec<Tile>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Tile {
    /// Share of the split it is in. All shares in a split add up to 1.
    size: f32,
    what: What,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum What {
    Window(WindowId),
    Split(Split),
}

/// Where a window was, so it can go back there.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    split: u32,
    index: usize,
    size: f32,
    siblings: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tiling {
    root: Split,
    next: u32,
}

impl Default for Tiling {
    fn default() -> Self {
        Self { root: Split { key: 0, axis: Axis::Row, tiles: vec![] }, next: 1 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moved {
    /// It has a new place.
    Yes,
    /// Nothing lies in this direction. Another display may.
    Edge,
    /// The window is not tiled here.
    No,
}

/// The smallest width and height a window takes, 0 when unknown.
type Least<'a> = &'a dyn Fn(WindowId) -> (i32, i32);

/// Larger is more recent.
type Used<'a> = &'a dyn Fn(WindowId) -> u64;

impl Split {
    fn find(&self, id: WindowId) -> Option<Vec<usize>> {
        self.tiles.iter().enumerate().find_map(|(i, t)| match &t.what {
            What::Window(w) => (*w == id).then(|| vec![i]),
            What::Split(s) => s.find(id).map(|mut rest| {
                rest.insert(0, i);
                rest
            }),
        })
    }

    fn keyed(&mut self, key: u32) -> Option<&mut Split> {
        if self.key == key {
            return Some(self);
        }
        self.tiles.iter_mut().find_map(|t| match &mut t.what {
            What::Split(s) => s.keyed(key),
            What::Window(_) => None,
        })
    }

    /// The split at this path. Every step but the last of a window's path leads to a split.
    fn at(&self, path: &[usize]) -> Option<&Split> {
        path.iter().try_fold(self, |s, &i| match &s.tiles.get(i)?.what {
            What::Split(s) => Some(s),
            What::Window(_) => None,
        })
    }

    fn at_mut(&mut self, path: &[usize]) -> Option<&mut Split> {
        path.iter().try_fold(self, |s, &i| match &mut s.tiles.get_mut(i)?.what {
            What::Split(s) => Some(s),
            What::Window(_) => None,
        })
    }

    fn windows(&self, all: &mut Vec<WindowId>) {
        for t in &self.tiles {
            match &t.what {
                What::Window(id) => all.push(*id),
                What::Split(s) => s.windows(all),
            }
        }
    }

    /// The others give or take room in proportion to what they have.
    fn resize(&mut self, index: usize, size: f32) {
        let others = self.tiles.len() - 1;
        if others == 0 {
            self.tiles[index].size = 1.0;
            return;
        }
        let size = size.clamp(MIN, (1.0 - others as f32 * MIN).max(MIN));
        let change = size - self.tiles[index].size;
        self.tiles[index].size = size;
        self.share(Some(index), -change);
    }

    /// Hand out room to all tiles but one, or take it when negative.
    fn share(&mut self, except: Option<usize>, room: f32) {
        let spare = |t: &Tile| t.size - MIN;
        let not = |i: usize| Some(i) != except;
        let all: f32 = self.tiles.iter().enumerate().filter(|(i, _)| not(*i)).map(|(_, t)| spare(t)).sum();
        let count = self.tiles.len() - usize::from(except.is_some());
        for (_, t) in self.tiles.iter_mut().enumerate().filter(|(i, _)| not(*i)) {
            // All at the smallest size have nothing to go by.
            let part = if all > f32::EPSILON { spare(t) / all } else { 1.0 / count as f32 };
            t.size += part * room;
        }
    }

    fn insert(&mut self, index: usize, what: What) {
        let index = index.min(self.tiles.len());
        self.tiles.insert(index, Tile { size: 0.0, what });
        self.resize(index, 1.0 / self.tiles.len() as f32);
    }

    fn remove(&mut self, index: usize) -> Tile {
        let tile = self.tiles.remove(index);
        self.share(None, tile.size);
        tile
    }

    /// Put these tiles in a split of their own, in place of the first of them.
    fn wrap(&mut self, tiles: std::ops::Range<usize>, key: u32, axis: Axis) {
        let first = tiles.start;
        let mut inner: Vec<Tile> = self.tiles.drain(tiles).collect();
        let size: f32 = inner.iter().map(|t| t.size).sum();
        inner.iter_mut().for_each(|t| t.size /= size);
        self.tiles.insert(first, Tile { size, what: What::Split(Split { key, axis, tiles: inner }) });
    }

    /// Replace a split by the tiles in it.
    fn unwrap(&mut self, index: usize) {
        if !matches!(self.tiles[index].what, What::Split(_)) {
            return;
        }
        let outer = self.tiles.remove(index);
        let What::Split(inner) = outer.what else { return };
        self.tiles.splice(index..index, inner.tiles.into_iter().map(|t| Tile { size: t.size * outer.size, ..t }));
    }

    /// Drop splits that change nothing. A split with a single window stays, because the next window goes in there.
    fn tidy(&mut self) {
        self.tiles.retain_mut(|t| match &mut t.what {
            What::Split(s) => {
                s.tidy();
                !s.tiles.is_empty()
            }
            What::Window(_) => true,
        });
        if let [Tile { what: What::Split(only), .. }] = self.tiles.as_mut_slice() {
            // This split keeps its key: the root is always 0.
            self.axis = only.axis;
            self.tiles = std::mem::take(&mut only.tiles);
        }
        for i in (0..self.tiles.len()).rev() {
            if matches!(&self.tiles[i].what, What::Split(s) if s.axis == self.axis) {
                self.unwrap(i);
            }
        }
        // A small tile out of a small split can be too small. This also makes up for rounding.
        self.tiles.iter_mut().for_each(|t| t.size = t.size.max(MIN));
        let sum: f32 = self.tiles.iter().map(|t| t.size).sum();
        self.tiles.iter_mut().for_each(|t| t.size /= sum);
    }

    fn used(&self, used: Used) -> u64 {
        self.tiles.iter().map(|t| t.used(used)).max().unwrap_or(0)
    }

    /// The window on this side. Across the split it is the last used one.
    fn window_at(&self, side: Dir, used: Used) -> Option<WindowId> {
        let tile = if self.axis != side.axis() {
            self.tiles.iter().max_by_key(|t| t.used(used))
        } else if side.back() {
            self.tiles.first()
        } else {
            self.tiles.last()
        };
        match &tile?.what {
            What::Window(id) => Some(*id),
            What::Split(s) => s.window_at(side, used),
        }
    }

    fn length(&self, area: Rect) -> i32 {
        if self.axis == Axis::Row { area.w } else { area.h }
    }

    /// Length the tiles can share.
    fn room(&self, area: Rect, gap: i32) -> i32 {
        (self.length(area) - gap * (self.tiles.len() as i32 - 1)).max(1)
    }

    fn places(&self, area: Rect, gap: i32) -> Vec<Rect> {
        let room = self.room(area, gap);
        let mut sum = 0.0;
        let last = self.tiles.len().saturating_sub(1);
        self.tiles
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let start = (sum * room as f32).round() as i32;
                sum += t.size;
                // Exactly up to the edge.
                let end = if i == last { room } else { (sum * room as f32).round() as i32 };
                let (at, long) = (start + gap * i as i32, (end - start).max(1));
                match self.axis {
                    Axis::Row => Rect { x: area.x + at, w: long, ..area },
                    Axis::Column => Rect { y: area.y + at, h: long, ..area },
                }
            })
            .collect()
    }

    /// The smallest width and height its tiles need together.
    fn least(&self, gap: i32, least: Least) -> (i32, i32) {
        let gaps = gap * (self.tiles.len() as i32 - 1).max(0);
        let all = self.tiles.iter().map(|t| t.least(gap, least));
        match self.axis {
            Axis::Row => all.fold((gaps, 0), |(w, h), t| (w + t.0, h.max(t.1))),
            Axis::Column => all.fold((0, gaps), |(w, h), t| (w.max(t.0), h + t.1)),
        }
    }

    /// Stack tiles until the rest fits next to each other, then give each the length it needs.
    fn make_room(&mut self, area: Rect, gap: i32, least: Least, next: &mut u32) {
        let row = self.axis == Axis::Row;
        // Along the split and across it.
        let turned = |(w, h): (i32, i32)| if row { (w, h) } else { (h, w) };
        let (long, wide) = turned((area.w, area.h));
        while turned(self.least(gap, least)).0 > long {
            let all: Vec<_> = self.tiles.iter().map(|t| (turned(t.least(gap, least)), t.count())).collect();
            let pairs = (1..all.len()).flat_map(|j| (0..j).map(move |i| (i, j)));
            // The fewest windows on top of each other, and from the end, where new ones come in.
            let best = pairs
                .filter(|&(i, j)| all[i].0.0.min(all[j].0.0) > 0 && all[i].0.1 + gap + all[j].0.1 <= wide)
                .min_by_key(|&(i, j)| (all[i].1 + all[j].1, std::cmp::Reverse((j, i))));
            let Some((i, j)) = best else { break };
            self.stack(i, j, *next);
            *next += 1;
        }
        let room = self.room(area, gap) as f32;
        // One more pixel, because places are rounded.
        let needs: Vec<f32> = self.tiles.iter().map(|t| (turned(t.least(gap, least)).0 + 1) as f32 / room).collect();
        let sum = |part: &dyn Fn(f32, f32) -> f32| self.tiles.iter().zip(&needs).map(|(t, &need)| part(t.size, need).max(0.0)).sum::<f32>();
        let (short, spare) = (sum(&|size, need| need - size), sum(&|size, need| size - need));
        if short > 0.0 && spare >= short {
            for (t, need) in self.tiles.iter_mut().zip(needs) {
                t.size = if t.size < need { need } else { t.size - (t.size - need) * short / spare };
            }
        }
        for (t, r) in self.places(area, gap).into_iter().enumerate() {
            if let What::Split(s) = &mut self.tiles[t].what {
                s.make_room(r, gap, least, next);
            }
        }
    }

    /// Put tile `j` behind the end of tile `i`, across this split. All get the same share.
    fn stack(&mut self, i: usize, j: usize, key: u32) {
        let from = self.tiles.remove(j);
        if matches!(self.tiles[i].what, What::Window(_)) {
            self.wrap(i..i + 1, key, self.axis.other());
        }
        if let What::Split(s) = &mut self.tiles[i].what {
            match from.what {
                What::Split(other) if other.axis == s.axis => s.tiles.extend(other.tiles),
                what => s.tiles.push(Tile { size: 0.0, what }),
            }
            s.level();
        }
        self.level();
    }

    fn level(&mut self) {
        let size = 1.0 / self.tiles.len() as f32;
        self.tiles.iter_mut().for_each(|t| t.size = size);
    }

    fn rects(&self, area: Rect, gap: i32, all: &mut Vec<(WindowId, Rect)>) {
        for (t, r) in self.tiles.iter().zip(self.places(area, gap)) {
            match &t.what {
                What::Window(id) => all.push((*id, r)),
                What::Split(s) => s.rects(r, gap, all),
            }
        }
    }

    /// The deepest split under this point, with its own place.
    fn under(&mut self, area: Rect, gap: i32, x: i32, y: i32) -> (&mut Split, Rect) {
        let inside = |r: &Rect| (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y);
        let hit = self.places(area, gap).into_iter().enumerate().find(|(i, r)| inside(r) && matches!(self.tiles[*i].what, What::Split(_)));
        match hit {
            Some((i, r)) => match &mut self.tiles[i].what {
                What::Split(s) => s.under(r, gap, x, y),
                What::Window(_) => unreachable!("only splits are looked for"),
            },
            None => (self, area),
        }
    }
}

impl Tile {
    fn least(&self, gap: i32, least: Least) -> (i32, i32) {
        match &self.what {
            What::Window(id) => least(*id),
            What::Split(s) => s.least(gap, least),
        }
    }

    fn count(&self) -> usize {
        match &self.what {
            What::Window(_) => 1,
            What::Split(s) => s.tiles.iter().map(Tile::count).sum(),
        }
    }

    fn used(&self, used: Used) -> u64 {
        match &self.what {
            What::Window(id) => used(*id),
            What::Split(s) => s.used(used),
        }
    }
}

impl Tiling {
    pub fn windows(&self) -> Vec<WindowId> {
        let mut all = vec![];
        self.root.windows(&mut all);
        all
    }

    pub fn holds(&self, id: WindowId) -> bool {
        self.root.find(id).is_some()
    }

    fn key(&mut self) -> u32 {
        let key = self.next;
        self.next += 1;
        key
    }

    /// Next to the window used last. A window that comes back gets its old place and share.
    pub fn insert(&mut self, id: WindowId, slot: Option<Slot>, used: Used) {
        if self.holds(id) {
            return;
        }
        if let Some(slot) = slot
            && let Some(split) = self.root.keyed(slot.split)
        {
            let index = slot.index.min(split.tiles.len());
            split.insert(index, What::Window(id));
            // With more or fewer neighbours than before, its share shrinks or grows with theirs.
            let size = slot.size * (slot.siblings + 1) as f32 / split.tiles.len() as f32;
            split.resize(index, size);
            return;
        }
        let near = self.windows().into_iter().max_by_key(|&w| used(w)).and_then(|w| self.root.find(w));
        match near.as_deref().and_then(<[usize]>::split_last) {
            Some((last, path)) => {
                if let Some(split) = self.root.at_mut(path) {
                    split.insert(last + 1, What::Window(id));
                }
            }
            None => self.root.insert(usize::MAX, What::Window(id)),
        }
    }

    /// Take a window out. The others fill its place.
    pub fn remove(&mut self, id: WindowId) -> Option<Slot> {
        let slot = self.detach(id);
        self.root.tidy();
        slot
    }

    fn detach(&mut self, id: WindowId) -> Option<Slot> {
        let mut path = self.root.find(id)?;
        let mut slot = None;
        while let Some(index) = path.pop() {
            let split = self.root.at_mut(&path)?;
            let siblings = split.tiles.len() - 1;
            let tile = split.remove(index);
            slot.get_or_insert(Slot { split: split.key, index, size: tile.size, siblings });
            if siblings > 0 {
                break;
            }
            // The split has nothing left, so it goes too.
        }
        slot
    }

    /// Put another window in the place of this one.
    pub fn replace(&mut self, id: WindowId, by: WindowId) {
        if let Some((&last, path)) = self.root.find(id).as_deref().and_then(<[usize]>::split_last)
            && let Some(split) = self.root.at_mut(path)
        {
            split.tiles[last].what = What::Window(by);
        }
    }

    pub fn rects(&self, area: Rect, gap: i32) -> Vec<(WindowId, Rect)> {
        let mut all = vec![];
        self.root.rects(area, gap, &mut all);
        all
    }

    /// Change the layout where windows do not get as small as their tiles, so they do not cover each other. What fits stays.
    pub fn make_room(&mut self, area: Rect, gap: i32, least: Least) {
        self.root.make_room(area, gap, least, &mut self.next);
        self.root.tidy();
    }

    /// The window to go to from this one.
    pub fn neighbor(&self, id: WindowId, dir: Dir, used: Used) -> Option<WindowId> {
        let mut path = self.root.find(id)?;
        while let Some(index) = path.pop() {
            let split = self.root.at(&path)?;
            if split.axis != dir.axis() {
                continue;
            }
            let next = if dir.back() { index.checked_sub(1) } else { Some(index + 1) };
            if let Some(tile) = next.and_then(|i| split.tiles.get(i)) {
                return match &tile.what {
                    What::Window(id) => Some(*id),
                    What::Split(s) => s.window_at(dir.other(), used),
                };
            }
        }
        None
    }

    /// The window to go to when coming from another display in this direction.
    pub fn enter(&self, dir: Dir, used: Used) -> Option<WindowId> {
        self.root.window_at(dir.other(), used)
    }

    /// Put a window that comes from another display at the side it comes from.
    pub fn insert_from(&mut self, id: WindowId, dir: Dir) {
        if !self.holds(id) {
            self.root.insert(if dir.back() { usize::MAX } else { 0 }, What::Window(id));
        }
    }

    pub fn shift(&mut self, id: WindowId, dir: Dir, used: Used) -> Moved {
        let Some(mut path) = self.root.find(id) else { return Moved::No };
        // Alone in a split it moves as if the split were not there.
        if path.len() > 1 && self.root.at(&path[..path.len() - 1]).is_some_and(|s| s.tiles.len() == 1) {
            path.pop();
            let index = path[path.len() - 1];
            if let Some(s) = self.root.at_mut(&path[..path.len() - 1]) {
                s.unwrap(index);
            }
        }
        let (index, above) = (path[path.len() - 1], &path[..path.len() - 1]);
        let Some(split) = self.root.at_mut(above) else { return Moved::No };
        let along = split.axis == dir.axis();
        let next = if dir.back() { index.checked_sub(1) } else { Some(index + 1).filter(|&i| i < split.tiles.len()) };
        if along && let Some(next) = next {
            let inner = match &split.tiles[next].what {
                What::Window(_) => {
                    split.tiles.swap(index, next);
                    return Moved::Yes;
                }
                What::Split(s) => s.window_at(dir.other(), used),
            };
            let Some(beside) = inner else { return Moved::No };
            self.detach(id);
            if let Some((&at, path)) = self.root.find(beside).as_deref().and_then(<[usize]>::split_last)
                && let Some(s) = self.root.at_mut(path)
            {
                let before = s.axis == dir.axis() && !dir.back();
                s.insert(at + usize::from(!before), What::Window(id));
            }
            self.root.tidy();
            return Moved::Yes;
        }
        if above.is_empty() && (along || split.tiles.len() == 1) {
            return Moved::Edge;
        }
        // Out of this split, next to the branch it was in.
        let outer = (0..above.len()).rev().find(|&n| self.root.at(&above[..n]).is_some_and(|s| s.axis == dir.axis()));
        if let Some(n) = outer {
            let (above, at) = (above[..n].to_vec(), above[n] + usize::from(!dir.back()));
            self.detach(id);
            if let Some(s) = self.root.at_mut(&above) {
                s.insert(at, What::Window(id));
            }
            self.root.tidy();
            return Moved::Yes;
        }
        // Nothing lies along this direction, so the whole workspace turns: this window on one side, the rest on the other.
        self.detach(id);
        if self.root.tiles.len() > 1 {
            let key = self.key();
            self.root.wrap(0..self.root.tiles.len(), key, self.root.axis);
        }
        self.root.axis = self.root.axis.other();
        self.root.insert(if dir.back() { 0 } else { 1 }, What::Window(id));
        self.root.tidy();
        if let Some([at]) = self.root.find(id).as_deref() {
            self.root.resize(*at, 0.5);
        }
        Moved::Yes
    }

    /// The next window opened beside this one goes the other way. Without a window, or for one that is alone, the whole
    /// workspace turns.
    pub fn turn(&mut self, id: Option<WindowId>) {
        let Some(path) = id.and_then(|id| self.root.find(id)) else {
            self.root.axis = self.root.axis.other();
            return self.root.tidy();
        };
        let key = self.key();
        let (index, above) = (path[path.len() - 1], &path[..path.len() - 1]);
        let Some(split) = self.root.at_mut(above) else { return };
        if split.tiles.len() > 1 {
            split.wrap(index..index + 1, key, split.axis.other());
        } else if let Some((&index, above)) = above.split_last() {
            if let Some(s) = self.root.at_mut(above) {
                s.unwrap(index);
            }
            self.root.tidy();
        } else {
            split.axis = split.axis.other();
        }
    }

    /// The direction the windows beside this one go.
    pub fn axis(&self, id: Option<WindowId>) -> Axis {
        let path = id.and_then(|id| self.root.find(id)).unwrap_or_default();
        path.split_last().and_then(|(_, above)| self.root.at(above)).map_or(self.root.axis, |s| s.axis)
    }

    /// Path to the tile that changes when this window gets longer or shorter. Across its own split it is the split.
    fn resized(&self, id: WindowId, axis: Axis) -> Option<Vec<usize>> {
        let mut path = self.root.find(id)?;
        loop {
            let split = self.root.at(&path[..path.len().checked_sub(1)?])?;
            if split.axis == axis && split.tiles.len() > 1 {
                return Some(path);
            }
            path.pop();
            if path.is_empty() {
                return None;
            }
        }
    }

    fn place(&self, path: &[usize], area: Rect, gap: i32) -> Option<Rect> {
        let mut split = Some(&self.root);
        path.iter().try_fold(area, |area, &i| {
            let s = split?;
            split = match &s.tiles.get(i)?.what {
                What::Split(s) => Some(s),
                What::Window(_) => None,
            };
            s.places(area, gap).get(i).copied()
        })
    }

    /// Make a window this long along one axis, as a mouse drag or a fixed size asks. `false` when nothing shares the room.
    pub fn set_length(&mut self, id: WindowId, axis: Axis, length: i32, area: Rect, gap: i32) -> bool {
        let Some(path) = self.resized(id, axis) else { return false };
        let Some((&index, above)) = path.split_last() else { return false };
        let Some(area) = self.place(above, area, gap) else { return false };
        let Some(split) = self.root.at_mut(above) else { return false };
        split.resize(index, length as f32 / split.room(area, gap) as f32);
        true
    }

    /// Give a window more or less of the room it shares. `by` is a share of that room.
    pub fn grow(&mut self, id: WindowId, axis: Axis, by: f32) -> bool {
        let Some(path) = self.resized(id, axis) else { return false };
        let Some((&index, above)) = path.split_last() else { return false };
        let Some(split) = self.root.at_mut(above) else { return false };
        split.resize(index, split.tiles[index].size + by);
        true
    }

    /// Put a window where the mouse let go of it. It must not be tiled at that time.
    pub fn drop_at(&mut self, id: WindowId, (x, y): (i32, i32), area: Rect, gap: i32) {
        if self.holds(id) {
            return;
        }
        let key = self.key();
        let (split, area) = self.root.under(area, gap, x, y);
        let away = |r: &Rect| {
            let (dx, dy) = ((r.x - x).max(x - (r.x + r.w)).max(0), (r.y - y).max(y - (r.y + r.h)).max(0));
            i64::from(dx).pow(2) + i64::from(dy).pow(2)
        };
        let Some((near, rect)) = split.places(area, gap).into_iter().enumerate().min_by_key(|(_, r)| away(r)) else {
            return split.insert(0, What::Window(id));
        };
        let side = Dir::of(rect, x, y);
        if side.axis() != split.axis && matches!(split.tiles[near].what, What::Window(_)) {
            split.wrap(near..near + 1, key, side.axis());
            if let What::Split(s) = &mut split.tiles[near].what {
                s.insert(usize::from(!side.back()), What::Window(id));
            }
        } else {
            split.insert(near + usize::from(!side.back()), What::Window(id));
        }
        self.root.tidy();
    }

    /// Repair what a damaged file could break.
    pub fn checked(mut self) -> Self {
        fn sound(s: &Split, keys: &mut Vec<u32>, ids: &mut Vec<WindowId>) -> bool {
            let new = !keys.contains(&s.key);
            keys.push(s.key);
            new && s.tiles.iter().all(|t| {
                t.size.is_finite()
                    && t.size > 0.0
                    && match &t.what {
                        What::Window(id) => !ids.contains(id) && {
                            ids.push(*id);
                            true
                        },
                        What::Split(s) => sound(s, keys, ids),
                    }
            })
        }
        let mut keys = vec![];
        if self.root.key != 0 || !sound(&self.root, &mut keys, &mut vec![]) || keys.iter().any(|&k| k >= self.next) {
            return Self::default();
        }
        self.root.tidy();
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 0, y: 0, w: 1000, h: 800 };

    /// `H[1 V[2 3]]`, the way GlazeWM's comments write it.
    fn show(t: &Tiling) -> String {
        fn split(s: &Split) -> String {
            let inner: Vec<String> = s
                .tiles
                .iter()
                .map(|t| match &t.what {
                    What::Window(id) => id.to_string(),
                    What::Split(s) => split(s),
                })
                .collect();
            format!("{}[{}]", if s.axis == Axis::Row { "H" } else { "V" }, inner.join(" "))
        }
        split(&t.root)
    }

    /// Reads what `show` writes. All tiles in a split get the same share.
    fn tree(text: &str) -> Tiling {
        fn split(t: &mut Tiling, words: &mut std::iter::Peekable<std::str::Chars>, key: u32) -> Split {
            let axis = if words.next() == Some('H') { Axis::Row } else { Axis::Column };
            assert_eq!(words.next(), Some('['));
            let mut tiles = vec![];
            loop {
                let what = match words.peek() {
                    Some(']') => {
                        words.next();
                        break;
                    }
                    Some(' ') => {
                        words.next();
                        continue;
                    }
                    Some('H' | 'V') => {
                        let key = t.key();
                        What::Split(split(t, words, key))
                    }
                    Some(c) => {
                        let id = c.to_digit(10).unwrap() as WindowId;
                        words.next();
                        What::Window(id)
                    }
                    None => panic!("no end"),
                };
                tiles.push(Tile { size: 1.0, what });
            }
            let n = tiles.len() as f32;
            tiles.iter_mut().for_each(|t| t.size = 1.0 / n);
            Split { key, axis, tiles }
        }
        let mut t = Tiling::default();
        t.root = split(&mut t, &mut text.chars().peekable(), 0);
        t
    }

    /// The window with the highest number was used last.
    fn newest(id: WindowId) -> u64 {
        id as u64
    }

    fn after(text: &str, change: impl FnOnce(&mut Tiling)) -> String {
        let mut t = tree(text);
        change(&mut t);
        sound(&t);
        show(&t)
    }

    /// Whatever happens, the shares fill the screen, no window is there twice, and no two overlap.
    fn sound(t: &Tiling) {
        fn sums(s: &Split) {
            let sum: f32 = s.tiles.iter().map(|t| t.size).sum();
            assert!(s.tiles.is_empty() || (sum - 1.0).abs() < 1e-3, "{sum}");
            for t in &s.tiles {
                assert!(t.size >= MIN * 0.9, "{}", t.size);
                if let What::Split(inner) = &t.what {
                    assert!((inner.axis != s.axis) && !inner.tiles.is_empty(), "a split that changes nothing");
                    sums(inner);
                }
            }
        }
        sums(&t.root);
        assert_eq!(&t.clone().checked().windows(), &t.windows());
        let all = t.rects(AREA, 4);
        if all.iter().any(|(_, r)| r.w == 1 || r.h == 1) {
            // Small shares inside small shares. There is no room for the gaps any more.
            return;
        }
        for (i, (a, r)) in all.iter().enumerate() {
            assert!(r.x >= 0 && r.y >= 0 && r.x + r.w <= AREA.w && r.y + r.h <= AREA.h, "{r:?}");
            for (b, q) in &all[..i] {
                assert!(a != b);
                assert!(r.x + r.w <= q.x || q.x + q.w <= r.x || r.y + r.h <= q.y || q.y + q.h <= r.y, "{r:?} {q:?}");
            }
        }
    }

    fn widths(t: &Tiling) -> Vec<i32> {
        t.rects(AREA, 0).iter().map(|(_, r)| r.w).collect()
    }

    #[test]
    fn new_windows_share_the_row_and_go_next_to_the_one_in_use() {
        let mut t = Tiling::default();
        for id in 1..=3 {
            t.insert(id, None, &newest);
        }
        assert_eq!(show(&t), "H[1 2 3]");
        assert_eq!(t.rects(AREA, 5), [
            (1, Rect { x: 0, w: 330, ..AREA }),
            (2, Rect { x: 335, w: 330, ..AREA }),
            (3, Rect { x: 670, w: 330, ..AREA })
        ]);
        t.insert(4, None, &|id| u64::from(id == 1));
        assert_eq!(show(&t), "H[1 4 2 3]");
        assert_eq!(widths(&t), [250; 4]);
    }

    #[test]
    fn the_last_tile_reaches_the_edge_whatever_the_rounding() {
        let mut t = Tiling::default();
        for id in 1..=7 {
            t.insert(id, None, &newest);
        }
        for w in 990..1010 {
            let all = t.rects(Rect { w, ..AREA }, 3);
            let last = all[6].1;
            assert_eq!(last.x + last.w, w);
            assert!(all.windows(2).all(|p| p[0].1.x + p[0].1.w + 3 == p[1].1.x));
        }
    }

    #[test]
    fn turning_makes_the_next_window_open_the_other_way() {
        assert_eq!(after("H[1 2]", |t| t.turn(Some(2))), "H[1 V[2]]");
        assert_eq!(after("H[1 V[2]]", |t| t.insert(3, None, &newest)), "H[1 V[2 3]]");
        assert_eq!(after("H[1 V[2]]", |t| t.turn(Some(2))), "H[1 2]", "twice is as before");
        assert_eq!(after("H[1]", |t| t.turn(Some(1))), "V[1]");
        assert_eq!(after("H[]", |t| t.turn(None)), "V[]");
    }

    #[test]
    fn closing_a_window_leaves_no_empty_or_useless_split() {
        let close = |text, id| after(text, |t| {
            t.remove(id);
        });
        assert_eq!(close("H[1 V[2 3]]", 1), "V[2 3]");
        assert_eq!(close("H[1 V[2 3]]", 3), "H[1 V[2]]");
        assert_eq!(close("H[1 V[2]]", 2), "H[1]");
        assert_eq!(close("H[1 V[2 H[3 4]]]", 2), "H[1 3 4]");
        assert_eq!(close("H[1]", 1), "H[]");
        assert_eq!(close("H[1]", 9), "H[1]");
    }

    #[test]
    fn moving_swaps_enters_leaves_and_turns() {
        let go = |text, id, dir| after(text, |t| assert_eq!(t.shift(id, dir, &newest), Moved::Yes));
        assert_eq!(go("H[1 2 3]", 1, Dir::Right), "H[2 1 3]");
        assert_eq!(go("H[1 V[2 3]]", 1, Dir::Right), "V[2 3 1]");
        assert_eq!(go("H[1 V[2 3] 4]", 1, Dir::Right), "H[V[2 3 1] 4]", "next to the one used last");
        assert_eq!(go("H[1 V[2 H[3 4]] 5]", 1, Dir::Right), "H[V[2 H[1 3 4]] 5]", "in at the near side");
        assert_eq!(go("H[V[2 H[3 4]] 5]", 5, Dir::Left), "V[2 H[3 4 5]]");
        assert_eq!(go("H[1 V[2 3]]", 3, Dir::Left), "H[1 3 V[2]]");
        assert_eq!(go("H[1 V[2 3]]", 3, Dir::Right), "H[1 V[2] 3]");
        assert_eq!(go("H[1 2]", 1, Dir::Down), "V[2 1]");
        assert_eq!(go("H[1 V[2 3]]", 3, Dir::Down), "V[H[1 V[2]] 3]");
        assert_eq!(go("V[H[1 2] 3]", 3, Dir::Right), "H[1 2 3]");
        assert_eq!(go("H[1 V[2] 3]", 2, Dir::Right), "H[1 3 2]");
    }

    #[test]
    fn moving_past_the_edge_says_so_and_changes_nothing() {
        for (text, id, dir) in [("H[1 2]", 2, Dir::Right), ("H[1 2]", 1, Dir::Left), ("H[1]", 1, Dir::Up), ("V[1 2]", 1, Dir::Up)] {
            assert_eq!(after(text, |t| assert_eq!(t.shift(id, dir, &newest), Moved::Edge)), text);
        }
        assert_eq!(tree("H[1]").shift(7, Dir::Up, &newest), Moved::No);
    }

    #[test]
    fn a_window_moved_out_across_takes_half() {
        let mut t = tree("H[1 2 3]");
        t.shift(2, Dir::Up, &newest);
        assert_eq!(show(&t), "V[2 H[1 3]]");
        assert_eq!(t.rects(AREA, 0)[0].1.h, 400);
    }

    #[test]
    fn focus_goes_to_the_window_seen_in_that_direction() {
        let t = tree("H[1 V[2 H[3 4]] 5]");
        let to = |id, dir| t.neighbor(id, dir, &newest);
        assert_eq!(to(1, Dir::Right), Some(3), "the lower half was used last, and its left side is near");
        assert_eq!(to(5, Dir::Left), Some(4));
        assert_eq!(to(3, Dir::Right), Some(4));
        assert_eq!(to(4, Dir::Right), Some(5));
        assert_eq!(to(3, Dir::Left), Some(1));
        assert_eq!(to(3, Dir::Up), Some(2));
        assert_eq!(to(2, Dir::Down), Some(4));
        assert_eq!((to(1, Dir::Left), to(1, Dir::Up), to(9, Dir::Up)), (None, None, None));
        assert_eq!(t.enter(Dir::Right, &newest), Some(1));
        assert_eq!(t.enter(Dir::Left, &newest), Some(5));
    }

    #[test]
    fn resizing_takes_from_the_neighbours_in_proportion() {
        let mut t = tree("H[1 2 3]");
        assert!(t.set_length(1, Axis::Row, 500, AREA, 0));
        assert_eq!(widths(&t), [500, 250, 250]);
        assert!(t.grow(3, Axis::Row, 0.15));
        assert_eq!(widths(&t), [399, 201, 400], "the smallest size does not count as room to take");
        assert!(!t.grow(1, Axis::Column, 0.1), "nothing above or below");
        t.set_length(1, Axis::Row, 5000, AREA, 0);
        assert_eq!(widths(&t), [980, 10, 10]);
        t.set_length(1, Axis::Row, -5, AREA, 0);
        assert_eq!(widths(&t)[0], 10);
        sound(&t);
    }

    #[test]
    fn resizing_across_a_split_changes_the_split() {
        let mut t = tree("H[1 V[2 3]]");
        assert!(t.grow(3, Axis::Row, 0.1));
        assert_eq!(widths(&t), [400, 600, 600]);
        assert!(t.set_length(2, Axis::Column, 600, AREA, 0));
        assert_eq!(t.rects(AREA, 0)[1].1, Rect { x: 400, y: 0, w: 600, h: 600 });
        // Asked for in pixels with a gap, it gets those pixels.
        let mut t = tree("H[1 V[2 H[3 4]]]");
        assert!(t.set_length(4, Axis::Row, 123, AREA, 7));
        assert_eq!(t.rects(AREA, 7)[3].1.w, 123);
    }

    #[test]
    fn a_window_that_was_away_returns_to_its_place_and_share() {
        let mut t = tree("H[1 V[2 3]]");
        t.set_length(2, Axis::Column, 600, AREA, 0);
        let before = t.clone();
        let slot = t.remove(2);
        t.insert(2, slot, &newest);
        assert_eq!(show(&t), "H[1 V[2 3]]");
        assert_eq!(t.rects(AREA, 0), before.rects(AREA, 0));

        let slot = t.remove(1);
        assert_eq!(show(&t), "V[2 3]");
        t.insert(1, slot, &newest);
        sound(&t);
        assert!(t.holds(1));
        // The split it was in is gone.
        let mut t = tree("H[1 V[2]]");
        let slot = t.remove(2);
        t.insert(2, slot, &newest);
        assert_eq!(show(&t), "H[1 2]");
    }

    #[test]
    fn a_dropped_window_goes_to_the_side_it_was_dropped_on() {
        let on = |text, x, y| after(text, |t| t.drop_at(9, (x, y), AREA, 0));
        assert_eq!(on("H[]", 5, 5), "H[9]");
        assert_eq!(on("H[1 2]", 10, 400), "H[9 1 2]");
        assert_eq!(on("H[1 2]", 490, 400), "H[1 9 2]");
        assert_eq!(on("H[1 2]", 250, 10), "H[V[9 1] 2]");
        assert_eq!(on("H[1 2]", 750, 790), "H[1 V[2 9]]");
        assert_eq!(on("H[1 V[2 3]]", 750, 410), "H[1 V[2 9 3]]");
        assert_eq!(on("H[1 V[2 3]]", 510, 200), "H[1 V[H[9 2] 3]]");
        assert_eq!(on("H[1]", 500, 10), "V[9 1]");
        assert_eq!(on("H[1 2]", -500, 400), "H[9 1 2]", "outside counts for the nearest");
    }

    #[test]
    fn a_damaged_file_starts_over() {
        assert_eq!(tree("H[1 V[2 3]]").checked(), tree("H[1 V[2 3]]"));
        let mut t = tree("H[1 V[2 3]]");
        t.root.tiles[0].size = f32::NAN;
        assert_eq!(t.checked(), Tiling::default());
        assert_eq!(tree("H[1 1]").checked(), Tiling::default());
        let text = serde_json::to_string(&tree("H[1 V[2 3]]")).unwrap();
        assert_eq!(serde_json::from_str::<Tiling>(&text).unwrap(), tree("H[1 V[2 3]]"));
    }

    #[test]
    fn a_long_run_of_random_changes_keeps_the_tree_sound() {
        // A fixed sequence, so a failure can be repeated.
        let mut seed = 12345u64;
        let mut roll = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let mut t = Tiling::default();
        let mut slots: Vec<(WindowId, Option<Slot>)> = (1..=9).map(|id| (id, None)).collect();
        for _ in 0..20_000 {
            let id = roll(9) as WindowId + 1;
            let dir = [Dir::Left, Dir::Right, Dir::Up, Dir::Down][roll(4) as usize];
            let recent = roll(9);
            let used = move |w: WindowId| (w as u64 + recent) % 9;
            let had = t.windows().len();
            let mut change = 0i32;
            match roll(8) {
                0 | 1 if !t.holds(id) => {
                    t.insert(id, slots[id as usize - 1].1, &used);
                    change = 1;
                }
                2 => {
                    if let Some(s) = t.remove(id) {
                        slots[id as usize - 1].1 = Some(s);
                        change = -1;
                    }
                }
                3 => {
                    t.shift(id, dir, &used);
                }
                4 => t.turn(Some(id).filter(|&i| t.holds(i))),
                5 => {
                    t.grow(id, dir.axis(), roll(100) as f32 / 100.0 - 0.5);
                }
                6 if !t.holds(id) => {
                    t.drop_at(id, (roll(1000) as i32, roll(800) as i32), AREA, 4);
                    change = 1;
                }
                7 => {
                    let size = (roll(600) as i32, roll(500) as i32);
                    t.make_room(AREA, 4, &|w| if w % 2 == 0 { size } else { (0, 0) });
                }
                _ => {}
            }
            assert_eq!(t.windows().len() as i32, had as i32 + change, "{}", show(&t));
            let mut ids = t.windows();
            ids.sort_unstable();
            ids.dedup();
            assert_eq!(ids.len(), t.windows().len());
            sound(&t);
        }
    }
}
