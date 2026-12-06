//! The bell, notifications and progress a program sends reach whoever
//! takes them, in the words it used.

use cordis_terminal::{Notice, Progress, ScreenSize, Terminal};

#[test]
fn bell_and_notifications_are_taken_once_in_order() {
    let mut terminal = Terminal::new(ScreenSize::new(40, 5));
    terminal.feed(b"\x07\x07\x1b]9;build done\x07\x1b]777;notify;Claude;needs input\x1b\\");
    assert_eq!(
        terminal.take_notices(),
        [
            Notice::Bell,
            Notice::Message { title: String::new(), body: "build done".into() },
            Notice::Message { title: "Claude".into(), body: "needs input".into() },
        ]
    );
    assert!(terminal.take_notices().is_empty());
}

#[test]
fn progress_is_kept_until_the_program_says_it_is_done() {
    let mut terminal = Terminal::new(ScreenSize::new(40, 5));
    assert_eq!(terminal.progress(), None);
    terminal.feed(b"\x1b]9;4;1;40\x07");
    assert_eq!(terminal.progress(), Some(Progress::Part(40)));
    terminal.feed(b"\x1b]9;4;3\x07");
    assert_eq!(terminal.progress(), Some(Progress::Going));
    terminal.feed(b"\x1b]9;4;2;70\x07");
    assert_eq!(terminal.progress(), Some(Progress::Failed(Some(70))));
    terminal.feed(b"\x1b]9;4;0\x07");
    assert_eq!(terminal.progress(), None);
}

#[test]
fn a_password_prompt_at_the_cursor_asks_for_a_secret() {
    let mut terminal = Terminal::new(ScreenSize::new(40, 5));
    terminal.feed(b"$ sudo ls\r\n[sudo] password for ada: ");
    assert!(terminal.asks_secret());
    terminal.feed(b"\r\nfile\r\n$ ");
    assert!(!terminal.asks_secret());
}

/// A command is timed from leaving its marked prompt to the prompt coming
/// back; a shell that marks nothing reports nothing.
#[test]
fn a_command_finishing_is_told_with_how_long_it_ran() {
    let mut terminal = Terminal::new(ScreenSize::new(40, 5));
    terminal.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
    assert!(terminal.take_notices().is_empty(), "the first prompt finishes nothing");
    terminal.feed(b"make\r\n\x1b]133;C\x07");
    terminal.feed(b"building\r\n");
    assert!(terminal.take_notices().is_empty());
    terminal.feed(b"\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07");
    assert!(matches!(terminal.take_notices().as_slice(), [Notice::Finished(_)]));

    let mut unmarked = Terminal::new(ScreenSize::new(40, 5));
    unmarked.feed(b"$ make\r\nbuilding\r\n$ ");
    assert!(unmarked.take_notices().is_empty());
}
