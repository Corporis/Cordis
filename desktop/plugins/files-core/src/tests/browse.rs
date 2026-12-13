//! Listing, following the shell, previews and printed paths.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Waker};

use cordis_plugin::testing::{FakeShelf, block_on};
use cordis_plugin::{Attachment, FileKind, Plugin, Pointed};

use super::{browser, entry, names, open_on, rows};
use crate::model::PREVIEW_LIMIT;
use crate::paths::join;

#[test]
fn branches_expand_in_place_and_refresh_in_tree_order() {
    let (tab, _, _, shelf) = open_on(&["notes.txt"]);
    let root = "/home/a";
    let src = "/home/a/src";
    let nested = "/home/a/src/sub";
    shelf.put(root, entry(root, "src", FileKind::Directory, 0));
    shelf.put(src, entry(src, "sub", FileKind::Directory, 0));
    shelf.put(nested, entry(nested, "one", FileKind::File, 3));
    block_on(tab.inner.reload_now());
    block_on(tab.inner.toggle_folder(src.into()));
    block_on(tab.inner.toggle_folder(nested.into()));
    assert_eq!(tab.inner.face().directory.as_deref(), Some(root));
    assert_eq!(names(&tab), ["src", "sub", "one", "notes.txt"]);
    assert_eq!(rows(&tab).iter().map(|row| row.depth).collect::<Vec<_>>(), [0, 1, 2, 0]);
    shelf.put(nested, entry(nested, "two", FileKind::File, 3));
    block_on(tab.inner.reload_now());
    assert_eq!(names(&tab), ["src", "sub", "one", "two", "notes.txt"]);
    tab.inner.select(&join(nested, "one"));
    block_on(tab.inner.toggle_folder(src.into()));
    assert_eq!(names(&tab), ["src", "notes.txt"]);
    assert!(tab.inner.chosen().is_empty());
    block_on(tab.inner.toggle_folder(src.into()));
    assert_eq!(names(&tab), ["src", "sub", "notes.txt"]);
}

#[test]
fn hidden_attributes_keep_their_branch_and_selection_off_screen() {
    let (tab, _, _, shelf) = open_on(&["visible.txt"]);
    let here = "/home/a";
    let folder = "/home/a/AppData";
    let child = "/home/a/AppData/cache.txt";
    shelf.put(
        here,
        cordis_plugin::FileEntry { hidden: true, ..entry(here, "AppData", FileKind::Directory, 0) },
    );
    shelf.put(folder, entry(folder, "cache.txt", FileKind::File, 2));
    let hidden_file =
        cordis_plugin::FileEntry { hidden: true, ..entry(here, "desktop.ini", FileKind::File, 8) };
    shelf.put(here, hidden_file.clone());
    block_on(tab.inner.reload_now());
    assert_eq!(names(&tab), ["visible.txt"]);

    tab.inner.toggle_hidden();
    block_on(tab.inner.toggle_folder(folder.into()));
    assert_eq!(names(&tab), ["AppData", "cache.txt", "desktop.ini", "visible.txt"]);
    tab.inner.begin_rename(child);
    tab.inner.toggle_hidden();
    assert_eq!(names(&tab), ["visible.txt"]);
    assert!(tab.inner.chosen().is_empty());
    assert!(tab.inner.selected().is_none());
    assert!(tab.inner.face().renaming.is_none());

    block_on(tab.inner.reveal(hidden_file));
    assert!(tab.inner.face().hidden);
    assert_eq!(tab.inner.selected().unwrap().name, "desktop.ini");
    assert!(rows(&tab)[0].expanded);
}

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
    let pointed =
        Pointed { path: "plot.png".into(), directory: Some("/home/a".into()), nearby: Vec::new() };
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
    assert!(
        quiet
            .link_actions(&Pointed { path: "plot.png".into(), directory: None, nearby: Vec::new() })
            .is_empty()
    );
}

/// A shell that reports no directory is still followed: the far side is
/// asked where the terminal works, by the button and on the first open.
#[test]
fn a_shell_that_reports_no_directory_is_looked_up() {
    let shelf = FakeShelf::new("/home/a");
    shelf.put("/work", entry("/work", "run.log", FileKind::File, 3));
    let (tab, _, surface) = browser(None, Some(Arc::clone(&shelf)));
    *surface.looked_up.lock().unwrap() = Some("/work".into());
    block_on(tab.inner.open_browser());
    assert_eq!(names(&tab), ["run.log"]);
    block_on(tab.inner.list("/home/a".into()));
    block_on(tab.inner.go_to_terminal_now());
    assert_eq!(names(&tab), ["run.log"]);
    assert_eq!(tab.inner.face().problem, None);
    *surface.looked_up.lock().unwrap() = None;
    block_on(tab.inner.go_to_terminal_now());
    assert_eq!(tab.inner.face().problem.as_deref(), Some(crate::NO_WORKING_DIRECTORY));
}

/// A relative path is the terminal's: it is looked for there and only there,
/// and one that is not there is said by the link, not in the inspector.
#[test]
fn a_relative_path_is_looked_for_in_the_terminal_s_directory_and_a_miss_is_said_by_the_link() {
    let (tab, _, surface, shelf) = open_on(&["plot.png"]);
    shelf.put("/work", entry("/work", "run.log", FileKind::File, 3));
    let elsewhere =
        Pointed { path: "plot.png".into(), directory: Some("/work".into()), nearby: Vec::new() };
    block_on(tab.inner.perform_now("open", &elsewhere));
    // In the browser's folder, but not where the terminal is: not found.
    assert_eq!(*surface.noted.lock().unwrap(), [crate::NOT_FOUND]);
    assert!(!surface.shown.load(Ordering::SeqCst));
    assert_eq!(tab.inner.face().problem, None);
    assert!(!shelf.calls().iter().any(|call| call == "stat /home/a/plot.png"));
    let there =
        Pointed { path: "./run.log".into(), directory: Some("/work".into()), nearby: Vec::new() };
    block_on(tab.inner.perform_now("open", &there));
    assert!(surface.shown.load(Ordering::SeqCst));
    assert_eq!(surface.noted.lock().unwrap().len(), 1);
}

/// A name an agent printed after the path it shortened — `brochure.py`
/// after `build/build.sh` — is looked for beside those paths, nearest
/// first, once the terminal's directory does not have it; and only there.
#[test]
fn a_name_missing_from_the_terminal_s_directory_is_looked_for_beside_printed_paths() {
    let (tab, _, surface, shelf) = open_on(&[]);
    shelf.put("/work/build", entry("/work/build", "brochure.py", FileKind::File, 3));
    shelf.put("/tmp/prev", entry("/tmp/prev", "brochure.py", FileKind::File, 3));
    let pointed = Pointed {
        path: "brochure.py".into(),
        directory: Some("/work".into()),
        nearby: vec!["build".into(), "/tmp/prev".into()],
    };
    let before = shelf.calls().len();
    block_on(tab.inner.perform_now("reveal", &pointed));
    assert_eq!(tab.inner.face().directory.as_deref(), Some("/work/build"));
    assert_eq!(
        shelf.calls()[before..before + 2],
        ["stat /work/brochure.py", "stat /work/build/brochure.py"]
    );
    let nowhere = Pointed {
        path: "missing.py".into(),
        directory: Some("/work".into()),
        nearby: vec!["build".into()],
    };
    block_on(tab.inner.perform_now("reveal", &nowhere));
    assert_eq!(*surface.noted.lock().unwrap(), [crate::NOT_FOUND]);
    assert!(!shelf.calls().iter().any(|call| call == "home"));
}

/// A file opened from a link — previewed, or edited — is also shown in
/// the browser: its folder listed, it selected. Back returns.
#[test]
fn a_file_opened_from_a_link_is_shown_in_its_folder() {
    let (tab, _, _, shelf) = open_on(&["notes.txt"]);
    shelf.put("/work/results", entry("/work/results", "run.log", FileKind::File, 3));
    shelf.put("/work/results", entry("/work/results", "other.log", FileKind::File, 3));
    shelf.body("/work/results/run.log", b"log");
    let pointed = Pointed {
        path: "results/run.log".into(),
        directory: Some("/work".into()),
        nearby: Vec::new(),
    };
    for action in ["open", "edit"] {
        block_on(tab.inner.list("/home/a".into()));
        block_on(tab.inner.perform_now(action, &pointed));
        assert_eq!(tab.inner.face().directory.as_deref(), Some("/work/results"), "{action}");
        let selected: Vec<_> =
            rows(&tab).into_iter().filter(|row| row.selected).map(|row| row.name).collect();
        assert_eq!(selected, ["run.log"], "{action}");
        assert!(tab.inner.face().can_go_back, "{action}");
    }
    // The preview is still shown once the folder is listed.
    assert_eq!(tab.inner.face().preview.as_deref(), Some("log"));
}

/// A path printed by a shell on this machine is shown in Finder or File
/// Explorer as it is; the inspector does not open for it.
#[test]
fn a_printed_path_on_this_machine_shows_in_the_file_manager() {
    let shelf = FakeShelf::new("/home/a");
    shelf.put("/home/a", entry("/home/a", "plot.png", FileKind::File, 12));
    shelf.local.store(true, Ordering::SeqCst);
    let (tab, host, surface) = browser(Some("/home/a"), Some(Arc::clone(&shelf)));
    let pointed =
        Pointed { path: "plot.png".into(), directory: Some("/home/a".into()), nearby: Vec::new() };
    let titles: Vec<_> =
        tab.link_actions(&pointed).into_iter().map(|action| action.title).collect();
    let show = cordis_plugin::text::SHOW_IN_FILE_MANAGER;
    assert_eq!(titles, ["Quick Look", "Show in Files", show, "Download"]);
    block_on(tab.inner.perform_now(crate::SHOW_LOCALLY, &pointed));
    assert_eq!(*host.revealed.lock().unwrap(), ["/home/a/plot.png"]);
    assert!(!surface.shown.load(Ordering::SeqCst));
}

#[test]
fn opening_in_the_editor_says_when_to_ask_before_downloading() {
    let (tab, host, _, shelf) = open_on(&["plot.png"]);
    let pointed =
        Pointed { path: "plot.png".into(), directory: Some("/home/a".into()), nearby: Vec::new() };
    block_on(tab.inner.perform_now("edit", &pointed));
    assert!(shelf.calls().contains(&"edit /home/a/plot.png 50000000".to_owned()));
    let files = super::plugin();
    files.setting(
        &*host,
        &cordis_plugin::SettingsEvent::Changed("askAboveMegabytes".into(), "200".into()),
    );
    block_on(tab.inner.perform_now("edit", &pointed));
    assert!(shelf.calls().contains(&"edit /home/a/plot.png 200000000".to_owned()));
    assert_eq!(files.settings(&*host).len(), 2);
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
