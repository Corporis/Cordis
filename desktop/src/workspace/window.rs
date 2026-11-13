//! The workspace window: opening it, and what it hears from AppKit and the app.

use std::sync::Arc;

use gpui::{
    App, Bounds, Context, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowKind,
    WindowOptions, point, prelude::*, px, size,
};
use gpui_platform::application;
use tether_ui::{Assets, Chrome, ChromeView, Ink, Workspace};

use super::Desktop;
use crate::platform;

const TITLE: &str = "Tether";
const LOCALHOST: &str = "localhost";

/// Opens the workspace window. `open` names a saved host to connect to
/// (`--open NAME`) in place of this machine.
pub fn run(open: Option<String>) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("tether-session")
        .build()
        .map_err(|error| error.to_string())?;
    let runtime = Arc::new(runtime);
    let app = application().with_assets(Assets);
    // The Dock, when the window is ordered out. A visible summon is not this:
    // that click activates the app, and the panel puts the main window back.
    app.on_reopen(|_| platform::reveal());
    app.run(move |cx: &mut App| {
        // Before the window exists, so Dock Quit during launch still lands here.
        platform::install_quit_guard(TITLE);
        let _ = platform::apple_service(&serde_json::json!({"action":"state"}));
        // The Mac app's preferences come over before anything reads them.
        platform::adopt_legacy_preferences();
        crate::pane::apply_window_look(tether_desktop::quick::Preferences::load().terminal, cx);
        // A plugin that paints its own inspector draws the panels' symbols.
        cx.set_global(tether_ui::PanelSymbols(platform::symbols()));
        let opened = cx.open_window(options(cx), |window, cx| {
            let chrome = cx.new(|_| chrome_view(window));
            cx.new(|cx| Desktop::new(chrome, runtime.clone(), open.clone(), window, cx))
        });
        let handle = match opened {
            Ok(handle) => handle,
            Err(error) => {
                eprintln!("tether-desktop: window: {error}");
                cx.quit();
                return;
            }
        };
        opened_window(handle, cx);
    });
    Ok(())
}

/// The chrome as a new window first draws it.
fn chrome_view(window: &Window) -> ChromeView {
    let ink = Ink::for_appearance(window.appearance());
    let glass = crate::pane::glass(tether_desktop::quick::Preferences::load().terminal);
    ChromeView {
        status_ribbons: Default::default(),
        workspace: Workspace::mac(Chrome::WINDOW_WIDTH, Chrome::WINDOW_HEIGHT),
        tabs: Vec::new(),
        tab_scroll: Default::default(),
        host: LOCALHOST.to_owned(),
        hosts: Vec::new(),
        presence: tether_ui::Presence::Idle,
        host_open: false,
        settings_open: false,
        ink,
        glass: glass.is_some(),
        glass_opacity: glass.unwrap_or(1.0),
        symbols: platform::symbols(),
        mark: None,
        route: None,
        renaming: None,
        accessories: Vec::new(),
        picker: Default::default(),
        dragging: Default::default(),
        notes: Default::default(),
    }
}

/// The window exists: commands, the platform's hold on it, and quitting with it.
fn opened_window(handle: WindowHandle<Desktop>, cx: &mut App) {
    crate::commands::install(handle, cx);
    handle.update(cx, |_, window, cx| watch_window(window, cx)).ok();
    platform::attach_window(TITLE);
    let _ = handle.update(cx, |this, _, _| {
        this.quick_unregistered = this.apply_global_shortcuts();
    });
    platform::place_window(TITLE);
    cx.spawn(async move |cx| {
        // Finish-launching can still collapse the frame after the first
        // placement. Put the size back, without activating again.
        for delay in [50, 300] {
            cx.background_executor().timer(std::time::Duration::from_millis(delay)).await;
            cx.update(|_| platform::repair_window(TITLE));
        }
    })
    .detach();
    let workspace = gpui::AnyWindowHandle::from(handle).window_id();
    cx.on_window_closed(move |cx, closed| {
        if closed == workspace {
            cx.quit();
        }
    })
    .detach();
}

/// The red button and a terminate both ask here. Hide orders the window out,
/// so closing it does not quit the process. Quit asks before `cx.quit()`.
fn watch_window(window: &mut Window, cx: &mut Context<Desktop>) {
    cx.on_app_quit(|this, _| {
        this.checkpoint_for_quit();
        std::future::ready(())
    })
    .detach();
    let desktop = cx.entity().downgrade();
    window.on_window_should_close(cx, move |window, cx| keep_open(desktop.clone(), window, cx));
    cx.observe_window_visibility(window, |_, _, _, cx| cx.notify()).detach();
    cx.observe_window_appearance(window, |this, window, cx| {
        let ink = Ink::for_appearance(window.appearance());
        this.chrome.update(cx, |view, cx| {
            view.ink = ink;
            cx.notify();
        });
        this.plugins.panel.update(cx, |panel, cx| {
            panel.ink = ink;
            cx.notify();
        });
        this.sync_plugins(cx);
        cx.notify();
    })
    .detach();
    listen_for_commands(window, cx);
    poll_apple(window, cx);
}

/// What the platform asks of the window: quit, a Handoff, a notification clicked.
fn listen_for_commands(window: &mut Window, cx: &mut Context<Desktop>) {
    cx.spawn_in(window, async move |this, cx| {
        loop {
            let command = platform::NextCommand.await;
            let quit = matches!(command, platform::Command::Quit);
            let alive = this.update_in(cx, |this, window, cx| match command {
                platform::Command::Quit => this.request_quit(window, cx),
                platform::Command::AcceptHandoff => this.accept_handoff(window, cx),
                #[cfg(target_os = "macos")]
                platform::Command::PluginNotification { plugin, token } => {
                    this.activate_plugin_notification(&plugin, &token, window, cx)
                }
            });
            if alive.is_err() {
                // A quit AppKit is holding still gets its answer.
                if quit {
                    platform::answer_terminate(false);
                }
                break;
            }
        }
    })
    .detach();
}

fn poll_apple(window: &mut Window, cx: &mut Context<Desktop>) {
    cx.spawn_in(window, async move |this, cx| {
        loop {
            cx.background_executor().timer(std::time::Duration::from_millis(750)).await;
            let polled = this.update_in(cx, |this, window, cx| {
                this.open_pending_host(window, cx);
                this.poll_apple(cx)
            });
            if !polled.unwrap_or(false) {
                break;
            }
        }
    })
    .detach();
}

pub(super) fn keep_open(
    desktop: gpui::WeakEntity<Desktop>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if platform::close_allowed() {
        return true;
    }
    match platform::close_decision() {
        platform::CloseDecision::Allow => true,
        platform::CloseDecision::Hide => {
            platform::hide_for_close();
            false
        }
        platform::CloseDecision::Quit => {
            window
                .spawn(cx, async move |cx| {
                    let _ = desktop.update_in(cx, |this, window, cx| this.request_quit(window, cx));
                })
                .detach();
            false
        }
    }
}

fn options(cx: &App) -> WindowOptions {
    let wanted = size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT));
    let bounds = cx
        .primary_display()
        .map(|display| Bounds::centered_at(display.visible_bounds().center(), wanted))
        .unwrap_or_else(|| Bounds::new(point(px(80.0), px(80.0)), wanted));
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(TITLE.into()),
            appears_transparent: true,
            // AppKit's own cluster; the layout reserves `Chrome::TRAFFIC_LIGHTS` for it.
            traffic_light_position: None,
        }),
        app_id: Some("tether-desktop".to_owned()),
        // Frosted Glass is blurred; every other theme is opaque.
        window_background: crate::pane::window_background(
            tether_desktop::quick::Preferences::load().terminal,
        ),
        // The strip is ours. Without this macOS delays clicks there while it decides about a drag.
        app_owns_titlebar_drag: true,
        // A panel, so the shortcut can take keys without activating the app.
        // The ordinary level is set once the window exists.
        kind: WindowKind::Floating,
        window_min_size: Some(size(px(Chrome::WINDOW_MIN_WIDTH), px(Chrome::WINDOW_MIN_HEIGHT))),
        focus: true,
        show: true,
        ..Default::default()
    }
}
