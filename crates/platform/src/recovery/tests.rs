use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    pid: u32,
    start: u64,
    class: u32,
}
const ORIGINAL: Identity = Identity {
    pid: 7,
    start: 29,
    class: 3,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Planned,
    Confirmed,
}
#[derive(Default)]
struct Journal {
    record: Option<(Identity, Phase)>,
}
#[derive(Default)]
struct Fake {
    gone: bool,
    reused: bool,
    new_start: bool,
    marked: bool,
    released: bool,
    other: bool,
    unavailable: bool,
    denied: bool,
    unreadable: bool,
    hidden: bool,
    switch_on_call: bool,
    now: u64,
    due: u64,
    defer_hide: bool,
    pending: bool,
    foreign_show: bool,
    shows: usize,
    stale: std::cell::Cell<usize>,
}
impl Fake {
    fn advance(&mut self, ms: u64) {
        self.now += ms;
        if self.pending && self.now >= self.due {
            self.hidden = true;
            self.pending = false;
        }
    }
}
impl Fake {
    fn identity(&self) -> Result<Option<Identity>, ()> {
        if self.unavailable {
            return Err(());
        }
        Ok((!self.gone).then_some(Identity {
            start: ORIGINAL.start + u64::from(self.new_start),
            ..ORIGINAL
        }))
    }
}
impl Shell for Fake {
    fn mark(&mut self) -> Result<(), ()> {
        if self.denied {
            return Err(());
        }
        self.marked = true;
        self.released = false;
        Ok(())
    }
    fn released(&self) -> bool {
        self.released
    }
    fn release_marker(&mut self, handoff: bool) -> Result<(), ()> {
        self.released = true;
        self.marked = !handoff;
        Ok(())
    }
    fn marked(&self) -> Result<bool, ()> {
        if self.unreadable {
            return Err(());
        }
        Ok(self.marked && !self.reused)
    }
    fn current(&self) -> Result<bool, ()> {
        if self.unavailable {
            Err(())
        } else {
            Ok(!self.other)
        }
    }
    fn hidden(&self) -> Result<bool, ()> {
        if self.unavailable {
            Err(())
        } else {
            let left = self.stale.get();
            if self.shows > 0 && left > 0 {
                self.stale.set(left - 1);
                return Ok(true);
            }
            Ok(self.hidden || self.other)
        }
    }
    fn cloak(&mut self, on: bool) -> Result<(), ()> {
        if on && self.defer_hide {
            self.pending = true;
            return Ok(());
        }
        if !on {
            if self.switch_on_call {
                self.other = true;
            }
            self.shows += 1;
            self.foreign_show |= self.other;
            self.other = false;
        }
        self.hidden = on;
        Ok(())
    }
}
fn hide(s: &mut Fake, j: &mut Journal, kill: usize, writable: bool) -> Result<(), ()> {
    if j.record.is_some() || !writable || !s.current()? || s.hidden()? || kill == 0 {
        return Ok(());
    }
    j.record = Some((s.identity()?.ok_or(())?, Phase::Planned));
    if kill == 1 {
        return Ok(());
    }
    prepare(s)?;
    if kill == 2 {
        return Ok(());
    }
    s.cloak(true)?;
    if kill == 3 || !s.hidden()? {
        return Ok(());
    }
    j.record = Some((ORIGINAL, Phase::Confirmed));
    Ok(())
}
fn recover(s: &mut Fake, j: &mut Journal) -> Result<(), ()> {
    if !matches!(s.identity()?, Some(ORIGINAL)) || !s.marked()? {
        j.record = None;
        return Ok(());
    }
    if !s.current()? {
        return Err(());
    }
    restore_checked(s, false, false)?;
    j.record = None;
    Ok(())
}
fn scan(s: &mut Fake) -> Result<(), ()> {
    restore_checked(s, false, false)
}
#[test]
fn waits_for_dwm_but_gives_up_on_a_stuck_cloak() {
    for reads in [10, 100] {
        let mut window = Fake { hidden: true, marked: true, stale: reads.into(), ..Default::default() };
        assert_eq!(scan(&mut window).is_ok(), reads == 10);
        assert_eq!(window.shows, 1);
    }
}

#[test]
fn several_windows_are_asked_for_before_any_is_awaited() {
    let hidden = |stale: usize| Fake { hidden: true, marked: true, stale: stale.into(), ..Default::default() };
    let mut all = [hidden(3), hidden(3), hidden(1000)];
    let left = |all: &[Fake]| all.iter().map(|w| w.stale.get()).collect::<Vec<_>>();
    for w in &mut all {
        assert_eq!(ask_show(w, false), Ok(true));
        assert_eq!((w.shows, w.released), (1, false));
    }
    assert_eq!(left(&all), [3, 3, 1000], "nobody looked whether they are there yet");
    let soon = Duration::from_millis(40);
    let [first, _, stuck] = &mut all;
    for _ in 0..3 {
        assert_eq!(settle_one(first, soon, false), Some(true));
    }
    assert_eq!(settle_one(first, soon, false), None);
    assert!(first.released && first.marked, "a late hide can still be undone");
    assert_eq!(settle_one(stuck, soon, false), Some(true));
    assert_eq!(settle_one(stuck, APPEARS, false), Some(false));
    assert!(stuck.marked && !stuck.released, "the next scan tries it again");

    let mut visible = Fake { marked: true, ..Default::default() };
    assert_eq!((ask_show(&mut visible, false), visible.shows, visible.released), (Ok(false), 0, true));
    let mut foreign = Fake { hidden: true, ..Default::default() };
    assert_eq!((ask_show(&mut foreign, false), foreign.shows), (Ok(false), 0));
}

#[test]
fn kill_matrix() {
    for kill in 0..=4 {
        for scenario in 0..=7 {
            let mut j = Journal::default();
            let mut s = Fake {
                other: scenario == 1,
                ..Fake::default()
            };
            hide(&mut s, &mut j, kill, true).unwrap();
            if scenario == 1 {
                assert!(!s.hidden && !s.marked);
            }
            match scenario {
                2 => s.other = true,
                3 => s.gone = true,
                4 => s.reused = true,
                5 => s.new_start = true,
                6 => s.unavailable = true,
                7 => {
                    s.other = true;
                    s.other = false;
                }
                _ => {}
            }
            let saved = j.record;
            let _ = recover(&mut s, &mut j);
            assert!(!s.foreign_show);
            if s.gone || s.reused || s.new_start {
                assert_eq!(s.shows, 0);
                continue;
            }
            if s.unavailable || s.other && s.marked {
                assert_eq!(saved, j.record);
                if saved.is_some() {
                    hide(&mut s, &mut j, 4, true).unwrap();
                    assert_eq!(saved, j.record);
                }
            }
            s.other = false;
            s.unavailable = false;
            recover(&mut s, &mut j).unwrap();
            assert!(!s.hidden && j.record.is_none());
        }
    }
}
#[test]
fn no_hide_without_journal_or_property() {
    let mut failed = Fake {
        unreadable: true,
        ..Fake::default()
    };
    assert!(prepare(&mut failed).is_err());
    for denied in [false, true] {
        let mut j = Journal::default();
        let mut s = Fake {
            denied,
            ..Fake::default()
        };
        let _ = hide(&mut s, &mut j, 4, denied);
        assert!(!s.hidden);
    }
}
#[test]
fn desktop_switch_is_resolved() {
    let mut j = Journal::default();
    let mut s = Fake {
        switch_on_call: true,
        ..Fake::default()
    };
    hide(&mut s, &mut j, 4, true).unwrap();
    recover(&mut s, &mut j).unwrap();
    assert!(s.foreign_show && !s.hidden && j.record.is_none());
    assert!(s.marked);
}
fn late(due: u64) -> Fake {
    let mut window = Fake { defer_hide: true, due, ..Fake::default() };
    let mut journal = Journal::default();
    hide(&mut window, &mut journal, 3, true).unwrap();
    assert_eq!(journal.record, Some((ORIGINAL, Phase::Planned)));
    // The guard has no journal and only two scans, at most two seconds apart.
    window.advance(0);
    scan(&mut window).unwrap();
    window.advance(2_000);
    scan(&mut window).unwrap();
    window
}

#[test]
fn guard_finds_a_hide_before_or_between_its_two_scans() {
    for due in [0, 1, 999, 1_001, 2_000] {
        let window = late(due);
        assert!(!window.hidden && !window.pending);
        assert_eq!(window.shows, 1);
    }
}

#[test]
fn hide_after_last_guard_scan_needs_next_start_or_command() {
    for due in [2_001, 60_001] {
        let mut window = late(due);
        window.advance(due - 2_000);
        assert!(window.hidden && window.marked);
        assert_eq!(window.shows, 0);
        scan(&mut window).unwrap();
        assert!(!window.hidden);
        assert_eq!(window.shows, 1);
    }
}

#[test]
fn visible_foreign_and_wanted_windows_are_untouched() {
    let mut s = Fake {
        marked: true,
        ..Fake::default()
    };
    scan(&mut s).unwrap();
    s.other = true;
    let _ = scan(&mut s);
    s.other = false;
    s.hidden = true;
    restore_checked(&mut s, true, false).unwrap();
    assert_eq!(s.shows, 0);
    scan(&mut s).unwrap();
    assert_eq!(s.shows, 1);
    assert!(s.marked);
}

#[test]
fn a_new_shell_can_retry_even_after_both_guard_scans_fail() {
    let mut window = Fake {
        hidden: true,
        marked: true,
        unavailable: true,
        ..Default::default()
    };
    for _ in 0..2 {
        assert_eq!(scan(&mut window), Err(()));
        assert!(window.marked && window.hidden);
    }
    window.unavailable = false;
    window.other = true;
    scan(&mut window).unwrap();
    assert_eq!(window.shows, 0);
    window.other = false;
    scan(&mut window).unwrap();
    assert_eq!(window.shows, 1);
    assert!(!window.hidden && window.marked);
}

#[test]
fn independent_retry_does_not_wait_on_the_first_shell() {
    use std::time::Duration;
    let (tx, rx) = std::sync::mpsc::channel();
    assert_eq!(
        bounded(Duration::from_millis(20), move || rx.recv().is_ok()),
        None
    );
    assert_eq!(bounded(Duration::from_secs(2), || true), Some(true));
    let _ = tx.send(());
}

#[test]
fn handoff_does_not_reopen_a_window_hidden_by_glazewm() {
    let mut window = Fake { marked: true, hidden: true, ..Default::default() };
    restore_checked(&mut window, false, false).unwrap();
    assert!(window.marked && !window.hidden);
    window.hidden = true;
    restore_checked(&mut window, false, true).unwrap();
    scan(&mut window).unwrap();
    assert!(window.hidden && !window.marked);
    assert_eq!(window.shows, 1);
}

#[test]
fn handoff_keeps_unverified_pilune_hides_recoverable() {
    let mut window = Fake { marked: true, hidden: true, other: true, ..Default::default() };
    restore_checked(&mut window, false, true).unwrap();
    assert!(window.hidden && window.marked);
    window.other = false;
    restore_checked(&mut window, false, true).unwrap();
    assert!(!window.hidden && !window.marked);
    window.hidden = true;
    scan(&mut window).unwrap();
    assert!(window.hidden);
}

#[test]
fn stage_columns_survive_controller_guard_and_shell_loss() {
    use pilune_core::desks::{Desks, Seen};
    let mut desks = Desks::default();
    desks.displays(0, &["main".into()]);
    let seen: Vec<_> = (1..=9).map(|id| Seen { id, pid: 7, ..Default::default() }).collect();
    let apps = seen.iter().map(|s| ((s.id, s.pid), s.id.to_string())).collect();
    desks.sync_stage(0, &seen, |_, _| false, &apps);
    desks.desktop(0);
    assert_eq!(desks.hidden().len(), 9);
    for (controller, guard, explorer) in [(false, true, true), (true, false, true), (true, true, false),
        (false, false, true), (false, true, false), (true, false, false), (false, false, false)] {
        let mut windows: Vec<_> = desks.hidden().iter().map(|_| {
            let mut w = Fake::default();
            hide(&mut w, &mut Journal::default(), 4, true).unwrap();
            assert!(w.marked && w.hidden);
            w
        }).collect();
        for w in &mut windows {
            w.unavailable = !explorer;
            if controller {
                // The live engine still owns its column until a switch or Show All.
                restore_checked(w, true, false).unwrap();
                assert!(w.hidden);
            } else if guard {
                assert_eq!(scan(w).is_ok(), explorer);
            }
            if w.hidden { assert!(w.marked); }
            // Show All, guard retry or next startup needs only the surviving HWND property.
            w.unavailable = false;
            scan(w).unwrap();
            assert!(!w.hidden && w.released && w.shows == 1);
        }
    }
}
