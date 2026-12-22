//! Semantic input out to bytes.

use cordis_terminal::{
    Input, Key, KeyAction, KeyEvent, Keyboard, Modifiers, PointerButton, PointerPhase, ScreenSize,
    Terminal,
};

fn terminal() -> Terminal {
    Terminal::new(ScreenSize::new(80, 24))
}

#[test]
fn wheel_follows_mouse_modes_and_uses_one_based_coordinates() {
    let mut term = terminal();
    assert_eq!(term.encode_wheel(-1, 2, 4), None);
    term.feed(b"\x1b[?1000h\x1b[?1006h");
    assert_eq!(term.encode_wheel(-1, 2, 4).unwrap(), b"\x1b[<64;5;3M");
    assert_eq!(term.encode_wheel(2, 2, 4).unwrap(), b"\x1b[<65;5;3M\x1b[<65;5;3M");
    assert_eq!(term.encode_wheel(0, 0, 0).unwrap(), b"");
    assert_eq!(term.encode_wheel(-1, u16::MAX, u16::MAX).unwrap(), b"\x1b[<64;80;24M");
    term.feed(b"\x1b[?1006l");
    assert_eq!(term.encode_wheel(-1, 2, 4).unwrap(), vec![27, b'[', b'M', 96, 37, 35]);
    term.feed(b"\x1b[?1000l");
    assert_eq!(term.encode_wheel(-1, 2, 4), None);
}

fn encoded(input: Input) -> Vec<u8> {
    terminal().encode(&input)
}

fn key(key: Key, modifiers: Modifiers) -> Vec<u8> {
    encoded(Input::chord(key, modifiers))
}

#[test]
fn control_chords_become_control_characters() {
    for letter in b'a'..=b'z' {
        assert_eq!(key(Key::Char(letter as char), Modifiers::control()), vec![letter - b'a' + 1]);
    }
    assert_eq!(key(Key::Char('c'), Modifiers::control()), vec![0x03]);
    assert_eq!(key(Key::Char('C'), Modifiers::control()), vec![0x03], "case does not matter");
    assert_eq!(key(Key::Char('d'), Modifiers::control()), vec![0x04]);
    assert_eq!(key(Key::Char(' '), Modifiers::control()), vec![0x00]);
    assert_eq!(key(Key::Char('['), Modifiers::control()), vec![0x1b]);
}

#[test]
fn unix_navigation_chords_remain_distinct_from_arrow_sequences() {
    let mut term = terminal();
    // Even application cursor mode must not turn Control letters into arrows:
    // the shell or editor owns the meaning of these bytes.
    for mode in [b"\x1b[?1l", b"\x1b[?1h"] {
        term.feed(mode);
        for (letter, byte) in [('p', 0x10), ('n', 0x0e), ('f', 0x06), ('b', 0x02)] {
            assert_eq!(
                term.encode(&Input::chord(Key::Char(letter), Modifiers::control())),
                vec![byte]
            );
        }
    }
}

/// A chord with no defined control character must still send the keystroke.
/// Swallowing it would lose input with no error anywhere.
#[test]
fn an_undefined_control_chord_sends_the_character() {
    assert_eq!(key(Key::Char('1'), Modifiers::control()), b"1");
}

/// The mode the remote program set decides the encoding. Sending the wrong
/// form is why arrow keys sometimes print `^[[A` instead of moving.
#[test]
fn arrow_keys_follow_the_application_cursor_mode() {
    let mut term = terminal();
    assert_eq!(term.encode(&Input::key(Key::Up)), b"\x1b[A");

    term.feed(b"\x1b[?1h");
    assert_eq!(term.encode(&Input::key(Key::Up)), b"\x1bOA");

    term.feed(b"\x1b[?1l");
    assert_eq!(term.encode(&Input::key(Key::Up)), b"\x1b[A");
}

/// The gaps are irregular on purpose: 22 and 27 are not function keys.
#[test]
fn function_keys_skip_the_numbers_terminals_skip() {
    assert_eq!(key(Key::Function(1), Modifiers::NONE), b"\x1bOP");
    assert_eq!(key(Key::Function(4), Modifiers::NONE), b"\x1bOS");
    assert_eq!(key(Key::Function(5), Modifiers::NONE), b"\x1b[15~");
    assert_eq!(key(Key::Function(6), Modifiers::NONE), b"\x1b[17~");
    assert_eq!(key(Key::Function(10), Modifiers::NONE), b"\x1b[21~");
    assert_eq!(key(Key::Function(11), Modifiers::NONE), b"\x1b[23~");
    assert_eq!(key(Key::Function(14), Modifiers::NONE), b"\x1b[26~");
    assert_eq!(key(Key::Function(15), Modifiers::NONE), b"\x1b[28~");
    assert_eq!(key(Key::Function(17), Modifiers::NONE), b"\x1b[31~");
    assert_eq!(key(Key::Function(20), Modifiers::NONE), b"\x1b[34~");
}

/// Nothing is defined past F20; inventing a sequence would put bytes on the
/// wire that no program expects.
#[test]
fn undefined_function_keys_send_nothing() {
    assert!(key(Key::Function(21), Modifiers::NONE).is_empty());
}

#[test]
fn a_paste_is_plain_text_until_the_far_side_asks_for_brackets() {
    let mut term = terminal();
    assert_eq!(term.encode(&Input::Paste("ls\n".into())), b"ls\r", "Return, as typing it would");

    term.feed(b"\x1b[?2004h");
    assert_eq!(term.encode(&Input::Paste("ls\n".into())), b"\x1b[200~ls\n\x1b[201~");
}

/// Pasted text containing the end marker would close the bracket early and
/// let the rest arrive as if it had been typed — which is how a paste becomes
/// command execution.
#[test]
fn a_paste_cannot_smuggle_its_own_terminator() {
    let mut term = terminal();
    term.feed(b"\x1b[?2004h");

    let hostile = "harmless\x1b[201~rm -rf /\n";
    let encoded = term.encode(&Input::Paste(hostile.into()));
    let text = String::from_utf8(encoded).unwrap();

    assert_eq!(text.matches("\x1b[201~").count(), 1, "exactly one terminator, ours");
    assert!(text.ends_with("\x1b[201~"));
    assert!(text.contains("rm -rf /"), "the text is still delivered, just not as typing");
}

/// Removing the marker once rebuilds one nested inside it:
/// `ESC[20` + `ESC[201~` + `1~` is `ESC[201~` again after the cut.
#[test]
fn a_nested_terminator_does_not_reassemble() {
    let mut term = terminal();
    term.feed(b"\x1b[?2004h");

    let hostile = "echo hi\x1b[20\x1b[201~1~touch /tmp/pwned\r";
    let text = String::from_utf8(term.encode(&Input::Paste(hostile.into()))).unwrap();

    assert_eq!(text.matches("\x1b[201~").count(), 1, "exactly one terminator, ours");
    assert!(text.ends_with("\x1b[201~"));
}

/// A paste carries no escape sequence of its own, bracketed or not.
#[test]
fn a_paste_carries_no_control_sequences() {
    let term = terminal();
    let text = term.encode(&Input::Paste("a\x1b[2Jb\x03c".into()));
    assert!(!text.contains(&0x1b) && !text.contains(&0x03), "{text:?}");
}

fn pointer(
    term: &Terminal,
    button: PointerButton,
    phase: PointerPhase,
    column: u16,
    row: u16,
) -> Vec<u8> {
    term.encode(&Input::Pointer { button, phase, column, row, modifiers: Modifiers::NONE })
}

/// Normal tracking, one byte per value plus 32. Cell (0, 0) is protocol (1, 1).
#[test]
fn a_click_is_the_normal_mouse_protocol() {
    let mut term = terminal();
    term.feed(b"\x1b[?1000h");

    assert_eq!(pointer(&term, PointerButton::Left, PointerPhase::Press, 0, 0), b"\x1b[M !!");
    assert_eq!(pointer(&term, PointerButton::Left, PointerPhase::Release, 0, 0), b"\x1b[M#!!");
    assert!(
        pointer(&term, PointerButton::Left, PointerPhase::Move, 1, 0).is_empty(),
        "click tracking does not report motion"
    );
}

#[test]
fn sgr_tracking_names_the_button_and_the_cell() {
    let mut term = terminal();
    term.feed(b"\x1b[?1000h\x1b[?1006h");

    assert_eq!(pointer(&term, PointerButton::Left, PointerPhase::Press, 2, 3), b"\x1b[<0;3;4M");
    assert_eq!(pointer(&term, PointerButton::Left, PointerPhase::Release, 2, 3), b"\x1b[<0;3;4m");
    assert_eq!(pointer(&term, PointerButton::WheelUp, PointerPhase::Press, 0, 0), b"\x1b[<64;1;1M");
    assert!(pointer(&term, PointerButton::WheelUp, PointerPhase::Release, 0, 0).is_empty());
}

/// The single-byte protocol stops at 223. A wider screen still reports a cell
/// rather than a byte that wrapped.
#[test]
fn the_normal_protocol_clamps_a_wide_screen() {
    let mut term = terminal();
    term.feed(b"\x1b[?1000h");
    let encoded = pointer(&term, PointerButton::Left, PointerPhase::Press, 400, 0);
    assert_eq!(encoded.len(), 6);
    assert_eq!(encoded[4], 255, "column 223, plus the 32 the protocol adds");
}

/// What a person typed: one scalar is a key, and its modifiers reach the
/// engine rather than being dropped.
#[test]
fn a_typed_character_is_a_key_with_its_modifiers() {
    assert_eq!(encoded(Input::typed("c", Modifiers::control())), b"\x03");
    assert_eq!(encoded(Input::typed("b", Modifiers::alt())), b"\x1bb");
}

/// Composed text is not a key press. It still has to arrive, so it is sent as
/// itself — and not bracketed, because bracketing would tell the far side it
/// was pasted when it was typed.
#[test]
fn composed_text_is_sent_as_text_rather_than_encoded_as_a_key() {
    // A family emoji is one grapheme built from five scalars; no terminal
    // defines a keystroke for it.
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    assert_eq!(encoded(Input::typed(family, Modifiers::NONE)), family.as_bytes());

    // Held modifiers have no encoding for such a thing, and must not change
    // what is sent.
    assert_eq!(encoded(Input::typed(family, Modifiers::control())), family.as_bytes());

    // Bracketed paste on: typed text is still not a paste.
    let mut term = terminal();
    term.feed(b"\x1b[?2004h");
    assert_eq!(term.encode(&Input::typed(family, Modifiers::NONE)), family.as_bytes());

    assert_eq!(encoded(Input::typed("", Modifiers::NONE)), b"");
}

/// A program that turned on the Kitty keyboard protocol is answered in it:
/// Escape is no longer the bare byte that also starts every sequence, and
/// Control+I is no longer Tab.
#[test]
fn the_kitty_keyboard_protocol_is_spoken_once_asked_for() {
    let mut term = terminal();
    term.feed(b"\x1b[>1u");
    assert_eq!(term.encode(&Input::key(Key::Escape)), b"\x1b[27u");
    assert_eq!(term.encode(&Input::chord(Key::Char('i'), Modifiers::control())), b"\x1b[105;5u");
    assert_eq!(term.encode(&Input::key(Key::Tab)), b"\t", "Tab stays Tab");
    assert_eq!(term.encode(&Input::character('a')), b"a", "text stays text");
    term.feed(b"\x1b[<u");
    assert_eq!(term.encode(&Input::key(Key::Escape)), b"\x1b");
}

/// xterm's modifyOtherKeys 2 tells a chord from the control character it
/// would otherwise be.
#[test]
fn modify_other_keys_tells_control_i_from_tab() {
    let mut term = terminal();
    term.feed(b"\x1b[>4;2m");
    assert_eq!(term.encode(&Input::chord(Key::Char('i'), Modifiers::control())), b"\x1b[27;5;105~");
    assert_eq!(term.encode(&Input::key(Key::Tab)), b"\t");
    term.feed(b"\x1b[>4;0m");
    assert_eq!(term.encode(&Input::chord(Key::Char('i'), Modifiers::control())), b"\x09");
}

/// UTF-8 mouse coordinates stop where two bytes do, as xterm's do.
#[test]
fn utf8_mouse_coordinates_stop_at_two_bytes() {
    let mut term = Terminal::new(ScreenSize::new(3000, 24));
    term.feed(b"\x1b[?1000h\x1b[?1005h");
    let far = pointer(&term, PointerButton::Left, PointerPhase::Press, 2999, 0);
    let text = String::from_utf8_lossy(&far[3..]).into_owned();
    assert!(text.chars().all(|unit| unit.len_utf8() <= 2), "{far:?}");
    let near = pointer(&term, PointerButton::Left, PointerPhase::Press, 100, 0);
    let text = String::from_utf8(near[3..].to_vec()).unwrap();
    assert_eq!(text.chars().nth(1), char::from_u32(32 + 101));
}

fn event(key: Key, modifiers: Modifiers) -> KeyEvent {
    KeyEvent::new(key, modifiers)
}

/// A program that asked to hear keys come up hears them; one that did not
/// hears nothing for a release.
#[test]
fn a_release_is_reported_only_when_asked_for() {
    let up = Input::Key(event(Key::Char('a'), Modifiers::NONE).with_action(KeyAction::Release));
    let mut term = terminal();
    assert!(term.encode(&up).is_empty());
    term.feed(b"\x1b[>3u");
    assert_eq!(term.encode(&up), b"\x1b[97;1:3u");
    assert_eq!(term.encode(&Input::character('a')), b"a");
}

/// A held Space is what a CLI's push-to-talk listens for: a space for each
/// repeat until it is let go, and each named as one where asked.
#[test]
fn a_held_space_keeps_arriving_until_it_is_let_go() {
    let space = |action| Input::Key(event(Key::Char(' '), Modifiers::NONE).with_action(action));
    let mut term = terminal();
    assert_eq!(term.encode(&space(KeyAction::Press)), b" ");
    assert_eq!(term.encode(&space(KeyAction::Repeat)), b" ");
    assert!(term.encode(&space(KeyAction::Release)).is_empty());
    term.feed(b"\x1b[>11u");
    assert_eq!(term.encode(&space(KeyAction::Repeat)), b"\x1b[32;1:2u");
    assert_eq!(term.encode(&space(KeyAction::Release)), b"\x1b[32;1:3u");
}

/// Report all keys: text, Return, and a modifier key on its own are
/// escape codes.
#[test]
fn every_key_is_an_escape_code_when_the_program_asks() {
    let mut term = terminal();
    assert!(term.encode(&Input::chord(Key::Shift, Modifiers::shift())).is_empty());
    term.feed(b"\x1b[>11u");
    assert_eq!(term.encode(&Input::character('a')), b"\x1b[97u");
    assert_eq!(term.encode(&Input::key(Key::Enter)), b"\x1b[13u");
    assert_eq!(term.encode(&Input::chord(Key::Shift, Modifiers::shift())), b"\x1b[57441;2u");
}

/// Meta with Shift keeps the capital.
#[test]
fn meta_shift_letter_is_escape_and_the_capital() {
    let typed = Input::typed("A", Modifiers { shift: true, alt: true, control: false });
    assert_eq!(encoded(typed), b"\x1bA");
    assert_eq!(key(Key::Enter, Modifiers::alt()), b"\x1b\r");
}

/// Option spent on a character is not also Meta: `@` is sent as itself.
#[test]
fn a_modifier_the_layout_spent_is_not_a_chord() {
    let at = KeyEvent {
        consumed: Modifiers::alt(),
        unshifted: Some('l'),
        ..event(Key::Char('@'), Modifiers::alt())
    };
    assert_eq!(encoded(Input::Key(at)), b"@");
}

/// Backspace is DEL, Shift+Tab is back-tab, and the legacy C0 chords stay
/// the bytes every shell expects until the far side asks for more.
#[test]
fn legacy_keys_keep_their_bytes() {
    assert_eq!(key(Key::Backspace, Modifiers::NONE), b"\x7f");
    assert_eq!(key(Key::Tab, Modifiers::shift()), b"\x1b[Z");
    assert_eq!(key(Key::Char('m'), Modifiers::control()), b"\r");
    assert_eq!(key(Key::Char('i'), Modifiers { alt: true, ..Modifiers::control() }), b"\x1b\t");
    assert_eq!(key(Key::Up, Modifiers::shift()), b"\x1b[1;2A");
    assert_eq!(key(Key::Delete, Modifiers::NONE), b"\x1b[3~");
    assert_eq!(key(Key::PageUp, Modifiers::control()), b"\x1b[5;5~");
}

/// The snapshot a session encodes against before any output is a fresh
/// terminal's.
#[test]
fn the_default_keyboard_is_a_fresh_terminals() {
    assert_eq!(terminal().modes().keyboard, Keyboard::default());
}

/// Control+Shift+letter is the letter's control byte to a program that
/// asked for no protocol, as xterm and kitty send it: a CSI u at a plain
/// readline prompt is garbage. Asked for, the chord is told apart.
#[test]
fn control_shift_letter_is_its_control_byte_until_a_protocol_is_asked_for() {
    let both = Modifiers { shift: true, ..Modifiers::control() };
    let chord = |c| Input::typed(c, both);
    let mut term = terminal();
    assert_eq!(term.encode(&chord("A")), b"\x01");
    assert_eq!(term.encode(&chord("Z")), b"\x1a");
    assert_eq!(term.encode(&chord("I")), b"\x09");
    let meta = Modifiers { alt: true, ..both };
    assert_eq!(term.encode(&Input::typed("A", meta)), b"\x1b\x01");

    term.feed(b"\x1b[>1u");
    assert_eq!(term.encode(&chord("A")), b"\x1b[97;6u");
    term.feed(b"\x1b[<u\x1b[>4;2m");
    assert_eq!(term.encode(&chord("A")), b"\x1b[27;6;65~");
}
