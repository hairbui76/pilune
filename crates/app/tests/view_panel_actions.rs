//! The buttons of the pill's right-click menu inside the main panel.

use pilune::view::{self, Cx};
use pilune_core::app::{App, Open};
use pilune_core::msg::{Action, Menu, Msg, Page, Place};
use pilune_core::sample;
use pilune_core::settings::{Do, Tab};
use pilune_ui::node::{Gesture, Kind, Node, col, row};
use pilune_ui::{Ink, Laid, layout, paint, sample_pic, save_png};

fn app(ink: &Ink) -> App {
    let mut app = sample::app(&|name| sample_pic(ink, name));
    app.open = Some(Open { monitor: 0, place: Place::Panel(Page::Home), held: false });
    app
}

fn found(n: &Node<Action>) -> Vec<Action> {
    let mut out: Vec<Action> = n.on.iter().map(|(_, a)| a.clone()).collect();
    if let Kind::Row(k) | Kind::Col(k) | Kind::Stack(k) = &n.kind {
        out.extend(k.iter().flat_map(found));
    }
    out
}

fn right_edge(n: &Node<Action>, l: &Laid, x: f32, most: &mut f32) {
    if !n.on.is_empty() {
        *most = most.max(x + l.rect.x + l.rect.w);
    }
    if let Kind::Row(k) | Kind::Col(k) | Kind::Stack(k) = &n.kind {
        k.iter().zip(&l.kids).for_each(|(n, l)| right_edge(n, l, 0.0, most));
    }
}

#[test]
fn the_panel_has_the_menu_and_asks_before_exiting() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let pages = app.config.pill.pages.clone();
    for with_pages in [true, false] {
        app.config.pill.pages = if with_pages { pages.clone() } else { vec![] };
        app.quit_asked = false;
        let on = found(&view::panel(&Cx::new(&app, 0, &ink), Page::Home));
        for want in [
            Action::Settings(Do::Open(Tab::Pill)),
            Action::Settings(Do::Open(Tab::Hello)),
            Action::ShowTaskbar,
            Action::Autostart(!app.autostart),
            Action::QuitAsk(true),
        ] {
            assert!(on.contains(&want), "{want:?}");
        }
        assert!(!on.contains(&Action::Quit), "one click must not exit");
        app.on(1, Msg::Do(0, Action::QuitAsk(true)));
        let n = view::panel(&Cx::new(&app, 0, &ink), Page::Home);
        assert!(found(&n).contains(&Action::Quit) && found(&n).contains(&Action::QuitAsk(false)));
        let l = layout(&ink, &n, view::PANEL_W, 2000.0);
        let mut most = 0.0;
        right_edge(&n, &l, 0.0, &mut most);
        assert!(most <= view::PANEL_W, "{most}");
    }
}

#[test]
fn opened_by_a_click_the_panel_leaves_the_menu_to_the_pill() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.config.pill.open_by = pilune_core::config::OpenBy::Click;
    let on = found(&view::panel(&Cx::new(&app, 0, &ink), Page::Home));
    assert!(!on.contains(&Action::QuitAsk(true)) && !on.contains(&Action::ShowTaskbar));
}

#[test]
fn right_click_on_the_panel_opens_the_menu() {
    let ink = Ink::new().unwrap();
    let app = app(&ink);
    let frames = pilune::frames::pill(&Cx::new(&app, 0, &ink), 1920.0);
    let menu = Action::Open(Place::Menu(Menu::Pill));
    assert!(frames[0].content.on.iter().any(|(g, a)| *g == Gesture::Right && *a == menu));
}

#[test]
fn picture() {
    let Some(dir) = std::env::var_os("PILUNE_OUT") else { return };
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.autostart = true;
    let calm = view::panel(&Cx::new(&app, 0, &ink), Page::Home);
    app.quit_asked = true;
    let asked = view::panel(&Cx::new(&app, 0, &ink), Page::Home);
    let n = col([row([calm, asked]).gap(20.0)]).pad(20.0, 20.0, 20.0, 20.0).bg(pilune_core::color::Color::rgb(0x35506e));
    let l = layout(&ink, &n, 940.0, 1200.0);
    save_png(&paint(&ink, &n, &l, 2.0), &std::path::Path::new(&dir).join("panel.png")).unwrap();
}
