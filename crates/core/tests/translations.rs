#[path = "../catalog.rs"]
mod catalog;

use catalog::{decode, parse};
use std::{collections::BTreeSet, fs, path::Path};

fn literal(input: &str) -> Option<(String, &str)> {
    let body = input.trim_start().strip_prefix('"')?;
    let mut chars = body.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '"' => return Some((decode(&body[..i]).unwrap(), body[i + 1..].trim_start())),
            _ => {}
        }
    }
    panic!("unterminated string")
}

fn collect(dir: &Path, keys: &mut BTreeSet<String>) {
    for file in fs::read_dir(dir).unwrap() {
        let path = file.unwrap().path();
        if path.is_dir() {
            collect(&path, keys);
            continue;
        }
        if path.extension().is_none_or(|ext| ext != "rs") || path.ends_with("lang.rs") {
            continue;
        }
        let source = fs::read_to_string(path).unwrap();
        for marker in ["t!(", "tf!(", "label("] {
            for (at, _) in source.match_indices(marker) {
                let before = &source[..at];
                if before.ends_with(|c: char| c.is_alphanumeric() || c == '_')
                    || before
                        .rsplit('\n')
                        .next()
                        .unwrap()
                        .trim_start()
                        .starts_with("//")
                {
                    continue;
                }
                let args = &source[at + marker.len()..];
                let rest = if let Some((_, rest)) = literal(args) {
                    rest.strip_prefix(',')
                } else {
                    // Some Vietnamese labels are shared constants.
                    args.split_once(',')
                        .filter(|(s, _)| {
                            s.trim().chars().all(|c| c.is_ascii_uppercase() || c == '_')
                        })
                        .map(|(_, rest)| rest)
                };
                let Some((mut key, tail)) = rest.and_then(literal) else {
                    continue;
                };
                if marker == "t!("
                    && let Some((context, _)) = tail.strip_prefix(',').and_then(literal)
                {
                    key.push_str(&format!(" [{context}]"));
                }
                if !key.is_empty() {
                    keys.insert(key);
                }
            }
        }
    }
}

fn template() -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for name in ["core", "app", "platform", "setup", "ui", "clean"] {
        collect(&Path::new("..").join(name).join("src"), &mut keys);
    }
    for page in pilune_core::windows_pages::PAGES {
        keys.insert(page.en.to_owned());
    }
    keys
}

fn validate(input: &str, keys: &BTreeSet<String>) -> Result<(), String> {
    for key in parse(input)?.1.keys() {
        if !keys.contains(key) {
            return Err(format!("unused key {key:?}"));
        }
    }
    Ok(())
}

#[test]
fn translations() {
    let keys = template();
    pilune_core::lang::set("en");
    for (n, expected) in [(0, "Stored 0 files"), (1, "Stored 1 file"), (2, "Stored 2 files")] {
        assert_eq!(pilune_core::shelf::drop_feedback(n), expected);
    }
    for (index, &(code, name)) in pilune_core::lang::LANGUAGES.iter().enumerate() {
        let config =
            pilune_core::config::parse(&format!("[appearance]\nlanguage = {code:?}")).unwrap();
        pilune_core::lang::select(config.appearance.language, || unreachable!());
        assert_eq!(pilune_core::lang::active() as usize, index + 2);
        let input = fs::read_to_string(format!("languages/{code}.tsv")).unwrap();
        validate(&input, &keys).unwrap_or_else(|err| panic!("{code}: {err}"));
        let (native, entries) = parse(&input).unwrap();
        assert_eq!(native, name);
        for key in &keys {
            assert!(entries.get(key).is_some_and(|v| !v.is_empty()), "{code}: missing {key:?}");
        }
        assert_eq!(pilune_core::shelf::drop_feedback(1), entries["Stored {count} files"].replace("{count}", "1"));
        check_start_commands(&config, |key| entries[key].clone());
        if matches!(code, "fr" | "ru" | "pl") {
            use pilune_core::{app::App, msg::{Action, Msg}, widget::{Bit, Do, tools}};
            let mut app = App::new(config, Default::default());
            let input = format!("1{}234,5 km", pilune_core::lang::thousands());
            let action = Do::Tools(tools::Do::UnitInput(input.clone()));
            app.on(0, Msg::Do(0, Action::Widget(action)));
            let face = tools::face(&app, "unit_converter").unwrap();
            assert!(matches!(&face.chip[0], Bit::Text(label, _) if label.starts_with(&input)), "{code}");
        }
        let expected = |key: &'static str| {
            entries
                .get(key)
                .map(String::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(key)
        };
        assert_eq!(pilune_core::t!("Đang tải", "Loading"), expected("Loading"));
        assert_eq!(
            pilune_core::widget::find("clipboard").unwrap().name,
            expected("Clipboard")
        );
        let name = "A";
        assert_eq!(
            pilune_core::tf!("Đã nối {name}", "Connected to {name}"),
            expected("Connected to {name}").replace("{name}", name)
        );
    }
    if let Some(path) = std::env::var_os("PILUNE_TEMPLATE") {
        let mut output = String::from("Native name\n");
        for key in &keys {
            let escaped = format!("{key:?}");
            output.push_str(&escaped[1..escaped.len() - 1]);
            output.push_str("\t\n");
        }
        assert_eq!(
            parse(&output)
                .unwrap()
                .1
                .into_keys()
                .collect::<BTreeSet<_>>(),
            keys
        );
        fs::write(path, output).unwrap();
    }
    println!("{} unique keys", keys.len());
}

fn check_start_commands(config: &pilune_core::config::Config, label: impl Fn(&str) -> String) {
    use pilune_core::{app::App, data::{Displays, Volume}, msg::{Action, Event, Msg, Set}, search::Found};
    let mut app = App::new(config.clone(), Default::default());
    app.on(0, Msg::Do(0, Action::StartButton));
    app.on(1, Msg::Event(Event::Volume(Volume::default())));
    app.control.radios.wifi = Some(true);
    app.control.power.night = Some(true);
    app.control.power.quiet = Some(false);
    app.control.displays = Some(Displays::default());
    for (q, expected) in [
        (format!("{} 40", label("Volume [audio]")), Set::Volume(40)),
        (label("Unmute [audio]"), Set::Mute(false)),
        (format!("{} {}", label("Wi-Fi"), label("Off")), Set::Wifi(false)),
        (format!("{} {}", label("On"), label("Quiet mode")), Set::Quiet(true)),
        (label("Night light"), Set::Night(false)),
        (label("Airplane mode"), Set::Airplane(true)),
        (label("Dark mode"), Set::Dark(true)),
        (label("Light mode"), Set::Dark(true)),
        ("tắt wifi".into(), Set::Wifi(false)),
        ("wifi off".into(), Set::Wifi(false)),
    ] {
        app.on(2, Msg::Do(0, Action::StartType(q.clone())));
        assert!(app.start.found.iter().any(|f| matches!(f, Found::Control { set, .. } if *set == expected)), "{q}");
    }
}

#[test]
fn rejects_bad_catalogs() {
    let keys = BTreeSet::from(["{name} {:.1}".into()]);
    for value in [
        "{name}",
        "{name} {:.1} {}",
        "{other} {:.1}",
        "{name} {:.2}",
        "{name} {",
    ] {
        assert!(validate(&format!("Test\n{{name}} {{:.1}}\t{value}"), &keys).is_err());
    }
    assert!(validate("Test\n{name} {:.1}\t{0:.1} {name}", &keys).is_ok());
    assert!(validate("Test\n{name} {:.1}\t\n{name} {:.1}\t", &keys).is_err());
    assert!(validate("Test\nUnused\t", &keys).is_err());
}
