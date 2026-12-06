//! Damage is part of the contract, not an optimisation (spec §12).
//!
//! The claim these tests defend is narrow and checkable: a small mutation must
//! not cost a consumer a whole-screen diff. Asserting only "something changed"
//! would pass against an engine that reported `Full` for every keystroke,
//! which is exactly the failure worth preventing.

use cordis_terminal::{Changes, ScreenDamage, ScreenSize, Terminal};

fn terminal() -> Terminal {
    let mut term = Terminal::new(ScreenSize::new(80, 24));
    // A new terminal reports a full first paint, which is correct and not what
    // any of these tests are measuring. Drain it.
    assert_eq!(term.take_changes().screen, ScreenDamage::Full);
    term
}

fn spans(changes: &Changes) -> Vec<(u16, u16, u16)> {
    match &changes.screen {
        ScreenDamage::Rows(rows) => {
            rows.iter().map(|r| (r.row, r.first_column, r.last_column)).collect()
        }
        other => panic!("expected row damage, got {other:?}"),
    }
}

/// One character typed on one row must damage one row — and a span of two
/// cells, not the width of the screen.
///
/// Two cells rather than one because the cursor moved: where it was and where
/// it now is both have to be redrawn. That is the engine's contract as much as
/// ours, and a test that demanded one cell would be asserting a terminal that
/// leaves a cursor behind.
#[test]
fn a_single_character_damages_one_narrow_span() {
    let mut term = terminal();
    term.feed(b"x");

    assert_eq!(spans(&term.take_changes()), vec![(0, 0, 1)]);
}

#[test]
fn an_edit_far_down_the_screen_damages_only_that_row() {
    let mut term = terminal();
    term.feed(b"\x1b[10;5Hedit");

    let changes = term.take_changes();
    let damaged: Vec<u16> = match &changes.screen {
        ScreenDamage::Rows(rows) => rows.iter().map(|r| r.row).collect(),
        other => panic!("expected row damage, got {other:?}"),
    };

    // Row 0 as well as row 9: the cursor left row 0, so the cell it vacated
    // has to be repainted. Two rows out of twenty-four is the claim being
    // defended — not "only the row you typed on", which no terminal can offer.
    assert_eq!(damaged, vec![0, 9], "the edited row and the one the cursor left");
    let edited = match &changes.screen {
        ScreenDamage::Rows(rows) => *rows.iter().find(|r| r.row == 9).expect("row 9"),
        _ => unreachable!(),
    };
    // The text landed on columns 4..8, and the span reaches one cell further
    // left: a zero-width scalar attaches to the cell before the cursor, so
    // every span carries that cell with it (see `Terminal::take_changes`).
    // A cell of slack per span is the price of never under-reporting.
    assert!(
        edited.first_column >= 3 && edited.last_column <= 8,
        "expected a span around columns 4..8, got {edited:?}"
    );
}

#[test]
fn a_resize_is_a_full_frame() {
    let mut term = terminal();
    term.resize(ScreenSize::new(40, 12));
    assert!(term.take_frame_delta().full.is_some());
}

#[test]
fn release_history_keeps_the_live_screen_and_caps_the_rest() {
    use cordis_terminal::Options;
    let mut term =
        Terminal::with_options(ScreenSize::new(40, 5), Options { scrollback_lines: 100 });
    let _ = term.take_changes();
    for index in 0..40 {
        term.feed(format!("row-{index}\r\n").as_bytes());
    }
    assert!(term.history_lines() > 10, "the fixture has history to drop");
    term.release_history(4);
    assert!(term.history_lines() <= 4);
    assert!(term.screen().text().contains("row-39"));
    assert!(term.take_frame_delta().full.is_some());
}

#[test]
fn damage_is_taken_not_repeated() {
    let mut term = terminal();
    term.feed(b"x");

    assert!(!term.take_changes().is_empty());
    assert!(term.take_changes().is_empty());
}

/// A full-screen redraw is allowed to say "everything", but the common case —
/// a prompt redrawn after a keystroke — must not.
#[test]
fn a_prompt_redraw_does_not_invalidate_the_screen() {
    let mut term = terminal();
    term.feed(b"$ ls -la");
    let _ = term.take_changes();

    // Backspace over a character and retype, the way line editing does.
    term.feed(b"\x08 \x08x");

    let changes = term.take_changes();
    match &changes.screen {
        ScreenDamage::Rows(rows) => {
            assert_eq!(rows.len(), 1, "one row touched, got {rows:?}");
        }
        other => panic!("line editing must not invalidate the screen, got {other:?}"),
    }
}

/// A zero-width scalar changes the cell *before* the cursor, and the engine
/// reports the cursor's column. Found by `fuzz/terminal_damage`: a frontend
/// that redrew only the reported column left a family emoji drawn as three
/// separate people (spec §12).
#[test]
fn a_zero_width_joiner_damages_the_cell_it_joined() {
    let mut term = terminal();
    term.feed("👨\u{200d}👩".as_bytes());
    let _ = term.take_changes();

    // The joiner alone: it attaches to the 👩 at columns 2..3, while the
    // cursor sits at column 4.
    term.feed("\u{200d}".as_bytes());

    let damaged = spans(&term.take_changes());
    assert!(
        damaged.iter().any(|(row, first, last)| *row == 0 && *first <= 2 && *last >= 2),
        "the joined cell starts at column 2; damage was {damaged:?}"
    );
}

/// Text that wraps on the bottom row, when a scroll region stops above it,
/// starts that row over in place — and the cell it wrapped from was written
/// without the engine reporting it. Found by `fuzz/terminal_damage`: a
/// frontend that redrew only what it was told left the last column blank.
#[test]
fn a_wrap_on_a_bottom_row_outside_the_scroll_region_damages_the_last_column() {
    let mut term = terminal();
    // Region rows 1..22, then the cursor at column 79 of row 24 — where the
    // engine remembers it, so only the column after it can go unreported.
    term.feed(b"\x1b[1;22r\x1b[24;78Ha");
    let _ = term.take_changes();

    // `b` and `c` fill columns 79 and 80, and `d` wraps — back to column 1
    // of the same row.
    term.feed(b"bcd");

    let changes = term.take_changes();
    assert!(term.screen().text().lines().nth(23).is_some_and(|row| row.ends_with("abc")));
    let damaged = spans(&changes);
    assert!(
        damaged.iter().any(|(row, _, last)| *row == 23 && *last == 79),
        "column 80 of the bottom row was written; damage was {damaged:?}"
    );
}
