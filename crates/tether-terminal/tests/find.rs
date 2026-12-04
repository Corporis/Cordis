//! Finding text on the screen and in the history behind it.

use tether_terminal::{Found, FoundSpan, ScreenSize, Terminal};

fn terminal_with(lines: usize) -> Terminal {
    let mut terminal = Terminal::new(ScreenSize::new(20, 4));
    for line in 0..lines {
        terminal.feed(format!("line {line}\r\n").as_bytes());
    }
    terminal
}

#[test]
fn a_needle_is_found_on_screen_and_in_history_newest_first() {
    let mut terminal = terminal_with(30);
    terminal.feed(b"needle here");
    let found = terminal.find(Some("NEEDLE"));
    assert_eq!(found, Found { total: 1, chosen: Some(0) });
    let view = terminal.found_in_view();
    assert_eq!(view.chosen, vec![FoundSpan { row: 3, start: 0, end: 6 }]);
    assert_eq!(view.all, view.chosen);
}

#[test]
fn stepping_older_moves_the_viewport_to_the_match() {
    let mut terminal = terminal_with(0);
    terminal.feed(b"old match\r\n");
    for line in 0..30 {
        terminal.feed(format!("filler {line}\r\n").as_bytes());
    }
    terminal.feed(b"new match");
    assert_eq!(terminal.find(Some("match")).total, 2);
    assert!(terminal.viewport().is_live(), "the newest is on the live screen");
    let found = terminal.find_step(true);
    assert_eq!(found.chosen, Some(1));
    assert!(!terminal.viewport().is_live(), "the viewport went back to the old one");
    let view = terminal.found_in_view();
    assert_eq!(view.chosen.len(), 1);
    assert_eq!((view.chosen[0].start, view.chosen[0].end), (4, 9));
    // Wrapping: past the oldest is the newest again.
    assert_eq!(terminal.find_step(true).chosen, Some(0));
    assert_eq!(terminal.find_step(false).chosen, Some(1));
}

#[test]
fn nothing_found_and_no_needle_are_quiet() {
    let mut terminal = terminal_with(3);
    assert_eq!(terminal.find(Some("absent")), Found { total: 0, chosen: None });
    assert!(terminal.found_in_view().all.is_empty());
    terminal.find(Some("line"));
    assert_eq!(terminal.find(None), Found::default());
    assert_eq!(terminal.found(), Found::default());
    assert!(terminal.found_in_view().all.is_empty());
}

#[test]
fn output_written_while_looking_is_counted() {
    let mut terminal = terminal_with(0);
    terminal.feed(b"one\r\n");
    assert_eq!(terminal.find(Some("one")).total, 1);
    terminal.feed(b"one more");
    assert_eq!(terminal.found().total, 2);
}
