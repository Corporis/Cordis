//! A row's menu, its keys, renaming and deleting.

use std::sync::atomic::Ordering;

use cordis_plugin::testing::block_on;
use cordis_plugin::{FileKind, MenuItem};

use super::{entry, names, open_on, rows};
use crate::actions::{RowAction, row_actions};
use crate::model::Reach;

fn titles(items: &[MenuItem]) -> Vec<String> {
    items
        .iter()
        .map(|item| match item {
            MenuItem::Item { title, .. } => title.clone(),
            MenuItem::Separator => "-".into(),
        })
        .collect()
}

#[test]
fn a_file_offers_quick_look_download_and_its_path_and_a_folder_opens() {
    let file = entry("/home/a", "a.txt", FileKind::File, 3);
    let folder = entry("/home/a", "src", FileKind::Directory, 0);
    let open = |entries: &[_], editing| {
        let reach = Reach { editing, on_this_machine: false };
        row_actions(entries, reach).into_iter().flatten().collect::<Vec<_>>()
    };
    use RowAction::*;
    assert_eq!(
        open(std::slice::from_ref(&file), true),
        [QuickLook, Open, Download, Rename, CopyPath, InsertPath, Delete]
    );
    assert_eq!(
        open(std::slice::from_ref(&file), false),
        [QuickLook, Download, Rename, CopyPath, InsertPath, Delete]
    );
    // A folder downloads with what is in it.
    assert_eq!(
        open(std::slice::from_ref(&folder), false),
        [Open, Download, Rename, CopyPath, InsertPath, Delete]
    );
    // Several: nothing that is for one row.
    assert_eq!(open(&[file, folder], true), [QuickLook, Download, CopyPath, InsertPath, Delete]);
}

#[test]
fn one_row_on_this_machine_offers_the_file_manager_and_a_far_one_does_not() {
    let file = entry("/home/a", "a.txt", FileKind::File, 3);
    let folder = entry("/home/a", "src", FileKind::Directory, 0);
    let here = Reach { editing: false, on_this_machine: true };
    let offered =
        |entries: &[_], reach| row_actions(entries, reach).contains(&Some(RowAction::ShowLocally));
    assert!(offered(std::slice::from_ref(&file), here));
    assert!(offered(std::slice::from_ref(&folder), here), "a folder is shown too");
    assert!(!offered(&[file.clone(), folder], here), "one row at a time");
    assert!(!offered(&[file], Reach::default()), "a far side's file has no place here");
}

#[test]
fn show_in_finder_hands_the_path_to_the_host_and_leaves_the_browser() {
    let (tab, host, _, shelf) = open_on(&["a.txt"]);
    shelf.local.store(true, Ordering::SeqCst);
    let row = entry("/home/a", "a.txt", FileKind::File, 3);
    block_on(tab.inner.act(RowAction::ShowLocally, vec![row]));
    assert_eq!(*host.revealed.lock().unwrap(), ["/home/a/a.txt"]);
    tab.inner.row_menu("/home/a/a.txt".into());
    let menus = host.menus.lock().unwrap().clone();
    assert!(titles(&menus[0]).contains(&cordis_plugin::text::SHOW_IN_FILE_MANAGER.to_owned()));
}

#[test]
fn a_right_click_selects_the_row_and_shows_its_menu_in_words() {
    let (tab, host, _, _) = open_on(&["a.txt"]);
    tab.inner.row_menu("/home/a/a.txt".into());
    assert!(rows(&tab)[0].selected);
    let menus = host.menus.lock().unwrap().clone();
    assert_eq!(
        titles(&menus[0]),
        ["Quick Look", "Download…", "-", "Rename", "Copy Path", "Insert Path", "-", "Delete…"]
    );
}

#[test]
fn delete_asks_with_a_title_and_a_verb_and_cancel_keeps_the_file() {
    let (tab, host, _, shelf) = open_on(&["a.txt", "b.txt"]);
    let doomed = entry("/home/a", "a.txt", FileKind::File, 3);
    block_on(tab.inner.act(RowAction::Delete, vec![doomed.clone()]));
    let asked = host.asked.lock().unwrap().clone();
    assert_eq!(asked, [("Delete “a.txt”?".to_owned(), "Delete".to_owned())]);
    assert!(shelf.has("/home/a/a.txt"));
    host.allow.store(true, Ordering::SeqCst);
    block_on(tab.inner.act(RowAction::Delete, vec![doomed]));
    assert!(!shelf.has("/home/a/a.txt"));
    assert_eq!(names(&tab), ["b.txt"]);
}

/// A removal is a row as a copy is: gone when it lands, and one that fails
/// stays on its row, under the trash, saying why.
#[test]
fn a_failed_delete_stays_on_its_row_saying_why() {
    let (tab, host, _, shelf) = open_on(&["a.txt"]);
    host.allow.store(true, Ordering::SeqCst);
    let missing = entry("/home/a", "gone.txt", FileKind::File, 3);
    block_on(tab.inner.act(RowAction::Delete, vec![missing]));
    let rows = tab.inner.transfers.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].direction, crate::transfers::Direction::Delete);
    assert!(rows[0].failure.as_deref().is_some_and(|why| why.contains("does not exist")));
    let a = entry("/home/a", "a.txt", FileKind::File, 3);
    block_on(tab.inner.act(RowAction::Delete, vec![a]));
    assert!(!shelf.has("/home/a/a.txt"));
    assert_eq!(tab.inner.transfers.rows().len(), 1, "a landed removal leaves no row");
}

#[test]
fn a_rename_keeps_the_directory_and_never_replaces() {
    let (tab, _, _, shelf) = open_on(&["a.txt", "b.txt"]);
    tab.inner.begin_rename("/home/a/a.txt");
    assert_eq!(tab.inner.face().renaming.as_deref(), Some("/home/a/a.txt"));
    block_on(tab.inner.rename_now("/home/a/a.txt".into(), " c.txt ".into()));
    assert_eq!(tab.inner.face().renaming, None);
    assert_eq!(names(&tab), ["b.txt", "c.txt"]);
    assert!(rows(&tab)[1].selected);
    // Taken: refused, and said.
    block_on(tab.inner.rename_now("/home/a/c.txt".into(), "b.txt".into()));
    assert!(tab.inner.face().problem.is_some());
    assert!(shelf.has("/home/a/c.txt"));
    // Not a name: nothing is asked of the far side.
    let before = shelf.calls().len();
    for name in ["", "c.txt", "x/y", "..", "."] {
        block_on(tab.inner.rename_now("/home/a/c.txt".into(), name.into()));
    }
    assert_eq!(shelf.calls().len(), before);
}

#[test]
fn a_path_is_copied_as_it_is_and_inserted_as_one_word() {
    let (tab, host, surface, _) = open_on(&["my file"]);
    let row = entry("/home/a", "my file", FileKind::File, 3);
    block_on(tab.inner.act(RowAction::CopyPath, vec![row.clone()]));
    block_on(tab.inner.act(RowAction::InsertPath, vec![row]));
    assert_eq!(host.copied.lock().unwrap().clone(), ["/home/a/my file"]);
    assert_eq!(surface.pasted.lock().unwrap().clone(), ["'/home/a/my file' "]);
    assert!(surface.focused.load(Ordering::SeqCst));
}

#[test]
fn the_arrows_move_through_the_rows_and_stop_at_the_ends() {
    let (tab, host, _, shelf) = open_on(&["a.txt", "b.txt"]);
    shelf.put("/home/a", entry("/home/a", "src", FileKind::Directory, 0));
    block_on(tab.inner.reload_now());
    let selected = || rows(&tab).into_iter().find(|row| row.selected).map(|row| row.name);
    tab.inner.move_selection(1);
    assert_eq!(selected().as_deref(), Some("src"));
    tab.inner.move_selection(5);
    assert_eq!(selected().as_deref(), Some("b.txt"));
    tab.inner.move_selection(-1);
    assert_eq!(selected().as_deref(), Some("a.txt"));
    let spawned = host.spawned.load(Ordering::SeqCst);
    // → goes into a folder only.
    tab.inner.descend();
    assert_eq!(host.spawned.load(Ordering::SeqCst), spawned);
    tab.inner.move_selection(-9);
    tab.inner.descend();
    assert_eq!(host.spawned.load(Ordering::SeqCst), spawned + 1);
}

#[test]
fn a_drag_fetches_a_small_file_and_never_a_large_one() {
    let (tab, host, _, shelf) = open_on(&["a.txt"]);
    shelf.put("/home/a", entry("/home/a", "big.bin", FileKind::File, 900_000_000));
    block_on(tab.inner.reload_now());
    let spawned = host.spawned.load(Ordering::SeqCst);
    tab.inner.drag_started("/home/a/big.bin");
    assert_eq!(host.spawned.load(Ordering::SeqCst), spawned);
    tab.inner.drag_started("/home/a/a.txt");
    assert_eq!(host.spawned.load(Ordering::SeqCst), spawned + 1);
    // Nothing on this machine yet: the drag stays inside the window.
    assert_eq!(tab.inner.dragged_copy("/home/a/a.txt"), None);
}

#[test]
fn what_the_view_hands_back_is_work_the_host_runs() {
    let (tab, host, _, _) = open_on(&["a.txt"]);
    let spawned = || host.spawned.load(Ordering::SeqCst);
    let before = spawned();
    // Nothing selected: Delete has nothing to ask about.
    tab.inner.request_delete();
    assert_eq!(spawned(), before);
    tab.inner.begin_rename("/home/a/a.txt");
    tab.inner.end_rename();
    assert_eq!(tab.inner.face().renaming, None);
    tab.inner.request_delete();
    tab.inner.rename("/home/a/a.txt".into(), "b.txt".into());
    let upload = crate::model::Ask::Upload { directory: "/home/a".into() };
    // A cancelled panel is the person's own no.
    tab.inner.answer(upload.clone(), None);
    tab.inner.answer(upload.clone(), Some(Vec::new()));
    assert_eq!(spawned(), before + 2);
    tab.inner.answer(upload, Some(vec!["/tmp/a.txt".into()]));
    assert_eq!(spawned(), before + 3);
}

/// Rows dragged onto a folder move there under their own names; one already
/// there, the folder itself, or a name taken there stays put, and the taken
/// name is said, not replaced.
#[test]
fn rows_dropped_on_a_folder_move_into_it_and_replace_nothing() {
    let (tab, _, _, shelf) = open_on(&["a.txt", "b.txt", "c.txt"]);
    shelf.put("/home/a", entry("/home/a", "src", FileKind::Directory, 0));
    shelf.put("/home/a/src", entry("/home/a/src", "c.txt", FileKind::File, 3));
    cordis_plugin::testing::block_on(tab.inner.reload_now());
    let moving = ["/home/a/a.txt", "/home/a/b.txt", "/home/a/src"].map(String::from).to_vec();
    cordis_plugin::testing::block_on(tab.inner.move_into_now(moving, "/home/a/src".into()));
    assert_eq!(names(&tab), ["src", "c.txt"]);
    assert!(shelf.calls().contains(&"rename /home/a/a.txt /home/a/src/a.txt".to_owned()));
    assert!(!shelf.calls().iter().any(|call| call.starts_with("rename /home/a/src ")));
    assert_eq!(tab.inner.face().problem, None);

    let taken = vec!["/home/a/c.txt".to_owned()];
    cordis_plugin::testing::block_on(tab.inner.move_into_now(taken, "/home/a/src".into()));
    assert_eq!(names(&tab), ["src", "c.txt"]);
    assert!(tab.inner.face().problem.is_some());

    // Up a level, as a crumb takes it; a folder is never moved into itself.
    let up = vec!["/home/a/src/a.txt".to_owned()];
    cordis_plugin::testing::block_on(tab.inner.list("/home/a/src".into()));
    cordis_plugin::testing::block_on(tab.inner.move_into_now(up, "/home/a".into()));
    assert_eq!(names(&tab), ["b.txt", "c.txt"]);
    let into_itself = vec!["/home/a".to_owned()];
    cordis_plugin::testing::block_on(tab.inner.move_into_now(into_itself, "/home/a/src".into()));
    assert!(!shelf.calls().iter().any(|call| call.starts_with("rename /home/a /")));
}
