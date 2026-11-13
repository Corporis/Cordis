//! Listing, following the shell, previews and printed paths.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Waker};

use tether_plugin::testing::{FakeShelf, block_on};
use tether_plugin::{Attachment, FileKind, Plugin, Pointed};

use super::{browser, entry, names, open_on, rows};
use crate::model::PREVIEW_LIMIT;
use crate::paths::join;

#[test]
fn a_failure_is_shown_with_the_listing_it_had() {
    let (tab, _, _, shelf) = open_on(&["notes.txt"]);
    // A preview that cannot be read.
    block_on(tab.inner.preview_entry(entry("/home/a", "notes.txt", FileKind::File, 3)));
    assert!(tab.inner.face().problem.is_some());
    assert_eq!(names(&tab), ["notes.txt"]);
    // The same directory, refused when asked again.
    shelf.forget("/home/a");
    block_on(tab.inner.reload_now());
    assert!(tab.inner.face().problem.is_some());
    assert_eq!(names(&tab), ["notes.txt"]);
    // Another directory that will not list has no rows of its own.
    block_on(tab.inner.list("/gone".into()));
    assert_eq!(tab.inner.face().directory.as_deref(), Some("/gone"));
    assert!(rows(&tab).is_empty());
}

#[test]
fn a_name_from_the_far_side_cannot_reorder_or_control_what_is_drawn() {
    let (tab, _, _, _) = open_on(&["invoice\u{202E}fdp.exe"]);
    let row = rows(&tab).remove(0);
    assert_eq!(row.name, "invoicefdp.exe");
    // The path is the server's, untouched: it is what is asked for.
    assert_eq!(row.path, "/home/a/invoice\u{202E}fdp.exe");
}

#[test]
fn a_preview_cannot_reorder_or_control_what_is_drawn() {
    let (tab, _, _, shelf) = open_on(&["log.txt"]);
    shelf.body("/home/a/log.txt", b"ok\n\tred\x1b[31m\xe2\x80\xae");
    block_on(tab.inner.preview_entry(entry("/home/a", "log.txt", FileKind::File, 3)));
    assert_eq!(tab.inner.face().preview.as_deref(), Some("ok\n\tred\u{FFFD}[31m"));
}

#[test]
fn the_browser_is_quiet_until_it_is_shown() {
    let shelf = FakeShelf::new("/home/a");
    let (tab, host, _) = browser(Some("/home/a"), Some(Arc::clone(&shelf)));
    assert!(tab.inspector().toolbar.is_empty());
    #[cfg(not(feature = "gpui"))]
    assert!(tab.canvas().is_none());
    #[cfg(feature = "gpui")]
    assert!(tab.canvas().is_some());
    assert!(shelf.calls().is_empty());
    assert_eq!(host.spawned.load(Ordering::SeqCst), 0);
    assert!(rows(&tab).is_empty());
}

#[test]
fn opening_lists_the_shell_directory_folders_first() {
    let (tab, _, _, shelf) = open_on(&["notes.txt"]);
    shelf.put("/home/a", entry("/home/a", "src", FileKind::Directory, 0));
    shelf.put("/home/a", entry("/home/a", ".git", FileKind::Directory, 0));
    block_on(tab.inner.reload_now());
    let face = tab.inner.face();
    assert_eq!(face.directory.as_deref(), Some("/home/a"));
    assert_eq!(face.count, 2);
    assert_eq!(names(&tab), ["src", "notes.txt"]);
    tab.inner.toggle_hidden();
    assert_eq!(tab.inner.face().count, 3);
    assert_eq!(names(&tab), [".git", "src", "notes.txt"]);
    // The view asks for what it draws, counted among the rows shown.
    let drawn: Vec<_> = tab.inner.rows(1..2).into_iter().map(|row| row.name).collect();
    assert_eq!(drawn, ["src"]);
    assert!(tab.inner.rows(3..9).is_empty());
    assert!(shelf.calls().iter().any(|call| call == "list /home/a"));
}

#[test]
fn a_slow_preview_cannot_replace_a_newer_selection() {
    let (tab, _, _, shelf) = open_on(&["old.txt", "new.txt"]);
    let (old, new) = (join("/home/a", "old.txt"), join("/home/a", "new.txt"));
    shelf.body(&old, b"old");
    shelf.body(&new, b"new");
    let ready = Arc::new(AtomicBool::new(false));
    shelf.delay_read(&old, ready.clone());
    let mut pending =
        std::pin::pin!(tab.inner.preview_entry(entry("/home/a", "old.txt", FileKind::File, 3)));
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(pending.as_mut().poll(&mut cx), Poll::Pending);
    block_on(tab.inner.preview_entry(entry("/home/a", "new.txt", FileKind::File, 3)));
    ready.store(true, Ordering::SeqCst);
    assert_eq!(pending.as_mut().poll(&mut cx), Poll::Ready(()));
    assert_eq!(tab.inner.face().preview.as_deref(), Some("new"));
}

#[test]
fn a_terminal_move_follows_and_a_manual_one_stays_until_then() {
    let (tab, _, surface, shelf) = open_on(&[]);
    shelf.put("/home/a", entry("/home/a", "src", FileKind::Directory, 0));
    shelf.put("/home/a", entry("/home/a", "other", FileKind::Directory, 0));
    block_on(tab.inner.list("/home/a/src".into()));
    block_on(tab.inner.note_terminal());
    assert_eq!(tab.inner.face().directory.as_deref(), Some("/home/a/src"));
    *surface.directory.lock().unwrap() = Some("/home/a/other".into());
    block_on(tab.inner.note_terminal());
    assert_eq!(tab.inner.face().directory.as_deref(), Some("/home/a/other"));
}

#[test]
fn new_folder_uses_the_next_free_name() {
    let (tab, _, _, shelf) = open_on(&[]);
    shelf.put("/home/a", entry("/home/a", "untitled folder", FileKind::Directory, 0));
    block_on(tab.inner.reload_now());
    block_on(tab.inner.create_folder());
    assert_eq!(names(&tab), ["untitled folder", "untitled folder 2"]);
    assert!(rows(&tab)[1].selected);
}

#[test]
fn a_printed_path_can_be_shown_previewed_and_saved() {
    let shelf = FakeShelf::new("/home/a");
    shelf.put("/home/a", entry("/home/a", "plot.png", FileKind::File, 12));
    shelf.body(&join("/home/a", "plot.png"), b"png");
    let (tab, _, surface) = browser(Some("/home/a"), Some(Arc::clone(&shelf)));
    let pointed = Pointed { path: "plot.png".into(), directory: Some("/home/a".into()) };
    let actions = tab.link_actions(&pointed);
    let titles: Vec<_> = actions.iter().map(|action| action.title.as_str()).collect();
    assert_eq!(titles, ["Quick Look", "Show in Files", "Download"]);
    let before_open = shelf.calls().len();
    block_on(tab.inner.perform_now("open", &pointed));
    assert!(surface.shown.load(Ordering::SeqCst));
    // No previewer here: the bytes are shown under the list.
    assert_eq!(tab.inner.face().preview.as_deref(), Some("png"));
    assert_eq!(shelf.calls()[before_open], "stat /home/a/plot.png");
    assert!(!shelf.calls()[before_open..].iter().any(|call| call == "home"));
    block_on(tab.inner.open_browser());
    assert_eq!(tab.inner.face().preview.as_deref(), Some("png"));
    let (quiet, _, _) = browser(None, None);
    assert!(quiet.link_actions(&Pointed { path: "plot.png".into(), directory: None }).is_empty());
}

#[test]
fn opening_in_the_editor_says_when_to_ask_before_downloading() {
    let (tab, host, _, shelf) = open_on(&["plot.png"]);
    let pointed = Pointed { path: "plot.png".into(), directory: Some("/home/a".into()) };
    block_on(tab.inner.perform_now("edit", &pointed));
    assert!(shelf.calls().contains(&"edit /home/a/plot.png 50000000".to_owned()));
    let files = crate::Files;
    files.setting(
        &*host,
        &tether_plugin::SettingsEvent::Changed("askAboveMegabytes".into(), "200".into()),
    );
    block_on(tab.inner.perform_now("edit", &pointed));
    assert!(shelf.calls().contains(&"edit /home/a/plot.png 200000000".to_owned()));
    assert_eq!(files.settings(&*host).len(), 3);
}

#[test]
fn a_large_file_is_not_read_for_a_preview() {
    let (tab, _, _, shelf) = open_on(&[]);
    let big = entry("/home/a", "big.bin", FileKind::File, PREVIEW_LIMIT + 1);
    shelf.put("/home/a", big.clone());
    block_on(tab.inner.preview_entry(big));
    let expected = format!("{} bytes", PREVIEW_LIMIT + 1);
    assert_eq!(tab.inner.face().preview.as_deref(), Some(expected.as_str()));
    assert!(!shelf.calls().iter().any(|call| call.starts_with("read ")));
}

#[test]
fn moving_around_is_work_the_host_runs() {
    let (tab, host, _, shelf) = open_on(&["notes.txt"]);
    shelf.put("/home/a", entry("/home/a", "src", FileKind::Directory, 0));
    block_on(tab.inner.reload_now());
    let opened = host.spawned.load(Ordering::SeqCst);
    tab.inner.go_up();
    tab.inner.go("/home/a".into());
    tab.inner.open_row(join("/home/a", "src"), false);
    tab.inner.open_row(join("/home/a", "notes.txt"), false);
    tab.inner.receive(vec!["/tmp/a.txt".into()]);
    assert_eq!(host.spawned.load(Ordering::SeqCst), opened + 5);
    block_on(tab.inner.list("/".into()));
    let at_root = host.spawned.load(Ordering::SeqCst);
    tab.inner.go_up();
    assert_eq!(host.spawned.load(Ordering::SeqCst), at_root);
}
