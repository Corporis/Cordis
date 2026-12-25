//! The workspace window: opening it, and what it hears from AppKit and the app.

use std::sync::Arc;

use cordis_ui::{Chrome, Workspace};
use cordis_ui_gpui::{Assets, ChromeView};
use gpui::{
    App, Bounds, Context, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowKind,
    WindowOptions, point, prelude::*, px, size,
};
use gpui_platform::application;

use super::Desktop;
use crate::platform;
use crate::settings_window::corporis_window::open_window;

const TITLE: &str = "Cordis";

/// Opens the workspace window. `open` names a saved host to connect to
/// (`--open NAME`) in place of this machine.
pub fn run(
    open: Option<String>,
    #[cfg(windows)] ssh_destination: Option<cordis_desktop_core::destination::Destination>,
) -> Result<(), String> {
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
        crate::stall_watch::watch_main_thread(cx);
        #[cfg(any(windows, target_os = "macos"))]
        crate::dialog::install(cx);
        #[cfg(windows)]
        {
            cx.set_app_identity(platform::notifications::APP_ID, TITLE);
            cx.set_global(cordis_ui_gpui::CaptionActions(platform::caption_action));
            cx.set_global(cordis_ui_gpui::CaptionHitTest(platform::caption_bounds));
            cx.set_global(cordis_ui_gpui::TooltipLayout(Desktop::report_tooltip));
            cx.set_global(cordis_plugin_draw::WindowsFileDrag(platform::start_file_drag));
        }
        // Before the window exists, so Dock Quit during launch still lands here.
        platform::install_quit_guard(TITLE);
        // The scene delegate exists by now: an export to the running app.
        platform::catch_activities();
        let _ = platform::apple_service(&serde_json::json!({"action":"state"}));
        let terminal = cordis_desktop_core::quick::Preferences::load().terminal;
        crate::pane::apply_window_look(terminal, None, cx);
        // The person's style file, and the app's style before any window
        // exists: what the first window, and anything opened before the
        // workspace resolves its own, draw in.
        let problem = crate::theme::reload_user_style(cx);
        let system = crate::pane::system_window_appearance(cx.window_appearance());
        let tokens = crate::theme::resolve(&terminal, cordis_ui_gpui::is_dark(system), cx);
        cordis_ui_gpui::AppTokens::set(tokens, cx);
        // A plugin that paints its own inspector draws the panels' symbols.
        cx.set_global(cordis_ui_gpui::PanelSymbols(platform::symbols()));
        #[cfg(windows)]
        let from_ssh = ssh_destination.is_some();
        // A field keeps a composing keyboard's candidates, as the terminal does.
        cx.set_global(cordis_ui_gpui::Keyboard { composes: cordis_view::composing_keyboard });
        let build = move |window: &mut Window, cx: &mut App| {
            let chrome = cx.new(|cx| {
                cordis_ui_gpui::follow_style(cx);
                chrome_view()
            });
            cx.new(|cx| {
                Desktop::new(
                    chrome,
                    runtime.clone(),
                    open.clone(),
                    #[cfg(windows)]
                    from_ssh,
                    window,
                    cx,
                )
            })
        };
        open_window(options(cx), cx, build, move |opened, cx| {
            let handle = match opened {
                Ok(handle) => handle,
                Err(error) => {
                    eprintln!("cordis-desktop: window: {error}");
                    cx.quit();
                    return;
                }
            };
            opened_window(handle, cx);
            if let Some(dialog) = problem {
                let _ = handle.update(cx, |this, _, cx| this.tell(dialog, cx));
            }
            #[cfg(windows)]
            if let Some(destination) = ssh_destination {
                platform::push_command(platform::Command::OpenDestination(destination));
            }
        })
        .detach();
    });
    Ok(())
}

/// The chrome as a new window first draws it, in the app's `ink`.
fn chrome_view() -> ChromeView {
    let workspace = if cfg!(windows) { Workspace::windows } else { Workspace::mac };
    ChromeView {
        status_ribbons: Default::default(),
        workspace: Workspace {
            form: platform::form(),
            ..workspace(Chrome::WINDOW_WIDTH, Chrome::WINDOW_HEIGHT)
        },
        tabs: Vec::new(),
        tab_scroll: Default::default(),
        host: String::new(),
        hosts: Vec::new(),
        presence: cordis_ui_gpui::Presence::Idle,
        host_open: false,
        settings_open: false,
        symbols: platform::symbols(),
        mark: None,
        route: None,
        renaming: None,
        finding: None,
        accessories: Vec::new(),
        picker: Default::default(),
        // A desk's terminal is a surface of its own: the picker goes over it
        // in a window, its glass blurring the terminal under it.
        picker_window: cfg!(any(target_os = "macos", windows)),
        dragging: Default::default(),
        notes: Default::default(),
        phone: Default::default(),
    }
}

/// The window exists: commands, the platform's hold on it, and quitting with it.
fn opened_window(handle: WindowHandle<Desktop>, cx: &mut App) {
    crate::commands::install(handle, cx);
    handle
        .update(cx, |_, window, cx| {
            watch_window(window, cx);
            #[cfg(windows)]
            {
                platform::set_window_icon(window);
                platform::attach_window(window, cx);
                window.activate_window();
            }
        })
        .ok();
    #[cfg(not(windows))]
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
    #[cfg(target_os = "macos")]
    {
        // Option as Meta's Automatic follows the layout.
        let desktop = cx.entity().downgrade();
        cx.on_keyboard_layout_change(move |cx| {
            let _ = desktop.update(cx, |this, cx| this.apply_option_key(cx));
        })
        .detach();
    }
    #[cfg(windows)]
    {
        platform::track_workspace(window, cx);
        crate::pane::track_native_frame(window, cx);
        let desktop = cx.entity().downgrade();
        cx.on_keyboard_layout_change(move |cx| {
            let _ = desktop.update(cx, |this, cx| {
                let overrides = this.bindings.overrides().clone();
                this.bindings = crate::commands::Bindings::for_app(overrides, cx);
                this.sync(cx);
            });
        })
        .detach();
    }
    #[cfg(not(any(target_os = "macos", windows)))]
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
        let appearance = crate::pane::system_window_appearance(window.appearance());
        let dark = cordis_ui_gpui::is_dark(appearance);
        #[cfg(windows)]
        if this.window_dark == dark {
            return;
        }
        this.window_dark = dark;
        this.apply_ink(cx);
        this.sync_plugins(cx);
    })
    .detach();
    // The app's style is the one copy every window reads; a terminal view
    // is the SDK's and reads no global of the app's, so it is handed its
    // style whenever that changes.
    cx.observe_global::<cordis_ui_gpui::AppTokens>(|this, cx| {
        this.restyle_terminals(cx);
        cx.notify();
    })
    .detach();
    cx.observe_global::<crate::theme::UserStyleFile>(|this, cx| this.apply_ink(cx)).detach();
    listen_for_commands(window, cx);
    poll_apple(window, cx);
    watch_user_style(window, cx);
    follow_package_updates(window, cx);
}

/// How often installed packages are looked at: an update published from
/// outside the app runs within this.
const PACKAGE_POLL: std::time::Duration = std::time::Duration::from_secs(2);

fn follow_package_updates(window: &mut Window, cx: &mut Context<Desktop>) {
    cx.spawn_in(window, async move |this, cx| {
        loop {
            cx.background_executor().timer(PACKAGE_POLL).await;
            if this.update(cx, |this, cx| this.reload_replaced_packages(cx)).is_err() {
                break;
            }
        }
    })
    .detach();
}

/// How often `style.json` is looked at: a save shows within this.
const USER_STYLE_POLL: std::time::Duration = std::time::Duration::from_secs(1);

/// `style.json` is read again whenever it is saved, and the app repaints
/// in it; what could not be applied is said once, over this window.
fn watch_user_style(window: &mut Window, cx: &mut Context<Desktop>) {
    cx.spawn_in(window, async move |this, cx| {
        loop {
            cx.background_executor().timer(USER_STYLE_POLL).await;
            let alive = this.update(cx, |this, cx| {
                if let Some(dialog) = crate::theme::reload_user_style(cx) {
                    this.tell(dialog, cx);
                }
            });
            if alive.is_err() {
                break;
            }
        }
    })
    .detach();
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
                #[cfg(any(target_os = "macos", windows))]
                platform::Command::Settings => this.open_settings(None, cx),
                #[cfg(windows)]
                platform::Command::AppearanceChanged => {
                    let opaque_before = platform::opaque_required();
                    if !platform::refresh_appearance() {
                        return;
                    }
                    let appearance = crate::pane::system_window_appearance(window.appearance());
                    this.window_dark = cordis_ui_gpui::is_dark(appearance);
                    let opaque_changed = opaque_before != platform::opaque_required();
                    if opaque_changed {
                        window.set_background_appearance(crate::pane::window_background(
                            this.terminal_appearance(),
                        ));
                        this.set_terminal_appearance(this.appearance, cx);
                    } else {
                        this.apply_ink(cx);
                    }
                    this.refresh_settings_appearance(opaque_changed, cx);
                    this.sync_plugins(cx);
                }
                platform::Command::OpenPlugin(plugin) => this.open_plugin(&plugin, window, cx),
                platform::Command::OpenUrl(url) => cx.open_url(&url),
                platform::Command::TextStep(step) => this.pinched(step, cx),
                platform::Command::OpenDestination(destination) => {
                    this.open_destination(destination, window, cx)
                }
                platform::Command::RunOnHost(destination, command) => {
                    this.run_on_host(destination, command, window, cx)
                }
                #[cfg(windows)]
                platform::Command::OpenNamedHost(host) => {
                    this.open_at_launch = Some((host, std::time::Instant::now()));
                    this.open_named_host(window, cx);
                }
                platform::Command::ContinueFrom(info) => this.offered(&info, window, cx),
                #[cfg(target_os = "ios")]
                platform::Command::OpenedNotice(payload) => this.open_noticed(&payload, window, cx),
                #[cfg(any(target_os = "macos", target_os = "ios", windows))]
                platform::Command::PluginNotification { plugin, token } => {
                    this.activate_plugin_notification(&plugin, &token, window, cx)
                }
                #[cfg(any(target_os = "macos", target_os = "ios", windows))]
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
                #[cfg(target_os = "ios")]
                this.land_pending_notice(window, cx);
                this.land_waiting_devices(window, cx);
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
    if window.has_active_prompt() {
        crate::platform::dismiss(window);
        return false;
    }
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
    let options = WindowOptions {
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
    };
    #[cfg(windows)]
    let options = windows_options(options, prefs.frame, cx);
    options
}

#[cfg(windows)]
fn windows_options(
    mut options: WindowOptions,
    legacy: Option<cordis_desktop_core::quick::Frame>,
    cx: &App,
) -> WindowOptions {
    // Install the taskbar message handler before Explorer sees the window.
    options.show = false;
    let placement = platform::restore_workspace(cx).or_else(|| {
        let frame = legacy?;
        let position = point(px(frame.x as f32), px(frame.y as f32));
        let anchor = position + point(px(40.0), px(12.0));
        let display =
            cx.displays().into_iter().find(|display| display.visible_bounds().contains(&anchor))?;
        let work = display.visible_bounds();
        let extent = size(
            px(frame.width as f32).min(work.size.width),
            px(frame.height as f32).min(work.size.height),
        );
        let origin = point(
            position.x.max(work.left()).min(work.right() - extent.width),
            position.y.max(work.top()).min(work.bottom() - extent.height),
        );
        Some((display, WindowBounds::Windowed(Bounds::new(origin, extent))))
    });
    let display = if let Some((display, bounds)) = placement {
        options.window_bounds = Some(bounds);
        Some(display)
    } else {
        cx.primary_display()
    };
    let minimum = size(px(Chrome::WINDOWS_MIN_WIDTH), px(Chrome::WINDOWS_MIN_HEIGHT));
    options.window_min_size = Some(minimum);
    if let Some(display) = display {
        let work = display.visible_bounds().size;
        options.display_id = Some(display.id());
        options.window_min_size =
            Some(size(minimum.width.min(work.width), minimum.height.min(work.height)));
    }
    options
}

#[cfg(all(test, windows, feature = "snapshot"))]
mod tests {
    use super::*;
    use crate::theme::set_style;
    use cordis_ui_gpui::Ink;
    use gpui::{Entity, WindowBackgroundAppearance, div, rgb};

    #[test]
    #[ignore = "requires the Windows desktop and GPUI compositor"]
    fn a_frosted_tab_continues_the_terminal_backdrop() {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use std::{cell::RefCell, rc::Rc};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SendMessageW, WA_ACTIVE, WA_INACTIVE, WM_ACTIVATE,
        };

        if !crate::tests::in_compositor_process() {
            return;
        }

        struct WorkspaceBackdrop {
            chrome: Entity<ChromeView>,
            fixed_opacity: Option<f32>,
        }

        impl gpui::Render for WorkspaceBackdrop {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let chrome = self.chrome.read(cx);
                div()
                    .relative()
                    .size_full()
                    .bg(rgb(chrome.ink(cx).surface)
                        .opacity(self.fixed_opacity.unwrap_or(chrome.glass_opacity(cx))))
                    .child(self.chrome.clone())
            }
        }

        let captured = Rc::new(RefCell::new(Vec::new()));
        let samples = captured.clone();
        let captured_edges = Rc::new(RefCell::new(Vec::new()));
        let edges = captured_edges.clone();
        let captured_captions = Rc::new(RefCell::new(Vec::new()));
        let captions = captured_captions.clone();
        let captured_foregrounds = Rc::new(RefCell::new(Vec::new()));
        let foregrounds = captured_foregrounds.clone();
        application().with_assets(Assets).run(move |cx| {
            let frame = Bounds::new(point(px(120.0), px(120.0)), size(px(620.0), px(340.0)));
            let opening = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(frame)),
                    window_background: WindowBackgroundAppearance::Blurred,
                    focus: false,
                    ..Default::default()
                },
                |window, cx| {
                    let chrome = cx.new(|cx| {
                        cordis_ui_gpui::follow_style(cx);
                        let mut view = chrome_view();
                        view.workspace = Workspace::windows(620.0, 340.0);
                        view.tabs = vec![cordis_ui::Tab::new("Terminal").selected()];
                        view
                    });
                    cx.new(|_| WorkspaceBackdrop { chrome, fixed_opacity: None })
                },
            );
            cx.spawn(async move |cx| {
                let window = opening.await.unwrap();
                use WindowBackgroundAppearance::{Blurred, Opaque};
                for (dark, background, opacity) in [
                    (true, Blurred, 0.5),
                    (true, Blurred, 0.6),
                    (true, Blurred, 0.8),
                    (true, Opaque, 1.0),
                    (false, Blurred, 0.5),
                    (false, Blurred, 0.8),
                    (false, Opaque, 1.0),
                ] {
                    window
                        .update(cx, |page, window, cx| {
                            use cordis_desktop_core::appearance::{Theme, colors};
                            let ink =
                                Ink::for_dark(dark).on(colors(Theme::Frosted, dark).background);
                            set_style(ink, (opacity < 1.0).then_some(opacity), cx);
                            page.chrome.update(cx, |chrome, cx| {
                                chrome.tabs = vec![
                                    cordis_ui::Tab::new("Terminal 1").selected(),
                                    cordis_ui::Tab::new("Build logs"),
                                ];
                                cx.notify();
                            });
                            window.set_background_appearance(background);
                            cx.notify();
                        })
                        .unwrap();
                    cx.update_window(window.into(), |_, window, cx| {
                        window.draw(cx).clear(cx);
                        let image = window.render_to_image().unwrap();
                        let physical =
                            |points: f32| (points * window.scale_factor()).round() as u32;
                        let pixel = |x, y| image.get_pixel(physical(x), physical(y)).0;
                        let inside = Chrome::APP_MENU_WIDTH + Chrome::TAB_FILLET + 35.0;
                        let tab = pixel(inside, Chrome::TAB_LIFT + 4.0);
                        let tab_foot = pixel(inside, Chrome::TAB - 0.8);
                        let terminal = pixel(inside, Chrome::TAB + 20.0);
                        let strip = pixel(320.0, 10.0);
                        let status = pixel(320.0, 340.0 - Chrome::STATUS / 2.0);
                        samples
                            .borrow_mut()
                            .push((opacity, tab, tab_foot, terminal, strip, status));
                    })
                    .unwrap();
                }
                for (selected, delta) in [(0, -70.0), (5, 70.0)] {
                    window
                        .update(cx, |page, window, cx| {
                            set_style(Ink::for_dark(true), Some(0.5), cx);
                            page.chrome.update(cx, |chrome, cx| {
                                chrome.tabs = (0..6)
                                    .map(|index| {
                                        let mut tab = cordis_ui::Tab::new(format!(
                                            "Terminal {index} with a long title"
                                        ));
                                        tab.selected = index == selected;
                                        tab
                                    })
                                    .collect();
                                cx.notify();
                            });
                            window.set_background_appearance(Blurred);
                            cx.notify();
                        })
                        .unwrap();
                    // Let the overflow button take its place before scrolling the strip.
                    cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                    cx.update_window(window.into(), |_, window, cx| {
                        window.draw(cx).clear(cx);
                        window.dispatch_event(
                            gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                                position: point(px(140.0), px(18.0)),
                                delta: gpui::ScrollDelta::Pixels(point(px(delta), px(0.0))),
                                modifiers: gpui::Modifiers::default(),
                                touch_phase: gpui::TouchPhase::Moved,
                                source: gpui::ScrollSource::Pointer,
                            }),
                            cx,
                        );
                        window.draw(cx).clear(cx);
                        let image = window.render_to_image().unwrap();
                        let scale = window.scale_factor();
                        let pixel = |x: f32, y: f32| {
                            image
                                .get_pixel((x * scale).round() as u32, (y * scale).floor() as u32)
                                .0
                        };
                        let end = 620.0
                            - 3.0 * Chrome::CAPTION_BUTTON_WIDTH
                            - Chrome::WINDOWS_DRAG_WIDTH
                            - 2.0 * Chrome::TAB;
                        let (inside, outside) = if selected == 0 {
                            (Chrome::APP_MENU_WIDTH + 4.0, Chrome::APP_MENU_WIDTH - 4.0)
                        } else {
                            (end - 4.0, end + 4.0)
                        };
                        let y = Chrome::TAB_LIFT + 4.0;
                        let terminal = pixel(inside, Chrome::TAB + 20.0);
                        let tab = pixel(inside, y);
                        let strip = pixel(outside, y);
                        let line = pixel(inside, Chrome::TAB - 0.5);
                        edges.borrow_mut().push((selected, terminal, tab, strip, line));
                    })
                    .unwrap();
                }
                let hwnd = window
                    .update(cx, |_, window, _| {
                        let RawWindowHandle::Win32(handle) =
                            window.window_handle().unwrap().as_raw()
                        else {
                            unreachable!("Windows test window")
                        };
                        handle.hwnd.get()
                    })
                    .unwrap();
                for active in [true, false, true] {
                    // This test owns the window. Exercise the activation callback
                    // without changing which application has the real foreground.
                    let state = if active { WA_ACTIVE } else { WA_INACTIVE };
                    unsafe { SendMessageW(hwnd as _, WM_ACTIVATE, state as usize, 0) };
                    for _ in 0..50 {
                        if window.update(cx, |_, window, _| window.is_window_active()).unwrap()
                            == active
                        {
                            break;
                        }
                        cx.background_executor().timer(std::time::Duration::from_millis(10)).await;
                    }
                    cx.update_window(window.into(), |_, window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: point(px(200.0), px(120.0)),
                                modifiers: gpui::Modifiers::default(),
                                pressed_button: None,
                            }),
                            cx,
                        );
                        window.draw(cx).clear(cx);
                        let image = window.render_to_image().unwrap();
                        let physical = |value: f32| (value * window.scale_factor()).round() as u32;
                        let center = 620.0 - 2.5 * Chrome::CAPTION_BUTTON_WIDTH;
                        let image = &image;
                        let foreground = (physical(6.0)..physical(26.0))
                            .flat_map(|y| {
                                (physical(center - 10.0)..physical(center + 10.0)).map(move |x| {
                                    let [red, _, _, alpha] = image.get_pixel(x, y).0;
                                    red.saturating_add(255 - alpha)
                                })
                            })
                            .max()
                            .unwrap();
                        captions.borrow_mut().push((window.is_window_active(), foreground));
                    })
                    .unwrap();
                }
                // Render the chrome over identical glass for both samples, varying only the
                // opacity reported to the foreground paint.
                for dark in [true, false] {
                    let mut samples = Vec::new();
                    for opacity in [1.0, 0.5] {
                        window
                            .update(cx, |page, _, cx| {
                                page.fixed_opacity = Some(0.5);
                                set_style(Ink::for_dark(dark), Some(opacity), cx);
                                page.chrome.update(cx, |chrome, cx| {
                                    chrome.tabs = vec![
                                        cordis_ui::Tab::new("A").selected(),
                                        cordis_ui::Tab::new("Review"),
                                    ];
                                    cx.notify();
                                });
                                cx.notify();
                            })
                            .unwrap();
                        cx.update_window(window.into(), |_, window, cx| {
                            window.draw(cx).clear(cx);
                            let image = window.render_to_image().unwrap();
                            let physical =
                                |value: f32| (value * window.scale_factor()).round() as u32;
                            let minimize = 620.0 - 2.5 * Chrome::CAPTION_BUTTON_WIDTH;
                            let settings = 620.0 - Chrome::SPACE_INSET - Chrome::STATUS / 2.0;
                            let status_center = 340.0 - Chrome::STATUS / 2.0;
                            let backdrop = if dark { 245u16 } else { 10u16 };
                            let separation = |left, top, right, bottom| {
                                let (low, high) = (physical(top)..physical(bottom))
                                    .flat_map(|y| {
                                        let image = &image;
                                        (physical(left)..physical(right)).map(move |x| {
                                            let [red, _, _, alpha] = image.get_pixel(x, y).0;
                                            u16::from(red) + backdrop * u16::from(255 - alpha) / 255
                                        })
                                    })
                                    .fold((255, 0), |(low, high), value| {
                                        (low.min(value), high.max(value))
                                    });
                                high - low
                            };
                            samples.push([
                                separation(minimize - 10.0, 6.0, minimize + 10.0, 26.0),
                                separation(102.0, 10.0, 142.0, 27.0),
                                separation(
                                    settings - 8.0,
                                    status_center - 8.0,
                                    settings + 8.0,
                                    status_center + 8.0,
                                ),
                            ]);
                        })
                        .unwrap();
                    }
                    foregrounds.borrow_mut().push((dark, samples));
                }
                cx.update_window(window.into(), |_, window, cx| {
                    window.remove_window();
                    cx.quit();
                })
                .unwrap();
            })
            .detach();
        });
        let samples = captured.borrow();
        assert_eq!(samples.len(), 7);
        for &(opacity, tab, tab_foot, terminal, strip, status) in samples.iter() {
            let alpha = (255.0 * opacity).round() as u8;
            assert!(terminal[3].abs_diff(alpha) <= 1, "terminal at {opacity}: {terminal:?}");
            assert_eq!(tab_foot, terminal, "tab meets the terminal at {opacity}");
            assert_ne!(strip, tab, "the surrounding tab strip keeps its shade");
            if opacity <= 0.6 {
                assert!(
                    tab[3] >= 165 && tab[3] < strip[3],
                    "selected tab tint at {opacity}: {tab:?}"
                );
                assert!(strip[3] >= 195, "tab strip tint over low-opacity glass: {strip:?}");
                assert!(status[3] >= 195, "status bar tint over low-opacity glass: {status:?}");
            } else {
                assert_eq!(tab, terminal, "the tab shares the terminal tint at {opacity}");
                assert_eq!(status, terminal, "unmodified status bar tint at {opacity}");
            }
        }
        let edges = captured_edges.borrow();
        assert_eq!(edges.len(), 2);
        for &(selected, terminal, tab, strip, line) in edges.iter() {
            assert!(tab[3] > terminal[3], "title tint on partly visible tab {selected}");
            assert_ne!(strip, terminal, "shade outside the scroll viewport for tab {selected}");
            assert_eq!(line, terminal, "bottom edge below partly visible tab {selected}");
        }
        let captions = captured_captions.borrow();
        let [(true, active), (false, inactive), (true, restored)] = captions.as_slice() else {
            panic!("expected active, inactive and restored captions, got {captions:?}");
        };
        assert!(active.saturating_sub(*inactive) > 10, "{captions:?}");
        assert_eq!(active, restored);
        for (dark, samples) in captured_foregrounds.borrow().iter() {
            let [normal, boosted] = samples.as_slice() else {
                panic!("expected two foreground samples, got {samples:?}");
            };
            for (index, label) in ["caption", "unselected tab", "settings"].iter().enumerate() {
                assert!(
                    boosted[index].saturating_sub(normal[index]) > 5,
                    "{label} (dark = {dark}): normal {normal:?}, boosted {boosted:?}",
                );
            }
        }
    }
}
