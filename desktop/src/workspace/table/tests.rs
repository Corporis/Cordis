use cordis_desktop_core::split::PaneId;

use super::Terminals;
use crate::hosting::Stage;

/// Ids and serials count up as terminals are made, and are not given again.
#[test]
fn terminals_are_numbered_as_they_are_made() {
    let mut terminals = Terminals::default();
    let one = terminals.create("A");
    let two = terminals.create("B");
    assert_eq!((one, two), (PaneId(1), PaneId(2)));
    assert_eq!(terminals.get(two).map(|t| t.names.serial.as_str()), Some("Terminal 2"));
    let _ = terminals.remove(two);
    assert_eq!(terminals.create("B"), PaneId(3));
}

/// A terminal keeps the host it was made on, whatever happens to it.
#[test]
fn a_terminal_keeps_its_host() {
    let mut terminals = Terminals::default();
    let id = terminals.create("A");
    terminals.create("B");
    terminals.set_stage(id, Stage::Connected);
    terminals.set_stage(id, Stage::Down("lost".into()));
    terminals.mark_shown(id);
    assert_eq!(terminals.host(id), Some("A"));
    assert_eq!(terminals.on_host("A").collect::<Vec<_>>(), [id]);
}

/// A new terminal has no stage until it dials; each move says where it was;
/// one that is gone is not brought back by a late stage.
#[test]
fn stages_move_and_a_gone_terminal_stays_gone() {
    let mut terminals = Terminals::default();
    let id = terminals.create("A");
    assert_eq!(terminals.stage(id), None);
    assert_eq!(terminals.set_stage(id, Stage::Connecting), None);
    assert_eq!(terminals.set_stage(id, Stage::Asking), Some(Stage::Connecting));
    assert_eq!(terminals.set_stage(id, Stage::Connected), Some(Stage::Asking));
    assert_eq!(terminals.stage(id), Some(&Stage::Connected));
    let _ = terminals.remove(id);
    assert_eq!(terminals.set_stage(id, Stage::Ended), None);
    assert_eq!(terminals.stage(id), None);
    assert!(terminals.get(id).is_none());
}

/// Removing a terminal takes everything kept about it, in one place.
#[test]
fn removal_drops_everything() {
    let mut terminals = Terminals::default();
    let id = terminals.create("A");
    terminals.set_stage(id, Stage::Connected);
    terminals.mark_shown(id);
    if let Some(terminal) = terminals.get_mut(id) {
        terminal.names.pinned = Some("build".into());
        terminal.plugin_states = vec![("plugin".into(), b"state".to_vec())];
    }
    let removed = terminals.remove(id).expect("it was there");
    assert_eq!(removed.names.pinned.as_deref(), Some("build"));
    assert!(terminals.get(id).is_none());
    assert_eq!(terminals.host(id), None);
    assert_eq!(terminals.stage(id), None);
    assert!(terminals.live(id).is_none());
    assert_eq!(terminals.on_host("A").count(), 0);
    assert_eq!(terminals.ids().count(), 0);
    assert_eq!(terminals.last_shown_on("A"), None);
    assert!(terminals.remove(id).is_none());
}

/// The terminal to return to is the last one shown on each host, kept
/// apart per host; once it closes there is none, not an older one.
#[test]
fn the_last_shown_terminal_is_derived_per_host() {
    let mut terminals = Terminals::default();
    let a1 = terminals.create("A");
    let a2 = terminals.create("A");
    let b1 = terminals.create("B");
    assert_eq!(terminals.last_shown_on("A"), None);
    terminals.mark_shown(a1);
    terminals.mark_shown(b1);
    terminals.mark_shown(a2);
    assert_eq!(terminals.last_shown_on("A"), Some(a2));
    assert_eq!(terminals.last_shown_on("B"), Some(b1));
    let _ = terminals.remove(a2);
    assert_eq!(terminals.last_shown_on("A"), None);
    assert_eq!(terminals.last_shown_on("B"), Some(b1));
    terminals.mark_shown(a1);
    assert_eq!(terminals.last_shown_on("A"), Some(a1));
}
