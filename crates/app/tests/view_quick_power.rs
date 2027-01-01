use pilune::view::{self, Cx};
use pilune_core::app::App;
use pilune_core::msg::{Action, Menu, Msg, Place, Sys};
use pilune_core::sample;
use pilune_ui::node::{Kind, Node, row};
use pilune_ui::{Ink, layout, paint, sample_pic, save_png};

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

/// U in the quick menu asks for a second key and hides the tools. That list is shorter.
#[test]
fn the_power_keys_also_show_with_workspaces() {
    let ink = Ink::new().unwrap();
    let mut app = sample::app(&|name| sample_pic(&ink, name));
    app.config.keys.win_x = true;
    app.config.dock.workspaces = true;
    let show_all = |app: &App| found(&view::menu(&Cx::new(app, 0, &ink), &Menu::Windows)).contains(&Action::ShowAllWindows);
    assert!(show_all(&app));
    app.on(1, Msg::Do(0, Action::Open(Place::Menu(Menu::Windows))));
    app.on(2, Msg::Do(0, Action::QuickKey(b'U')));
    assert!(app.control.power_keys);
    assert!(!show_all(&app));
    assert!(found(&view::menu(&Cx::new(&app, 0, &ink), &Menu::Windows)).contains(&Action::Sys(Sys::ShutDown)));
}

#[test]
fn the_quick_menu_has_the_power_actions() {
    let ink = Ink::new().unwrap();
    let mut app = sample::app(&|name| sample_pic(&ink, name));
    let menu = |app: &App| view::menu(&Cx::new(app, 0, &ink), &Menu::Windows);
    let power = |app: &App| {
        let all = [
            Sys::Sleep,
            Sys::Hibernate,
            Sys::SignOut,
            Sys::Restart,
            Sys::ShutDown,
        ];
        found(&menu(app))
            .into_iter()
            .filter_map(|a| {
                if let Action::Sys(s) = a {
                    Some(s)
                } else {
                    None
                }
            })
            .filter(|s| all.contains(s))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        power(&app),
        [Sys::Sleep, Sys::SignOut, Sys::Restart, Sys::ShutDown],
        "no Hibernate when Windows has it off"
    );
    app.can_hibernate = true;
    assert_eq!(
        power(&app),
        [
            Sys::Sleep,
            Sys::Hibernate,
            Sys::SignOut,
            Sys::Restart,
            Sys::ShutDown
        ]
    );
    let calm = menu(&app);
    app.on(1, Msg::Do(0, Action::Open(Place::Menu(Menu::Windows))));
    app.on(2, Msg::Do(0, Action::Sys(Sys::ShutDown)));
    let asked = menu(&app);
    let size = |n: &Node<Action>| layout(&ink, n, 600.0, 900.0).rect.h;
    assert_eq!(size(&calm), size(&asked), "nothing moves under the pointer");
    assert_eq!(power(&app).len(), 5);
    let Some(dir) = std::env::var_os("PILUNE_OUT") else {
        return;
    };
    let n = row([calm, asked])
        .gap(24.0)
        .pad(20.0, 20.0, 20.0, 20.0)
        .bg(pilune_core::color::Color::rgb(0x35506e));
    let l = layout(&ink, &n, 900.0, 900.0);
    save_png(
        &paint(&ink, &n, &l, 1.5),
        &std::path::Path::new(&dir).join("quick-menu.png"),
    )
    .unwrap();
}

#[test]
fn quick_access_keys_are_visible_only_when_enabled() {
    let ink = Ink::new().unwrap();
    let mut app = sample::app(&|name| sample_pic(&ink, name));
    for enabled in [true, false] {
        app.config.keys.win_x = enabled;
        let menu = view::menu(&Cx::new(&app, 0, &ink), &Menu::Windows);
        fn contains(n: &Node<Action>, key: &str) -> bool {
            match &n.kind {
                Kind::Text(s, _) => s == key,
                Kind::Row(k) | Kind::Col(k) | Kind::Stack(k) => k.iter().any(|n| contains(n, key)),
                _ => false,
            }
        }
        for key in ["I", "A", "T", "E", "M", "K", "N", "U U"] {
            assert_eq!(contains(&menu, key), enabled, "{key}");
        }
    }
}

#[test]
fn quick_access_gallery() {
    use pilune_core::{look::{Brightness, Material}, settings::Do};
    use pilune_ui::{RectF, node::{Align, Len}};
    let Some(dir) = std::env::var_os("PILUNE_OUT") else { return };
    let ink = Ink::new().unwrap();
    let mut app = sample::app(&|name| sample_pic(&ink, name));
    app.can_hibernate = true;
    let place = Place::Menu(Menu::Windows);
    app.on(0, Msg::Do(0, Action::Open(place.clone())));
    for (name, brightness, material) in [
        ("light", Brightness::Light, Material::Solid),
        ("dark", Brightness::Dark, Material::Solid),
        ("glass", Brightness::Dark, Material::LiquidGlass),
    ] {
        app.on(1, Msg::Do(0, Action::Settings(Do::SetBrightness(brightness))));
        app.on(2, Msg::Do(0, Action::Settings(Do::SetMaterial(material))));
        if name == "dark" {
            fn style(n: &mut Node<Action>, variant: usize) {
                if let Kind::Row(kids) | Kind::Col(kids) | Kind::Stack(kids) = &mut n.kind {
                    for child in kids { style(child, variant); }
                } else if let Kind::Text(value, _) = &n.kind
                    && (value.len() == 1 || value.starts_with("U ")) {
                    if variant == 1 {
                        *n = n.clone().justify(Align::Center).h(Len::Px(20.)).radius(5.)
                            .bg(pilune_core::color::WHITE.alpha(0.1));
                    } else if variant == 2 { n.color = Some(pilune_core::color::WHITE); }
                }
            }
            let variants = (0..3).map(|i| {
                let mut n = view::menu(&Cx::new(&app, 0, &ink), &Menu::Windows);
                style(&mut n, i);
                n
            }).collect::<Vec<_>>();
            let n = row(variants).gap(16.).pad(16., 16., 16., 16.).bg(pilune_core::color::Color::rgb(0x486080));
            let laid = layout(&ink, &n, 960., 900.);
            save_png(&paint(&ink, &n, &laid, 1.), &std::path::Path::new(&dir).join("choices.png")).unwrap();
        }
        let mut samples = Vec::new();
        for waiting in [false, true] {
            app.control.power_keys = waiting;
            let f = pilune::frames::pop(&Cx::new(&app, 0, &ink), &place, 1920.,
                RectF { x: 100., y: 0., w: 34., h: 34. }).unwrap();
            let mut node = f.content.size(f.rect.w, f.rect.h).radius(f.radius[0]);
            node.fill = Some(f.fill);
            samples.push(node);
        }
        let sheet = row(samples).align(Align::Start).pad(16., 16., 16., 16.).gap(16.)
            .bg(pilune_core::color::Color::rgb(0x486080)).w(Len::Px(644.));
        let laid = layout(&ink, &sheet, 644., 900.);
        save_png(&paint(&ink, &sheet, &laid, 1.), &std::path::Path::new(&dir).join(format!("winx-{name}.png"))).unwrap();
    }
}
