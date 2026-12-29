//! Reads the settings of GlazeWM and turns them into Pilune's.
//!
//! The file belongs to another program and may be of another version, so everything unknown is passed over. What the user
//! asked for but Pilune does not have is listed, so nothing goes missing unnoticed.

use yaml_rust2::{Yaml, YamlLoader};

use crate::binds::Bind;
use crate::config::{Config, Value};
use crate::desks::{COUNT, KEYS, Tile};
use crate::msg::Hot;
use crate::snap::{Shortcut, parse_shortcut};

/// Rules from GlazeWM's own sample and other common ones. Pilune has them built in, see `ignore.rs`.
const SAMPLE_RULES: &str = r"
- window_process: { equals: 'zebar' }
- window_title: { regex: '[Pp]icture.in.[Pp]icture' }
  window_class: { regex: 'Chrome_WidgetWin_1|MozillaDialogClass' }
- window_process: { equals: 'PowerToys' }
  window_class: { regex: 'HwndWrapper\[PowerToys\.PowerAccent.*?\]' }
- window_title: { equals: 'Command Palette' }
  window_class: { equals: 'WinUIDesktopWin32WindowClass' }
- window_process: { equals: 'PowerToys' }
  window_title: { regex: '.*? - Peek' }
- window_process: { equals: 'Lively' }
  window_class: { regex: 'HwndWrapper' }
- window_process: { equals: 'EXCEL' }
  window_class: { not_regex: 'XLMAIN' }
- window_process: { equals: 'WINWORD' }
  window_class: { not_regex: 'OpusApp' }
- window_process: { equals: 'POWERPNT' }
  window_class: { not_regex: 'PPTFrameClass' }
- window_process: { equals: 'CleanShot X' }
- window_process: { equals: 'TextInputHost' }
- window_process: { equals: 'ClickToDo' }
- window_class: { equals: 'Windows.UI.Core.CoreWindow' }
";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Import {
    /// Section, key and value for the settings file.
    pub puts: Vec<(&'static str, &'static str, Value)>,
    /// What Pilune cannot do, as it is written in the file.
    pub skipped: Vec<String>,
}

/// `old` keeps its own keys and rules where the file says nothing about them.
pub fn import(text: &str, old: &Config) -> Result<Import, String> {
    let docs = YamlLoader::load_from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
    let doc = docs.first().filter(|d| d.as_hash().is_some()).ok_or_else(|| crate::t!("File trống", "The file is empty"))?;
    let mut to = Import::default();
    to.put("dock", "workspaces", Value::Bool(true));
    to.put("dock", "workspace_keys", Value::Text("alt".into()));
    to.put("tiling", "enabled", Value::Bool(true));
    to.general(&doc["general"]);
    to.gaps(&doc["gaps"]);
    to.effects(&doc["window_effects"]);
    to.behavior(&doc["window_behavior"]);
    let one = doc["general"]["multi_monitor_workspaces"].as_bool() == Some(false);
    let names = to.workspaces(&doc["workspaces"], one);
    to.rules(&doc["window_rules"], &names, old);
    to.keys(&doc["keybindings"], &names, old);
    for mode in list(&doc["binding_modes"]) {
        match mode["name"].as_str() {
            None | Some("resize") => {}
            Some(name) => to.skipped.push(format!("binding_modes: {name}")),
        }
    }
    Ok(to)
}

impl Import {
    fn put(&mut self, section: &'static str, key: &'static str, value: Value) {
        self.puts.push((section, key, value));
    }

    fn general(&mut self, g: &Yaml) {
        if let Some(on) = g["focus_follows_cursor"].as_bool() {
            self.put("tiling", "focus_follows_mouse", Value::Bool(on));
        }
        if let Some(on) = g["toggle_workspace_on_refocus"].as_bool() {
            self.put("dock", "workspace_toggle", Value::Bool(on));
        }
        if let Some(on) = g["multi_monitor_workspaces"].as_bool() {
            self.put("dock", "workspace_primary_only", Value::Bool(!on));
        }
        let jump = &g["cursor_jump"];
        if let Some(on) = jump["enabled"].as_bool() {
            let to = match jump["trigger"].as_str() {
                _ if !on => "off",
                Some("window_focus") => "window",
                _ => "display",
            };
            self.put("tiling", "cursor_jump", Value::Text(to.into()));
        }
        // They start other programs next to GlazeWM, mostly a bar, which Pilune is itself.
        for key in ["startup_commands", "shutdown_commands", "config_reload_commands"] {
            self.skipped.extend(strings(&g[key]).map(|c| format!("{key}: {c}")));
        }
    }

    fn gaps(&mut self, g: &Yaml) {
        let mut put = |key, from: &Yaml| {
            if let Some(px) = pixels(from) {
                self.put("tiling", key, Value::Int(px));
            }
        };
        put("gap", &g["inner_gap"]);
        // One value for all sides, or one for each.
        let outer = &g["outer_gap"];
        let side = |name: &str| if outer.as_hash().is_some() { &outer[name] } else { outer };
        put("edge", side("left"));
        // A lot more at the top leaves room for another bar. Pilune's own takes its room by itself.
        let bar = pixels(side("top")).zip(pixels(side("left"))).is_some_and(|(top, left)| top >= left + 24);
        put("edge_top", side(if bar { "left" } else { "top" }));
        let one = &g["single_window_outer_gap"];
        if !one.is_badvalue() && !one.is_null() {
            let none = |y: &Yaml| pixels(y) == Some(0);
            let bare = one.as_hash().map_or_else(|| none(one), |h| h.values().all(none));
            self.put("tiling", "smart_edges", Value::Bool(bare));
        }
    }

    fn effects(&mut self, e: &Yaml) {
        let (front, other) = (&e["focused_window"], &e["other_windows"]);
        for (from, color, solid) in [(front, "border", "opacity"), (other, "border_other", "opacity_other")] {
            let border = &from["border"];
            if let Some(on) = border["enabled"].as_bool() {
                // Pilune's frames have no transparency.
                let hex = border["color"].as_str().and_then(|c| c.get(..7)).filter(|c| crate::color::hex(c).is_some());
                self.put("tiling", color, Value::Text(hex.filter(|_| on).unwrap_or_default().into()));
            }
            let clear = &from["transparency"];
            if let Some(on) = clear["enabled"].as_bool() {
                let percent = share(&clear["opacity"]).filter(|_| on).unwrap_or(100);
                self.put("tiling", solid, Value::Int(percent.clamp(20, 100)));
            }
        }
        // Only some versions have it.
        if let Some(px) = pixels(&front["border"]["thickness"]) {
            self.put("tiling", "border_width", Value::Int(px.clamp(1, 20)));
        }
        // Pilune has one choice for all windows, so the window in use decides.
        if let Some(on) = front["hide_title_bar"]["enabled"].as_bool() {
            self.put("tiling", "hide_title_bars", Value::Bool(on));
        }
        let corner = &front["corner_style"];
        if let Some(on) = corner["enabled"].as_bool() {
            let to = match corner["style"].as_str() {
                Some("square") if on => "square",
                Some("rounded") if on => "round",
                Some("small_rounded") if on => "small",
                _ => "auto",
            };
            self.put("tiling", "corners", Value::Text(to.into()));
        }
    }

    fn behavior(&mut self, b: &Yaml) {
        if let Some(state) = b["initial_state"].as_str() {
            self.put("tiling", "new_windows", Value::Text(if state == "floating" { "float" } else { "tile" }.into()));
        }
        let states = &b["state_defaults"];
        if let Some(on) = states["floating"]["centered"].as_bool() {
            self.put("tiling", "center_floating", Value::Bool(on));
        }
        if let Some(on) = states["fullscreen"]["maximized"].as_bool() {
            self.put("tiling", "full_screen", Value::Text(if on { "maximize" } else { "cover" }.into()));
        }
    }

    /// With workspaces on one display only, there is nothing to tie them to. Returns the names in order. Pilune counts its workspaces, so the first one becomes number 1.
    fn workspaces(&mut self, all: &Yaml, one_display: bool) -> Vec<String> {
        let (mut names, mut keep, mut displays, mut known) = (vec![], vec![], vec![], vec![]);
        for (i, w) in list(all).iter().enumerate() {
            let Some(name) = word(&w["name"]) else { continue };
            if i >= COUNT {
                self.skipped.push(format!("workspaces: {name}"));
                continue;
            }
            let n = i + 1;
            let label = w["display_name"].as_str().unwrap_or(&name);
            if label != n.to_string() {
                names.push(format!("{n}: {label}"));
            }
            if w["keep_alive"].as_bool() == Some(true) {
                keep.push(n.to_string());
            }
            if let Some(display) = w["bind_to_monitor"].as_i64().filter(|_| !one_display) {
                displays.push(format!("{n}: {}", display + 1));
            }
            known.push(name);
        }
        if !known.is_empty() {
            self.put("dock", "workspace_names", Value::List(names));
            self.put("dock", "workspace_keep", Value::List(keep));
            self.put("dock", "workspace_displays", Value::List(displays));
        }
        known
    }

    fn rules(&mut self, all: &Yaml, names: &[String], old: &Config) {
        let sample = YamlLoader::load_from_str(SAMPLE_RULES).unwrap_or_default();
        let sample = sample.first().map(list).unwrap_or_default();
        let t = &old.tiling;
        let (mut float, mut ignore, mut desks) = (t.float_apps.clone(), t.ignore_apps.clone(), t.workspace_apps.clone());
        for rule in list(all) {
            let commands: Vec<String> = strings(&rule["commands"]).map(|c| numbered(c, names)).collect();
            for to in list(&rule["match"]) {
                if commands == ["ignore"] && sample.contains(to) {
                    continue;
                }
                let app = app(to);
                for command in &commands {
                    let words: Vec<&str> = command.split_whitespace().collect();
                    let (into, line) = match (&app, words.as_slice()) {
                        (Some(app), ["ignore"]) => (&mut ignore, app.clone()),
                        (Some(app), ["set-floating", ..]) => (&mut float, app.clone()),
                        (Some(app), ["move", "--workspace", n]) if number(n) => (&mut desks, format!("{app}: {n}")),
                        _ => {
                            self.skipped.push(format!("window_rules: {command}, {}", brief(to)));
                            continue;
                        }
                    };
                    if !into.contains(&line) {
                        into.push(line);
                    }
                }
            }
        }
        self.put("tiling", "float_apps", Value::List(float));
        self.put("tiling", "ignore_apps", Value::List(ignore));
        self.put("tiling", "workspace_apps", Value::List(desks));
    }

    fn keys(&mut self, all: &Yaml, names: &[String], old: &Config) {
        let mut own: Vec<(Shortcut, String)> = vec![];
        let mut seen = vec![];
        for binding in list(all) {
            let commands: Vec<String> = strings(&binding["commands"]).map(|c| numbered(c, names)).collect();
            let commands = commands.join("; ");
            for text in strings(&binding["bindings"]) {
                let text = plain(text);
                let line = format!("{text}: {commands}");
                match Bind::parse(&line) {
                    // The first one wins in GlazeWM too.
                    Some(bind) if seen.contains(&bind.key) => {}
                    Some(bind) => {
                        seen.push(bind.key);
                        let same = matches!(bind.acts.as_slice(), [crate::binds::Act::Hot(h)] if built_in(bind.key) == Some(*h));
                        if !same {
                            own.push((bind.key, line));
                        }
                    }
                    None => self.skipped.push(line),
                }
            }
        }
        // Keys set in Pilune before stay, unless the file has something else for them.
        let kept = old.tiling.keys.iter().filter(|l| {
            let key = l.split_once(':').and_then(|l| parse_shortcut(l.0));
            key.is_none_or(|k| !seen.contains(&k))
        });
        let mut lines: Vec<String> = own.into_iter().map(|o| o.1).chain(kept.cloned()).collect();
        if lines.len() > crate::binds::MAX {
            self.skipped.extend(lines.split_off(crate::binds::MAX));
        }
        self.put("tiling", "keys", Value::List(lines));
    }
}

/// What this key does in Pilune anyway, with Alt as the key for workspaces.
fn built_in(key: Shortcut) -> Option<Hot> {
    if !key.alt || key.ctrl || key.win {
        return None;
    }
    if let Some(n) = key.vk.checked_sub(0x31).filter(|&n| usize::from(n) < COUNT) {
        return Some(if key.shift { Hot::ToWorkspace(n.into()) } else { Hot::Workspace(n.into()) });
    }
    if key.vk == u16::from(b'D') && !key.shift {
        return Some(Hot::LastWorkspace);
    }
    KEYS.iter().find(|k| (k.0, k.1) == (key.vk, key.shift)).map(|k| k.2).filter(|&t| t != Tile::Terminal).map(Hot::Tile)
}

fn list(y: &Yaml) -> &[Yaml] {
    y.as_vec().map_or(&[], Vec::as_slice)
}

fn strings(y: &Yaml) -> impl Iterator<Item = &str> {
    list(y).iter().filter_map(Yaml::as_str)
}

/// A name that may be written as a number.
fn word(y: &Yaml) -> Option<String> {
    y.as_str().map(str::to_owned).or_else(|| y.as_i64().map(|n| n.to_string()))
}

fn pixels(y: &Yaml) -> Option<i64> {
    let text = word(y)?;
    let px = text.trim().strip_suffix("px").unwrap_or(&text).trim().parse::<i64>().ok()?;
    Some(px.clamp(0, 200))
}

/// `95%`, `0.95` or 0.95, in percent.
fn share(y: &Yaml) -> Option<i64> {
    let text = word(y).or_else(|| y.as_f64().map(|n| n.to_string()))?;
    let part = match text.trim().strip_suffix('%') {
        Some(percent) => percent.parse::<f64>().ok()?,
        None => text.trim().parse::<f64>().ok()? * 100.0,
    };
    Some(part.round() as i64)
}

fn number(word: &str) -> bool {
    word.parse::<usize>().is_ok_and(|n| (1..=COUNT).contains(&n))
}

/// Put the number of a workspace in place of its name.
fn numbered(command: &str, names: &[String]) -> String {
    let Some((before, name)) = command.split_once("--workspace ") else { return command.trim().to_owned() };
    let at = names.iter().position(|n| n == name.trim());
    at.map_or_else(|| command.trim().to_owned(), |i| format!("{before}--workspace {}", i + 1))
}

/// The keys as Pilune writes them. It does not tell the left one of two from the right one.
fn plain(keys: &str) -> String {
    let one = |key: &str| {
        let key = key.trim().to_lowercase();
        match key.as_str() {
            "lalt" | "lmenu" => "alt",
            "lctrl" => "ctrl",
            "lshift" => "shift",
            "lwin" => "win",
            "print_screen" => "printscreen",
            "oem_semicolon" => ";",
            "oem_plus" => "=",
            "oem_comma" => ",",
            "oem_minus" => "-",
            "oem_period" => ".",
            "oem_question" => "/",
            "oem_tilde" => "`",
            "oem_open_brackets" => "[",
            "oem_pipe" => "\\",
            "oem_close_brackets" => "]",
            "oem_quotes" => "'",
            k if k.len() == 2 && k.starts_with('d') && k.ends_with(|c: char| c.is_ascii_digit()) => &k[1..],
            k => k,
        }
        .to_owned()
    };
    keys.split('+').map(one).collect::<Vec<_>>().join("+")
}

/// The program, and part of the title if the rule has one. `None` when the rule asks for more than that.
fn app(rule: &Yaml) -> Option<String> {
    let fields = rule.as_hash()?;
    let only = fields.keys().all(|k| matches!(k.as_str(), Some("window_process" | "window_title")));
    let process = &rule["window_process"];
    let name = process["equals"].as_str().filter(|n| only && !n.contains(':'))?;
    let title = &rule["window_title"];
    if title.is_badvalue() {
        return Some(name.into());
    }
    title["includes"].as_str().map(|t| format!("{name}: {t}"))
}

/// A rule in one line, for the list of what was left out.
fn brief(rule: &Yaml) -> String {
    let part = |(field, is): (&Yaml, &Yaml)| {
        let (how, what) = is.as_hash()?.iter().next()?;
        Some(format!("{} {} {}", field.as_str()?.trim_start_matches("window_"), how.as_str()?, what.as_str()?))
    };
    rule.as_hash().into_iter().flatten().filter_map(part).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{CursorJump, DEFAULT, Edit, FullScreen, WindowCorners, edit, parse};

    fn after(text: &str) -> (Config, Vec<String>) {
        let import = import(text, &parse(DEFAULT).unwrap()).unwrap();
        let put = |src: String, (section, key, value): (&str, &str, Value)| {
            edit(&src, &Edit::Put(section.into(), key.into(), value)).unwrap()
        };
        let text = import.puts.into_iter().fold(DEFAULT.to_owned(), put);
        (parse(&text).unwrap(), import.skipped)
    }

    #[test]
    fn the_settings_that_both_have_come_over() {
        let (c, skipped) = after(
            "
general:
  startup_commands: ['shell-exec zebar']
  toggle_workspace_on_refocus: true
  cursor_jump: { enabled: true, trigger: 'monitor_focus' }
  something_new: { a: 1 }
gaps:
  inner_gap: '5px'
  outer_gap: { top: '1px', right: '2px', bottom: '2px', left: '2px' }
window_effects:
  focused_window:
    border: { enabled: true, color: '#F54927', thickness: 4 }
    corner_style: { enabled: true, style: 'small_rounded' }
    transparency: { enabled: true, opacity: 0.9 }
  other_windows:
    border: { enabled: false, color: '#a1a1a1' }
    transparency: { enabled: true, opacity: '0%' }
window_behavior:
  initial_state: 'tiling'
  state_defaults: { floating: { centered: false }, fullscreen: { maximized: false } }
workspaces:
  - { name: '1', bind_to_monitor: 0 }
  - { name: web, display_name: Web, keep_alive: true }
",
        );
        assert!(c.dock.workspaces && c.dock.workspace_toggle && c.tiling.enabled);
        assert_eq!((c.tiling.gap, c.tiling.edge, c.tiling.edge_top), (5, 2, 1));
        assert_eq!((c.tiling.cursor_jump, c.tiling.full_screen), (CursorJump::Display, FullScreen::Cover));
        assert_eq!((c.tiling.border.as_str(), c.tiling.border_other.as_str()), ("#F54927", ""));
        assert_eq!((c.tiling.opacity, c.tiling.opacity_other), (90, 20), "never quite out of sight");
        assert_eq!((c.tiling.corners, c.tiling.center_floating), (WindowCorners::Small, false));
        assert_eq!((c.dock.workspace_names, c.dock.workspace_keep), (vec!["2: Web".to_string()], vec!["2".to_string()]));
        assert_eq!((c.dock.workspace_displays, c.tiling.border_width), (vec!["1: 1".to_string()], 4));
        let one = "general: { multi_monitor_workspaces: false }\nworkspaces: [{ name: a, bind_to_monitor: 0 }]";
        let (c, _) = after(one);
        assert!(c.dock.workspace_primary_only && c.dock.workspace_displays.is_empty());
        assert_eq!(skipped, ["startup_commands: shell-exec zebar"]);
    }

    #[test]
    fn room_for_another_bar_does_not_come_over() {
        let (c, _) = after("gaps: { outer_gap: { top: '60px', left: '20px' } }");
        assert_eq!((c.tiling.edge, c.tiling.edge_top), (20, 20));
        assert_eq!(after("gaps: { outer_gap: '7px' }").0.tiling.edge_top, 7);
    }

    #[test]
    fn only_keys_that_differ_become_keys_of_the_user() {
        let (c, skipped) = after(
            "
workspaces: [{ name: '1' }, { name: 'web' }]
keybindings:
  - { commands: ['focus --direction left'], bindings: ['alt+h', 'alt+left'] }
  - { commands: ['move --workspace web', 'focus --workspace web'], bindings: ['alt+shift+2'] }
  - { commands: ['focus --workspace web'], bindings: ['lwin+oem_comma', 'alt+d2'] }
  - { commands: ['shell-exec wt'], bindings: ['alt+shift+enter'] }
  - { commands: ['close'], bindings: ['alt+h', 'ralt+x'] }
  - { commands: ['wm-exit'], bindings: ['alt+shift+e'] }
",
        );
        assert_eq!(c.tiling.keys, ["alt+left: focus --direction left", "win+,: focus --workspace 2", "alt+shift+enter: shell-exec wt"]);
        assert_eq!(c.tiling.binds().len(), 3);
        assert_eq!(skipped, ["ralt+x: close", "alt+shift+e: wm-exit"]);
    }

    #[test]
    fn rules_come_over_when_they_name_an_app() {
        let (c, skipped) = after(
            r"
workspaces: [{ name: 'a' }, { name: 'chat' }]
window_rules:
  - commands: ['ignore']
    match:
      - window_process: { equals: 'EXCEL' }
        window_class: { not_regex: 'XLMAIN' }
      - window_class: { equals: 'Windows.UI.Core.CoreWindow' }
      - window_process: { equals: 'Flow' }
      - window_process: { regex: 'a.*' }
  - commands: ['set-floating', 'move --workspace chat']
    match: [{ window_process: { equals: 'telegram' }, window_title: { includes: 'Call' } }]
",
        );
        assert_eq!((c.tiling.ignore_apps, c.tiling.float_apps), (vec!["Flow".to_string()], vec!["telegram: Call".to_string()]));
        assert_eq!(c.tiling.workspace_apps, ["telegram: Call: 2"]);
        assert_eq!(skipped, ["window_rules: ignore, process regex a.*"], "the sample's own rule is built in");
    }

    #[test]
    fn keys_set_before_stay_unless_the_file_has_them() {
        let mut old = parse(DEFAULT).unwrap();
        old.tiling.keys = vec!["alt+x: close".into(), "alt+y: none".into()];
        let import = import("keybindings: [{ commands: ['wm-redraw'], bindings: ['alt+x'] }]", &old).unwrap();
        let keys = import.puts.iter().find(|p| p.1 == "keys").map(|p| p.2.clone());
        assert_eq!(keys, Some(Value::List(vec!["alt+x: wm-redraw".into(), "alt+y: none".into()])));
        assert!(super::import("a: [", &old).is_err() && super::import("", &old).is_err());
    }
}
