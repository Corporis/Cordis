//! Find: a name narrows the rows, a path goes there.

use std::sync::atomic::Ordering;

use cordis_plugin::FileKind;
use cordis_plugin::testing::block_on;

use super::{entry, names, open_on, rows};

#[test]
fn a_name_narrows_the_rows_and_keeps_a_match_selected() {
    let (tab, _, _, shelf) = open_on(&["notes.txt", "plot.png", "Notebook.ipynb"]);
    shelf.put("/home/a", entry("/home/a", ".notes", FileKind::File, 1));
    block_on(tab.inner.reload_now());
    tab.inner.set_query("not");
    // Not open: typing elsewhere changes nothing.
    assert_eq!(names(&tab).len(), 3);
    tab.inner.begin_find();
    assert_eq!(tab.inner.face().find_ticket, 1);
    tab.inner.set_query("NOT");
    assert_eq!(names(&tab), ["Notebook.ipynb", "notes.txt"]);
    assert!(rows(&tab)[0].selected);
    tab.inner.move_selection(1);
    tab.inner.set_query("note");
    assert!(rows(&tab)[1].selected);
    // A leading dot looks among the hidden ones too.
    tab.inner.set_query(".no");
    assert_eq!(names(&tab), [".notes"]);
    tab.inner.close_find();
    assert_eq!(names(&tab).len(), 3);
    assert_eq!(tab.inner.face().query, None);
}

#[test]
fn a_pasted_path_goes_at_once_and_a_typed_one_waits_for_return() {
    let (tab, host, _, _) = open_on(&[]);
    tab.inner.begin_find();
    let spawned = host.spawned.load(Ordering::SeqCst);
    tab.inner.set_query("/");
    tab.inner.set_query("/e");
    assert_eq!(host.spawned.load(Ordering::SeqCst), spawned);
    tab.inner.set_query("/etc/hosts\n");
    assert_eq!(host.spawned.load(Ordering::SeqCst), spawned + 1);
    tab.inner.commit_find();
    assert_eq!(host.spawned.load(Ordering::SeqCst), spawned + 2);
}

#[test]
fn a_native_path_keeps_the_listing_visible_until_it_is_submitted() {
    use crate::paths::Base;

    let (tab, host, _, shelf) = open_on(&["notes.txt", "plot.png"]);
    shelf.map_browser_path(r"C:\work", "/C:/work");
    tab.inner.begin_find();
    let spawned = host.spawned.load(Ordering::SeqCst);
    tab.inner.set_query(r"C:\wor");
    tab.inner.set_query(r"C:\work");
    assert_eq!(tab.inner.face().find_base, Some(Base::Shell));
    assert_eq!(names(&tab), ["notes.txt", "plot.png"]);
    assert_eq!(host.spawned.load(Ordering::SeqCst), spawned);
    tab.inner.commit_find();
    assert_eq!(host.spawned.load(Ordering::SeqCst), spawned + 1);
}

#[test]
fn a_path_found_is_shown_in_its_directory_and_find_closes() {
    let (tab, _, _, shelf) = open_on(&[]);
    shelf.put("/home/a", entry("/home/a", "src", FileKind::Directory, 0));
    shelf.put("/home/a/src", entry("/home/a/src", "main.rs", FileKind::File, 3));
    tab.inner.begin_find();
    block_on(tab.inner.reveal_query("src/main.rs".into()));
    let face = tab.inner.face();
    assert_eq!(face.directory.as_deref(), Some("/home/a/src"));
    assert_eq!(face.query, None);
    assert!(rows(&tab)[0].selected);
    tab.inner.begin_find();
    block_on(tab.inner.reveal_query("~/nothing".into()));
    assert!(tab.inner.face().problem.is_some());
}
