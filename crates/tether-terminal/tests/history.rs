//! Recording is an observer: it must not alter VT behavior, even when input
//! is split inside escapes or UTF-8 and the live history buffer is full.
use tether_terminal::{Options, ScreenSize, Scroll, Terminal};

#[test]
fn recording_does_not_change_the_terminal_corpus() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    for name in ["shell", "agent", "vim", "less", "git", "dashboard", "finder", "tmux"] {
        let bytes = std::fs::read(directory.join(format!("{name}.vt"))).unwrap();
        for chunk_size in [1, 97, 4096] {
            let options = Options { scrollback_lines: 20 };
            let mut plain = Terminal::with_options(ScreenSize::new(80, 24), options);
            let mut recorded = Terminal::with_options(ScreenSize::new(80, 24), options);
            recorded.record_history();
            for chunk in bytes.chunks(chunk_size) {
                plain.feed(chunk);
                recorded.feed(chunk);
                recorded.take_history_events();
                assert_eq!(plain.take_replies(), recorded.take_replies(), "{name}");
            }
            assert_eq!(plain.screen(), recorded.screen(), "{name} chunks {chunk_size}");
            assert_eq!(plain.title(), recorded.title());
            plain.scroll(Scroll::Oldest);
            recorded.scroll(Scroll::Oldest);
            assert_eq!(plain.screen(), recorded.screen(), "{name} oldest chunks {chunk_size}");
        }
    }
}

/// Reading rows for the archive moves the viewport over them; it comes back
/// to what the person scrolled to, and the rows are the ones that went past.
#[test]
fn recording_leaves_a_scrolled_back_viewport_where_it_was() {
    let options = Options { scrollback_lines: 500 };
    let mut plain = Terminal::with_options(ScreenSize::new(12, 4), options);
    let mut recorded = Terminal::with_options(ScreenSize::new(12, 4), options);
    recorded.record_history();
    let first: String = (0..50).map(|line| format!("{line}\r\n")).collect();
    let more: String = (50..200).map(|line| format!("{line}\r\n")).collect();
    for terminal in [&mut plain, &mut recorded] {
        terminal.feed(first.as_bytes());
        terminal.scroll(Scroll::Lines(20));
        terminal.take_history_events();
        terminal.feed(more.as_bytes());
    }
    assert_eq!(plain.viewport(), recorded.viewport());
    assert!(recorded.viewport().offset > 0);
    assert_eq!(plain.screen(), recorded.screen());
    let rows: Vec<String> = recorded
        .take_history_events()
        .into_iter()
        .filter_map(|event| match event {
            tether_terminal::HistoryEvent::Row(row) => {
                Some(row.cells.iter().map(|cell| cell.text.as_str()).collect::<String>())
            }
            _ => None,
        })
        .collect();
    assert_eq!(rows.len(), 150);
    assert_eq!(rows[0].trim_end(), "47");
    assert_eq!(rows[149].trim_end(), "196");
}
