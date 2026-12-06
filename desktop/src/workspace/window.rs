//! The workspace window: opening it, and what it hears from AppKit and the app.

use std::sync::Arc;

use cordis_ui::{Chrome, Workspace};
use cordis_ui_gpui::{Assets, ChromeView, Ink};
use gpui::{
    App, Bounds, Context, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowKind,
    WindowOptions, point, prelude::*, px, size,
};
use gpui_platform::application;

use super::Desktop;
use crate::platform;

const TITLE: &str = "Cordis";
const LOCALHOST: &str = "localhost";

/// Opens the workspace window. `open` names a saved host to connect to
/// (`--open NAME`) in place of this machine.
pub fn run(open: Option<String>) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("cordis-session")
        .build()
        .map_err(|error| error.to_string())?;
    let runtime = Arc::new(runtime);
    let app = application().with_assets(Assets);
    // The Dock, when the window is ordered out. A visible summon is not this:
    // that click activates the app, and the panel puts the main window back.
    app.on_reopen(|_| platform::reveal());
    // A tap on a plugin's Live Activity: `cordis://plugin/<id>`. An
    // `ssh://` link: the host it names.
    app.on_open_urls(|urls| {
        for url in &urls {
            if let Some(plugin) = cordis_desktop_core::plugin_return::plugin(url) {
                platform::push_command(platform::Command::OpenPlugin(plugin));
            } else if let Some((destination, command)) =
                cordis_desktop_core::destination::run_request(url)
            {
                platform::push_command(platform::Command::RunOnHost(destination, command));
            } else if let Some(destination) = url
                .starts_with("ssh://")
                .then(|| cordis_desktop_core::destination::split(url))
                .flatten()
            {
                platform::push_command(platform::Command::OpenDestination(destination));
            }
        }
    });
    app.run(move |cx: &mut App| {
        // Before the window exists, so Dock Quit during launch still lands here.
        platform::install_quit_guard(TITLE);
        // The scene delegate exists by now: an export to the running app.
        platform::catch_activities();
        let _ = platform::apple_service(&serde_json::json!({"action":"state"}));
        crate::pane::apply_window_look(
            cordis_desktop_core::quick::Preferences::load().terminal,
            cx,
        );
        // A plugin that paints its own inspector draws the panels' symbols.
        cx.set_global(cordis_ui_gpui::PanelSymbols(platform::symbols()));
        // A field keeps a composing keyboard's candidates, as the terminal does.
        cx.set_global(cordis_ui_gpui::Keyboard { composes: cordis_view::composing_keyboard });
        let opened = cx.open_window(options(cx), |window, cx| {
            let chrome = cx.new(|_| chrome_view(window));
            cx.new(|cx| Desktop::new(chrome, runtime.clone(), open.clone(), window, cx))
        });
        let handle = match opened {
            Ok(handle) => handle,
            Err(error) => {
                eprintln!("cordis-desktop: window: {error}");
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
    let glass = crate::pane::glass(cordis_desktop_core::quick::Preferences::load().terminal);
    ChromeView {
        status_ribbons: Default::default(),
        workspace: Workspace {
            form: platform::form(),
            ..Workspace::mac(Chrome::WINDOW_WIDTH, Chrome::WINDOW_HEIGHT)
        },
        tabs: Vec::new(),
        tab_scroll: Default::default(),
        host: LOCALHOST.to_owned(),
        hosts: Vec::new(),
        presence: cordis_ui_gpui::Presence::Idle,
        host_open: false,
        settings_open: false,
        ink,
        glass: glass.is_some(),
        glass_opacity: glass.unwrap_or(1.0),
        symbols: platform::symbols(),
        mark: None,
        route: None,
        renaming: None,
        finding: None,
        accessories: Vec::new(),
        picker: Default::default(),
        dragging: Default::default(),
        notes: Default::default(),
        phone: Default::default(),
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
    #[cfg(not(target_os = "macos"))]
    {
        // Keep the restore bounds even if the platform removes the window before quit.
        let bounds = std::rc::Rc::new(std::cell::Cell::new(window.window_bounds().get_bounds()));
        let observed = bounds.clone();
        cx.observe_window_bounds(window, move |_, window, _| {
            observed.set(window.window_bounds().get_bounds());
        })
        .detach();
        let app: &mut App = cx;
        app.on_app_quit(move |_| {
            let bounds = bounds.get();
            let frame = cordis_desktop_core::quick::Frame {
                x: f32::from(bounds.origin.x).into(),
                y: f32::from(bounds.origin.y).into(),
                width: f32::from(bounds.size.width).into(),
                height: f32::from(bounds.size.height).into(),
            };
            if frame.width > 0.0 && frame.height > 0.0 {
                let mut prefs = cordis_desktop_core::quick::Preferences::load();
                prefs.frame = Some(frame);
                if let Err(error) = prefs.try_save() {
                    eprintln!("cordis-desktop: the window frame was not remembered: {error}");
                }
            }
            std::future::ready(())
        })
        .detach();
    }
    cx.on_app_quit(|this, _| {
        this.checkpoint_for_quit();
        std::future::ready(())
    })
    .detach();
    let desktop = cx.entity().downgrade();
    window.on_window_should_close(cx, move |window, cx| keep_open(desktop.clone(), window, cx));
    cx.observe_window_visibility(window, |_, _, _, cx| cx.notify()).detach();
    cx.observe_window_appearance(window, |this, window, cx| {
        this.window_dark = cordis_ui_gpui::is_dark(window.appearance());
        this.apply_ink(cx);
        this.sync_plugins(cx);
    })
    .detach();
    listen_for_commands(window, cx);
    poll_apple(window, cx);
}

/// What the platform asks of the window: quit, a Handoff offer tapped, a notification clicked.
fn listen_for_commands(window: &mut Window, cx: &mut Context<Desktop>) {
    cx.spawn_in(window, async move |this, cx| {
        loop {
            let command = platform::NextCommand.await;
            let quit = matches!(command, platform::Command::Quit);
            let alive = this.update_in(cx, |this, window, cx| match command {
                #[cfg(target_os = "macos")]
                platform::Command::Reopen(name) => {
                    platform::reveal();
                    window.activate_window();
                    if let Some(name) = name {
                        this.open_at_launch = Some((name, std::time::Instant::now()));
                        this.open_named_host(window, cx);
                    }
                }
                platform::Command::Quit => this.request_quit(window, cx),
                platform::Command::OpenPlugin(plugin) => this.open_plugin(&plugin, window, cx),
                platform::Command::OpenUrl(url) => cx.open_url(&url),
                platform::Command::TextStep(step) => this.pinched(step, cx),
                platform::Command::OpenDestination(destination) => {
                    this.open_destination(destination, window, cx)
                }
                platform::Command::RunOnHost(destination, command) => {
                    this.run_on_host(destination, command, window, cx)
                }
                platform::Command::ContinueFrom(info) => this.offered(&info, window, cx),
                #[cfg(target_os = "macos")]
                platform::Command::PluginNotification { plugin, token } => {
                    this.activate_plugin_notification(&plugin, &token, window, cx)
                }
                #[cfg(any(target_os = "macos", target_os = "ios"))]
                platform::Command::TerminalNotification(key) => {
                    this.activate_terminal_notification(key, window, cx)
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
    let prefs = cordis_desktop_core::quick::Preferences::load();
    let wanted =
        prefs.frame.map_or(size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT)), |frame| {
            size(px(frame.width as f32), px(frame.height as f32))
        });
    let bounds = cx
        .primary_display()
        .map(|display| {
            let visible = display.visible_bounds();
            let fitted =
                size(wanted.width.min(visible.size.width), wanted.height.min(visible.size.height));
            Bounds::centered_at(visible.center(), fitted)
        })
        .unwrap_or_else(|| Bounds::new(point(px(80.0), px(80.0)), wanted));
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(TITLE.into()),
            appears_transparent: true,
            // AppKit's own cluster; the layout reserves `Chrome::TRAFFIC_LIGHTS` for it.
            traffic_light_position: None,
        }),
        app_id: Some("cordis-desktop".to_owned()),
        // Frosted Glass is blurred; every other theme is opaque.
        window_background: crate::pane::window_background(prefs.terminal),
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
