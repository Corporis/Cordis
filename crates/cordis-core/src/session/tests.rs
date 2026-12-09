use std::time::Duration;

use cordis_terminal::Key;

use super::*;
use crate::producer::{Output, ProducerError};

/// What a producer was told of the window.
type Size = (ScreenSize, Option<[u32; 2]>);

/// A shell that prints what the test sends it and records what it is
/// sent, in order.
struct Probe {
    output: tokio::sync::mpsc::UnboundedReceiver<Output>,
    writes: Arc<Mutex<Vec<u8>>>,
    sizes: Arc<Mutex<Vec<Size>>>,
}

impl Producer for Probe {
    async fn write(&mut self, bytes: Vec<u8>) -> Result<(), ProducerError> {
        self.writes.lock().unwrap().extend(bytes);
        Ok(())
    }
    async fn resize(
        &mut self,
        size: ScreenSize,
        cell: Option<[u32; 2]>,
    ) -> Result<(), ProducerError> {
        self.sizes.lock().unwrap().push((size, cell));
        Ok(())
    }
    async fn next_output(&mut self) -> Option<Output> {
        self.output.recv().await
    }
    async fn close(self) {}
}

fn probe() -> (TerminalSession, tokio::sync::mpsc::UnboundedSender<Output>, Arc<Mutex<Vec<u8>>>) {
    let (sender, output) = tokio::sync::mpsc::unbounded_channel();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let session = TerminalSession::start(
        Probe { output, writes: Arc::clone(&writes), sizes: Arc::default() },
        ScreenSize::new(20, 4),
        Options::default(),
    );
    (session, sender, writes)
}

async fn printed(
    session: &TerminalSession,
    sender: &tokio::sync::mpsc::UnboundedSender<Output>,
    bytes: &[u8],
) {
    let before = session.shared.generation.load(Ordering::Relaxed);
    sender.send(Output::Bytes(bytes.to_vec())).unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while session.shared.generation.load(Ordering::Relaxed) == before {
            session.changed().await;
        }
    })
    .await
    .expect("the pump fed the bytes");
}

async fn received(writes: &Mutex<Vec<u8>>, expected: &[u8]) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while writes.lock().unwrap().as_slice() != expected {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("sent {:?}, wanted {:?}", writes.lock().unwrap(), expected));
}

/// The parser holding the terminal — a long feed during a `cat` — does
/// not hold up typing, and the keys still go out in order, encoded
/// against the modes the program set.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typing_does_not_wait_for_the_parser() {
    let (session, sender, writes) = probe();
    // Application cursor keys, then enough lines to scroll back over.
    printed(&session, &sender, b"\x1b[?1h1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8").await;
    session.scroll(Scroll::PageUp);
    assert!(session.viewport().offset > 0, "scrolled back before typing");

    let busy = session.shared.terminal.lock().unwrap();
    let (done, finished) = std::sync::mpsc::channel();
    let sent = std::thread::scope(|scope| {
        scope.spawn(|| {
            session.send(&Input::character('a')).unwrap();
            session.send(&Input::key(Key::Up)).unwrap();
            session.send(&Input::character('b')).unwrap();
            done.send(()).unwrap();
        });
        let sent = finished.recv_timeout(Duration::from_secs(1));
        // Released before asserting, so a regression fails rather than
        // deadlocking the scope.
        drop(busy);
        sent
    });
    assert!(sent.is_ok(), "send waited for the terminal lock");

    received(&writes, b"a\x1bOAb").await;
    assert_eq!(session.viewport().offset, 0, "typing returned to the live screen");
}

/// Unbracketed, a line break is the Return typing it would send — once for
/// CRLF — on every connection, a Windows console's included.
#[tokio::test]
async fn a_plain_paste_uses_one_return_per_line_break() {
    let (session, sender, writes) = probe();
    let text = "甲\nsecond\r\nthird\rfourth\n\n";
    let paste = Input::Paste(text.into());
    session.send(&paste).unwrap();
    received(&writes, "甲\rsecond\rthird\rfourth\r\r".as_bytes()).await;
    writes.lock().unwrap().clear();

    printed(&session, &sender, b"\x1b[?2004h").await;
    session.send(&paste).unwrap();
    let bracketed = format!("\x1b[200~{text}\x1b[201~");
    received(&writes, bracketed.as_bytes()).await;
}

/// A wheel that scrolls this side's history wakes the repaint loop, as
/// `scroll` does. Without it the viewport moved and nothing redrew.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wheel_over_history_is_a_change() {
    let (session, sender, _) = probe();
    printed(&session, &sender, b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8").await;
    let before = session.shared.generation.load(Ordering::Relaxed);
    session.wheel(-2, 0, 0, false).unwrap();
    assert_eq!(session.viewport().offset, 2, "two lines back into history");
    assert!(session.shared.generation.load(Ordering::Relaxed) > before, "the loop was told");
}

/// Composed text is typing too: it returns to the live screen as a key
/// does, and is sent as itself. It used to bypass `send`, so an emoji typed
/// while reading history landed somewhere off screen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn composed_text_returns_to_the_live_screen() {
    let (session, sender, writes) = probe();
    printed(&session, &sender, b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8").await;
    session.scroll(Scroll::PageUp);
    assert!(session.viewport().offset > 0, "scrolled back before typing");

    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    session.send(&Input::typed(family, cordis_terminal::Modifiers::control())).unwrap();

    received(&writes, family.as_bytes()).await;
    assert_eq!(session.viewport().offset, 0, "typing returned to the live screen");
}

/// A key coming up, which no program here asked to hear, sends nothing and
/// is not typing: the history being read stays on screen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_that_sends_nothing_leaves_the_history_in_view() {
    use cordis_terminal::{KeyAction, KeyEvent, Modifiers};
    let (session, sender, writes) = probe();
    printed(&session, &sender, b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8").await;
    session.scroll(Scroll::PageUp);
    let offset = session.viewport().offset;
    assert!(offset > 0, "scrolled back");

    let up = KeyEvent::new(Key::Char('a'), Modifiers::NONE).with_action(KeyAction::Release);
    session.send(&Input::Key(up)).unwrap();
    session.send(&Input::chord(Key::Shift, Modifiers::shift())).unwrap();
    assert_eq!(session.viewport().offset, offset, "still where it was read");
    assert!(writes.lock().unwrap().is_empty(), "nothing was sent");
}

/// A program part way through a synchronized redraw (DECSET 2026) is not a
/// change; finishing is one, and one that never finishes is shown anyway.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_frame_is_not_a_change_until_it_is_whole_or_late() {
    let (session, sender, _) = probe();
    printed(&session, &sender, b"first").await;
    let before = session.shared.generation.load(Ordering::Relaxed);

    sender.send(Output::Bytes(b"\x1b[?2026h\r\x1b[2Ksec".to_vec())).unwrap();
    received_by_terminal(&session).await;
    // Beginning to hold is a frame finished: the one left on screen.
    assert!(session.shared.generation.load(Ordering::Relaxed) <= before + 1);
    assert!(session.screen().text().contains("first"));
    printed(&session, &sender, b"ond\x1b[?2026l").await;
    assert!(session.screen().text().contains("second"));

    sender.send(Output::Bytes(b"\x1b[?2026h\r\x1b[2Kstuck".to_vec())).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !session.screen().text().contains("stuck") {
            session.changed().await;
        }
    })
    .await
    .expect("a hold that never ends is ended");
}

async fn received_by_terminal(session: &TerminalSession) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while !session.shared.lock().holding() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the pump fed the bytes");
}

/// What a frame asks of a session does not wait for the disk, however long
/// the archive's transaction takes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn drawing_does_not_wait_for_the_archive() {
    let directory =
        std::env::temp_dir().join(format!("cordis-busy-archive-{}", std::process::id()));
    let archive = crate::history::HistoryArchive::create(&directory, None).unwrap();
    let (sender, output) = tokio::sync::mpsc::unbounded_channel();
    let session = TerminalSession::start_recorded(
        Probe { output, writes: Arc::default(), sizes: Arc::default() },
        ScreenSize::new(20, 4),
        Options::default(),
        Some(archive),
    );
    // Another writer holds the database: the archive's own waits for it.
    let other = rusqlite::Connection::open(directory.join("history.sqlite")).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    printed(&session, &sender, b"1\r\n2\r\n3\r\n4\r\n5\r\n6").await;
    // Long enough for a checkpoint to begin and stay waiting.
    tokio::time::sleep(Duration::from_millis(600)).await;

    let started = std::time::Instant::now();
    session.update();
    session.history_error();
    printed(&session, &sender, b"\r\n7").await;
    assert!(started.elapsed() < Duration::from_millis(500), "waited for the disk");
    assert!(session.screen().text().contains('7'));

    other.execute_batch("COMMIT").unwrap();
    drop(other);
    session.close().await.unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}

/// The far side hears the cell's pixels with the size, once for both, and a
/// program in mode 2048 hears it in band without printing anything first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fitting_tells_the_far_side_how_big_a_cell_is() {
    let (_sender, output) = tokio::sync::mpsc::unbounded_channel();
    let (writes, sizes) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
    let session = TerminalSession::start(
        Probe { output, writes: Arc::clone(&writes), sizes: Arc::clone(&sizes) },
        ScreenSize::new(20, 4),
        Options::default(),
    );
    session.shared.lock().feed(b"\x1b[?2048h");
    session.shared.lock().take_replies();
    session.fit(ScreenSize::new(30, 5), Some([9, 18])).unwrap();
    received(&writes, b"\x1b[48;5;30;90;270t").await;
    session.resize(ScreenSize::new(40, 5)).unwrap();
    received(&writes, b"\x1b[48;5;30;90;270t\x1b[48;5;40;90;360t").await;
    assert_eq!(
        *sizes.lock().unwrap(),
        [
            (ScreenSize::new(30, 5), Some([9, 18])),
            // The cell stays what it was.
            (ScreenSize::new(40, 5), Some([9, 18])),
        ]
    );
}

// MARK: - A second window

/// What a share hands over before `deadline`, or nothing.
async fn shared_output(share: &mut Share) -> Option<Vec<u8>> {
    tokio::time::timeout(Duration::from_secs(2), share.next_output())
        .await
        .expect("the share heard something")
}

/// A second window is given the screen as it is, then every byte after
/// it, so a terminal of its own shows what this one shows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_window_sees_the_screen_then_what_follows() {
    let (session, sender, _) = probe();
    printed(&session, &sender, b"$ make\r\n\x1b[32mbuilding").await;

    let mut share = session.share();
    let mut window = cordis_terminal::Terminal::new(share.size());
    window.feed(share.state());
    assert_eq!(window.screen(), session.screen());

    printed(&session, &sender, b"\r\ndone\r\n$ ").await;
    while window.screen() != session.screen() {
        window.feed(&shared_output(&mut share).await.expect("the session is live"));
    }
}

/// What a second window types reaches the same shell, in order with what
/// this one types.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_window_types_into_the_same_shell() {
    let (session, _sender, writes) = probe();
    let share = session.share();
    session.write(b"a".to_vec()).unwrap();
    share.write(b"b".to_vec()).unwrap();
    session.write(b"c".to_vec()).unwrap();
    received(&writes, b"abc").await;
}

/// The window last fitted is the size the program draws for, whichever
/// window that was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_window_resizes_the_shell() {
    let (sender, output) = tokio::sync::mpsc::unbounded_channel::<Output>();
    let sizes = Arc::new(Mutex::new(Vec::new()));
    let session = TerminalSession::start(
        Probe { output, writes: Arc::default(), sizes: Arc::clone(&sizes) },
        ScreenSize::new(20, 4),
        Options::default(),
    );
    let share = session.share();
    let phone = ScreenSize::new(12, 9);
    share.fit(phone, Some([7, 14])).unwrap();
    assert_eq!(session.size(), phone, "the engine resized before fit returned");

    tokio::time::timeout(Duration::from_secs(2), async {
        while !sizes.lock().unwrap().contains(&(phone, Some([7, 14]))) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the producer was told");
    drop(sender);
}

/// The window in use is the one the program draws for: typing in a
/// window takes its size back from another, and a second window that goes
/// while it has the size gives it back to this one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_window_typed_in_has_the_size() {
    let (session, _sender, _) = probe();
    let mac = ScreenSize::new(120, 40);
    let phone = ScreenSize::new(40, 30);
    session.fit(mac, Some([9, 18])).unwrap();
    let share = session.share();
    share.fit(phone, Some([7, 14])).unwrap();
    assert_eq!(session.size(), phone, "the newcomer is drawn for");

    session.write(b"a".to_vec()).unwrap();
    assert_eq!(session.size(), mac, "typing here takes it back");
    session.write(b"b".to_vec()).unwrap();
    assert_eq!(session.size(), mac);

    share.write(b"c".to_vec()).unwrap();
    assert_eq!(session.size(), phone, "and typing there takes it again");

    drop(share);
    assert_eq!(session.size(), mac, "a window that goes gives it back");
}

/// A second window that goes without the size leaves it where it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_without_the_size_leaves_it_alone() {
    let (session, _sender, _) = probe();
    let mac = ScreenSize::new(120, 40);
    session.fit(mac, None).unwrap();
    let first = session.share();
    let second = session.share();
    first.fit(ScreenSize::new(40, 30), None).unwrap();
    second.fit(ScreenSize::new(50, 20), None).unwrap();
    drop(first);
    assert_eq!(session.size(), ScreenSize::new(50, 20), "the other still has it");
    drop(second);
    assert_eq!(session.size(), mac);
}

/// A shell that ends ends the share: its output stops, and it says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_window_hears_the_shell_end() {
    let (session, sender, _) = probe();
    let mut share = session.share();
    sender.send(Output::Exited(0)).unwrap();
    drop(sender);
    assert_eq!(shared_output(&mut share).await, None);
    assert_eq!(share.ending(), Some(Ending::Exited(0)));
}

/// Closing this window's session ends the share too, rather than leaving
/// it waiting on a shell nobody holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_window_hears_the_session_close() {
    let (session, _sender, _) = probe();
    let mut share = session.share();
    drop(session);
    assert_eq!(shared_output(&mut share).await, None);
    assert!(share.write(b"x".to_vec()).is_err(), "nothing is left to type into");
}

/// The bell, a notification and progress are moved out as the pump feeds,
/// so a hidden tab's poll gets them without waiting on the parser.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn notices_and_progress_reach_the_consumer() {
    use cordis_terminal::{Notice, Progress};
    let (session, sender, _) = probe();
    printed(&session, &sender, b"\x07\x1b]9;done\x07\x1b]9;4;1;30\x07").await;
    assert_eq!(
        session.take_notices(),
        [Notice::Bell, Notice::Message { title: String::new(), body: "done".into() }]
    );
    assert!(session.take_notices().is_empty(), "taken once");
    assert_eq!(session.progress(), Some(Progress::Part(30)));
    printed(&session, &sender, b"\x1b]9;4;0\x07").await;
    assert_eq!(session.progress(), None);
}
