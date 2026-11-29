//! Synchronized output (DECSET 2026): what a program is part way through
//! drawing is not shown.

use tether_terminal::{Options, ScreenDamage, ScreenSize, Terminal};

const BEGIN: &[u8] = b"\x1b[?2026h";
const END: &[u8] = b"\x1b[?2026l";

fn terminal() -> Terminal {
    Terminal::with_options(ScreenSize::new(12, 3), Options::default())
}

#[test]
fn a_redraw_is_shown_whole() {
    let mut terminal = terminal();
    terminal.feed(b"first");
    terminal.take_frame_delta();

    terminal.feed(&[BEGIN, b"\r\x1b[2Ksec"].concat());
    assert!(terminal.holding());
    assert!(terminal.screen().text().contains("first"), "the frame it left is kept");
    assert_eq!(terminal.take_changes().screen, ScreenDamage::None);

    terminal.feed(b"ond");
    assert!(terminal.screen().text().contains("first"));
    terminal.feed(END);
    assert!(!terminal.holding());
    assert!(matches!(terminal.take_changes().screen, ScreenDamage::Rows(_)));
    assert!(terminal.screen().text().contains("second"));
}

/// Two redraws in one read: the first is complete, and is drawn while the
/// second is held.
#[test]
fn a_frame_finished_before_the_next_begins_is_captured() {
    let mut terminal = terminal();
    terminal.feed(&[BEGIN, b"one"].concat());
    assert!(terminal.take_captured());
    terminal.feed(&[b" done", END, BEGIN, b"\r\x1b[2Ktw"].concat());
    assert!(terminal.holding());
    assert!(terminal.take_captured());
    assert!(!terminal.take_captured());
    assert!(terminal.screen().text().contains("one done"));
    assert!(!terminal.screen().text().contains("tw"));
}

#[test]
fn a_hold_that_never_ends_can_be_ended() {
    let mut terminal = terminal();
    terminal.take_frame_delta();
    terminal.feed(&[BEGIN, b"stuck"].concat());
    terminal.take_frame_delta();
    terminal.end_hold();
    assert!(!terminal.holding());
    assert!(matches!(terminal.take_changes().screen, ScreenDamage::Rows(_)));
    assert!(terminal.screen().text().contains("stuck"));
}

/// A resize shows its result at once, whatever was held.
#[test]
fn a_resize_ends_a_hold() {
    let mut terminal = terminal();
    terminal.feed(&[BEGIN, b"held"].concat());
    terminal.resize(ScreenSize::new(20, 3));
    assert!(!terminal.holding());
    assert!(terminal.screen().text().contains("held"));
}
