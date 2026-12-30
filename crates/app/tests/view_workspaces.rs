//! GlazeWM workspaces in place of the app icons on the bar.

use pilune::view::{self, Cluster, Cx};
use pilune_core::app::App;
use pilune_core::config::{Edge, Value};
use pilune_core::data::{WindowApp, Workspace};
use pilune_core::msg::{Action, Card, Effect, Menu, Msg, Place, Sys};
use pilune_core::settings::{Do, Tab};
use pilune_core::sample;
use pilune_ui::node::{Key, Kind, Node, col, row};
use pilune_ui::{Ink, layout, paint, sample_pic, save_png};

fn app(ink: &Ink) -> App {
    let mut app = sample::app(&|name| sample_pic(ink, name));
    app.config.dock.workspaces = true;
    let apps = app.apps.clone();
    let mut list = vec![];
    for (i, apps_in) in [1usize, 2, 1, 7, 1, 0, 1].into_iter().enumerate() {
        let windows: Vec<isize> = (0..apps_in).map(|n| (i * 10 + n + 1) as isize).collect();
        for (n, &window) in windows.iter().enumerate() {
            let a = &apps[(i + n) % apps.len()];
            app.window_apps.push(WindowApp { window, id: a.id.clone(), name: a.name.clone(), icon: a.icon.clone() });
        }
        let name = (i + 1).to_string();
        list.push(Workspace { label: name.clone(), name, focused: i == 4, shown: i == 4, monitor: None, axis: None, windows });
    }
    app.workspaces = Some(list);
    app
}

fn actions(n: &Node<Action>, out: &mut Vec<Action>) {
    out.extend(n.on.iter().map(|(_, a)| a.clone()));
    if let Kind::Row(k) | Kind::Col(k) | Kind::Stack(k) = &n.kind {
        k.iter().for_each(|c| actions(c, out));
    }
}

fn found(n: &Node<Action>) -> Vec<Action> {
    let mut out = vec![];
    actions(n, &mut out);
    out
}

#[test]
fn start_stays_and_workspaces_replace_the_apps() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let on = found(&view::cluster(&Cx::new(&app, 0, &ink), Cluster::Apps));
    assert!(on.contains(&Action::StartButton));
    assert!(!on.iter().any(|a| matches!(a, Action::AppClick(_) | Action::GroupClick(_))));
    let names: Vec<_> = on.iter().filter_map(|a| if let Action::Workspace(n) = a { Some(n.as_str()) } else { None }).collect();
    assert_eq!(names, ["1", "2", "3", "4", "5", "7"], "the empty workspace 6 is left out");

    app.workspaces = None;
    let on = found(&view::cluster(&Cx::new(&app, 0, &ink), Cluster::Apps));
    assert!(on.iter().any(|a| matches!(a, Action::AppClick(_))), "without GlazeWM the app icons are back");
}

#[test]
fn an_icon_beside_the_workspaces_turns_the_tiles() {
    use pilune_core::desks::Tile;
    use pilune_core::tiling::Axis;
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let turn = Action::Hot(pilune_core::msg::Hot::Tile(Tile::Turn));
    let bar = |app: &App| view::cluster(&Cx::new(app, 0, &ink), Cluster::Apps);
    assert!(!found(&bar(&app)).contains(&turn), "only with Pilune's own tiling");
    let dir = std::env::var_os("PILUNE_OUT");
    for (axis, name) in [(Axis::Row, "axis-row.png"), (Axis::Column, "axis-column.png")] {
        app.workspaces.iter_mut().flatten().for_each(|w| w.axis = Some(axis));
        let n = bar(&app);
        assert!(found(&n).contains(&turn));
        if let Some(dir) = &dir {
            let n = row([n]).pad(20.0, 20.0, 20.0, 20.0).bg(pilune_core::color::Color::rgb(0x303840));
            let l = layout(&ink, &n, f32::INFINITY, 80.0);
            save_png(&paint(&ink, &n, &l, 2.0), &std::path::Path::new(dir).join(name)).unwrap();
        }
    }
    assert!(app.on(5, Msg::Do(0, turn)).contains(&Effect::Tile(Tile::Turn)));
}

#[test]
fn one_radius_shapes_every_cluster_and_the_pill() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let radii = |app: &App| {
        let cx = Cx::new(app, 0, &ink);
        [view::cluster(&cx, Cluster::Apps), view::cluster(&cx, Cluster::Machine), view::cluster(&cx, Cluster::Status), view::pill(&cx)]
            .map(|n| n.radius)
    };
    assert_eq!(radii(&app), [17.0; 4], "fully round by default");
    app.config.bar.radius = 12;
    assert!(radii(&app).iter().all(|r| (r - 12.0).abs() < 0.01), "{:?}", radii(&app));

    // Dragging shows the new shape at once and saves it when let go.
    app.on(1, Msg::Do(0, Action::Settings(Do::Open(Tab::Bar))));
    app.on(2, Msg::Do(0, Action::Settings(Do::BarRadius(5))));
    assert!(radii(&app).iter().all(|r| (r - 5.0).abs() < 0.01), "{:?}", radii(&app));
    let fx = app.on(3, Msg::Do(0, Action::Settings(Do::FinishSize)));
    assert_eq!(saved(&fx).bar.radius, 5);
}

#[test]
fn a_narrow_screen_drops_icons_before_workspaces() {
    let ink = Ink::new().unwrap();
    let app = app(&ink);
    let cx = Cx::new(&app, 0, &ink);
    let pill = layout(&ink, &view::pill(&cx), 1920.0, 100.0).rect.w;
    let cap = |w: f32| view::apps_limit(&cx, w, pill);
    assert!(cap(3840.0) > cap(1280.0), "{} {}", cap(3840.0), cap(1280.0));
    for w in [1280.0, 1600.0, 1920.0, 2560.0, 3840.0] {
        let places = view::bar(&cx, w, pill);
        let mut spans: Vec<_> = places.iter().map(|p| (p.1.x, p.1.x + p.1.w)).collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(spans.windows(2).all(|p| p[0].1 <= p[1].0 + 0.5), "{w}: {places:?}");
        assert!(places.iter().any(|p| p.0 == Cluster::Apps), "{w}: Start must stay: {places:?}");
    }
    assert_eq!(view::dock_pointer(&cx, 1920.0, pill), None, "workspaces do not grow under the pointer");
}

#[test]
fn at_the_bottom_the_chips_line_up_with_start() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.config.bar.position = Edge::Bottom;
    let (frames, _) = pilune::frames::bar(&Cx::new(&app, 0, &ink), 1920.0);
    let dock = frames.iter().find(|f| f.id == Key::of("dock")).unwrap();
    let laid = layout(&ink, &dock.content, dock.rect.w, dock.rect.h);
    let bottoms: Vec<f32> = laid.kids.iter().map(|k| k.rect.y + k.rect.h).collect();
    assert!(bottoms.iter().all(|b| (b - bottoms[0]).abs() < 0.5 && *b <= dock.rect.h + 0.5), "{bottoms:?} {:?}", dock.rect);
}

#[test]
fn workspaces_on_the_left_start_at_the_screen_edge() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    (app.config.bar.left_edge, app.config.bar.left) = (vec!["apps".into()], vec![]);
    app.config.bar.right = vec![];
    for (w, pill) in [(1536.0, 200.0), (1920.0, 200.0), (1920.0, 700.0)] {
        let places = view::bar(&Cx::new(&app, 0, &ink), w, pill);
        let at = |c| places.iter().find(|p| p.0 == c).unwrap().1;
        let status = at(Cluster::Status);
        assert!((at(Cluster::Apps).x - (w - status.x - status.w)).abs() < 0.01, "same margin as the right side: {places:?}");
    }
    // A long lyric widens the pill only up to the workspaces.
    let cx = Cx::new(&app, 0, &ink);
    let room = view::lyric_room(&cx, 1536.0);
    let apps = view::bar(&cx, 1536.0, room).into_iter().find(|p| p.0 == Cluster::Apps).unwrap().1;
    assert!(apps.x + apps.w <= (1536.0 - room) * 0.5, "{apps:?} {room}");
}

#[test]
fn one_side_gap_moves_both_ends() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    (app.config.bar.left_edge, app.config.bar.left) = (vec!["apps".into()], vec![]);
    app.config.bar.right = vec![];
    for workspaces in [true, false] {
        app.config.dock.workspaces = workspaces;
        for gap in [0u8, 5, 14, 64] {
            app.config.bar.side_gap = gap;
            let places = view::bar(&Cx::new(&app, 0, &ink), 1920.0, 200.0);
            let at = |c| places.iter().find(|p| p.0 == c).unwrap().1;
            let status = at(Cluster::Status);
            assert!((1920.0 - status.x - status.w - f32::from(gap)).abs() < 0.01, "{gap}: {places:?}");
            if workspaces {
                assert_eq!(at(Cluster::Apps).x, f32::from(gap));
            }
        }
    }
    app.on(1, Msg::Do(0, Action::Settings(Do::Open(Tab::Bar))));
    app.on(2, Msg::Do(0, Action::Settings(Do::BarSide(9))));
    assert_eq!(app.bar_side_gap(), 9.0, "dragging shows it at once");
    let fx = app.on(3, Msg::Do(0, Action::Settings(Do::FinishSize)));
    assert_eq!(saved(&fx).bar.side_gap, 9);
}

fn kids(n: &Node<Action>) -> &[Node<Action>] {
    if let Kind::Row(k) | Kind::Col(k) | Kind::Stack(k) = &n.kind { k } else { &[] }
}

fn has(n: &Node<Action>, key: Key) -> bool {
    n.key == Some(key) || kids(n).iter().any(|c| has(c, key))
}

/// The settings file after these effects, starting from an empty one.
fn saved(fx: &[Effect]) -> pilune_core::config::Config {
    let text = fx.iter().fold(String::new(), |text, e| match e {
        Effect::EditConfig(e) => pilune_core::config::edit(&text, e).unwrap(),
        _ => text,
    });
    pilune_core::config::parse(&text).unwrap()
}

/// The smallest part of the open settings page that holds both keys. The page itself scrolls.
fn page_group(ink: &Ink, app: &App, a: &str, b: &str) -> Node<Action> {
    let page = view::settings::settings(&Cx::new(app, 0, ink), app.settings.as_ref().unwrap());
    let both = |n: &Node<Action>| has(n, Key::of(a)) && has(n, Key::at(b, 1));
    let mut group = &page;
    while let Some(c) = kids(group).iter().find(|c| both(c)) {
        group = c;
    }
    group.clone()
}

#[test]
fn the_gaps_sit_behind_one_row_that_a_search_opens() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.on(1, Msg::Do(0, Action::Settings(Do::Open(Tab::Bar))));
    let sliders = |app: &App| {
        let page = view::settings::settings(&Cx::new(app, 0, &ink), app.settings.as_ref().unwrap());
        [Key::of("bar-side"), Key::at("bar-style", true)].map(|k| has(&page, k))
    };
    assert_eq!(sliders(&app), [false; 2]);
    app.on(2, Msg::Do(0, Action::Settings(Do::ToggleSpacing)));
    assert_eq!(sliders(&app), [true; 2]);
    // The indented sliders end where the others do, and nothing is cut off on the right.
    fn right(n: &Node<Action>, l: &pilune_ui::Laid, key: Key) -> Option<f32> {
        if n.key == Some(key) { return Some(l.rect.x + l.rect.w); }
        kids(n).iter().zip(&l.kids).find_map(|(n, l)| right(n, l, key))
    }
    let group = page_group(&ink, &app, "bar-side", "bar-size");
    let l = layout(&ink, &group, 700.0, 900.0);
    let ends = [Key::of("bar-side"), Key::at("bar-style", true), Key::at("bar-size", 1)].map(|k| right(&group, &l, k).unwrap());
    assert!(ends.iter().all(|e| (e - ends[2]).abs() < 0.01), "{ends:?}");
    app.on(3, Msg::Do(0, Action::Settings(Do::ToggleSpacing)));
    assert_eq!(sliders(&app), [false; 2]);

    let hits = view::settings::search_index_hits(&Cx::new(&app, 0, &ink), "giãn cách");
    let (tab, row) = hits.into_iter().next().unwrap();
    assert_eq!(tab, Tab::Bar);
    app.on(4, Msg::Do(0, Action::Settings(Do::Jump { tab, row })));
    assert_eq!(sliders(&app), [true; 2]);
}

#[test]
fn picture_of_the_sliders() {
    let Some(dir) = std::env::var_os("PILUNE_OUT") else { return };
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.config.bar.radius = 10;
    app.config.bar.gap = 5;
    app.config.bar.side_gap = 5;
    app.on(1, Msg::Do(0, Action::Settings(Do::Open(Tab::Bar))));
    let closed = page_group(&ink, &app, "bar-spacing", "bar-size");
    app.on(2, Msg::Do(0, Action::Settings(Do::ToggleSpacing)));
    let open = page_group(&ink, &app, "bar-side", "bar-size");
    let n = col([closed, open]).gap(20.0).pad(16.0, 16.0, 16.0, 16.0).bg(pilune_core::color::Color::rgb(0x1a1512));
    let l = layout(&ink, &n, 700.0, 900.0);
    save_png(&paint(&ink, &n, &l, 2.0), &std::path::Path::new(&dir).join("sliders.png")).unwrap();
}

#[test]
fn the_widget_looks_like_the_old_switch_and_can_stand_beside_the_apps() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let frames = |app: &App| pilune::frames::bar(&Cx::new(app, 0, &ink), 1920.0);
    app.config.bar.left = vec!["apps".into()];
    app.config.bar.right = vec!["machine".into()];
    let old = frames(&app);
    app.config.bar.left = vec!["workspaces".into()];
    let new = frames(&app);
    assert_eq!(old.0.len(), new.0.len());
    for (a, b) in old.0.iter().zip(&new.0) {
        assert_eq!((a.rect, a.radius, &a.fill), (b.rect, b.radius, &b.fill));
    }
    let start = |app: &App, c| found(&view::cluster(&Cx::new(app, 0, &ink), c)).contains(&Action::StartButton);
    assert!(start(&app, Cluster::Workspaces), "alone it has Start");

    // Both at once: Start and the icons stay with the apps, in either order.
    for left in [["workspaces", "apps"], ["apps", "workspaces"]] {
        app.config.bar.left = left.map(String::from).into();
        let places = frames(&app).1;
        let at = |c| places.iter().find(|p| p.0 == c).unwrap_or_else(|| panic!("{c:?}: {places:?}")).1;
        assert_eq!(at(Cluster::Workspaces).x < at(Cluster::Apps).x, left[0] == "workspaces");
        assert!(start(&app, Cluster::Apps) && !start(&app, Cluster::Workspaces));
        assert!(found(&view::cluster(&Cx::new(&app, 0, &ink), Cluster::Apps)).iter().any(|a| matches!(a, Action::AppClick(_))));
    }

    // GlazeWM closed: alone it falls back to the apps, beside them it goes away.
    app.workspaces = None;
    assert!(!frames(&app).1.iter().any(|p| p.0 == Cluster::Workspaces));
    app.config.bar.left = vec!["workspaces".into()];
    assert!(found(&view::cluster(&Cx::new(&app, 0, &ink), Cluster::Workspaces)).iter().any(|a| matches!(a, Action::AppClick(_))));
}

#[test]
fn the_gallery_has_the_workspaces_and_installed_plugins() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.config.bar.left = vec!["workspaces".into()];
    app.config.bar.right = vec!["machine".into()];
    app.on(1, Msg::Do(0, Action::Settings(Do::Open(Tab::Bar))));
    app.on(2, Msg::Do(0, Action::Settings(Do::Arrange(true))));
    app.widgets.plugins.push(pilune_core::widget::Plugin {
        id: "my-plugin",
        name: "My plugin".into(),
        about: String::new(),
        group: String::new(),
        icon: None,
        bundled: false,
        hosts: vec![],
        command: String::new(),
        steps: vec![],
        fields: vec![],
        login: None,
        help: String::new(),
        key_page: None,
        state: pilune_core::widget::PluginState::Off,
        face: Default::default(),
    });
    let page = |app: &App| view::settings::settings(&Cx::new(app, 0, &ink), app.settings.as_ref().unwrap());
    assert!(has(&page(&app), Key::at("order", "workspaces")) && has(&page(&app), Key::at("order", "machine")));
    let places = |app: &App, id| found(&page(app)).iter().any(|a| matches!(a, Action::Settings(Do::Place(x, _) | Do::Plugin(Some(x))) if *x == id));
    assert!(places(&app, "my-plugin"));
    app.on(3, Msg::Do(0, Action::Settings(Do::Group(Some(pilune_core::widget::Group::Work)))));
    assert!(places(&app, "workspaces") && places(&app, "apps"));
    let Some(dir) = std::env::var_os("PILUNE_OUT") else { return };
    app.settings.as_mut().unwrap().window = Some((1000.0, 760.0));
    let n = page(&app);
    let l = layout(&ink, &n, 1000.0, 760.0);
    save_png(&paint(&ink, &n, &l, 1.5), &std::path::Path::new(&dir).join("widgets.png")).unwrap();
}

/// The bar of someone who has the workspaces and PC at the left edge, on a 1920x1200 screen at 125 %.
fn small_bar(ink: &Ink) -> App {
    let mut app = app(ink);
    let text = "[bar]\ngap = 5\nside_gap = 12\nradius = 10\nheight = 30\nleft = [\"workspaces\", \"machine\"]\nright = []\n[machine]\nshow = [\"cpu\", \"ram\"]\n[dock]\nworkspaces = true\n[pill]\nnotice_icon = true\n";
    app.config = pilune_core::config::parse(text).unwrap();
    app.media = None;
    app.agents = None;
    app.monitors[0].rect = pilune_core::data::Rect { x: 0, y: 0, w: 1920, h: 1200 };
    app.monitors[0].scale = 1.25;
    app.on(1, Msg::Do(0, Action::Settings(Do::Open(Tab::Bar))));
    app.on(2, Msg::Do(0, Action::Settings(Do::Arrange(true))));
    app.settings.as_mut().unwrap().window = Some((1908.0 / 1.25, 1144.0 / 1.25));
    app
}

fn at(n: &Node<Action>, l: &pilune_ui::Laid, key: Key) -> Option<pilune_ui::RectF> {
    if n.key == Some(key) {
        return Some(l.rect);
    }
    kids(n).iter().zip(&l.kids).find_map(|(n, l)| at(n, l, key))
}

#[test]
fn the_strip_in_settings_shows_the_widgets_where_the_bar_has_them() {
    let ink = Ink::new().unwrap();
    let mut app = small_bar(&ink);
    assert_eq!(app.config.bar.left_edge, ["workspaces", "machine"], "the bar from before stays as it was");
    let w = 1536.0;
    let zones = [
        [&["workspaces", "machine"][..], &[], &[], &[]],
        [&["workspaces"], &[], &[], &["machine"]],
        [&["workspaces"], &["machine"], &[], &[]],
        [&["workspaces"], &[], &["machine"], &[]],
        [&[], &["workspaces"], &["quota"], &["machine"]],
        [&["machine", "quota"], &[], &[], &["workspaces"]],
        [&["quota"], &["machine"], &[], &["workspaces"]],
        [&["workspaces"], &["machine"], &[], &["status", "quota"]],
    ];
    for z in zones {
        let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let b = &mut app.config.bar;
        (b.left_edge, b.left, b.right, b.right_edge) = (own(z[0]), own(z[1]), own(z[2]), own(z[3]));
        let cx = Cx::new(&app, 0, &ink);
        let bar = pilune::frames::bar(&cx, w).1;
        let pill = pilune::frames::pill(&cx, w)[0].rect;
        let page = view::settings::settings(&cx, app.settings.as_ref().unwrap());
        let l = layout(&ink, &page, 1526.4, 915.2);
        let strip = |id: &str| at(&page, &l, Key::at("order", id)).unwrap_or_else(|| panic!("{id} is not in the strip: {z:?}"));
        // The same order from left to right.
        let mut shown: Vec<&str> = bar.iter().map(|p| p.0.id()).collect();
        shown.sort_by(|a, b| strip(a).x.total_cmp(&strip(b).x));
        assert_eq!(shown, bar.iter().map(|p| p.0.id()).collect::<Vec<_>>(), "{z:?}");
        assert_eq!(bar.len(), z.iter().map(|v| v.len()).sum::<usize>() + usize::from(!z[3].contains(&"status")), "{z:?}: {bar:?}");
        // The pill in the middle of both.
        let middle = |r: pilune_ui::RectF| r.x + r.w * 0.5;
        let strip_pill = at(&page, &l, Key::of("order-pill")).unwrap();
        assert!((middle(pill) - w * 0.5).abs() < 0.6);
        assert!((middle(strip_pill) - (216.0 + (1526.4 - 216.0) * 0.5)).abs() < 0.6, "{z:?}: {strip_pill:?}");
        // And each one against the same thing: a screen edge or the pill.
        let rect = |id: &str| bar.iter().find(|p| p.0.id() == id).unwrap().1;
        let (first, last) = (strip(bar[0].0.id()), strip(bar.last().unwrap().0.id()));
        if let Some(id) = z[0].first() {
            assert_eq!(rect(id).x, 12.0, "{z:?}");
            assert_eq!(strip(id).x, first.x);
        }
        if let Some(id) = z[1].last() {
            assert!((pill.x - rect(id).x - rect(id).w - 14.0).abs() < 1.0, "{z:?}");
        }
        if let Some(id) = z[2].first() {
            assert!((rect(id).x - pill.x - pill.w - 14.0).abs() < 1.0, "{z:?}");
        }
        let end = bar.last().unwrap().1;
        assert!((w - end.x - end.w - 12.0).abs() < 0.01, "{z:?}");
        if let Some(id) = z[3].last().filter(|_| !z[3].contains(&"status")) {
            assert!((rect("status").x - rect(id).x - rect(id).w - 6.0).abs() < 0.01, "right beside the status cluster: {z:?}");
            assert!(last.x - strip(id).x - strip(id).w < 12.0, "and in the strip: {z:?}");
        }
        assert!(bar.windows(2).all(|p| p[0].1.x + p[0].1.w <= p[1].1.x + 0.01), "{z:?}: {bar:?}");
    }
}

#[test]
fn a_full_side_keeps_start_and_the_status_cluster() {
    let ink = Ink::new().unwrap();
    let mut app = small_bar(&ink);
    let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let all = ["machine", "quota", "todos", "progress", "uptime", "moon"];
    for main in ["workspaces", "apps"] {
        for zone in 0..4 {
            for crowded in 0..4 {
                let mut z: [Vec<String>; 4] = Default::default();
                z[crowded] = own(&all);
                z[zone].insert(z[zone].len() / 2, main.into());
                let b = &mut app.config.bar;
                [b.left_edge, b.left, b.right, b.right_edge] = z.clone();
                for w in [1024.0, 1280.0, 1536.0, 1920.0] {
                    for pill in [140.0, 300.0, 438.0] {
                        let places = view::bar(&Cx::new(&app, 0, &ink), w, pill);
                        let ids: Vec<_> = places.iter().map(|p| p.0.id()).collect();
                        assert!(ids.contains(&"status"), "{w} {pill} {z:?}: {ids:?}");
                        assert!(places.windows(2).all(|p| p[0].1.x + p[0].1.w <= p[1].1.x + 0.5), "{w} {pill} {z:?}: {places:?}");
                        let (from, to) = ((w - pill) * 0.5, (w + pill) * 0.5);
                        assert!(places.iter().all(|p| p.1.x + p.1.w <= from + 0.5 || p.1.x >= to - 0.5), "over the pill, {w} {pill} {z:?}: {places:?}");
                        if w >= 1280.0 && pill < 400.0 {
                            assert!(ids.contains(&main), "Start is gone, {w} {pill} {z:?}: {ids:?}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn picture_of_the_four_places() {
    let Some(dir) = std::env::var_os("PILUNE_OUT") else { return };
    let ink = Ink::new().unwrap();
    let mut app = small_bar(&ink);
    let shot = |app: &App, name: &str| {
        let cx = Cx::new(app, 0, &ink);
        let mut layers = vec![row([]).size(1536.0, 960.0).bg(pilune_core::color::Color::rgb(0x35506e))];
        let put = |f: pilune_ui::Frame<Action>, x: f32, y: f32| row([f.content.size(f.rect.w, f.rect.h).fill(f.fill).radius(f.radius[0])]).pad(x + f.rect.x, y + f.rect.y, 0.0, 0.0);
        let clear = |f: &pilune_ui::Frame<Action>| ![Key::of("bar-space"), Key::of("desktop-corner")].contains(&f.id);
        layers.extend(pilune::frames::bar(&cx, 1536.0).0.into_iter().filter(clear).map(|f| put(f, 0.0, 0.0)));
        layers.extend(pilune::frames::pill(&cx, 1536.0).into_iter().take(1).map(|f| put(f, 0.0, 0.0)));
        layers.push(put(pilune::frames::settings(&cx, app.settings.as_ref().unwrap()), 5.0, 41.0));
        let n = pilune_ui::node::stack(layers).size(1536.0, 960.0);
        let l = layout(&ink, &n, 1536.0, 960.0);
        save_png(&paint(&ink, &n, &l, 1.25), &std::path::Path::new(&dir).join(name)).unwrap();
    };
    shot(&app, "places-now.png");
    let id = pilune_core::settings::code("machine");
    let step = |app: &mut App, t, s| { app.on(t, Msg::Do(0, Action::Settings(Do::Sort { id, step: s, bar: true }))); };
    step(&mut app, 10, pilune_core::msg::Sorted::Start);
    shot(&app, "places-drag.png");
    step(&mut app, 11, pilune_core::msg::Sorted::Near(pilune_core::settings::RIGHT_EDGE, false));
    step(&mut app, 12, pilune_core::msg::Sorted::Drop);
    app.on(13, Msg::Do(0, Action::Settings(Do::Pick(Some("machine")))));
    shot(&app, "places-moved.png");
}

#[test]
fn the_bell_counts_and_its_card_marks_all_read() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let open = Action::Toggle(Place::Card(Card::Notices));
    let bar = |app: &App| found(&view::cluster(&Cx::new(app, 0, &ink), Cluster::Status));
    assert!(!bar(&app).contains(&open), "off by default");
    app.config.pill.notice_icon = true;
    assert!(bar(&app).contains(&open) && app.unread() > 0);
    let card = |app: &App| found(&view::card(&Cx::new(app, 0, &ink), &Card::Notices));
    assert!(card(&app).contains(&Action::NoticesRead));
    app.on(1, Msg::Do(0, Action::NoticesRead));
    assert!(app.unread() == 0 && !app.notices.is_empty());
    assert!(!card(&app).contains(&Action::NoticesRead), "nothing left to mark");
}

#[test]
fn settings_offer_a_source_and_keys_only_when_they_matter() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.on(1, Msg::Do(0, Action::Settings(Do::Open(Tab::Desks))));
    let keys = |app: &App| {
        let text = format!("{:?}", found(&view::settings::settings(&Cx::new(app, 0, &ink), app.settings.as_ref().unwrap())));
        (text.contains("workspace_source"), text.contains("workspace_keys"))
    };
    assert_eq!(keys(&app), (true, true));
    app.config.dock.workspace_source = pilune_core::config::WorkspaceSource::Glazewm;
    assert_eq!(keys(&app), (true, false), "GlazeWM has its own keys");
    app.config.dock.workspaces = false;
    assert_eq!(keys(&app), (false, false));
}

#[test]
fn the_switch_for_new_notices_comes_with_the_icon() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.on(1, Msg::Do(0, Action::Settings(Do::Open(Tab::Alerts))));
    let page = |app: &App| view::settings::settings(&Cx::new(app, 0, &ink), app.settings.as_ref().unwrap());
    let off = Action::Settings(Do::Put("pill".into(), "notice_pop".into(), Value::Bool(false)));
    assert!(!found(&page(&app)).contains(&off));
    app.config.pill.notice_icon = true;
    assert!(found(&page(&app)).contains(&off), "on by default");
    let Some(dir) = std::env::var_os("PILUNE_OUT") else { return };
    let n = page(&app);
    let l = layout(&ink, &n, 900.0, 640.0);
    save_png(&paint(&ink, &n, &l, 1.5), &std::path::Path::new(&dir).join("alerts.png")).unwrap();
}

#[test]
fn the_quick_menu_has_the_power_actions() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let menu = |app: &App| view::menu(&Cx::new(app, 0, &ink), &Menu::Windows);
    let power = |app: &App| {
        let all = [Sys::Sleep, Sys::Hibernate, Sys::SignOut, Sys::Restart, Sys::ShutDown];
        found(&menu(app)).into_iter().filter_map(|a| if let Action::Sys(s) = a { Some(s) } else { None }).filter(|s| all.contains(s)).collect::<Vec<_>>()
    };
    assert_eq!(power(&app), [Sys::Sleep, Sys::SignOut, Sys::Restart, Sys::ShutDown], "no Hibernate when Windows has it off");
    app.can_hibernate = true;
    assert_eq!(power(&app), [Sys::Sleep, Sys::Hibernate, Sys::SignOut, Sys::Restart, Sys::ShutDown]);
    let calm = menu(&app);
    app.on(1, Msg::Do(0, Action::Open(Place::Menu(Menu::Windows))));
    app.on(2, Msg::Do(0, Action::Sys(Sys::ShutDown)));
    let asked = menu(&app);
    let size = |n: &Node<Action>| layout(&ink, n, 600.0, 900.0).rect.h;
    assert_eq!(size(&calm), size(&asked), "nothing moves under the pointer");
    assert_eq!(power(&app).len(), 5);
    let Some(dir) = std::env::var_os("PILUNE_OUT") else { return };
    let n = row([calm, asked]).gap(24.0).pad(20.0, 20.0, 20.0, 20.0).bg(pilune_core::color::Color::rgb(0x35506e));
    let l = layout(&ink, &n, 900.0, 900.0);
    save_png(&paint(&ink, &n, &l, 1.5), &std::path::Path::new(&dir).join("quick-menu.png")).unwrap();
}

#[test]
fn picture_of_the_notices() {
    let Some(dir) = std::env::var_os("PILUNE_OUT") else { return };
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.config.pill.notice_icon = true;
    let mut lines = vec![row([view::cluster(&Cx::new(&app, 0, &ink), Cluster::Status)]), row([view::card(&Cx::new(&app, 0, &ink), &Card::Notices)])];
    app.on(1, Msg::Do(0, Action::NoticesRead));
    lines.push(row([view::cluster(&Cx::new(&app, 0, &ink), Cluster::Status)]));
    let n = col(lines).gap(14.0).pad(20.0, 20.0, 20.0, 20.0).bg(pilune_core::color::Color::rgb(0x35506e));
    let l = layout(&ink, &n, 700.0, 900.0);
    save_png(&paint(&ink, &n, &l, 2.0), &std::path::Path::new(&dir).join("notices.png")).unwrap();
}

#[test]
fn picture() {
    let Some(dir) = std::env::var_os("PILUNE_OUT") else { return };
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.config.bar.radius = 12;
    let mut lines = vec![];
    for step in [6, 2, 1, 0] {
        let cx = Cx { apps_cap: Some(step), ..Cx::new(&app, 0, &ink) };
        lines.push(row([view::cluster(&cx, Cluster::Apps)]));
    }
    let cx = Cx::new(&app, 0, &ink);
    lines.push(row([Cluster::Machine, Cluster::Status].map(|c| view::cluster(&cx, c))).gap(6.0));
    for radius in [25, 12, 5] {
        app.config.bar.radius = radius;
        let cx = Cx { apps_cap: Some(2), ..Cx::new(&app, 0, &ink) };
        lines.push(row([view::cluster(&cx, Cluster::Apps), view::pill(&cx)]).gap(14.0));
    }
    let n = col(lines).gap(16.0).pad(20.0, 20.0, 20.0, 20.0).bg(pilune_core::color::Color::rgb(0x35506e));
    let l = layout(&ink, &n, 1100.0, 600.0);
    save_png(&paint(&ink, &n, &l, 2.0), &std::path::Path::new(&dir).join("workspaces.png")).unwrap();
}

#[test]
fn the_frame_has_colors_to_pick_and_a_width() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.on(1, Msg::Do(0, Action::Settings(Do::Open(Tab::Desks))));
    let page = |app: &App| view::settings::settings(&Cx::new(app, 0, &ink), app.settings.as_ref().unwrap());
    let red = Action::Settings(Do::Put("tiling".into(), "border".into(), Value::Text("#f54927".into())));
    assert!(!found(&page(&app)).contains(&red), "Pilune draws frames only when it tiles");
    app.config.tiling.enabled = true;
    let actions = found(&page(&app));
    assert!(actions.contains(&red) && !actions.contains(&Action::Settings(Do::FinishSize)), "no width without a color");
    app.config.tiling.border = "#f54927".into();
    app.config.tiling.border_other = "#a1a1a1".into();
    assert!(found(&page(&app)).contains(&Action::Settings(Do::FinishSize)));
    assert!(app.on(2, Msg::Do(0, Action::Settings(Do::BorderWidth(7)))).iter().all(|e| !matches!(e, Effect::EditConfig(_))));
    let fx = app.on(3, Msg::Do(0, Action::Settings(Do::FinishSize)));
    assert_eq!(saved(&fx).tiling.border_width, 7);
    assert_eq!(app.config.tiling.border_width, 3, "the new file changes it, so that the windows get the new width");
    let Some(dir) = std::env::var_os("PILUNE_OUT") else { return };
    let n = page(&app);
    let l = layout(&ink, &n, view::settings::SIZE.0, view::settings::SIZE.1);
    save_png(&paint(&ink, &n, &l, 1.5), &std::path::Path::new(&dir).join("workspaces.png")).unwrap();
}

#[test]
fn a_widget_on_the_bar_opens_its_own_settings() {
    use pilune_core::settings::STATUS_ID;
    use pilune_core::widget;
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.config.bar.left = widget::ALL.iter().map(|w| w.id.to_string()).collect();
    app.config.bar.right.clear();
    app.on(1, Msg::Do(0, Action::Settings(Do::Widgets)));
    let page = |app: &App| view::settings::settings(&Cx::new(app, 0, &ink), app.settings.as_ref().unwrap());
    let gallery = Action::Settings(Do::Pick(None));
    assert!(!found(&page(&app)).contains(&gallery), "the gallery itself is open");
    let dir = std::env::var_os("PILUNE_OUT");
    for id in widget::ALL.iter().map(|w| w.id).chain([STATUS_ID]) {
        app.on(2, Msg::Do(0, Action::Settings(Do::Pick(Some(id)))));
        let n = page(&app);
        assert!(found(&n).contains(&gallery), "{id} has a way back");
        let l = layout(&ink, &n, view::settings::SIZE.0, view::settings::SIZE.1);
        assert_eq!((l.rect.w, l.rect.h), view::settings::SIZE, "{id}");
        if let Some(dir) = &dir {
            save_png(&paint(&ink, &n, &l, 1.0), &std::path::Path::new(dir).join(format!("widget-{id}.png"))).unwrap();
        }
    }
    let seconds = Action::Settings(Do::Put("clock".into(), "seconds".into(), Value::Bool(!app.config.clock.seconds)));
    assert!(found(&page(&app)).contains(&seconds), "the clock is set up at the clock");
    app.on(3, Msg::Do(0, gallery.clone()));
    assert!(!found(&page(&app)).contains(&seconds));
}

#[test]
fn a_side_bar_stacks_the_workspaces() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.workspaces.iter_mut().flatten().for_each(|w| w.axis = Some(pilune_core::tiling::Axis::Row));
    for own in [false, true] {
        if own {
            // Next to the app icons, as a widget of its own.
            app.config.bar.left = vec!["workspaces".into()];
            app.config.bar.right = vec!["apps".into()];
        }
        let c = if own { Cluster::Workspaces } else { Cluster::Apps };
        for (edge, height) in [(Edge::Left, 1080), (Edge::Right, 1080), (Edge::Left, 600)] {
            app.config.bar.position = edge;
            app.monitors[0].rect.h = height;
            let cx = Cx::new(&app, 0, &ink);
            let (frames, places) = pilune::frames::bar(&cx, cx.screen_w());
            let rect = places.iter().find(|p| p.0 == c).expect("on the bar").1;
            assert!(rect.w <= cx.thickness() && rect.y >= 0.0 && rect.y + rect.h <= cx.screen_h(), "{rect:?}");
            assert!(places.windows(2).all(|p| p[0].1.y + p[0].1.h <= p[1].1.y), "{places:?}");
            let frame = frames.iter().find(|f| f.rect == rect && !found(&f.content).is_empty()).unwrap();
            let on = found(&frame.content);
            let shown = on.iter().filter(|a| matches!(a, Action::Workspace(_))).count();
            assert!(shown == 6 || height == 600 && shown >= 1, "{shown} workspaces");
            assert_eq!(on.contains(&Action::StartButton), !own);
            let laid = layout(&ink, &frame.content, rect.w, rect.h);
            assert!(laid.rect.w <= rect.w + 0.01 && laid.rect.h <= rect.h + 0.01, "{:?} in {rect:?}", laid.rect);
        }
    }
}
