//! When to use the dark mode of Windows: by the sun at the weather city, or between two hours. Worked out on this PC.
use crate::app::App;
use crate::config::{AutoDark, LookConfig, WeatherConfig};
use crate::data::{Clock, Unix};
use crate::msg::{Effect, Set};

/// The sun is below the horizon. Good to about a minute, which is plenty for a theme.
fn sun_down(unix: Unix, latitude: f64, longitude: f64) -> bool {
    let days = unix as f64 / 86_400. - 10_957.5;
    let mean = (357.529 + 0.985_600_28 * days).to_radians();
    let along = (280.459 + 0.985_647_36 * days + 1.915 * mean.sin() + 0.02 * (2. * mean).sin()).to_radians();
    let tilt = 23.439_f64.to_radians();
    let right = (tilt.cos() * along.sin()).atan2(along.cos());
    let up = (tilt.sin() * along.sin()).asin();
    let turn = (280.460_62 + 360.985_647_366 * days + longitude).to_radians() - right;
    let here = latitude.to_radians();
    let height = (here.sin() * up.sin() + here.cos() * up.cos() * turn.cos()).asin();
    height.to_degrees() < -0.833
}

/// `None` leaves Windows alone: turned off, or no city chosen yet.
fn wanted(look: &LookConfig, place: &WeatherConfig, clock: &Clock) -> Option<bool> {
    let (from, to, hour) = (look.dark_from, look.dark_to, clock.hour);
    match look.auto_dark {
        AutoDark::Off => None,
        AutoDark::Sun => (!place.place.is_empty()).then(|| sun_down(clock.unix, place.latitude, place.longitude)),
        AutoDark::Hours if from <= to => Some((from..to).contains(&hour)),
        AutoDark::Hours => Some(hour >= from || hour < to),
    }
}

impl App {
    /// Changes the mode only when day turns to night or back, so a change made by hand lasts until then.
    pub(crate) fn follow_daylight(&mut self, fx: &mut Vec<Effect>) {
        let want = wanted(&self.config.appearance, &self.config.weather, &self.clock);
        if std::mem::replace(&mut self.night, want) != want
            && let Some(dark) = want
        {
            self.control_set(Set::Dark(dark), fx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::msg::{Event, Msg};

    /// 2027-01-01 00:00 in Hanoi.
    const MIDNIGHT: Unix = 1_798_736_400;

    fn at(hour: i64, minute: i64) -> Clock {
        Clock { unix: MIDNIGHT + hour * 3600 + minute * 60, hour: hour as u8, minute: minute as u8, ..Default::default() }
    }

    #[test]
    fn the_sun_sets_when_the_almanac_says() {
        // Hanoi: up at 06:33, down at 17:26.
        for (h, m, down) in [(6, 28, true), (6, 38, false), (12, 0, false), (17, 21, false), (17, 31, true), (0, 0, true)] {
            assert_eq!(sun_down(at(h, m).unix, 21.0245, 105.8412), down, "{h}:{m}");
        }
        // Tromsø has no day at all at the start of January, and no night in June.
        assert!(sun_down(at(18, 0).unix, 69.65, 18.96));
        assert!(!sun_down(at(6, 0).unix + 172 * 86_400, 69.65, 18.96));
    }

    #[test]
    fn dark_mode_changes_once_and_respects_a_change_by_hand() {
        let mut app = App::new(Config::default(), Default::default());
        app.set_windows_light(true);
        let dark = |fx: &[Effect]| fx.iter().find_map(|e| match e { Effect::Set(Set::Dark(on)) => Some(*on), _ => None });
        let clock = |app: &mut App, h, m| dark(&app.on(1, Msg::Event(Event::Clock(at(h, m)))));
        assert_eq!(clock(&mut app, 20, 0), None, "off by default");
        app.config.appearance.auto_dark = AutoDark::Hours;
        assert_eq!(clock(&mut app, 18, 59), Some(false));
        assert_eq!(clock(&mut app, 19, 0), Some(true));
        app.set_windows_light(true);
        assert_eq!(clock(&mut app, 19, 1), None, "turned back by hand");
        app.set_windows_light(false);
        assert_eq!(clock(&mut app, 7, 0), Some(false));
        // The dark taskbar of Windows says nothing about the apps, which are light here.
        app.set_windows_light(false);
        assert_eq!(clock(&mut app, 19, 0), Some(true));
        app.config.appearance.auto_dark = AutoDark::Sun;
        assert_eq!(clock(&mut app, 23, 0), None, "no city yet");
    }
}
