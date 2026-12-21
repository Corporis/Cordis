//! Copies both ways: a row while they move, a question when a name is
//! taken, a folder asked for when none is set, and Quick Look.

use std::sync::atomic::Ordering;

use cordis_plugin::testing::block_on;
use cordis_plugin::{FileKind, Host, TransferError};

use super::{entry, names, open_on};
use crate::model::Ask;

#[test]
fn a_drop_uploads_into_the_open_directory() {
    let (tab, _, _, shelf) = open_on(&[]);
    block_on(tab.inner.upload_all(vec!["/tmp/notes.txt".into()]));
    assert_eq!(names(&tab), ["notes.txt"]);
    assert!(shelf.calls().contains(&"upload /tmp/notes.txt /home/a/notes.txt".to_owned()));
    // A finished copy leaves no row behind.
    assert!(tab.inner.transfers.rows().is_empty());
}

#[test]
fn a_taken_name_asks_replace_or_keep_both_and_skip_leaves_it() {
    let (tab, host, _, shelf) = open_on(&["a.txt"]);
    let upload = || block_on(tab.inner.upload_into(vec!["/tmp/a.txt".into()], "/home/a".into()));
    upload();
    let asked = host.choices.lock().unwrap().clone();
    assert_eq!(asked[0].0, "Replace “a.txt”?");
    assert_eq!(asked[0].1, ["Keep Both", "Replace"]);
    assert!(!shelf.calls().iter().any(|call| call.ends_with("replacing")));
    *host.choice.lock().unwrap() = Some(0);
    upload();
    assert_eq!(names(&tab), ["a 2.txt", "a.txt"]);
    *host.choice.lock().unwrap() = Some(1);
    upload();
    assert!(shelf.calls().contains(&"upload /tmp/a.txt /home/a/a.txt replacing".to_owned()));
    assert!(tab.inner.transfers.rows().is_empty());
}

#[test]
fn a_failed_copy_stays_saying_why_until_dismissed() {
    let (tab, _, _, shelf) = open_on(&[]);
    *shelf.failure.lock().unwrap() = Some(TransferError::Failed("No space left.".into()));
    block_on(tab.inner.upload_all(vec!["/tmp/a.txt".into()]));
    let rows = tab.inner.transfers.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].failure.as_deref(), Some("No space left."));
    tab.inner.transfers.stop(rows[0].id);
    assert!(tab.inner.transfers.rows().is_empty());
    // A stopped copy is the person's own: no row, no problem.
    *shelf.failure.lock().unwrap() = Some(TransferError::Stopped);
    block_on(tab.inner.upload_all(vec!["/tmp/b.txt".into()]));
    assert!(tab.inner.transfers.rows().is_empty());
    assert_eq!(tab.inner.face().problem, None);
}

#[test]
fn a_download_asks_for_a_folder_until_one_is_set() {
    let (tab, host, _, shelf) = open_on(&["plot.png"]);
    let plot = entry("/home/a", "plot.png", FileKind::File, 3);
    block_on(tab.inner.download(vec![plot.clone()]));
    assert!(tab.inner.face().asking);
    assert_eq!(tab.inner.take_ask(), Some(Ask::SaveTo { entries: vec![plot.clone()] }));
    assert_eq!(tab.inner.take_ask(), None);
    block_on(tab.inner.save_into(vec![plot.clone()], "/tmp/picked".into()));
    assert!(shelf.calls().contains(&"save /home/a/plot.png /tmp/picked".to_owned()));
    let folder = std::env::temp_dir().display().to_string();
    host.set("downloadFolder", &folder).unwrap();
    block_on(tab.inner.download(vec![plot]));
    assert!(!tab.inner.face().asking);
    assert!(shelf.calls().contains(&format!("save /home/a/plot.png {folder}")));
}

#[test]
fn quick_look_fetches_the_file_and_asks_first_when_it_is_large() {
    let (tab, host, _, shelf) = open_on(&["plot.png"]);
    host.previewer.store(true, Ordering::SeqCst);
    block_on(tab.inner.look(entry("/home/a", "plot.png", FileKind::File, 3)));
    // A stand-in under the file's name opens the previewer before the copy lands.
    assert_eq!(
        host.looked.lock().unwrap().clone(),
        [vec!["/loading/plot.png".to_owned()], vec!["/previews/plot.png".to_owned()]]
    );
    let large = entry("/home/a", "scan.tif", FileKind::File, 60_000_000);
    shelf.put("/home/a", large.clone());
    block_on(tab.inner.look(large.clone()));
    let asked = host.asked.lock().unwrap().clone();
    assert_eq!(asked, [("Download 60 MB?".to_owned(), "Download".to_owned())]);
    assert!(!shelf.calls().contains(&"fetch /home/a/scan.tif".to_owned()));
    host.allow.store(true, Ordering::SeqCst);
    block_on(tab.inner.look(large));
    assert!(shelf.calls().contains(&"fetch /home/a/scan.tif".to_owned()));
}

#[test]
fn space_closes_an_open_preview_before_it_opens_another() {
    let (tab, host, _, _) = open_on(&["plot.png"]);
    tab.inner.move_selection(1);
    let spawned = host.spawned.load(Ordering::SeqCst);
    tab.inner.toggle_look();
    // The previewer is asked whether it is open; the rest is work.
    assert_eq!(host.looked.lock().unwrap().clone(), [Vec::<String>::new()]);
    assert_eq!(host.spawned.load(Ordering::SeqCst), spawned + 1);
}

#[test]
fn upload_asks_the_view_for_files_into_the_open_directory() {
    let (tab, host, _, _) = open_on(&[]);
    *host.menu_choice.lock().unwrap() = Some(1);
    tab.inner.ask_upload();
    assert_eq!(tab.inner.take_ask(), Some(Ask::Upload { directory: "/home/a".into() }));
    tab.inner.add_menu();
    let titles = host.menus.lock().unwrap().len();
    assert_eq!(titles, 1);
}

#[test]
fn files_dropped_on_the_terminal_go_where_the_browser_is_and_their_paths_are_typed() {
    let (tab, _, surface, shelf) = open_on(&[]);
    let mut attached = tab;
    use cordis_plugin::Attachment;
    assert!(!attached.receive_files(&[]));
    assert!(attached.receive_files(&["/tmp/a b.txt".into()]));
    block_on(attached.inner.upload_for_shell(vec!["/tmp/a b.txt".into()]));
    assert!(shelf.has("/home/a/a b.txt"));
    assert_eq!(surface.pasted.lock().unwrap().clone(), ["'/home/a/a b.txt' "]);
    // Without a file session nothing is taken, and the next plugin is asked.
    let (mut quiet, _, _) = super::browser(None, None);
    assert!(!quiet.receive_files(&["/tmp/a.txt".into()]));
}

#[test]
fn before_the_browser_opens_a_drop_on_the_terminal_goes_home_and_moves_nothing() {
    let shelf = cordis_plugin::testing::FakeShelf::new("/home/a");
    let (tab, _, surface) = super::browser(Some("/srv"), Some(shelf.clone()));
    block_on(tab.inner.upload_for_shell(vec!["/tmp/a.txt".into()]));
    assert!(shelf.has("/home/a/a.txt"));
    assert_eq!(surface.pasted.lock().unwrap().clone(), ["/home/a/a.txt "]);
    assert_eq!(tab.inner.face().directory, None);
}

#[test]
fn a_drop_on_a_folder_row_lands_in_it_and_the_browser_stays() {
    let (tab, host, _, shelf) = open_on(&[]);
    shelf.put("/home/a", entry("/home/a", "src", FileKind::Directory, 0));
    block_on(tab.inner.reload_now());
    let spawned = host.spawned.load(Ordering::SeqCst);
    tab.inner.receive_into(vec!["/tmp/a.txt".into()], "/home/a/src".into());
    assert_eq!(host.spawned.load(Ordering::SeqCst), spawned + 1);
    let arrived = block_on(tab.inner.upload_into(vec!["/tmp/a.txt".into()], "/home/a/src".into()));
    assert_eq!(arrived, ["/home/a/src/a.txt"]);
    assert_eq!(tab.inner.face().directory.as_deref(), Some("/home/a"));
    assert_eq!(names(&tab), ["src"]);
}

#[test]
fn a_folder_downloads_with_what_is_in_it_under_a_free_name_and_skips_links() {
    let (tab, _, _, shelf) = open_on(&[]);
    let src = entry("/home/a", "src", FileKind::Directory, 0);
    shelf.put("/home/a", src.clone());
    shelf.put("/home/a/src", entry("/home/a/src", "main.rs", FileKind::File, 3));
    shelf.put("/home/a/src", entry("/home/a/src", "lib", FileKind::Directory, 0));
    shelf.put("/home/a/src/lib", entry("/home/a/src/lib", "mod.rs", FileKind::File, 3));
    shelf.put("/home/a/src", entry("/home/a/src", "loop", FileKind::Link, 0));
    let here = std::env::temp_dir().join(format!("cordis-files-test-{}", std::process::id()));
    std::fs::create_dir_all(here.join("src")).unwrap();
    block_on(tab.inner.save_into(vec![src], here.display().to_string()));
    // `src` was taken here, so the copy is `src 2`, with its folder inside.
    assert!(here.join("src 2").is_dir() && here.join("src 2/lib").is_dir());
    let calls = shelf.calls();
    let copy = here.join("src 2");
    assert!(calls.contains(&format!("save /home/a/src/main.rs {}", copy.display())));
    assert!(calls.contains(&format!("save /home/a/src/lib/mod.rs {}", copy.join("lib").display())));
    assert!(!calls.iter().any(|call| call.contains("loop")));
    std::fs::remove_dir_all(&here).unwrap();
}

#[test]
fn a_folder_name_from_the_far_side_stays_one_component_here() {
    let here = std::env::temp_dir().join(format!("cordis-files-name-{}", std::process::id()));
    std::fs::create_dir_all(&here).unwrap();
    let made = crate::save::fresh_directory(&here.display().to_string(), "../escape").unwrap();
    assert_eq!(std::path::Path::new(&made), here.join(".._escape"));
    std::fs::remove_dir_all(&here).unwrap();
}

#[test]
fn a_look_that_lands_nothing_takes_its_stand_in_away() {
    let (tab, host, _, shelf) = open_on(&["plot.png"]);
    host.previewer.store(true, Ordering::SeqCst);
    *shelf.failure.lock().unwrap() = Some(TransferError::Failed("gone".into()));
    block_on(tab.inner.look(entry("/home/a", "plot.png", FileKind::File, 3)));
    assert_eq!(
        host.looked.lock().unwrap().clone(),
        [vec!["/loading/plot.png".to_owned()], Vec::new()]
    );
}

#[test]
fn a_second_selection_skips_running_and_waiting_downloads_only_in_the_same_session_and_folder() {
    use crate::transfers::Direction;
    use std::task::{Context, Waker};

    let (tab, _, _, shelf) = open_on(&[]);
    let file = entry("/home/a", "plot.png", FileKind::File, 3);
    let folder = entry("/home/a", "plots", FileKind::Directory, 0);
    let other = entry("/home/b", "plot.png", FileKind::File, 3);
    let transfers = &tab.inner.transfers;
    let (batch, _) = transfers.reserve(vec![file.clone(), folder.clone()], "/tmp/picked");
    let mut running = std::pin::pin!(tab.inner.transfer::<()>(
        &file.name,
        Direction::Down,
        3,
        Some(batch[0].1.id),
        |_| Box::pin(std::future::pending())
    ));
    assert!(running.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
    block_on(tab.inner.save_into(vec![folder, file.clone(), other], "/tmp/picked/".into()));
    assert_eq!(transfers.rows().len(), 1);
    assert!(transfers.rows()[0].highlighted);
    assert_eq!(transfers.repeated_download().unwrap().1, "plot.png");
    assert!(
        !shelf
            .calls()
            .iter()
            .any(|call| call == "list /home/a/plots" || call.starts_with("save /home/a/"))
    );
    assert!(shelf.calls().iter().any(|call| call.starts_with("save /home/b/plot.png ")));
    block_on(tab.inner.save_into(vec![file.clone()], "/tmp/other".into()));
    assert!(shelf.calls().contains(&"save /home/a/plot.png /tmp/other".into()));
    let (second, _, _, remote) = open_on(&[]);
    block_on(second.inner.save_into(vec![file.clone()], "/tmp/picked".into()));
    assert!(remote.calls().contains(&"save /home/a/plot.png /tmp/picked".into()));
    drop(batch);
    assert!(transfers.repeated_download().is_none());
}

#[test]
fn failed_stopped_and_finished_downloads_release_the_destination() {
    let (tab, _, _, shelf) = open_on(&[]);
    let file = entry("/home/a", "plot.png", FileKind::File, 3);
    for failure in
        [Some(TransferError::Failed("Offline".into())), Some(TransferError::Stopped), None, None]
    {
        *shelf.failure.lock().unwrap() = failure;
        block_on(tab.inner.save_into(vec![file.clone()], "/tmp/picked".into()));
    }
    assert_eq!(shelf.calls().iter().filter(|call| call.starts_with("save ")).count(), 4);
    assert_eq!(tab.inner.transfers.rows().len(), 1);
}
