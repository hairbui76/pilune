//! The workspaces the bar shows, from GlazeWM or from Pilune itself.
//!
//! Both sources only hand over a list. GlazeWM's comes first: Pilune's own workspaces rest while it runs.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use pilune_core::config::WorkspaceSource;
use pilune_core::data::{WindowId, Workspace};
use pilune_core::desks::Tile;
use pilune_core::msg::{Emit, Event};

use crate::desks::{Engine, Options};
use crate::glaze::Glaze;

#[derive(Default)]
struct Lists {
    glaze: Option<Vec<Workspace>>,
    own: Option<Vec<Workspace>>,
}

impl Lists {
    fn best(&self) -> Option<Vec<Workspace>> {
        self.glaze.as_ref().or(self.own.as_ref()).cloned()
    }
}

pub struct Spaces {
    lists: Arc<Mutex<Lists>>,
    glaze: Option<Glaze>,
    own: Option<Engine>,
}

impl Spaces {
    /// `journal` is where Pilune's own workspaces are kept. `None` leaves them out, because nothing would bring the hidden
    /// windows back after a crash.
    pub fn start(source: WorkspaceSource, journal: Option<PathBuf>, options: Options, log: impl Fn(&str) + Send + 'static, emit: &Emit) -> Self {
        let lists = Arc::new(Mutex::new(Lists::default()));
        let glaze = (source != WorkspaceSource::Pilune).then(|| {
            let (lists, emit) = (lists.clone(), emit.clone());
            Glaze::start(Arc::new(move |event| match event {
                Event::Workspaces(list) => put(&lists, &emit, |l| l.glaze = list),
                other => emit(other),
            }))
        });
        let own = journal.filter(|_| source != WorkspaceSource::Glazewm).and_then(|path| {
            let (lists, emit) = (lists.clone(), emit.clone());
            Engine::start(path, options, log, move |state| {
                let (list, rest) = match state {
                    Ok(list) => (Some(list), None),
                    Err(rest) => (None, Some(rest)),
                };
                emit(Event::WorkspaceRest(rest));
                put(&lists, &emit, |l| l.own = list);
            })
            .ok()
        });
        if own.is_none() {
            emit(Event::WorkspaceRest(None));
        }
        Self { lists, glaze, own }
    }

    pub fn focus(&self, name: &str) {
        let glaze = self.lists.lock().unwrap_or_else(|e| e.into_inner()).glaze.is_some();
        if let Some(g) = self.glaze.as_ref().filter(|_| glaze) {
            g.focus(name);
        } else if let (Some(own), Some(n)) = (&self.own, number(name)) {
            own.focus(n);
        }
    }

    /// Move the window in use to one of Pilune's own workspaces, counted from 0.
    pub fn send(&self, desk: usize) {
        if let Some(own) = &self.own {
            own.send(desk);
        }
    }

    pub fn back(&self) {
        if let Some(own) = &self.own {
            own.back();
        }
    }

    pub fn tile(&self, what: Tile) {
        if let Some(own) = &self.own {
            own.tile(what);
        }
    }

    pub fn options(&self, options: Options) {
        if let Some(own) = &self.own {
            own.options(options);
        }
    }

    /// Bring up a window from another of Pilune's workspaces. `false` when it is not in one.
    pub fn reveal(&self, id: WindowId) -> bool {
        self.own.as_ref().is_some_and(|own| own.reveal(id))
    }
}

/// Sent while locked, so two sources cannot overtake each other.
fn put(lists: &Mutex<Lists>, emit: &Emit, change: impl FnOnce(&mut Lists)) {
    let mut l = lists.lock().unwrap_or_else(|e| e.into_inner());
    let before = l.best();
    change(&mut l);
    let now = l.best();
    if before != now {
        emit(Event::Workspaces(now));
    }
}

fn number(name: &str) -> Option<usize> {
    name.parse::<usize>().ok()?.checked_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glazewm_comes_before_pilune_and_only_changes_are_sent() {
        let ws = |name: &str| Workspace { name: name.into(), label: name.into(), focused: true, shown: true, monitor: None, axis: None, windows: vec![] };
        let sent = Arc::new(Mutex::new(vec![]));
        let to = sent.clone();
        let emit: Emit = Arc::new(move |e| {
            if let Event::Workspaces(list) = e {
                to.lock().unwrap().push(list.map(|l| l[0].name.clone()));
            }
        });
        let lists = Mutex::new(Lists::default());
        put(&lists, &emit, |l| l.own = Some(vec![ws("own")]));
        put(&lists, &emit, |l| l.glaze = None);
        put(&lists, &emit, |l| l.glaze = Some(vec![ws("glaze")]));
        put(&lists, &emit, |l| l.own = None);
        put(&lists, &emit, |l| l.glaze = None);
        assert_eq!(*sent.lock().unwrap(), [Some("own".to_owned()), Some("glaze".to_owned()), None]);
        assert_eq!((number("1"), number("9"), number("0"), number("web")), (Some(0), Some(8), None, None));
    }
}
