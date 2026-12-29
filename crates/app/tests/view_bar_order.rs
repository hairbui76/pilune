//! Dragging a widget to any place in the bar editor of Settings, through a real window.

use std::cell::RefCell;
use std::rc::Rc;

use pilune::{frames, view::{self, Cx}};
use pilune_core::app::App;
use pilune_core::config;
use pilune_core::msg::{Action, Effect, Msg};
use pilune_core::sample;
use pilune_core::settings::{Do, Tab};
use pilune_ui::node::{Key, Kind, Node};
use pilune_ui::{Input, Laid, RectF, Ui, Win, layout, sample_pic};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetWindowPos, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE};

struct Bench {
    /// The bar itself instead of the editor in Settings.
    bar: bool,
    win: Win<Action>,
    app: App,
    seen: Rc<RefCell<Vec<Action>>>,
    ui: Rc<Ui>,
}

impl Bench {
    fn new(left: &[&str], right: &[&str]) -> Self {
        Self::on(false, left, right)
    }

    fn on(bar: bool, left: &[&str], right: &[&str]) -> Self {
        let ui = Ui::new().unwrap();
        let mut app = sample::app(&|name| sample_pic(ui.ink(), name));
        app.config.bar.left = left.iter().map(|s| (*s).into()).collect();
        app.config.bar.right = right.iter().map(|s| (*s).into()).collect();
        app.on(1, Msg::Do(0, Action::Settings(Do::Open(Tab::Bar))));
        app.on(2, Msg::Do(0, Action::Settings(Do::Arrange(true))));
        let seen = Rc::new(RefCell::new(vec![]));
        let sink = seen.clone();
        let take = move |i| {
            if let Input::Do(a) = i {
                sink.borrow_mut().push(a);
            }
        };
        let win = if bar { Win::new(&ui, false, take) } else { Win::resizable(&ui, "Pilune test", take) }.unwrap();
        win.origin(0, 0, 1.0);
        let bench = Self { bar, win, app, seen, ui };
        bench.draw();
        bench
    }

    fn frame(&self) -> pilune_ui::Frame<Action> {
        frames::settings(&Cx::new(&self.app, 0, self.ui.ink()), self.app.settings.as_ref().unwrap())
    }

    fn draw(&self) {
        if self.bar {
            return self.win.set(frames::bar(&Cx::new(&self.app, 0, self.ui.ink()), 1920.0).0);
        }
        self.win.set(vec![self.frame()]);
    }

    fn cell(&self, id: &str) -> RectF {
        if self.bar {
            let places = frames::bar(&Cx::new(&self.app, 0, self.ui.ink()), 1920.0).1;
            return places.iter().find(|p| p.0.id() == id).unwrap_or_else(|| panic!("{id}: {places:?}")).1;
        }
        fn find(n: &Node<Action>, l: &Laid, key: Key) -> Option<RectF> {
            if n.key == Some(key) {
                return Some(l.rect);
            }
            let (Kind::Row(k) | Kind::Col(k) | Kind::Stack(k)) = &n.kind else { return None };
            k.iter().zip(&l.kids).find_map(|(n, l)| find(n, l, key))
        }
        let f = self.frame();
        find(&f.content, &layout(self.ui.ink(), &f.content, f.rect.w, f.rect.h), Key::at("order", id)).unwrap()
    }

    fn send(&mut self, msg: u32, x: f32, y: f32) {
        let at = LPARAM((((y as i32) << 16) | (x as i32 & 0xffff)) as isize);
        // SAFETY: The window belongs to this thread and the message carries no pointer.
        unsafe { SendMessageW(HWND(self.win.hwnd().0), msg, Some(WPARAM(1)), Some(at)) };
        for a in self.seen.take() {
            for e in self.app.on(10, Msg::Do(0, a)) {
                if let Effect::EditConfig(e) = e {
                    config::edit("", &e).unwrap();
                }
            }
            self.draw();
        }
    }

    /// Drags in small steps, as a hand does, until `to` is near the left or right part of the target.
    fn drag(&mut self, id: &str, target: &str, after: bool) {
        let from = self.cell(id);
        // App icons on the bar have an order of their own, so the apps cluster is held by Start.
        let grab = if self.bar && id == "apps" { 20.0 } else { from.w * 0.5 };
        let (mut x, y) = (from.x + grab, from.y + from.h * 0.5);
        self.send(WM_LBUTTONDOWN, x, y);
        for _ in 0..400 {
            let t = self.cell(target);
            let goal = t.x + t.w * if after { 0.85 } else { 0.15 };
            if (goal - x).abs() < 4.0 {
                break;
            }
            x += (goal - x).clamp(-4.0, 4.0);
            self.send(WM_MOUSEMOVE, x, y);
        }
        self.send(WM_LBUTTONUP, x, y);
        assert!(self.app.sorting.is_none());
    }

    fn order(&self) -> String {
        let b = &self.app.config.bar;
        format!("{} | {}", [&b.left_edge[..], &b.left].concat().join(" "), [&b.right[..], &b.right_edge].concat().join(" "))
    }
}

#[test]
fn any_widget_goes_before_or_after_any_other() {
    let all = ["apps", "machine", "github", "weather"];
    for workspaces in [false, true] {
        for id in all {
            for target in all.into_iter().filter(|t| *t != id) {
                for after in [false, true] {
                    let mut b = Bench::new(&["apps", "machine"], &["github", "weather"]);
                    b.app.config.dock.workspaces = workspaces;
                    b.drag(id, target, after);
                    let order = b.order();
                    let list: Vec<&str> = order.split(' ').filter(|s| *s != "|").collect();
                    let at = |x| list.iter().position(|s| *s == x).unwrap();
                    assert_eq!(at(id) > at(target), after, "{id} {} {target}: {order}", if after { "after" } else { "before" });
                }
            }
        }
    }
}

#[test]
fn one_on_each_side_can_change_places() {
    let mut b = Bench::new(&["apps"], &["machine"]);
    b.drag("machine", "apps", false);
    assert_eq!(b.order(), "machine apps | ");
    let mut b = Bench::new(&["apps"], &["machine"]);
    b.drag("machine", "apps", true);
    assert_eq!(b.order(), "apps machine | ");
    let mut b = Bench::new(&["apps"], &["machine"]);
    b.drag("apps", "machine", true);
    assert_eq!(b.order(), " | machine apps");
}

#[test]
fn the_workspace_widget_moves_like_any_other() {
    let ws = |n: &str, shown, w: &[isize]| pilune_core::data::Workspace { name: n.into(), label: n.into(), focused: shown, shown, monitor: None, axis: None, windows: w.into() };
    let all = ["workspaces", "apps", "machine"];
    for bar in [false, true] {
        for id in all {
            for target in all.into_iter().filter(|t| *t != id) {
                for after in [false, true] {
                    let mut b = Bench::on(bar, &["workspaces", "apps"], &["machine"]);
                    b.app.config.dock.workspaces = true;
                    b.app.workspaces = Some(vec![ws("1", true, &[1]), ws("2", false, &[2])]);
                    b.draw();
                    b.drag(id, target, after);
                    let order = b.order();
                    let list: Vec<&str> = order.split(' ').filter(|s| *s != "|").collect();
                    let at = |x| list.iter().position(|s| *s == x).unwrap_or_else(|| panic!("{x} is gone: {order}"));
                    assert_eq!(at(id) > at(target), after, "bar {bar}: {id} {} {target}: {order}", if after { "after" } else { "before" });
                    assert!(b.app.config.dock.workspaces, "moving it keeps it on");
                }
            }
        }
    }
    // As on a bar that only had the old switch.
    let mut b = Bench::new(&["workspaces"], &["machine"]);
    b.drag("machine", "workspaces", false);
    assert_eq!(b.order(), "machine workspaces | ");
}

#[test]
fn a_widget_drops_into_each_of_the_four_places() {
    let zones = |b: &Bench| b.app.config.bar.zones().map(|z| z.join(" ")).join("|");
    for bar in [false, true] {
        for (mark, want) in [
            (pilune_core::settings::LEFT_END, "workspaces|machine||"),
            (pilune_core::settings::RIGHT_END, "workspaces||machine|"),
            (pilune_core::settings::RIGHT_EDGE, "workspaces|||machine"),
        ] {
            let ws = |n: &str, shown, w: &[isize]| pilune_core::data::Workspace { name: n.into(), label: n.into(), focused: shown, shown, monitor: None, axis: None, windows: w.into() };
            let mut b = Bench::on(bar, &[], &[]);
            b.app.config.bar.left_edge = vec!["workspaces".into(), "machine".into()];
            b.app.config.dock.workspaces = true;
            b.app.workspaces = Some(vec![ws("1", true, &[1]), ws("2", false, &[2])]);
            b.draw();
            let from = b.cell("machine");
            let (mut x, y) = (from.x + from.w * 0.5, from.y + from.h * 0.5);
            b.send(WM_LBUTTONDOWN, x, y);
            for _ in 0..600 {
                x += 4.0;
                b.send(WM_MOUSEMOVE, x, y);
                if zones(&b) == want {
                    break;
                }
            }
            b.send(WM_LBUTTONUP, x, y);
            assert_eq!(zones(&b), want, "bar {bar}, mark {mark}");
        }
    }
}

#[test]
fn a_tiled_window_fills_its_place_and_keeps_the_drag() {
    let mut b = Bench::new(&["apps"], &["machine"]);
    b.win.visible(true);
    // SAFETY: Resizes a window of this thread, as a tiling window manager does.
    unsafe { SetWindowPos(HWND(b.win.hwnd().0), None, 0, 0, 1500, 1000, SWP_NOACTIVATE | SWP_NOZORDER).unwrap() };
    let fit = |b: &mut Bench| {
        let (size, scale) = view::settings::fit_window(b.win.client_size(), 1.0);
        b.app.settings.as_mut().unwrap().window = Some(size);
        b.win.rescale(scale, vec![b.frame()]);
    };
    fit(&mut b);
    assert_eq!(b.win.client_size(), (1500, 1000), "a redraw must not put the old size back");
    assert_eq!((b.frame().rect.w, b.frame().rect.h), (1500.0, 1000.0));
    b.drag("machine", "apps", false);
    assert_eq!(b.order(), "machine apps | ");
    assert_eq!(b.win.client_size(), (1500, 1000));
    b.win.visible(false);
}

#[test]
fn every_page_fills_a_window_of_any_size() {
    let ui = Ui::new().unwrap();
    let mut app = sample::app(&|name| sample_pic(ui.ink(), name));
    for (px, scale) in [((1908, 1134), 1.25), ((950, 1134), 1.25), ((1130, 560), 1.25), ((3800, 2000), 1.0)] {
        let (size, scale) = view::settings::fit_window(px, scale);
        assert!((size.0 * scale - px.0 as f32).abs() < 0.1 && (size.1 * scale - px.1 as f32).abs() < 0.1);
        assert!(size.0 >= 899.9 && size.1 >= 399.9, "{size:?}");
        for tab in Tab::ALL {
            for arrange in [false, true] {
                app.on(1, Msg::Do(0, Action::Settings(Do::Open(tab))));
                app.on(2, Msg::Do(0, Action::Settings(Do::Arrange(arrange))));
                app.settings.as_mut().unwrap().window = Some(size);
                let f = frames::settings(&Cx::new(&app, 0, ui.ink()), app.settings.as_ref().unwrap());
                let l = layout(ui.ink(), &f.content, f.rect.w, f.rect.h);
                assert_eq!((f.rect.w, f.rect.h), size, "{tab:?}");
                assert!((l.rect.w - size.0).abs() < 0.1 && (l.rect.h - size.1).abs() < 0.1, "{tab:?}: {:?}", l.rect);
                let page = l.kids[1].rect;
                assert!((page.x + page.w - size.0).abs() < 0.1, "{tab:?}: {page:?}");
            }
        }
    }
}

#[test]
fn pictures() {
    let Some(dir) = std::env::var_os("PILUNE_OUT") else { return };
    let ui = Ui::new().unwrap();
    let mut app = sample::app(&|name| sample_pic(ui.ink(), name));
    let (size, _) = view::settings::fit_window((1908, 1134), 1.25);
    for (tab, arrange) in [(Tab::Bar, true), (Tab::Bar, false), (Tab::Pill, true), (Tab::Look, false), (Tab::Walls, false), (Tab::Sort, false), (Tab::Hello, false)] {
        app.on(1, Msg::Do(0, Action::Settings(Do::Open(tab))));
        app.on(2, Msg::Do(0, Action::Settings(Do::Arrange(arrange))));
        app.settings.as_mut().unwrap().window = Some(size);
        let f = frames::settings(&Cx::new(&app, 0, ui.ink()), app.settings.as_ref().unwrap());
        let n = f.content.clone().fill(f.fill.clone());
        let l = layout(ui.ink(), &n, f.rect.w, f.rect.h);
        let name = format!("wide-{tab:?}-{arrange}.png");
        pilune_ui::save_png(&pilune_ui::paint(ui.ink(), &n, &l, 1.0), &std::path::Path::new(&dir).join(name)).unwrap();
    }
}

#[test]
fn the_bar_itself_takes_any_order_too() {
    let all = ["apps", "machine", "quota"];
    let mut bad = vec![];
    for workspaces in [false, true] {
        for id in all {
            for target in all.into_iter().filter(|t| *t != id) {
                for after in [false, true] {
                    let mut b = Bench::on(true, &["apps", "machine"], &["quota"]);
                    b.app.config.dock.workspaces = workspaces;
                    let ws = |n: &str, shown, w: &[isize]| pilune_core::data::Workspace { name: n.into(), label: n.into(), focused: shown, shown, monitor: None, axis: None, windows: w.into() };
                    b.app.workspaces = Some(vec![ws("1", true, &[1]), ws("2", false, &[2]), ws("3", false, &[3])]);
                    b.draw();
                    b.drag(id, target, after);
                    let order = b.order();
                    let list: Vec<&str> = order.split(' ').filter(|s| *s != "|").collect();
                    let at = |x| list.iter().position(|s| *s == x);
                    if at(id).is_none() || (at(id) > at(target)) != after {
                        bad.push(format!("workspaces {workspaces}: {id} {} {target}: {order}", if after { "after" } else { "before" }));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}
