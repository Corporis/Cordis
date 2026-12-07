//! The Windows shell, ConPTY and VT screen through the public session API.
#![cfg(windows)]

use std::time::Duration;

use cordis_core::local_shell::Command;
use cordis_core::terminal::{Input, Key, ScreenSize};
use cordis_core::{Local, TerminalSession};

async fn wait_for_text(session: &TerminalSession, predicate: impl Fn(&str) -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !predicate(&session.screen().text()) {
            assert!(session.changed().await, "the local shell exited");
        }
    })
    .await
    .expect("ConPTY output appeared on the terminal screen");
}

#[tokio::test]
async fn cmd_prompt_and_output_reach_the_screen() {
    let session = Local::running(Command::new("cmd.exe").arg("/D").arg("/Q"))
        .size(ScreenSize::new(100, 30))
        .open()
        .await
        .unwrap();
    assert_eq!(session.local_program(), Some("cmd.exe"));
    wait_for_text(&session, |text| text.contains('>')).await;
    session.send(&Input::Paste("echo cordis^_pty^_screen".to_owned())).unwrap();
    session.send(&Input::key(Key::Enter)).unwrap();
    wait_for_text(&session, |text| text.lines().any(|line| line.trim() == "cordis_pty_screen"))
        .await;
}

#[tokio::test]
async fn cmd_handles_a_multiline_paste_with_mixed_line_endings() {
    let session = Local::running(Command::new("cmd.exe").arg("/D").arg("/Q"))
        .size(ScreenSize::new(100, 30))
        .open()
        .await
        .unwrap();
    wait_for_text(&session, |text| text.contains('>')).await;
    session
        .send(&Input::Paste(
            "echo cordis^_paste^_first\necho cordis^_paste^_second\r\necho cordis^_paste^_third"
                .into(),
        ))
        .unwrap();
    session.send(&Input::key(Key::Enter)).unwrap();
    wait_for_text(&session, |text| {
        ["cordis_paste_first", "cordis_paste_second", "cordis_paste_third"]
            .into_iter()
            .all(|expected| text.lines().any(|line| line.trim() == expected))
    })
    .await;
    session.close().await.unwrap();
}
