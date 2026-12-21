# Desktop conventions

A primary click opens the main interaction. A secondary click opens the task menu.
Cordis reveals the workspace, Hepatis shows history, Oculi starts capture,
Nervi toggles its panel and Cerebri brings the library forward.

Edit the Rust modules here. From the parent of the five repositories, run
`python3 Cordis/scripts/sync_desktop.py` and check the result with
`python3 Cordis/scripts/sync_desktop.py --check`. Include each generated
`corporis_*.rs` snapshot in its consuming repository so it can build independently.

- `window.rs` handles GPUI Settings activation, placement and window options.
- `form.rs` lays out the sidebar and page and handles keyboard navigation.
- `group.rs` renders preference groups and warnings.
- `tray.rs` handles primary clicks for tray-icon apps with native menus.

Each app owns the contents and storage of its preferences. Cordis and Nervi
keep their platform menu implementations. Cerebri uses the shared GPUI windows and tray with Wry for React content.
