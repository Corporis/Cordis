//! Each page drawn off screen to a PNG, to compare with a reference:
//! `./scripts/cordis.sh --snapshot <dir>`, or
//! `CORDIS_SNAPSHOT_DIR=<dir> [CORDIS_SNAPSHOT_LIBRARY=<copy of identity.sqlite>]
//! [CORDIS_SNAPSHOT_HEIGHT=<points>] [CORDIS_SNAPSHOT_THEME=soft|classic|frosted] cargo run -p cordis-desktop --features snapshot`.
//! On the main thread, as the Mac platform must be, so not a test.
//!
//! What is drawn is the app's own: the chrome on the default theme's
//! background (`themed_ink`), and sample hosts that name nobody's machine.
//! Beside the PNGs, `tokens.json` is the chrome's colours and metrics as the
//! code has them, for a design file to be checked against. Nothing here
//! reads this Mac's hosts, keys or settings unless `CORDIS_SNAPSHOT_LIBRARY`
//! names a copy.
//!
//! The workspace is also drawn at work (`scenes`): terminals with sample
//! output in them, drawn by the app's own engine and renderer
//! (`terminal`), in a split tab beside the tmux panel, and a hovered path.
//!
//! `CORDIS_SNAPSHOT_ANSI=<file> CORDIS_SNAPSHOT_ANSI_SIZE=<columns>x<rows>`
//! draws that file's terminal bytes instead — a `tmux capture-pane -e -p`,
//! say — to `ansi.png`, and nothing else (`ansi`).
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyView, AppContext, HeadlessAppContext, IntoElement, ParentElement, Render, Styled, Window,
    div, px, size,
};

use cordis_desktop_core::library::Library;
use cordis_desktop_core::settings::{Page as Route_, Route, Section};
use cordis_ui_gpui::settings_metrics;

use std::task::{Context, Waker};
use std::time::Duration;

use cordis_plugin::testing::{Blank, FakeHost};
use cordis_plugin::{BoxFuture, Forwarded, Host, Lease, Output, Tab};
use cordis_ui::{Chrome, Page};
use cordis_ui_gpui::{Assets, PanelView};

use cordis_desktop_core::quick::TerminalAppearance;

use crate::platform;
use crate::settings_extensions::{extension, extensions_page};
use crate::settings_window::{Draft, page, view};

mod ansi;
mod samples;
mod scenes;
mod terminal;

/// Tall enough for the sample's rows and some empty list under them.
const INSPECTOR_HEIGHT: f32 = 240.0;

pub(crate) fn pages(out: PathBuf) {
    std::fs::create_dir_all(&out).expect("out");
    if let Ok(file) = std::env::var("CORDIS_SNAPSHOT_ANSI") {
        let grid = std::env::var("CORDIS_SNAPSHOT_ANSI_SIZE").unwrap_or_default();
        return ansi::draw(&mut headless(), &out, &file, &grid);
    }
    let library = std::env::var("CORDIS_SNAPSHOT_LIBRARY")
        .ok()
        .map(|path| Library::open(std::path::Path::new(&path)).expect("library"));
    let first = library.as_ref().and_then(|l| l.hosts().into_iter().next()).map(|h| h.id);
    let at = |section: Section| Route::default().choosing(section);
    let identities = at(Section::Identities);
    let mut pages = vec![
        ("general", at(Section::General), None),
        ("files", at(Section::Files), None),
        ("network", at(Section::Network), None),
        ("security", at(Section::Security), None),
        ("identities", identities.clone(), None),
        ("new-host", identities.pushed(Route_::NewHost), Some(Draft::blank())),
    ];
    if let (Some(id), Some(library)) = (first, library.as_ref()) {
        let edit = library.edit_of(&id).expect("edit");
        let mut keyed = Draft::of(edit.clone(), String::new());
        keyed.key = true;
        let mut typed = Draft::of(edit, "secret".into());
        typed.key = false;
        let host = identities.pushed(Route_::Host(id.clone()));
        pages.push(("host-password", host.clone(), Some(typed)));
        pages.push(("host-key", host.clone(), Some(keyed)));
        pages.push(("authorize", host.pushed(Route_::Authorize(id)), None));
    }
    let mut cx = headless();
    let mut drawn: Vec<(&str, Section, Page)> = pages
        .into_iter()
        .map(|(name, route, draft)| {
            (name, route.section, page(library.as_ref(), draft.as_ref(), &route))
        })
        .collect();
    drawn.push(("extensions", Section::Extensions, extensions()));
    drawn.push(("network-access", Section::Network, crate::settings_window::network_sample()));
    for (name, section, page) in drawn {
        let index = Section::ALL.iter().position(|s| *s == section).unwrap_or(0);
        let high = std::env::var("CORDIS_SNAPSHOT_HEIGHT").ok().and_then(|h| h.parse().ok());
        let bounds =
            size(px(settings_metrics::WIDTH), px(high.unwrap_or(settings_metrics::HEIGHT)));
        let window = cx
            .open_window(bounds, |_, cx| {
                cx.new(|cx| {
                    let mut view = view(
                        gpui::WindowAppearance::Dark,
                        #[cfg(windows)]
                        cx,
                    );
                    view.selected = index;
                    view.show(page, cx);
                    view
                })
            })
            .expect("window");
        capture(&mut cx, window.into(), &out.join(format!("{name}.png")), |_, _| {});
    }
    picker(&mut cx, &out);
    tab_strip(&mut cx, &out);
    workspace(&mut cx, &out);
    inspector(&mut cx, &out);
    scenes::draw(&mut cx, &out);
    tokens(&out);
}

/// The app's text system and assets, with no window on screen.
fn headless() -> HeadlessAppContext {
    let text = gpui_platform::current_platform(!cfg!(windows)).text_system();
    HeadlessAppContext::with_platform(
        text,
        Arc::new(Assets),
        #[cfg(not(windows))]
        gpui_platform::current_headless_renderer,
        #[cfg(windows)]
        || Ok(Some(Box::new(gpui_wgpu::WgpuHeadlessRenderer::new()?))),
    )
}

/// Draws `window` until it settles, hands its pixels (RGBA, so many
/// across) to `over` and writes them to `path`.
fn capture(
    cx: &mut HeadlessAppContext,
    window: gpui::AnyWindowHandle,
    path: &std::path::Path,
    over: impl FnOnce(&mut [u8], u32),
) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_window(window, |_, window, _| window.refresh()).expect("draw");
    }
    let mut image = cx.capture_screenshot(window).expect("capture");
    let width = image.width();
    over(&mut image, width);
    image.save(path).expect("png");
}

/// Pixels to a point in an off-screen window.
fn scale(cx: &mut HeadlessAppContext) -> f32 {
    let window = cx.open_window(size(px(1.0), px(1.0)), |_, cx| cx.new(|_| Bare)).expect("window");
    cx.update_window(window.into(), |_, window, _| window.scale_factor()).expect("scale")
}

struct Bare;

impl Render for Bare {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
    }
}

fn terminal_appearance() -> TerminalAppearance {
    let mut appearance = TerminalAppearance::default();
    if let Ok(theme) = std::env::var("CORDIS_SNAPSHOT_THEME") {
        appearance.theme = cordis_desktop_core::appearance::Theme::parse(&theme);
    }
    appearance
}

/// The chrome's ink in either appearance, as the app draws it with its
/// default terminal appearance.
fn ink(dark: bool) -> cordis_ui_gpui::Ink {
    crate::workspace::themed_ink(&terminal_appearance(), dark)
}

fn appearance(dark: bool) -> gpui::WindowAppearance {
    if dark { gpui::WindowAppearance::Dark } else { gpui::WindowAppearance::Light }
}

/// Settings ▸ Extensions with the built-in plugins, each on.
fn extensions() -> Page {
    let host = FakeHost::default();
    let registry = crate::builtins::registry();
    let list: Vec<_> =
        registry.plugins().iter().map(|plugin| extension(&**plugin, true, &host)).collect();
    extensions_page(&list)
}

/// A host whose work runs once, up to its first wait: a poll's first scan,
/// and nothing after.
#[derive(Default)]
struct Once(FakeHost);

impl Host for Once {
    fn spawn(&self, mut task: BoxFuture<()>) {
        let mut context = Context::from_waker(Waker::noop());
        let _ = task.as_mut().poll(&mut context);
    }

    fn sleep(&self, _: Duration) -> BoxFuture<()> {
        Box::pin(std::future::pending())
    }

    fn refresh(&self) {}

    fn open_url(&self, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn get(&self, key: &str) -> Option<String> {
        self.0.get(key)
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.0.set(key, value)
    }

    fn confirm(&self, title: &str, verb: &str) -> BoxFuture<bool> {
        self.0.confirm(title, verb)
    }
}

/// A session with three servers, one whose port is taken here, and three
/// tmux sessions: `train`, with three windows, has a client on
/// `/dev/pts/3`; `notebook`, one window, on `/dev/pts/7`; `sweeps` none.
struct Sample;

impl Lease for Sample {
    fn id(&self) -> u64 {
        1
    }

    fn execute(&self, command: String) -> BoxFuture<Result<Output, String>> {
        let stdout: &[u8] = if command.contains("list-sessions") {
            b"$1|1|train\n$2|1|notebook\n$3|0|sweeps\n"
        } else if command.contains("list-windows") {
            b"$1|@1|0|1|1|python\n$1|@2|1|0|1|squeue\n$1|@3|2|0|2|gpu\n$2|@4|0|1|1|jupyter\n\
              $3|@5|0|1|1|sweep-3\n$3|@6|1|0|1|sweep-4\n$3|@7|2|0|1|agent\n"
        } else if command.starts_with("tmux list-clients -F '#{client_tty}") {
            b"/dev/pts/3|$1\n/dev/pts/7|$2\n"
        } else if command.starts_with("tmux") {
            b""
        } else {
            b"5173\tnode\n8000\tpython3\n8888\tjupyter-lab\n"
        };
        let stdout = stdout.to_vec();
        Box::pin(async move { Ok(Output { status: Some(0), stdout, stderr: Vec::new() }) })
    }

    fn forward(&self, port: u16) -> BoxFuture<Result<Forwarded, String>> {
        Box::pin(async move {
            match port {
                5173 => Err("address already in use".into()),
                8888 => Ok(Forwarded { local_port: 8889, already_local: false }),
                _ => Ok(Forwarded { local_port: port, already_local: false }),
            }
        })
    }

    fn stop(&self, _: u16) {}
}

/// The open plugin's view on the surface the inspector column fills itself
/// with when not glass, in the appearance of the window it is drawn in: a
/// plugin reads that appearance itself, so its ink and this ground agree.
struct Drawn(AnyView);

impl Render for Drawn {
    fn render(&mut self, window: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let surface = ink(cordis_ui_gpui::is_dark(window.appearance())).surface;
        div().size_full().bg(gpui::rgb(surface)).child(self.0.clone())
    }
}

/// The inspector as the built-in plugins draw it, over a sample session.
/// A plugin that paints is mounted and not told it is on screen: the
/// snapshot is the idle view, and a load is not started. One that answers
/// with a panel is told it is shown, as the column tells it, so its first
/// scan runs against the sample.
fn inspector(cx: &mut HeadlessAppContext, out: &std::path::Path) {
    let registry = crate::builtins::registry();
    let host: Arc<dyn Host> = Arc::new(Once::default());
    cx.update(|cx| cx.set_global(cordis_ui_gpui::PanelSymbols(platform::symbols())));
    for plugin in registry.plugins() {
        let tab = Tab {
            host_id: "sample".into(),
            host_label: "sample".into(),
            lease: Some(Arc::new(Sample)),
            host: Arc::clone(&host),
            surface: Blank::shared(),
            files: None,
        };
        let mut attachment = plugin.attach(tab);
        let name = plugin.metadata().name.to_lowercase();
        let bounds = size(px(Chrome::INSPECTOR_IDEAL), px(INSPECTOR_HEIGHT));
        if let Some(any) = attachment.canvas()
            && let Ok(canvas) = any.downcast::<cordis_plugin_draw::Canvas>()
        {
            let window = cx
                .open_window(bounds, move |_, app| {
                    let view = canvas.mount(app);
                    app.new(|_| Drawn(view))
                })
                .expect("window");
            paint(cx, window, out, &name);
        } else {
            attachment.shown(true);
            let panel = attachment.inspector();
            let window = cx
                .open_window(bounds, |window, cx| {
                    let dark = cordis_ui_gpui::is_dark(window.appearance());
                    let view = cx.new(|cx| {
                        let mut view = PanelView::new(ink(dark), platform::symbols());
                        view.show(panel, cx);
                        view
                    });
                    cx.new(|_| Drawn(view.into()))
                })
                .expect("window");
            paint(cx, window, out, &name);
        }
        attachment.close();
    }
}

fn paint<V: 'static>(
    cx: &mut HeadlessAppContext,
    window: gpui::WindowHandle<V>,
    out: &std::path::Path,
    name: &str,
) {
    capture(cx, window.into(), &out.join(format!("inspector-{name}.png")), |_, _| {});
}

/// The workspace with the host picker open over it.
fn picker(cx: &mut HeadlessAppContext, out: &std::path::Path) {
    use cordis_ui::Tab;
    use cordis_ui_gpui::HostRow;
    let bindings = crate::commands::Bindings::new(crate::commands::Overrides::new());
    let row = |index: usize, name: &str, live: bool, current: bool, divider: bool| HostRow {
        name: name.into(),
        caption: name.into(),
        live,
        current,
        shortcut: bindings
            .menu_chord(crate::commands::Command::Host(index), &[])
            .map(|chord| chord.symbols()),
        divider_above: divider,
    };
    let hosts = || {
        vec![
            row(0, "localhost", true, true, false),
            row(1, "build", true, false, false),
            row(2, "staging", false, false, true),
            row(3, "lab", false, false, false),
        ]
    };
    for dark in [true, false] {
        let name = if dark { "picker-dark" } else { "picker-light" };
        let tabs = vec![Tab::new("localhost").selected()];
        chrome(cx, out, name, appearance(dark), tabs, hosts(), Chrome::WINDOW_HEIGHT);
    }
}

/// The whole window at its default size, three tabs and the host bar.
fn workspace(cx: &mut HeadlessAppContext, out: &std::path::Path) {
    use cordis_ui::Tab;
    for dark in [true, false] {
        let name = if dark { "workspace-dark" } else { "workspace-light" };
        let tabs = vec![Tab::new("build").selected(), Tab::new("logs"), Tab::new("vim")];
        chrome(cx, out, name, appearance(dark), tabs, Vec::new(), Chrome::WINDOW_HEIGHT);
    }
}

/// The tab strip, a middle tab selected, in either appearance.
fn tab_strip(cx: &mut HeadlessAppContext, out: &std::path::Path) {
    use cordis_ui::Tab;
    let tabs = || {
        vec![
            Tab { waiting: true, ..Tab::new("release build for the staging environment") },
            Tab::new("logs"),
            Tab::new("Terminal").selected(),
            Tab::new("vim"),
        ]
    };
    for dark in [true, false] {
        let name = if dark { "tabs-dark" } else { "tabs-light" };
        chrome(cx, out, name, appearance(dark), tabs(), Vec::new(), TAB_STRIP_HEIGHT);
    }
}

/// Enough window under the strip to see the selected tab run into it.
const TAB_STRIP_HEIGHT: f32 = 120.0;

/// The workspace chrome alone, drawn to `<name>.png`; the host picker is
/// open when there are hosts to pick.
fn chrome(
    cx: &mut HeadlessAppContext,
    out: &std::path::Path,
    name: &str,
    appearance: gpui::WindowAppearance,
    tabs: Vec<cordis_ui::Tab>,
    hosts: Vec<cordis_ui_gpui::HostRow>,
    height: f32,
) {
    let bounds = size(px(Chrome::WINDOW_WIDTH), px(height));
    let ink = ink(cordis_ui_gpui::is_dark(appearance));
    let workspace = cordis_ui::Workspace::mac(Chrome::WINDOW_WIDTH, height);
    let window = cx
        .open_window(bounds, |_, cx| cx.new(|_| chrome_view(ink, workspace, tabs, hosts)))
        .expect("window");
    capture(cx, window.into(), &out.join(format!("{name}.png")), |_, _| {});
}

/// The chrome over `workspace` on `localhost`, live, with `tabs`; the host
/// picker is open when there are hosts to pick.
fn chrome_view(
    ink: cordis_ui_gpui::Ink,
    workspace: cordis_ui::Workspace,
    tabs: Vec<cordis_ui::Tab>,
    hosts: Vec<cordis_ui_gpui::HostRow>,
) -> cordis_ui_gpui::ChromeView {
    cordis_ui_gpui::ChromeView {
        status_ribbons: Default::default(),
        workspace,
        tabs,
        tab_scroll: Default::default(),
        host: "localhost".into(),
        host_open: !hosts.is_empty(),
        hosts,
        presence: cordis_ui_gpui::Presence::Live,
        settings_open: false,
        ink,
        glass: false,
        glass_opacity: 1.0,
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

/// `tokens.json`: the chrome's colours and metrics, read from the code that
/// draws them, so a design file is checked against these rather than copied
/// from a screenshot.
fn tokens(out: &std::path::Path) {
    use cordis_desktop_core::appearance::{self, Theme};
    let hex = |value: u32| format!("#{value:06X}");
    // An f32 opacity, as written in the code rather than its binary neighbour.
    let alpha = |value: f32| (f64::from(value) * 1000.0).round() / 1000.0;
    let ink = |dark: bool| {
        let ink = ink(dark);
        serde_json::json!({
            "text": [hex(ink.text), alpha(ink.text_alpha)],
            "subtle": [hex(ink.subtle), alpha(ink.subtle_alpha)],
            "separator": [hex(ink.separator), alpha(ink.separator_alpha)],
            "accent": hex(ink.accent),
            "surface": hex(ink.surface),
            "presence": hex(ink.presence),
            "warning": hex(ink.warning),
            "danger": hex(ink.danger),
        })
    };
    let theme = |theme: Theme, dark: bool| {
        let colors = appearance::colors(theme, dark);
        serde_json::json!({
            "background": hex(colors.background),
            "foreground": hex(colors.foreground),
            "cursor": hex(colors.cursor),
            "ansi": colors.ansi.iter().map(|c| hex(*c)).collect::<Vec<_>>(),
        })
    };
    let tokens = serde_json::json!({
        "ink": { "dark": ink(true), "light": ink(false) },
        "themes": {
            "soft": { "dark": theme(Theme::Soft, true), "light": theme(Theme::Soft, false) },
            "classic": { "dark": theme(Theme::Classic, true), "light": theme(Theme::Classic, false) },
        },
        "chrome": {
            "tab": Chrome::TAB, "status": Chrome::STATUS, "titlebar": Chrome::TITLEBAR,
            "trafficLights": Chrome::TRAFFIC_LIGHTS, "margin": Chrome::MARGIN,
            "tabTitleWidth": Chrome::TAB_TITLE_WIDTH, "tabRadius": Chrome::TAB_RADIUS,
            "tabWidth": [Chrome::TAB_MIN_WIDTH, Chrome::TAB_MAX_WIDTH],
            "tabFillet": Chrome::TAB_FILLET, "tabSeparator": Chrome::TAB_SEPARATOR,
            "tabStripWash": Chrome::TAB_STRIP_WASH, "selectionOpacity": Chrome::SELECTION_OPACITY,
            "inspector": [Chrome::INSPECTOR_MIN, Chrome::INSPECTOR_IDEAL, Chrome::INSPECTOR_MAX],
            "tabSidebar": [Chrome::TAB_SIDEBAR_MIN, Chrome::TAB_SIDEBAR_IDEAL, Chrome::TAB_SIDEBAR_MAX],
            "window": [Chrome::WINDOW_WIDTH, Chrome::WINDOW_HEIGHT],
            "windowMin": [Chrome::WINDOW_MIN_WIDTH, Chrome::WINDOW_MIN_HEIGHT],
            "rowRadius": Chrome::ROW_RADIUS, "popoverRadius": Chrome::POPOVER_RADIUS,
            "presence": Chrome::PRESENCE, "icon": Chrome::ICON,
            "type": { "title": Chrome::TITLE, "detail": Chrome::DETAIL },
            "space": [Chrome::SPACE_TIGHT, Chrome::SPACE_SMALL, Chrome::SPACE_INLINE,
                      Chrome::SPACE_GROUP, Chrome::SPACE_INSET],
        },
        "settings": { "window": [settings_metrics::WIDTH, settings_metrics::HEIGHT] },
    });
    let text = serde_json::to_string_pretty(&tokens).expect("tokens");
    std::fs::write(out.join("tokens.json"), text + "\n").expect("tokens.json");
}
