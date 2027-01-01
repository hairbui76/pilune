//! So ảnh Start với mockup, và các trường hợp nhiều app, màn thấp, thiếu dữ liệu.

use pilune::frames;
use pilune::view::{self, Cx};
use pilune_core::app::App;
use pilune_core::data::{Installed, MonitorInfo, Rect};
use pilune_core::msg::{Action, Menu, Msg, Nav, Sys};
use pilune_core::sample;
use pilune_core::search::Found;
use pilune_core::start::View;
use pilune_ui::layer::LayerOp;
use pilune_ui::node::{Gesture, Key, Kind, Node};
use pilune_ui::{Diff, Ink, Laid, RectF, changes, compare_with, layout, paint, sample_pic, save_png};

fn app(ink: &Ink) -> App {
    sample::start(&|name| sample_pic(ink, name))
}

fn act(app: &mut App, action: Action) {
    app.on(0, Msg::Do(0, action));
}

fn view(ink: &Ink, app: &App) -> (Node<Action>, Laid) {
    let cx = Cx::new(app, 0, ink);
    let node = view::start(&cx);
    let laid = layout(ink, &node, view::start_width(&cx), f32::INFINITY);
    (node, laid)
}

fn walk<'a>(n: &'a Node<Action>, l: &Laid, out: &mut Vec<(&'a Node<Action>, RectF)>) {
    out.push((n, l.rect));
    if let Kind::Row(k) | Kind::Col(k) | Kind::Stack(k) = &n.kind {
        for (n, l) in k.iter().zip(&l.kids) {
            walk(n, l, out);
        }
    }
}

fn all<'a>(n: &'a Node<Action>, l: &Laid) -> Vec<(&'a Node<Action>, RectF)> {
    let mut out = vec![];
    walk(n, l, &mut out);
    out
}

fn words(n: &Node<Action>, l: &Laid) -> String {
    let text = |(n, _): &(&Node<Action>, RectF)| if let Kind::Text(s, _) = &n.kind { Some(s.clone()) } else { None };
    all(n, l).iter().filter_map(text).collect::<Vec<_>>().join("|")
}

#[test]
fn start_text_buttons_leave_room_for_hover() {
    let ink = Ink::new().unwrap();
    for (w, h) in [(520., 450.), (900., 700.)] {
        let mut app = app(&ink);
        app.start.custom = Some((w, h));
        let (node, laid) = view(&ink, &app);
        let nodes = all(&node, &laid);
        let (all_apps, plate) = nodes.iter().find(|(n, _)| n.key == Some(Key::of("start-all"))).unwrap();
        let (account, _) = nodes.iter().find(|(n, _)| n.on.iter().any(|(_, a)|
            matches!(a, Action::Settings(pilune_core::settings::Do::Open(_))))).unwrap();
        assert!(all_apps.pad[0] >= 6. && account.pad[2] >= 6.);
        assert_eq!(all_apps.pad[0], all_apps.pad[2]);
        assert!(all_apps.radius >= 7.);
        if let Some((_, clip)) = nodes.iter().find(|(n, _)| n.key == Some(Key::of("start-home-scroll"))) {
            assert!(plate.y >= clip.y, "the scroll viewport clips the top corners");
        }
        app.start.view = View::All;
        let (node, laid) = view(&ink, &app);
        let nodes = all(&node, &laid);
        let (back, rect) = nodes.iter().find(|(n, _)| n.on.contains(&(Gesture::Click, Action::Back))).unwrap();
        assert!(back.radius > 0. && rect.w == rect.h && rect.w >= 22.);
    }
}

#[test]
#[ignore = "Process-wide language selection and off-screen Start portraits"]
fn render_start_portraits() {
    use pilune_core::{config::UiSize, settings::{Settings, Tab}, start::{ACCOUNT_MENU, Picture}};
    fn highlight(node: &mut Node<Action>) {
        if node.key == Some(Key::of("start-all")) || node.key == Some(Key::at("start-app", ACCOUNT_MENU)) {
            node.fill = Some(pilune_ui::node::Fill::Color(node.hover.unwrap()));
        }
        if let Kind::Row(kids) | Kind::Col(kids) | Kind::Stack(kids) = &mut node.kind {
            kids.iter_mut().for_each(highlight);
        }
    }
    let ink = Ink::new().unwrap();
    let dir = std::path::PathBuf::from(std::env::var_os("PILUNE_OUT").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    for lang in ["vi", "en"] {
        pilune_core::lang::set_english(lang == "en");
        for (size, w, h) in [(UiSize::Small, 520., 450.), (UiSize::Large, 900., 700.)] {
            let mut a = app(&ink);
            a.config.appearance.size = size;
            a.start.custom = Some((w, h));
            a.start.picture = Some(sample_pic(&ink, "cover"));
            a.start.picture_source = Picture::Custom;
            let (mut node, laid) = view(&ink, &a);
            let cx = Cx::new(&a, 0, &ink);
            node.fill = Some(frames::pill(&cx, 1920.)[0].fill.clone());
            highlight(&mut node);
            save_png(&paint(&ink, &node, &laid, 1.), &dir.join(format!("start-{lang}-{w}.png"))).unwrap();
            if size == UiSize::Large {
                let settings = Settings { tab: Tab::Start, ..Default::default() };
                let frame = frames::settings(&cx, &settings);
                let n = frame.content.fill(frame.fill);
                let l = layout(&ink, &n, view::settings::SIZE.0, view::settings::SIZE.1);
                assert_eq!(all(&n, &l).iter().filter(|(n, _)| n.on.iter().any(|(_, a)|
                    matches!(a, Action::StartPicture(_)))).count(), 3);
                save_png(&paint(&ink, &n, &l, 1.), &dir.join(format!("settings-{lang}.png"))).unwrap();
                a.start.view = View::All;
                let (mut node, laid) = view(&ink, &a);
                node.fill = Some(frames::pill(&Cx::new(&a, 0, &ink), 1920.)[0].fill.clone());
                save_png(&paint(&ink, &node, &laid, 1.), &dir.join(format!("all-{lang}.png"))).unwrap();
            }
        }
    }
}

#[test]
fn start_picture_menu_offers_all_sources_and_keeps_the_page_open() {
    use pilune_core::{msg::{Effect, Event}, start::{ACCOUNT_MENU, Picture}};
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let (node, laid) = view(&ink, &app);
    let open = Action::StartMenu(Some(ACCOUNT_MENU.into()));
    assert!(all(&node, &laid).iter().any(|(n, _)| n.on.contains(&(Gesture::Right, open.clone()))));
    act(&mut app, open);
    let menu = view::menu(&Cx::new(&app, 0, &ink), &Menu::StartApp(ACCOUNT_MENU.into()));
    let laid = layout(&ink, &menu, 440., f32::INFINITY);
    for source in [Picture::Custom, Picture::Windows, Picture::Initials] {
        let action = Action::StartPicture(source);
        assert!(all(&menu, &laid).iter().any(|(n, _)| n.on.contains(&(Gesture::Click, action.clone()))));
        let fx = app.on(0, Msg::Do(0, action));
        assert!(fx.contains(&Effect::StartPicture(source)));
        assert!(app.start.menu.is_none());
    }
    let photo = sample_pic(&ink, "cover");
    app.on(0, Msg::Event(Event::StartPicture(Picture::Custom, Some(photo.clone()))));
    assert_eq!(app.start.picture.as_ref(), Some(&photo));
    let settings = pilune_core::settings::Settings { tab: pilune_core::settings::Tab::Start, ..Default::default() };
    let frame = frames::settings(&Cx::new(&app, 0, &ink), &settings);
    let n = frame.content;
    let l = layout(&ink, &n, view::settings::SIZE.0, view::settings::SIZE.1);
    let nodes = all(&n, &l);
    let (face, rect) = nodes.iter().find(|(n, _)| matches!(&n.kind, Kind::Pic(p) if p == &photo)).unwrap();
    assert_eq!(rect.w, rect.h);
    assert_eq!(face.radius, rect.w / 2.);
    assert!(nodes.iter().filter(|(n, _)| n.on.iter().any(|(_, a)| matches!(a, Action::StartPicture(_))))
        .all(|(_, button)| button.x > rect.x + rect.w));
    app.on(0, Msg::Event(Event::StartPicture(Picture::Initials, None)));
    assert!(app.start.picture.is_none());
}

#[test]
fn footer_tooltips_keep_system_actions() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    for pending in [None, Some(Sys::Restart), Some(Sys::ShutDown)] {
        app.start.confirm = pending;
        let (node, laid) = view(&ink, &app);
        let nodes = all(&node, &laid);
        for (what, label) in [
            (Sys::Settings, "Cài đặt"), (Sys::Lock, "Khóa"), (Sys::Sleep, "Ngủ"),
            (Sys::Restart, "Khởi động lại"), (Sys::ShutDown, "Tắt máy"),
        ] {
            let (n, _) = nodes.iter().find(|(n, _)| n.on.contains(&(Gesture::Click, Action::Sys(what)))).unwrap();
            let expected = if pending == Some(what) { format!("{label}?") } else { label.to_owned() };
            assert!(n.tip, "{what:?}");
            assert_eq!(n.label.as_ref(), Some(&expected));
        }
    }
}

#[test]
fn pages_match_the_mockup() {
    let ink = Ink::new().unwrap();
    let mut bad = vec![];
    for (name, action) in [
        ("start-home", None),
        ("start-all", Some(Action::StartGo(View::All))),
        ("start-app", Some(Action::StartType("vsc".into()))),
        ("start-project", Some(Action::StartType("api".into()))),
        ("start-math", Some(Action::StartType("18% của 240".into()))),
        ("start-timer", Some(Action::StartType("hẹn giờ 10".into()))),
        ("start-empty", Some(Action::StartType("zzzz".into()))),
    ] {
        let mut app = app(&ink);
        if let Some(a) = action {
            act(&mut app, a);
        }
        let (mut node, laid) = view(&ink, &app);
        // Nền và góc bo do khung của pill đặt.
        let frame = &frames::pill(&Cx::new(&app, 0, &ink), 1920.0)[0];
        (node.fill, node.radius) = (Some(frame.fill.clone()), frame.radius[0]);
        let result = compare_with(name, &paint(&ink, &node, &laid, 1.0), Diff { mean: 7.5, edge: 1.0 });
        println!("{name}: {:.2}x{:.2} {result:?} {}", laid.rect.w, laid.rect.h, words(&node, &laid));
        if let Err(e) = result {
            bad.push(format!("{name}: {e}"));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn start_fits_a_small_screen() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.monitors = vec![MonitorInfo { rect: Rect { x: 0, y: 0, w: 1366, h: 706 }, scale: 1.0, hz: 60 }];
    let s = &mut app.start;
    s.room = 706.0;
    s.apps = (0..300)
        .map(|i| Installed {
            id: format!("a{i}"),
            name: format!("{}{i} {}", (b'A' + (i / 12) as u8) as char, "tên rất dài 🚀".repeat(16)),
            exe: String::new(),
            since: None,
            loose: false,
        })
        .collect();
    s.repos[0].name = "r".repeat(200);
    s.recent[0].name = "Đồ án 🚀 ".repeat(25);
    for pins in [12, 60] {
        app.start.pinned = (0..pins).map(|i| format!("a{i}")).collect();
        for page in [Action::StartGo(View::Home), Action::StartGo(View::All), Action::StartType("tên".into())] {
            act(&mut app, page.clone());
            let (node, laid) = view(&ink, &app);
            let want_w = view::start_width(&Cx::new(&app, 0, &ink));
            assert!(laid.rect.h <= 706.0 - 24.0, "{pins} app ghim, {page:?}: cao {}", laid.rect.h);
            assert!((laid.rect.w - want_w).abs() < 0.1);
            for (n, r) in all(&node, &laid) {
                assert!(r.x >= -0.1 && r.x + r.w <= want_w + 0.1, "{page:?}: {:?} tràn {r:?}", n.label);
            }
        }
    }
}

#[test]
fn sections_without_data_disappear() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let (node, laid) = view(&ink, &app);
    let text = words(&node, &laid);
    assert!(text.contains("|Dự án|") && text.contains("|Mở gần đây|"), "{text}");
    app.start.repos.clear();
    app.start.recent.clear();
    let (node, laid) = view(&ink, &app);
    let text = words(&node, &laid);
    assert!(!text.contains("Dự án") && !text.contains("Mở gần đây"), "{text}");
}

#[test]
fn every_target_is_at_least_28_px_and_named() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    // Đủ 28 nhóm chữ cái là trường hợp cột chữ chật nhất.
    for (page, picked) in [
        (Action::StartGo(View::Home), 13),
        (Action::StartGo(View::All), 3),
        (Action::StartType("tem".into()), 0),
        (Action::Sys(Sys::ShutDown), 0),
    ] {
        act(&mut app, page.clone());
        act(&mut app, Action::StartPick(Some(picked)));
        let (node, laid) = view(&ink, &app);
        for (n, r) in all(&node, &laid) {
            if n.on.is_empty() && n.drag.is_none() {
                continue;
            }
            let name = n.label.clone().unwrap_or_default();
            assert!(!name.is_empty(), "{page:?}: có nút không tên");
            // Cột chữ cái là lối tắt, danh sách vẫn cuộn được, nên hẹp hơn như mockup.
            if !name.starts_with("Tới chữ") {
                assert!(r.w >= 28.0 && r.h >= 27.99, "{page:?}: '{name}' chỉ {}x{}", r.w, r.h);
            }
        }
    }
}

#[test]
fn search_height_stays_stable_between_app_and_web() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    act(&mut app, Action::StartType("vsc".into()));
    assert!(matches!(app.start.found.as_slice(), [Found::App(_), Found::Web(_)]));
    let height = view(&ink, &app).1.rect.h;
    for (nav, index) in [(Nav::Down, 1), (Nav::Up, 0)] {
        act(&mut app, Action::StartNav(nav));
        assert_eq!(app.start.picked, Some(index));
        assert_eq!(view(&ink, &app).1.rect.h, height);
    }
}

#[test]
fn picked_row_is_highlighted() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    act(&mut app, Action::StartType("t".into()));
    let (before_node, before_laid) = view(&ink, &app);
    act(&mut app, Action::StartNav(Nav::Down));
    let (node, laid) = view(&ink, &app);
    let nodes = all(&node, &laid);
    let mark = nodes.iter().find(|(n, _)| n.key == Some(Key::of("start-picked"))).unwrap().1;
    let rows: Vec<_> = nodes.iter().filter(|(n, _)| n.on.iter().any(|(_, a)| matches!(a, Action::StartRun(_)))).collect();
    assert!(rows.len() >= 2);
    assert_eq!((mark.x, mark.y, mark.h), (rows[1].1.x, rows[1].1.y, rows[1].1.h));
    // Đổi dòng đang chọn thì chỉ khung chi tiết vẽ lại; danh sách kết quả và gợi ý phím giữ nguyên.
    let ops = changes(&ink, &before_node, &node, before_laid.rect.w, before_laid.rect.h.max(laid.rect.h));
    let repainted = |k: Key| ops.iter().any(|op| matches!(op, LayerOp::Repaint { key, .. } if *key == k));
    assert!(repainted(Key::of("start-detail")), "khung chi tiết phải vẽ lại khi đổi dòng: {ops:?}");
    assert!(!repainted(Key::of("start-list")), "danh sách kết quả không được vẽ lại khi đổi dòng: {ops:?}");
    assert!(!repainted(Key::of("start-hint")), "dòng gợi ý phím không được vẽ lại khi đổi dòng: {ops:?}");
}

#[test]
fn shut_down_asks_first() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let (node, laid) = view(&ink, &app);
    assert!(!words(&node, &laid).contains("Tắt máy?"));
    act(&mut app, Action::Sys(Sys::ShutDown));
    let (node, laid) = view(&ink, &app);
    assert!(words(&node, &laid).contains("Tắt máy?"));
}

#[test]
fn first_context_menu_opens_from_its_anchor() {
    use pilune_core::msg::Place;
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let anchor = RectF { x: 425., y: 36., w: 36., h: 36. };
    let id = app.start.pinned[0].clone();
    for reduced in [false, true] {
        app.reduced_motion = reduced;
        let cx = Cx::new(&app, 0, &ink);
        for menu in [Menu::StartApp(id.clone()), Menu::App(id.clone()), Menu::Tray(4), Menu::Pill] {
            let frame = frames::pop(&cx, &Place::Menu(menu), 1280., anchor).unwrap();
            assert_eq!(frame.from, (!reduced).then_some(anchor));
            assert_eq!(frame.into, None);
        }
    }
}

#[test]
fn both_menus_have_named_items_that_fit() {
    let ink = Ink::new().unwrap();
    let app = app(&ink);
    let pinned = app.start.pinned[0].clone();
    for menu in [Menu::Windows, Menu::Pill, Menu::StartApp(pinned), Menu::StartApp("t-v".into())] {
        let node = view::menu(&Cx::new(&app, 0, &ink), &menu);
        let laid = layout(&ink, &node, 440.0, f32::INFINITY);
        let items: Vec<_> = all(&node, &laid).into_iter().filter(|(n, _)| n.on.iter().any(|(g, _)| *g == Gesture::Click)).collect();
        if menu == Menu::Pill {
            assert!(items.iter().any(|(n, _)| n.on.contains(&(Gesture::Click, Action::HidePill))));
        }
        assert!(items.len() >= 6, "{menu:?}");
        assert!(items.iter().all(|(n, r)| n.label.is_some() && r.h >= 28.0));
        println!("{menu:?} {}", words(&node, &laid));
    }
}

#[test]
fn start_conversion_and_power_rows() {
    let ink = Ink::new().unwrap();
    let mut a = app(&ink);
    let save = |name: &str, n: &Node<Action>, l: &Laid| {
        if let Some(dir) = std::env::var_os("PILUNE_OUT") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            save_png(&paint(&ink, n, l, 1.), &dir.join(format!("{name}.png"))).unwrap();
        }
    };
    for (query, expected, name) in [
        ("5 km in miles", "3,1069 mi", "units"),
        ("tắt máy lúc 23:30", "23:30:00", "power"),
        ("huỷ tắt máy", "Huỷ · Tắt máy", "cancel"),
    ] {
        act(&mut a, Action::StartType(query.into()));
        let (mut node, laid) = view(&ink, &a);
        let text = words(&node, &laid);
        assert!(text.contains(expected), "{text}");
        let frame = &frames::pill(&Cx::new(&a, 0, &ink), 1920.)[0];
        (node.fill, node.radius) = (Some(frame.fill.clone()), frame.radius[0]);
        save(name, &node, &laid);
        if name == "power" {
            act(&mut a, Action::StartRun(0));
            a.on(564 * 60_000, Msg::Event(pilune_core::msg::Event::Wake));
            let pill = view::pill_body(&Cx::new(&a, 0, &ink));
            let bounds = layout(&ink, &pill, 288., 48.);
            assert!(words(&pill, &bounds).contains("Huỷ"));
            save("warning", &pill, &bounds);
            act(&mut a, Action::StartButton);
        }
    }
}

#[test]
fn start_control_row_shows_target_and_current_state() {
    let ink = Ink::new().unwrap();
    let mut a = app(&ink);
    a.control.radios.wifi = Some(true);
    act(&mut a, Action::StartType("wifi off".into()));
    let (node, laid) = view(&ink, &a);
    let w = words(&node, &laid);
    assert!(w.contains("Tắt Wi-Fi") && w.contains("Đang bật") && w.contains("Áp dụng"), "{w}");
}

#[test]
fn start_event_and_todo_rows_render_cleanly() {
    let ink = Ink::new().unwrap();
    let save = |name: &str, app: &App, node: &Node<Action>, laid: &Laid| {
        if let Ok(dir) = std::env::var("PILUNE_OUT") {
            let dir = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(dir);
            let mut n = node.clone();
            let frame = &frames::pill(&Cx::new(app, 0, &ink), 1920.0)[0];
            (n.fill, n.radius) = (Some(frame.fill.clone()), frame.radius[0]);
            save_png(&paint(&ink, &n, laid, 1.0), &dir.join(format!("{name}.png"))).unwrap();
        }
    };

    // 24/12/2026 là thứ 5 -> "họp nhóm t6 14h" là Thứ 6, 25/12 lúc 14:00; "họp đầu năm 1/1 14h" là Thứ 6, 1/1 lúc 14:00.
    let mut a = app(&ink);
    act(&mut a, Action::StartType("họp đầu năm 1/1 14h".into()));
    let (node, laid) = view(&ink, &a);
    let w = words(&node, &laid);
    assert!(w.contains("họp đầu năm") && w.contains("Thứ 6, 1/1 lúc 14:00") && w.contains("Thêm"), "{w}");
    save("start-su-kien", &a, &node, &laid);

    let mut b = app(&ink);
    act(&mut b, Action::StartType("việc mua sữa".into()));
    let (node_b, laid_b) = view(&ink, &b);
    let wb = words(&node_b, &laid_b);
    assert!(wb.contains("mua sữa") && wb.contains("Việc cần làm") && wb.contains("Thêm"), "{wb}");
    save("start-tasks", &b, &node_b, &laid_b);
}

#[test]
fn dot6_search_mixed_detail_and_pinned_only_render_cleanly() {
    let ink = Ink::new().unwrap();
    let save = |name: &str, app: &App, node: &Node<Action>, laid: &Laid| {
        if let Ok(dir) = std::env::var("PILUNE_OUT") {
            let dir = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(dir);
            let mut n = node.clone();
            let frame = &frames::pill(&Cx::new(app, 0, &ink), 1920.0)[0];
            (n.fill, n.radius) = (Some(frame.fill.clone()), frame.radius[0]);
            save_png(&paint(&ink, &n, laid, 1.0), &dir.join(format!("{name}.png"))).unwrap();
        }
    };

    // 1. Trang tìm có app, game Steam và trang cài đặt Windows.
    let mut mixed = app(&ink);
    mixed.start.apps.push(Installed {
        id: "steam:1145360".into(),
        name: "Display Hades".into(),
        exe: String::new(),
        since: None,
        loose: false,
    });
    mixed.start.apps.push(Installed {
        id: "app-display-cal".into(),
        name: "DisplayCal".into(),
        exe: String::new(),
        since: None,
        loose: false,
    });
    mixed.start.icons.insert("steam:1145360".into(), sample_pic(&ink, "t-steam"));
    mixed.start.icons.insert("app-display-cal".into(), sample_pic(&ink, "k-image"));
    mixed.start.icons.insert(pilune_core::windows_pages::SETTINGS_ICON_KEY.into(), sample_pic(&ink, "k-settings"));
    act(&mut mixed, Action::StartType("display".into()));
    let (node, laid) = view(&ink, &mixed);
    let w = words(&node, &laid);
    assert!(w.contains("DisplayCal") && w.contains("Display Hades") && w.contains("Trò chơi Steam") && w.contains("Màn hình"), "{w}");
    assert!((laid.rect.w - view::START_SEARCH_W).abs() < 0.1);
    save("dot6-mixed-search", &mixed, &node, &laid);

    // 2. Khung chi tiết của app (đủ việc làm được và phím Ctrl ⇧ ↵).
    let mut app_det = app(&ink);
    act(&mut app_det, Action::StartType("vsc".into()));
    let (node, laid) = view(&ink, &app_det);
    let w = words(&node, &laid);
    for must in ["Visual Studio Code", "Ứng dụng", "Mở", "Quyền quản trị", "Ctrl ⇧", "Vị trí file", "Bỏ ghim Start", "Ghim lên thanh", "Ẩn khỏi Start", "Gỡ cài đặt"] {
        assert!(w.contains(must), "thiếu `{must}` trong khung chi tiết app: {w}");
    }
    save("dot6-detail-app", &app_det, &node, &laid);

    // 3. Khung chi tiết của dự án (nhánh git và các cách mở kèm phím).
    let mut repo_det = app(&ink);
    act(&mut repo_det, Action::StartType("api".into()));
    let (node, laid) = view(&ink, &repo_det);
    let w = words(&node, &laid);
    for must in ["api-server", "Dự án", "feat/login, 2 commit chưa đẩy", "Mở trong T3 Code", "Mở bằng VS Code", "Ctrl", "Mở Terminal", "⇧"] {
        assert!(w.contains(must), "thiếu `{must}` trong khung chi tiết dự án: {w}");
    }
    save("dot6-detail-project", &repo_det, &node, &laid);

    // 4. Trang chính chỉ có app ghim (`pinned_only = true`).
    let mut pinned = app(&ink);
    pinned.config.start.pinned_only = true;
    pinned.start.pinned_only = true;
    let (node, laid) = view(&ink, &pinned);
    let w = words(&node, &laid);
    assert!(w.contains("Đã ghim") && !w.contains("Dự án") && !w.contains("Mở gần đây"), "{w}");
    assert!((laid.rect.w - view::START_W).abs() < 0.1);
    save("dot6-pinned-only", &pinned, &node, &laid);

    // 5. Trang chính bình thường (tham khảo cỡ chữ và lề).
    let normal = app(&ink);
    let (node, laid) = view(&ink, &normal);
    save("dot6-home-reference", &normal, &node, &laid);

    // 6. Trang Start trong Cài đặt có app ẩn và nút Hiện lại.
    let mut with_hidden = app(&ink);
    with_hidden.config.start.hidden = vec!["i-app-discord".into(), "i-app-spotify".into()];
    with_hidden.config.start.pinned_only = true;
    let s = pilune_core::settings::Settings { tab: pilune_core::settings::Tab::Start, advanced: true, ..Default::default() };
    let sf = frames::settings(&Cx::new(&with_hidden, 0, &ink), &s);
    let snode = sf.content.fill(sf.fill);
    let slaid = layout(&ink, &snode, view::settings::SIZE.0, view::settings::SIZE.1);
    let sw = words(&snode, &slaid);
    for must in ["Chỉ hiện ứng dụng đã ghim trên Start", "Ứng dụng đã ẩn khỏi Start", "Discord", "Spotify", "Hiện lại"] {
        assert!(sw.contains(must), "thiếu `{must}` trong Cài đặt Start: {sw}");
    }
    if let Ok(dir) = std::env::var("PILUNE_OUT") {
        save_png(&paint(&ink, &snode, &slaid, 1.0), &std::path::Path::new(&dir).join("dot6-settings-start.png")).unwrap();
    }
}

#[test]
fn folder_icon_groups_while_tile_edge_reorders() {
    use pilune_core::start::Folder;
    use pilune_ui::hit;
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.config.start.pinned = Some(app.start.pinned.clone());
    let (node, laid) = view(&ink, &app);
    let tree = hit::build(&node, &laid, (0., 0.), &Default::default());
    use pilune_core::msg::Sorted;
    let source = tree.targets.iter().filter_map(|t| t.sort.as_ref()).find(|s| s.id == 0).unwrap();
    assert!(source.nest);
    let event = |step| Msg::Do(0, source.make.unwrap()(source.id, step));
    app.on(1, event(Sorted::Start));
    app.on(2, event(Sorted::Near(1, true)));
    assert_eq!(app.start.pin_target(300), Some((0, 1, false)));
    app.on(301, event(Sorted::Over(1)));
    assert_eq!(app.start.pin_target(302), Some((0, 1, false)));
    assert_eq!(app.start.pin_target(521), Some((0, 1, true)));
    app.on(522, event(Sorted::Drop));
    let (n, l) = view(&ink, &app);
    assert!(all(&n, &l).iter().any(|(n, _)| n.label.as_ref().is_some_and(|v| v.contains('2'))
        && n.on.contains(&(Gesture::Click, Action::StartFolder(Folder::Open(0))))));
    act(&mut app, Action::StartFolder(Folder::Open(0)));
    let (n, l) = view(&ink, &app);
    assert!(n.on.contains(&(Gesture::Click, Action::Back)));
    assert_eq!(all(&n, &l).iter().filter(|(n, _)| n.sort.as_ref().is_some_and(|s| !s.nest)).count(), 2);
}

#[test]
#[ignore = "Render the Start folder matrix with process-wide language selection"]
fn render_start_folders() {
    use pilune_core::{look::{Brightness, Material}, settings::Do, start::Folder};
    let dir = std::path::PathBuf::from(std::env::var_os("PILUNE_OUT").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    let ink = Ink::new().unwrap();
    for lang in ["vi", "en"] {
        pilune_core::lang::set_english(lang == "en");
        for (mode, material) in [(Brightness::Dark, Material::Solid), (Brightness::Light, Material::Solid),
            (Brightness::Dark, Material::LiquidGlass)] {
            for width in [600, 1920] {
                let mut a = app(&ink);
                a.monitors[0].rect.w = width;
                a.monitors[0].scale = 1.;
                a.start.room = if width == 600 { 550. } else { 1080. };
                a.config.start.pinned = Some(a.start.pinned.clone());
                act(&mut a, Action::Settings(Do::SetBrightness(mode)));
                act(&mut a, Action::Settings(Do::SetMaterial(material)));
                for _ in 0..3 { act(&mut a, Action::StartFolder(Folder::Join(1, 0))); }
                act(&mut a, Action::StartFolder(Folder::Open(0)));
                act(&mut a, Action::StartFolder(Folder::Rename));
                let name = if lang == "vi" { "Công việc" } else { "Work" };
                act(&mut a, Action::StartFolder(Folder::Draft(name.into())));
                act(&mut a, Action::StartFolder(Folder::Save));
                for state in ["open", "closed"] {
                    if state == "closed" { act(&mut a, Action::Back); }
                    let cx = Cx::new(&a, 0, &ink);
                    let f = frames::pill(&cx, width as f32).remove(0);
                    let mut node = f.content;
                    node.fill = Some(f.fill);
                    node.radius = f.radius[0];
                    let laid = layout(&ink, &node, f.rect.w, f.rect.h);
                    assert!(words(&node, &laid).contains(name));
                    assert!(laid.rect.w <= width as f32 && laid.rect.h <= a.start.room);
                    let path = dir.join(format!("{lang}-{mode:?}-{material:?}-{width}-{state}.png"));
                    save_png(&paint(&ink, &node, &laid, 1.), &path).unwrap();
                }
            }
        }
    }
}

#[test]
fn white_folder_icons_have_contrast_on_light_surfaces() {
    use pilune_core::{look::Brightness, settings::Do, start::Folder};
    let ink = Ink::new().unwrap();
    let mut a = app(&ink);
    a.config.start.pinned = Some(a.start.pinned.clone());
    act(&mut a, Action::Settings(Do::SetBrightness(Brightness::Light)));
    act(&mut a, Action::StartFolder(Folder::Join(7, 0)));
    for size in [14., 34.] {
        let (n, l) = view(&ink, &a);
        let github = &a.start.icons["m-github"];
        let (icon, _) = all(&n, &l).into_iter().find(|(node, r)| {
            r.w == size && matches!(&node.kind, Kind::Pic(p) if p == github)
        }).unwrap();
        assert!(icon.fill.is_some());
        act(&mut a, Action::StartFolder(Folder::Open(0)));
    }
}

#[test]
fn a_resized_start_fills_its_width_and_keeps_the_footer_clear() {
    let ink = Ink::new().unwrap();
    for (w, h) in [(520., 450.), (646., 420.), (900., 700.)] {
        for page in [View::Home, View::All] {
            let mut app = app(&ink);
            app.start.custom = Some((w, h));
            app.start.view = page;
            let (node, laid) = view(&ink, &app);
            let nodes = all(&node, &laid);
            let find = |key| nodes.iter().find(|(n, _)| n.key == Some(Key::of(key))).map(|(_, r)| *r);
            let foot = find("start-foot").unwrap();
            assert!((foot.y + foot.h - laid.rect.h).abs() < 1., "{w}x{h} {page:?}: footer is not at the bottom of the page");
            if let Some(list) = find(if page == View::All { "start-all-scroll" } else { "start-home-scroll" }) {
                assert!(list.y + list.h <= foot.y + 0.5, "{w}x{h} {page:?}: list covers the footer");
            } else { assert!(h > 450., "a short page scrolls"); }
            if page == View::Home {
                let right = nodes.iter().filter(|(n, _)| n.on.iter().any(|(_, a)| matches!(a, Action::RepoOpen(..))))
                    .map(|(_, r)| r.x + r.w).fold(0., f32::max);
                assert!((right - (laid.rect.w - 20.)).abs() < 5., "{w}: projects end at {right}");
            }
        }
    }
}

#[test]
fn dragging_an_edge_reflows_start_and_saves_only_when_let_go() {
    use pilune_core::msg::Place;
    let ink = Ink::new().unwrap();
    let mut a = app(&ink);
    act(&mut a, Action::Open(Place::Start));
    (a.start.display, a.start.bounds) = ("test".into(), (1900., 1000.));
    act(&mut a, Action::StartSize(900, 600, false));
    assert_eq!(a.start.sizing, Some((900., 600.)));
    assert!(a.saved.start_sizes.is_empty());
    act(&mut a, Action::StartSize(0, 0, false));
    assert_eq!(a.start.sizing, None);
    act(&mut a, Action::StartSize(900, 600, false));
    act(&mut a, Action::StartSize(900, 600, true));
    assert_eq!(a.start.sizing, None);
    assert_eq!(view::start::restored_size(a.saved.start_sizes["test"], a.start.bounds), (900., 600.));
    act(&mut a, Action::StartSize(700, 500, false));
    act(&mut a, Action::Dismiss);
    assert_eq!(a.start.sizing, None, "closing Start forgets an unfinished drag");
}

#[test]
fn scrolling_down_a_short_home_page_leads_to_all_apps() {
    let ink = Ink::new().unwrap();
    let mut a = app(&ink);
    let wheel = |a: &App| {
        let (node, laid) = view(&ink, a);
        all(&node, &laid).iter().find_map(|(n, _)| match n.wheel { Some(pilune_ui::node::Wheel::Plain(f)) => Some(f), _ => None })
    };
    a.start.room = 2000.;
    assert_eq!(wheel(&a).expect("a page that fits")(-1), Action::StartGo(View::All));
    a.start.room = 300.;
    assert!(wheel(&a).is_none(), "a long page scrolls by itself");
}

#[test]
fn saved_start_fits_after_a_display_change() {
    use pilune_core::{app::Open, config::Edge, msg::Place};
    let ink = Ink::new().unwrap();
    for (w, h, scale, edge) in [(1280, 720, 1., Edge::Top), (1280, 720, 2., Edge::Bottom),
        (1024, 768, 1.5, Edge::Left), (1366, 768, 2., Edge::Right)] {
        let mut a = app(&ink);
        a.open = Some(Open { monitor: 0, place: Place::Start, held: true });
        a.start.display = "test".into();
        a.start.bounds = (1900., 1000.);
        act(&mut a, Action::StartSize(1870, 995, true));
        let share = a.saved.start_sizes["test"];
        a.config.bar.position = edge;
        a.monitors[0] = MonitorInfo { rect: Rect { x: 0, y: 0, w, h }, scale, hz: 60 };
        let (sw, sh) = (w as f32 / scale, h as f32 / scale);
        let limits = if edge.vertical() { (sw - 64., sh - 24.) } else { (sw - 24., sh - 64.) };
        a.start.custom = Some(view::start::restored_size(share, limits));
        let frame = frames::pill(&Cx::new(&a, 0, &ink), sw).remove(0);
        let r = frame.rect;
        assert!(r.x >= -0.5 && r.y >= -0.5 && r.x + r.w <= sw + 0.5 && r.y + r.h <= sh + 0.5, "{edge:?} {r:?}");
        let (node, laid) = view(&ink, &a);
        let nodes = all(&node, &laid);
        let rect = |key| nodes.iter().find(|(n, _)| n.key == Some(key)).unwrap().1;
        let foot = rect(Key::of("start-foot"));
        let first = rect(Key::at("start-app", &a.start.pinned[0]));
        assert!(foot.y + foot.h <= r.h + 0.5 && first.y >= 0. && first.y + first.h <= foot.y + 0.5);
    }
}

#[test]
#[ignore = "Export Start power screenshots using PILUNE_OUT and PILUNE_POWER_STAGE"]
fn render_start_power_screenshots() {
    pilune_core::lang::set_english(true);
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.name = "Alex".into();
    app.themes[0].top = pilune_core::color::Color::rgb(0x232428);
    app.themes[0].deep = pilune_core::color::Color::rgb(0x1b1c1f);
    app.themes[0].surface.window_bottom = pilune_core::color::Color::rgb(0x1b1c1f);
    let dir = std::path::PathBuf::from(std::env::var_os("PILUNE_OUT").expect("set PILUNE_OUT"));
    let stage = std::env::var("PILUNE_POWER_STAGE").expect("set PILUNE_POWER_STAGE");
    app.can_hibernate = stage != "disabled";
    let (node, laid) = view(&ink, &app);
    let footer = all(&node, &laid).into_iter().find(|(n,_)| n.key == Some(Key::of("start-foot"))).unwrap().1;
    save_png(&paint(&ink, &node, &laid, 2.0), &dir.join(format!("start-{stage}.png"))).unwrap();
    std::fs::write(dir.join(format!("footer-{stage}.json")),
        format!("{{\"scale\":2,\"rect\":[{},{},{},{}]}}", footer.x, footer.y, footer.w, footer.h)).unwrap();
}

#[test]
fn hibernate_is_conditional_in_every_start_view_and_keeps_power_targets_clear() {
    for enabled in [false, true] {
        let ink = Ink::new().unwrap();
        for (w,h) in [(520.,450.), (646.,500.), (900.,700.)] {
            for page in [Action::StartGo(View::Home), Action::StartGo(View::All), Action::StartType("vsc".into())] {
                let mut app = app(&ink);
                app.name = "A long display name that must not cover any of the power buttons".into();
                app.can_hibernate = enabled;
                app.start.custom = Some((w,h));
                act(&mut app, page.clone());
                for pending in [None, Some(Sys::Restart), Some(Sys::ShutDown)] {
                    app.start.confirm = pending;
                    let (node,laid) = view(&ink,&app);
                    let nodes = all(&node,&laid);
                    let Some((footer,foot)) = nodes.iter().find(|(n,_)| n.key == Some(Key::of("start-foot"))) else {
                        assert!(!app.start.found.is_empty(), "home and All apps must retain the footer");
                        assert!(!nodes.iter().any(|(n,_)| n.on.contains(&(Gesture::Click,Action::Sys(Sys::Hibernate)))));
                        continue;
                    };
                    let footer_layout = layout(&ink,footer,foot.w,f32::INFINITY);
                    let buttons: Vec<_> = all(footer,&footer_layout).into_iter().filter_map(|(n,r)| {
                        n.on.iter().find_map(|(g,a)| match (g,a) {
                            (Gesture::Click, Action::Sys(what)) => Some((*what,n,r)), _ => None
                        })
                    }).collect();
                    let expected = if enabled {
                        vec![Sys::Settings,Sys::Lock,Sys::Sleep,Sys::Hibernate,Sys::Restart,Sys::ShutDown]
                    } else { vec![Sys::Settings,Sys::Lock,Sys::Sleep,Sys::Restart,Sys::ShutDown] };
                    assert_eq!(buttons.iter().map(|b| b.0).collect::<Vec<_>>(),expected);
                    let mut previous_right = 0.;
                    for (what,n,r) in &buttons {
                        assert!(r.w >= 28. && r.h >= 28.);
                        assert!(r.x >= previous_right - 0.1 && r.x + r.w <= foot.w + 0.1, "{what:?}: overlapping or overflowing power target");
                        previous_right = r.x + r.w;
                        if *what == Sys::Hibernate {
                            assert!(n.tip);
                            assert_eq!(n.label.as_deref(),Some(pilune_core::t!("Ngủ đông","Hibernate")));
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn start_hibernate_button_emits_the_existing_system_action_without_executing_it() {
    use pilune_core::app::Open;
    use pilune_core::msg::{Effect,Place};
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.can_hibernate = true;
    app.open = Some(Open { monitor:0,place:Place::Start,held:true });
    let (node,laid) = view(&ink,&app);
    let action = all(&node,&laid).into_iter().flat_map(|(n,_)| &n.on)
        .find(|(g,a)| *g == Gesture::Click && *a == Action::Sys(Sys::Hibernate)).unwrap().1.clone();
    let effects = app.on(100,Msg::Do(0,action));
    assert!(effects.iter().any(|fx| matches!(fx,Effect::Sys(Sys::Hibernate))));
    assert_eq!(app.start.confirm,None);
    assert!(app.open.is_none());
}
