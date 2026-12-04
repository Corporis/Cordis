//! Each page drawn off screen to a PNG, to compare with a reference:
//! `TETHER_SNAPSHOT_DIR=<dir> [TETHER_SNAPSHOT_LIBRARY=<copy of identity.sqlite>]
//! [TETHER_SNAPSHOT_HEIGHT=<points>] cargo run -p tether-desktop --features snapshot`.
//! On the main thread, as the Mac platform must be, so not a test.
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyView, AppContext, HeadlessAppContext, IntoElement, ParentElement, Render, Styled, Window,
    div, px, size,
};

use tether_desktop_core::library::Library;
use tether_desktop_core::settings::{Page as Route_, Route, Section};
use tether_ui_gpui::settings_metrics;

use std::task::{Context, Waker};
use std::time::Duration;

use tether_plugin::testing::{Blank, FakeHost};
use tether_plugin::{BoxFuture, Forwarded, Host, Lease, Output, Tab};
use tether_ui::{Chrome, Page};
use tether_ui_gpui::{Assets, PanelView};

use crate::platform;
use crate::settings_extensions::{extension, extensions_page};
use crate::settings_window::{Draft, page, view};

/// Tall enough for the sample's rows and some empty list under them.
const INSPECTOR_HEIGHT: f32 = 240.0;

pub(crate) fn pages(out: PathBuf) {
    let library = std::env::var("TETHER_SNAPSHOT_LIBRARY")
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
    let text = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(
        text,
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    std::fs::create_dir_all(&out).expect("out");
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
        let high = std::env::var("TETHER_SNAPSHOT_HEIGHT").ok().and_then(|h| h.parse().ok());
        let bounds =
            size(px(settings_metrics::WIDTH), px(high.unwrap_or(settings_metrics::HEIGHT)));
        let window = cx
            .open_window(bounds, |_, cx| {
                cx.new(|cx| {
                    let mut view = view(gpui::WindowAppearance::Dark);
                    view.selected = index;
                    view.show(page, cx);
                    view
                })
            })
            .expect("window");
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, _| window.refresh()).expect("draw");
        }
        let image = cx.capture_screenshot(window.into()).expect("capture");
        image.save(out.join(format!("{name}.png"))).expect("png");
    }
    picker(&mut cx, &out);
    tab_strip(&mut cx, &out);
    inspector(&mut cx, &out);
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

/// A session with three servers: one whose port is taken here.
struct Sample;

impl Lease for Sample {
    fn id(&self) -> u64 {
        1
    }

    fn execute(&self, _: String) -> BoxFuture<Result<Output, String>> {
        let stdout = b"5173\tnode\n8000\tpython3\n8888\tjupyter-lab\n".to_vec();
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

/// The open plugin's view, so a headless window can capture a canvas, on
/// the surface the inspector column fills itself with when not glass.
struct Drawn(AnyView);

impl Render for Drawn {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let surface = tether_ui_gpui::Ink::for_appearance(gpui::WindowAppearance::Dark).surface;
        div().size_full().bg(gpui::rgb(surface)).child(self.0.clone())
    }
}

/// The inspector as the built-in plugins draw it, over a sample session.
/// A plugin that paints is mounted and not told it is on screen: the
/// snapshot is the idle view, and a load is not started.
fn inspector(cx: &mut HeadlessAppContext, out: &std::path::Path) {
    let registry = crate::builtins::registry();
    let host: Arc<dyn Host> = Arc::new(Once::default());
    cx.update(|cx| cx.set_global(tether_ui_gpui::PanelSymbols(platform::symbols())));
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
            && let Ok(canvas) = any.downcast::<tether_plugin_draw::Canvas>()
        {
            let window = cx
                .open_window(bounds, move |_, app| {
                    let view = canvas.mount(app);
                    app.new(|_| Drawn(view))
                })
                .expect("window");
            paint(cx, window, out, &name);
        } else {
            let panel = attachment.inspector();
            let window = cx
                .open_window(bounds, |_, cx| {
                    cx.new(|cx| {
                        let mut view = PanelView::new(
                            tether_ui_gpui::Ink::for_appearance(gpui::WindowAppearance::Dark),
                            platform::symbols(),
                        );
                        view.show(panel, cx);
                        view
                    })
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
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, _| window.refresh()).expect("draw");
    }
    let image = cx.capture_screenshot(window.into()).expect("capture");
    image.save(out.join(format!("inspector-{name}.png"))).expect("png");
}

/// The workspace with the host picker open over it.
fn picker(cx: &mut HeadlessAppContext, out: &std::path::Path) {
    use tether_ui::Tab;
    use tether_ui_gpui::HostRow;
    let row = |name: &str, live: bool, current: bool, shortcut: u8, divider: bool| HostRow {
        name: name.into(),
        caption: name.into(),
        live,
        current,
        shortcut: Some(shortcut),
        divider_above: divider,
    };
    let hosts = vec![
        row("localhost", true, true, 1, false),
        row("Arrhenius", false, false, 2, true),
        row("dardel", false, false, 3, false),
    ];
    let tabs = vec![Tab::new("localhost").selected()];
    let height = Chrome::WINDOW_HEIGHT;
    chrome(cx, out, "picker", gpui::WindowAppearance::Dark, tabs, hosts, height);
}

/// The tab strip, a middle tab selected, in either appearance.
fn tab_strip(cx: &mut HeadlessAppContext, out: &std::path::Path) {
    use tether_ui::Tab;
    let tabs = || {
        vec![Tab::new("build"), Tab::new("logs"), Tab::new("Terminal").selected(), Tab::new("vim")]
    };
    for (name, appearance) in
        [("tabs-dark", gpui::WindowAppearance::Dark), ("tabs-light", gpui::WindowAppearance::Light)]
    {
        chrome(cx, out, name, appearance, tabs(), Vec::new(), TAB_STRIP_HEIGHT);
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
    tabs: Vec<tether_ui::Tab>,
    hosts: Vec<tether_ui_gpui::HostRow>,
    height: f32,
) {
    use tether_ui::Workspace;
    use tether_ui_gpui::{ChromeView, Presence};
    let bounds = size(px(Chrome::WINDOW_WIDTH), px(height));
    let window = cx
        .open_window(bounds, |_, cx| {
            cx.new(|_| ChromeView {
                status_ribbons: Default::default(),
                workspace: Workspace::mac(Chrome::WINDOW_WIDTH, height),
                tabs,
                tab_scroll: Default::default(),
                host: "localhost".into(),
                host_open: !hosts.is_empty(),
                hosts,
                presence: Presence::Live,
                settings_open: false,
                ink: tether_ui_gpui::Ink::for_appearance(appearance),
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
            })
        })
        .expect("window");
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, _| window.refresh()).expect("draw");
    }
    let image = cx.capture_screenshot(window.into()).expect("capture");
    image.save(out.join(format!("{name}.png"))).expect("png");
}
