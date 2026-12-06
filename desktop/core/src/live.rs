//! A plugin still at work, as a phone's Live Activity shows it: on the lock
//! screen and in the island while its lamp's light sweeps, gone when it
//! stops. The system draws it; this is only what it is told — the plugin's
//! name, its own words and its colour (`PluginLive` in the Apple services).

use cordis_plugin::Status;
use serde::Serialize;

/// What a plugin's name and words are cut to.
const NAME: usize = 40;
const DETAIL: usize = 80;

/// One activity, as the Apple services are handed it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Live {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub tint: u32,
}

/// The activity a plugin with this status keeps up, if it is still working:
/// its light sweeps and it is not hidden. Its colour is the first band that
/// carries weight; `accent` when none does.
pub fn living(id: &str, name: &str, status: &Status, accent: u32) -> Option<Live> {
    if !status.ribbon_sweep || status.hidden {
        return None;
    }
    let tint = status
        .segments
        .iter()
        .find(|(_, weight)| *weight > 0.0)
        .map_or(accent, |(color, _)| *color);
    Some(Live {
        id: id.to_owned(),
        name: name.chars().take(NAME).collect(),
        detail: status.label.chars().take(DETAIL).collect(),
        tint,
    })
}

/// What a terminal's activity is known by. No plugin's id has a `:`, so
/// a tap on one (`cordis://plugin/<id>`) is told apart.
const TERMINAL: &str = "terminal:";

/// A terminal whose program says how its work is going (OSC 9;4): its
/// title, how far it is, and the colour its tab's line has.
pub fn terminal(key: u64, title: &str, done: Option<u8>, tint: u32) -> Live {
    Live {
        id: format!("{TERMINAL}{key}"),
        name: title.chars().take(NAME).collect(),
        detail: done.map(|done| format!("{done}%")).unwrap_or_default(),
        tint,
    }
}

/// The terminal a tapped activity is, when it is a terminal's.
pub fn terminal_key(id: &str) -> Option<u64> {
    id.strip_prefix(TERMINAL)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_at_work_is_its_own_activity() {
        let live = terminal(12, "make — lumi", Some(40), 0x0A84FF);
        assert_eq!((live.detail.as_str(), terminal_key(&live.id)), ("40%", Some(12)));
        assert_eq!(terminal(3, "x", None, 0).detail, "");
        assert_eq!(terminal_key("nervi.jobs"), None);
        assert_eq!(terminal_key("terminal:x"), None);
    }

    fn status(sweep: bool, segments: Vec<(u32, f32)>) -> Status {
        Status {
            label: "3 running".into(),
            segments,
            ribbon_size: None,
            ribbon_sweep: sweep,
            ribbon_transition: false,
            ribbon_idle_color: None,
            ribbon_pulses: Vec::new(),
            hidden: false,
        }
    }

    #[test]
    fn a_plugin_at_work_lives_in_its_own_colour_and_words() {
        let working = status(true, vec![(0x111111, 0.0), (0x34C759, 0.6)]);
        assert_eq!(
            living("jobs", "Jobs", &working, 0x0A84FF),
            Some(Live {
                id: "jobs".into(),
                name: "Jobs".into(),
                detail: "3 running".into(),
                tint: 0x34C759
            })
        );
        assert_eq!(living("jobs", "Jobs", &status(true, vec![]), 0x0A84FF).unwrap().tint, 0x0A84FF);
    }

    #[test]
    fn one_at_rest_or_hidden_has_none() {
        assert_eq!(living("jobs", "Jobs", &status(false, vec![(1, 1.0)]), 0), None);
        let hidden = Status { hidden: true, ..status(true, vec![]) };
        assert_eq!(living("jobs", "Jobs", &hidden, 0), None);
    }

    #[test]
    fn long_words_are_cut() {
        let long = Status { label: "x".repeat(200), ..status(true, vec![]) };
        let live = living("j", &"名".repeat(60), &long, 0).unwrap();
        assert_eq!((live.name.chars().count(), live.detail.len()), (40, 80));
    }
}
