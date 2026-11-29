//! Several rows at once, and Back.

use std::sync::atomic::Ordering;

use tether_plugin::testing::block_on;
use tether_plugin::{FileKind, MenuItem};

use super::{entry, names, open_on, rows};
use crate::actions::{Click, RowAction};

const COMMAND: Click = Click { toggle: true, extend: false, double: false };
const SHIFT: Click = Click { toggle: false, extend: true, double: false };

fn chosen(tab: &crate::FilesTab) -> Vec<String> {
    rows(tab).into_iter().filter(|row| row.selected).map(|row| row.name).collect()
}

#[test]
fn command_adds_a_row_and_shift_takes_a_run_and_neither_opens_anything() {
    let (tab, host, _, _) = open_on(&["a.txt", "b.txt", "c.txt", "d.txt"]);
    let spawned = host.spawned.load(Ordering::SeqCst);
    tab.inner.click_row("/home/a/b.txt".into(), COMMAND);
    tab.inner.click_row("/home/a/d.txt".into(), COMMAND);
    assert_eq!(chosen(&tab), ["b.txt", "d.txt"]);
    tab.inner.click_row("/home/a/b.txt".into(), COMMAND);
    assert_eq!(chosen(&tab), ["d.txt"]);
    // The run starts where ⌘ last clicked, even a row it let go.
    tab.inner.click_row("/home/a/d.txt".into(), SHIFT);
    assert_eq!(chosen(&tab), ["b.txt", "c.txt", "d.txt"]);
    assert_eq!(host.spawned.load(Ordering::SeqCst), spawned);
    // A plain click chooses one row again.
    tab.inner.click_row("/home/a/a.txt".into(), Click::default());
    assert_eq!(chosen(&tab), ["a.txt"]);
}

#[test]
fn a_right_click_on_a_chosen_row_is_for_every_chosen_row() {
    let (tab, host, _, _) = open_on(&["a.txt", "b.txt", "c.txt"]);
    tab.inner.click_row("/home/a/a.txt".into(), Click::default());
    tab.inner.click_row("/home/a/c.txt".into(), COMMAND);
    tab.inner.row_menu("/home/a/c.txt".into());
    assert_eq!(chosen(&tab), ["a.txt", "c.txt"]);
    let titles: Vec<String> = host.menus.lock().unwrap()[0]
        .iter()
        .map(|item| match item {
            MenuItem::Item { title, .. } => title.clone(),
            MenuItem::Separator => "-".into(),
        })
        .collect();
    assert_eq!(
        titles,
        ["Quick Look", "Download…", "-", "Copy Path", "Insert Path", "-", "Delete…"]
    );
    // On a row that is not chosen, that row alone.
    tab.inner.row_menu("/home/a/b.txt".into());
    assert_eq!(chosen(&tab), ["b.txt"]);
    assert_eq!(tab.inner.dragged_paths("/home/a/a.txt"), ["/home/a/a.txt"]);
}

#[test]
fn chosen_rows_are_copied_inserted_dragged_and_deleted_together() {
    let (tab, host, surface, shelf) = open_on(&["a.txt", "b c.txt", "d.txt"]);
    tab.inner.click_row("/home/a/b c.txt".into(), Click::default());
    tab.inner.click_row("/home/a/a.txt".into(), COMMAND);
    assert!(tab.inner.copy_chosen());
    assert_eq!(host.copied.lock().unwrap().clone(), ["/home/a/a.txt\n/home/a/b c.txt"]);
    assert_eq!(tab.inner.dragged_paths("/home/a/a.txt"), ["/home/a/a.txt", "/home/a/b c.txt"]);
    let both = tab.inner.chosen();
    block_on(tab.inner.act(RowAction::InsertPath, both.clone()));
    assert_eq!(surface.pasted.lock().unwrap().clone(), ["/home/a/a.txt '/home/a/b c.txt' "]);
    host.allow.store(true, Ordering::SeqCst);
    block_on(tab.inner.act(RowAction::Delete, both));
    assert_eq!(host.asked.lock().unwrap()[0].0, "Delete 2 items?");
    assert_eq!(names(&tab), ["d.txt"]);
    assert!(!shelf.has("/home/a/a.txt") && chosen(&tab).is_empty());
    assert!(!tab.inner.copy_chosen());
}

#[test]
fn back_returns_where_the_browser_was_and_going_back_is_not_remembered() {
    let (tab, host, _, shelf) = open_on(&[]);
    shelf.put("/home/a", entry("/home/a", "src", FileKind::Directory, 0));
    assert!(!tab.inner.face().can_go_back);
    block_on(tab.inner.list("/home/a/src".into()));
    // Listing the same place again is a refresh, not a move.
    block_on(tab.inner.reload_now());
    let history = || crate::model::lock(&tab.inner.state).history.clone();
    assert_eq!(history(), ["/home/a"]);
    assert!(tab.inner.face().can_go_back);
    let spawned = host.spawned.load(Ordering::SeqCst);
    tab.inner.go_back();
    assert_eq!(host.spawned.load(Ordering::SeqCst), spawned + 1);
    // What that work does: the place it left is not put back on the stack.
    block_on(tab.inner.list_at("/home/a".into(), false));
    assert_eq!(tab.inner.face().directory.as_deref(), Some("/home/a"));
    assert!(history().is_empty() && !tab.inner.face().can_go_back);
    tab.inner.go_back();
    assert_eq!(host.spawned.load(Ordering::SeqCst), spawned + 1);
}
