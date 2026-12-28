//! GlazeWM workspaces in place of the app icons on the bar.

use pilune::view::{self, Cluster, Cx};
use pilune_core::app::App;
use pilune_core::config::{Edge, Edit, Value};
use pilune_core::data::{WindowApp, Workspace};
use pilune_core::msg::{Action, Card, Effect, Msg, Place};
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
        list.push(Workspace { label: name.clone(), name, focused: i == 4, shown: i == 4, windows });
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
    assert!(fx.contains(&Effect::EditConfig(Edit::Put("bar".into(), "radius".into(), Value::Int(5)))));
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
    app.config.bar.left = vec!["apps".into()];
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
    app.config.bar.left = vec!["apps".into()];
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
    assert!(fx.contains(&Effect::EditConfig(Edit::Put("bar".into(), "side_gap".into(), Value::Int(9)))));
}

fn kids(n: &Node<Action>) -> &[Node<Action>] {
    if let Kind::Row(k) | Kind::Col(k) | Kind::Stack(k) = &n.kind { k } else { &[] }
}

fn has(n: &Node<Action>, key: Key) -> bool {
    n.key == Some(key) || kids(n).iter().any(|c| has(c, key))
}

/// The smallest part of the open settings page that holds both keys. The page itself scrolls.
fn page_group(ink: &Ink, app: &App, a: &str, b: &str) -> Node<Action> {
    let page = view::settings::settings(&Cx::new(app, 0, ink), app.settings.as_ref().unwrap());
    let both = |n: &Node<Action>| has(n, Key::of(a)) && has(n, Key::at(b, true));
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
    let ends = [Key::of("bar-side"), Key::at("bar-style", true), Key::at("bar-size", true)].map(|k| right(&group, &l, k).unwrap());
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
    app.on(1, Msg::Do(0, Action::Settings(Do::Open(Tab::Apps))));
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
