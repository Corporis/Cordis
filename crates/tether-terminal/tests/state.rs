//! A terminal's state as bytes: what a second window is sent first, so a
//! fresh terminal of the same size shows what this one shows.

use tether_terminal::{Options, ScreenSize, Terminal};

fn terminal() -> Terminal {
    Terminal::with_options(ScreenSize::new(20, 5), Options::default())
}

/// A fresh terminal fed `original`'s state.
fn replica(original: &Terminal) -> Terminal {
    let mut replica = terminal();
    replica.feed(&original.state());
    replica
}

#[test]
fn a_replica_shows_the_same_screen() {
    let mut original = terminal();
    original.feed(b"$ ls\r\n\x1b[1;31mred\x1b[0m plain\r\n$ ");
    assert_eq!(replica(&original).screen(), original.screen());
}

#[test]
fn a_replica_has_the_cursor_where_it_was() {
    let mut original = terminal();
    original.feed(b"one\r\ntwo\x1b[1;2H");
    let replica = replica(&original);
    assert_eq!(replica.screen().cursor, original.screen().cursor);
}

#[test]
fn a_replica_keeps_the_modes_keys_are_encoded_against() {
    let mut original = terminal();
    // Application cursor keys and mouse reporting: what vim and htop ask for.
    original.feed(b"\x1b[?1h\x1b[?1000h\x1b[?1006h");
    assert_eq!(replica(&original).modes(), original.modes());
}

#[test]
fn a_replica_of_a_full_screen_program_is_on_the_alternate_screen() {
    let mut original = terminal();
    original.feed(b"shell line\r\n\x1b[?1049h\x1b[2J\x1b[Hfull screen");
    let replica = replica(&original);
    assert_eq!(replica.screen(), original.screen());
    assert!(replica.screen().text().contains("full screen"));
}

#[test]
fn output_after_the_state_lands_where_it_would_have() {
    let mut original = terminal();
    let mut replica = terminal();
    original.feed(b"\x1b[33mprompt> ");
    replica.feed(&original.state());

    // The style was still open: the next bytes are yellow on both sides.
    for terminal in [&mut original, &mut replica] {
        terminal.feed(b"typed");
    }
    assert_eq!(replica.screen(), original.screen());
}

#[test]
fn leaving_a_full_screen_program_shows_the_shell_it_covered() {
    // A recording terminal is the one that keeps the covered screen.
    let mut original = terminal();
    original.record_history();
    original.feed(b"shell line\r\n$ \x1b[?1049h\x1b[2J\x1b[Hfull screen");
    let mut replica = replica(&original);
    for terminal in [&mut original, &mut replica] {
        terminal.feed(b"\x1b[?1049l");
    }
    assert_eq!(replica.screen(), original.screen());
}

#[test]
fn a_replica_can_scroll_back_through_what_scrolled_away() {
    let mut original = terminal();
    for line in 0..12 {
        original.feed(format!("line {line}\r\n").as_bytes());
    }
    let mut replica = replica(&original);
    assert_eq!(replica.history_lines(), original.history_lines());
    for terminal in [&mut original, &mut replica] {
        terminal.scroll(tether_terminal::Scroll::Oldest);
    }
    assert_eq!(replica.screen(), original.screen());
}
