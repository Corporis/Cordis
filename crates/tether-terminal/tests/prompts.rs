//! Prompts the far side marks (OSC 133): moving between them, and the
//! output of the command before the one in front.

use tether_terminal::{ScreenSize, Scroll, Terminal};

/// `commands` commands, the n-th printing n lines, then a waiting prompt.
fn session(commands: usize) -> Terminal {
    let mut terminal = Terminal::new(ScreenSize::new(20, 5));
    for command in 0..commands {
        terminal.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
        terminal.feed(format!("cmd{command}\r\n\x1b]133;C\x07").as_bytes());
        for line in 0..command {
            terminal.feed(format!("out{command}.{line}\r\n").as_bytes());
        }
        terminal.feed(b"\x1b]133;D;0\x07");
    }
    terminal.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
    terminal
}

fn top_line(terminal: &Terminal) -> String {
    terminal.screen().row_text(0).trim_end().to_owned()
}

#[test]
fn prompts_are_visited_newest_first_and_back() {
    let mut terminal = session(4);
    assert!(terminal.jump_to_prompt(true));
    assert_eq!(top_line(&terminal), "$ cmd3");
    assert!(terminal.jump_to_prompt(true));
    assert_eq!(top_line(&terminal), "$ cmd2");
    assert!(terminal.jump_to_prompt(true));
    assert!(terminal.jump_to_prompt(true));
    assert_eq!(top_line(&terminal), "$ cmd0");
    assert!(!terminal.jump_to_prompt(true), "nothing before the first");
    assert!(terminal.jump_to_prompt(false));
    assert_eq!(top_line(&terminal), "$ cmd1");
}

#[test]
fn a_scroll_starts_the_walk_again_from_where_the_screen_is() {
    let mut terminal = session(4);
    terminal.jump_to_prompt(true);
    terminal.jump_to_prompt(true);
    terminal.scroll(Scroll::Live);
    assert!(terminal.jump_to_prompt(true));
    assert_eq!(top_line(&terminal), "$ cmd3");
}

#[test]
fn the_last_output_is_the_command_before_the_prompt() {
    let mut terminal = session(4);
    assert_eq!(terminal.last_output().as_deref(), Some("out3.0\nout3.1\nout3.2"));
    let mut quiet = session(1);
    assert_eq!(quiet.last_output(), None, "cmd0 printed nothing");
}

#[test]
fn unmarked_output_has_no_prompts() {
    let mut terminal = Terminal::new(ScreenSize::new(20, 5));
    for line in 0..20 {
        terminal.feed(format!("$ line{line}\r\n").as_bytes());
    }
    assert!(!terminal.jump_to_prompt(true));
    assert_eq!(terminal.last_output(), None);
}
