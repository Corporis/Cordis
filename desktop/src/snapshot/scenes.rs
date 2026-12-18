//! The workspace with terminals in it, for pictures of the app at work:
//! the chrome, a split tab, the inspector and the link hint as the window
//! draws them, and in each terminal's rect what the app's own renderer
//! draws for the sample bytes (`terminal.rs`).
//!
//! - `workspace-hero-{dark,light}.png`: a tab split three ways on
//!   `gpu-box` — training in tmux, the queue, the GPUs — with the tmux
//!   panel in the inspector.
//! - `tmux-menu-dark.png`: one terminal attached to tmux session `train`,
//!   its status line at the foot, and the inspector's tmux panel with that
//!   session's windows open under it.
//! - `files-dark.png`: `rg -l` printed paths, one hovered: underlined, with
//!   the hint ⌘-click opens it.
//!
//! What is laid out here is what `canvas.rs` lays out for the window; what
//! decides the plugin's panel and the chips' marks is the plugin itself,
//! over the sample session in `snapshot.rs`.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use cordis_desktop_core::labels::{self, Label};
use cordis_desktop_core::plugins::Registry;
use cordis_desktop_core::split::{Direction, PaneId, Split};
use cordis_plugin::testing::{Blank, FakeShelf};
use cordis_plugin::{Attachment, FileKind, Host, Mark, Panel, PanelEvent, Placement, Tab};
use cordis_plugin_draw::Canvas;
use cordis_ui::{Chrome, Kind, Rect, Workspace, layout};
use cordis_ui_gpui::{AccessoryButton, ChromeView, Ink, PanelView};
use gpui::{
    AnyView, AppContext, Bounds, HeadlessAppContext, IntoElement, ParentElement, Pixels, Point,
    Render, SharedString, Styled, Window, anchored, canvas, deferred, div, point, px, rgb, size,
};

use super::samples::{self, HOST, PROJECT_NAME};
use super::terminal::{self, Painter, Placed, backdrop, style};
use super::{Once, Sample, chrome_view, ink};
use crate::platform;

/// The ttys the sample's tmux clients are on: the hero's first terminal
/// shows session `train`, its fourth `notebook`.
const TRAIN_TTY: &str = "/dev/pts/3";
const NOTEBOOK_TTY: &str = "/dev/pts/7";

/// A smaller window for a picture of one terminal.
const SMALL: (f32, f32) = (900.0, 560.0);
/// A larger one than the default, for three terminals and the inspector.
const LARGE: (f32, f32) = (1280.0, 760.0);

/// Where the hint sits under the pointer, and how far it keeps from the
/// window's edges: `cordis-view`'s `link_tip.rs`, which keeps them to itself.
const BELOW_POINTER: f32 = 18.0;
const EDGE_MARGIN: f32 = 4.0;

pub(super) fn draw(cx: &mut HeadlessAppContext, out: &std::path::Path) {
    let scale = super::scale(cx);
    let mut dark = Painter::new(style(true), scale);
    hero(cx, out, &mut dark, true);
    hero(cx, out, &mut Painter::new(style(false), scale), false);
    tmux(cx, out, &mut dark);
    files(cx, out, &mut dark);
    files_panel(cx, out, &mut Painter::new(style(false), scale));
}

/// One picture: the window's chrome and what is shown in it. Each
/// terminal's bytes are asked of `shoot`'s caller once its grid is known.
struct Shot {
    name: &'static str,
    dark: bool,
    width: f32,
    height: f32,
    tabs: Vec<cordis_ui::Tab>,
    accessories: Vec<AccessoryButton>,
    /// The tab's terminals, and the one selected.
    split: Split,
    selected: PaneId,
    /// The inspector's panel, when it is open.
    panel: Option<Inspector>,
    /// The cell the pointer rests on, in which terminal.
    pointer: Option<(PaneId, u16, u16)>,
}

enum Inspector {
    Rows(Panel),
    PluginCanvas(Arc<Canvas>),
}

fn hero(cx: &mut HeadlessAppContext, out: &std::path::Path, painter: &mut Painter, dark: bool) {
    let registry = crate::builtins::registry();
    let host: Arc<dyn Host> = Arc::new(Once::default());
    let mut train = tmux_tab(&registry, &host, TRAIN_TTY);
    let notebook = tmux_tab(&registry, &host, NOTEBOOK_TTY);
    let named = labels::titles(&[
        label(3, |label| label.directory = Some("~".into())),
        label(4, |label| label.directory = Some(PROJECT_NAME.into())),
        label(5, |label| label.pinned = Some("ci logs".into())),
    ]);
    let title = |id: u64| named.get(&PaneId(id)).cloned().unwrap_or_default();
    let tabs = vec![
        chip(train.mark(), String::new(), true),
        chip(None, title(3), false),
        chip(None, title(4), false),
        chip(notebook.mark(), String::new(), false),
        chip(None, title(5), false),
    ];
    let column = |pane| Box::new(Split::Pane(PaneId(pane)));
    let right = Split::Branch {
        direction: Direction::Down,
        first: column(3),
        second: column(4),
        fraction: 0.46,
    };
    let split = Split::Branch {
        direction: Direction::Right,
        first: column(1),
        second: Box::new(right),
        fraction: 0.6,
    };
    let shot = Shot {
        name: if dark { "workspace-hero-dark" } else { "workspace-hero-light" },
        dark,
        width: LARGE.0,
        height: LARGE.1,
        tabs,
        accessories: accessories(&registry, shell_picker(&registry).as_deref()),
        split,
        selected: PaneId(1),
        panel: Some(Inspector::Rows(train.inspector())),
        pointer: None,
    };
    shoot(cx, out, painter, shot, |grid, pane| match pane {
        PaneId(1) => samples::training(grid),
        PaneId(3) => samples::queue(),
        _ => samples::gpus(),
    });
    train.close();
}

fn tmux(cx: &mut HeadlessAppContext, out: &std::path::Path, painter: &mut Painter) {
    let registry = crate::builtins::registry();
    let host: Arc<dyn Host> = Arc::new(Once::default());
    let mut train = tmux_tab(&registry, &host, TRAIN_TTY);
    // The session's chevron, pressed: its windows under it.
    train.event(PanelEvent::Press("level:$1".into()));
    let shot = Shot {
        name: "tmux-menu-dark",
        dark: true,
        width: SMALL.0,
        height: SMALL.1,
        tabs: vec![chip(train.mark(), String::new(), true), chip(None, PROJECT_NAME.into(), false)],
        accessories: accessories(&registry, shell_picker(&registry).as_deref()),
        split: Split::Pane(PaneId(1)),
        selected: PaneId(1),
        panel: Some(Inspector::Rows(train.inspector())),
        pointer: None,
    };
    shoot(cx, out, painter, shot, |grid, _| samples::training(grid));
    train.close();
}

fn files(cx: &mut HeadlessAppContext, out: &std::path::Path, painter: &mut Painter) {
    let registry = crate::builtins::registry();
    let host: Arc<dyn Host> = Arc::new(Once::default());
    let mut train = tmux_tab(&registry, &host, TRAIN_TTY);
    let shot = Shot {
        name: "files-dark",
        dark: true,
        width: SMALL.0,
        height: SMALL.1,
        tabs: vec![chip(train.mark(), String::new(), false), chip(None, PROJECT_NAME.into(), true)],
        accessories: accessories(&registry, None),
        split: Split::Pane(PaneId(2)),
        selected: PaneId(2),
        panel: None,
        // Near the end of the last path, past the prompt's first line.
        pointer: Some((PaneId(2), samples::found_row(3), 36)),
    };
    shoot(cx, out, painter, shot, |_, _| samples::search());
    train.close();
}

/// The built-in file browser itself, mounted over a clean sample
/// directory. `builtins` hands the plugin over: this scene names none.
fn files_panel(cx: &mut HeadlessAppContext, out: &std::path::Path, painter: &mut Painter) {
    const PROJECT: &str = "/home/you/projects/polymer-md";
    let registry = crate::builtins::registry();
    let plugin = crate::builtins::file_browser();
    let toggle = plugin.accessory().map(|accessory| accessory.name);
    let shelf = FakeShelf::new(PROJECT);
    for name in ["configs", "results", "src", "tests"] {
        shelf.put(PROJECT, FakeShelf::entry(PROJECT, name, FileKind::Directory, 0));
    }
    for (name, bytes) in [("README.md", 2410), ("pyproject.toml", 1805), ("train.py", 8931)] {
        shelf.put(PROJECT, FakeShelf::entry(PROJECT, name, FileKind::File, bytes));
    }
    let mut attachment = plugin.attach(Tab {
        host_id: HOST.into(),
        host_label: HOST.into(),
        host: Arc::new(Once::default()),
        lease: Some(Arc::new(Sample)),
        surface: Arc::new(Blank {
            directory: Mutex::new(Some(PROJECT.into())),
            ..Blank::default()
        }),
        files: Some(shelf.clone()),
    });
    attachment.shown(true);
    assert!(shelf.calls().iter().any(|call| call == &format!("list {PROJECT}")));
    let panel = attachment
        .canvas()
        .expect("the file browser paints its own inspector")
        .downcast::<Canvas>()
        .expect("a GPUI canvas from the file browser");
    let shot = Shot {
        name: "files-panel-light",
        dark: false,
        width: LARGE.0,
        height: SMALL.1,
        tabs: vec![chip(None, PROJECT_NAME.into(), true)],
        accessories: accessories(&registry, toggle.as_deref()),
        split: Split::Pane(PaneId(2)),
        selected: PaneId(2),
        panel: Some(Inspector::PluginCanvas(panel)),
        pointer: None,
    };
    shoot(cx, out, painter, shot, |_, _| samples::search());
    attachment.close();
}

/// A terminal on `gpu-box` whose shell is the tmux client on `tty`, with
/// the shell picker's plugin on it, shown in the inspector: the plugin
/// reads the sample's sessions once and finds which one the shell shows.
fn tmux_tab(registry: &Registry, host: &Arc<dyn Host>, tty: &str) -> Box<dyn Attachment> {
    let plugin = registry
        .plugins()
        .iter()
        .find(|plugin| plugin.accessory().is_some_and(|a| a.placement == Placement::Shell))
        .expect("a shell picker among the built-in plugins");
    let surface = Blank { tty: Mutex::new(Some(tty.into())), ..Blank::default() };
    let mut attachment = plugin.attach(Tab {
        host_id: HOST.into(),
        host_label: HOST.into(),
        lease: Some(Arc::new(Sample)),
        host: Arc::clone(host),
        surface: Arc::new(surface),
        files: None,
    });
    attachment.shown(true);
    attachment
}

/// The name on the shell picker's toggle, as its plugin gives it.
fn shell_picker(registry: &Registry) -> Option<String> {
    registry
        .plugins()
        .iter()
        .filter_map(|plugin| plugin.accessory())
        .find(|accessory| accessory.placement == Placement::Shell)
        .map(|accessory| accessory.name)
}

fn label(id: u64, set: impl FnOnce(&mut Label)) -> Label {
    let mut label =
        Label { id: Some(PaneId(id)), serial: format!("Terminal {id}"), ..Label::default() };
    set(&mut label);
    label
}

/// A chip as the workspace makes one: a plugin's mark names it and gives
/// its symbol, else its label does.
fn chip(mark: Option<Mark>, title: String, selected: bool) -> cordis_ui::Tab {
    let (title, symbol) = match mark {
        Some(mark) => (mark.title, mark.symbol),
        None => (title, String::new()),
    };
    cordis_ui::Tab { selected, symbol, ..cordis_ui::Tab::new(title) }
}

/// The status bar's plugin toggles, as `Plugins::accessories` gives them
/// with nothing rearranged: a status meter leads, the rest trail, in
/// registration order. The open accessory is marked active.
fn accessories(registry: &Registry, inspector: Option<&str>) -> Vec<AccessoryButton> {
    let mut buttons: Vec<AccessoryButton> = registry
        .plugins()
        .iter()
        .filter_map(|plugin| {
            let accessory = plugin.accessory()?;
            let leading = plugin.contributes_status_bar();
            let shell = accessory.placement == Placement::Shell;
            let showing = inspector == Some(accessory.name.as_str());
            Some(AccessoryButton {
                symbol: accessory.symbol,
                name: accessory.name,
                showing,
                segments: Vec::new(),
                status_meter: leading,
                ribbon_size: None,
                ribbon_sweep: false,
                ribbon_transition: false,
                ribbon_idle_color: None,
                ribbon_pulses: Vec::new(),
                hidden: false,
                leading,
                shell,
            })
        })
        .collect();
    buttons.sort_by_key(|button| !button.leading);
    buttons
}

/// Lays `shot` out as the window does, draws it, lays each terminal's
/// pixels over its rect and writes `<name>.png`.
fn shoot(
    cx: &mut HeadlessAppContext,
    out: &std::path::Path,
    painter: &mut Painter,
    shot: Shot,
    bytes: impl Fn(cordis_core::terminal::ScreenSize, PaneId) -> Vec<u8>,
) {
    let mut workspace = Workspace::mac(shot.width, shot.height);
    workspace.inspector = shot.panel.is_some();
    let frame = layout(&workspace, &shot.tabs);
    let arranged = frame.region(Kind::Terminal).map(|hole| arrange(&shot.split, hole));
    let (panes, dividers) = arranged.unwrap_or_default();
    let placed: Vec<(PaneId, Placed, Option<Rect>)> = panes
        .into_iter()
        .map(|share| (share.pane, painter.place(share.rect), share.rule))
        .collect();
    let screens: Vec<_> = placed
        .iter()
        .map(|(pane, at, _)| terminal::screen(at.grid, &bytes(at.grid, *pane)))
        .collect();
    let hovered = shot.pointer.and_then(|(pane, row, column)| {
        let index = placed.iter().position(|(id, _, _)| *id == pane)?;
        let link = terminal::link_at(&screens[index], row, column)?;
        let cell = painter.cell(&placed[index].1, row, column);
        let at =
            point(px(cell.x + cell.width / 2.0), px(cell.y + cell.height / 2.0 + BELOW_POINTER));
        Some((index, link, at))
    });
    let around = Around {
        ink: ink(shot.dark),
        backdrop: backdrop(shot.dark),
        hole: frame.region(Kind::Terminal),
        rules: placed
            .iter()
            .filter(|(pane, _, _)| *pane == shot.selected)
            .filter_map(|(_, _, rule)| *rule)
            .collect(),
        dividers,
        tip: hovered.as_ref().map(|(_, _, at)| (*at, cordis_view::LINK_HINT.into())),
        tip_drawn: Rc::default(),
    };
    let tip_drawn = Rc::clone(&around.tip_drawn);
    let plugin = frame.region(Kind::Plugin).zip(shot.panel);
    let tabs = shot.tabs;
    let accessories = shot.accessories;
    super::draw_in(cx, shot.dark);
    let window = cx
        .open_window(size(px(shot.width), px(shot.height)), move |_, cx| {
            let chrome = cx.new(|_| ChromeView {
                host: HOST.into(),
                accessories,
                ..chrome_view(workspace, tabs, Vec::new())
            });
            let inspector = plugin.map(|(rect, panel)| {
                let view = match panel {
                    Inspector::Rows(panel) => cx
                        .new(|cx| {
                            let mut view = PanelView::new(platform::symbols(), cx);
                            view.show(panel, cx);
                            view
                        })
                        .into(),
                    Inspector::PluginCanvas(canvas) => canvas.mount(cx),
                };
                (rect, view)
            });
            cx.new(|_| Scene { around, chrome: chrome.into(), inspector })
        })
        .expect("window");
    let scale = painter.scale();
    super::capture(cx, window.into(), &out.join(format!("{}.png", shot.name)), |image, width| {
        let holes: Vec<Rect> = tip_drawn.get().map(rect_of).into_iter().collect();
        for (index, ((_, at, _), screen)) in placed.iter().zip(&screens).enumerate() {
            let link = hovered.as_ref().filter(|(of, _, _)| *of == index).map(|(_, link, _)| link);
            let rgba = painter.paint(at, screen, link);
            terminal::lay(image, width, scale, at, &rgba, &holes);
        }
    });
}

/// The tab's terminals in the terminal rect, as `Desktop::arrange` places
/// them: each pane's rect, and in a split the band its selection rule
/// takes above it; and the dividers' hairlines.
fn arrange(split: &Split, hole: Rect) -> (Vec<Share>, Vec<Rect>) {
    let arranged = split.layout(hole);
    let several = arranged.panes.len() > 1;
    let panes = arranged
        .panes
        .into_iter()
        .map(|(pane, rect)| {
            if !several {
                return Share { pane, rule: None, rect };
            }
            let band = Chrome::RULE.min(rect.height);
            let terminal = Rect { y: rect.y + band, height: rect.height - band, ..rect };
            Share { pane, rule: Some(Rect { height: band, ..rect }), rect: terminal }
        })
        .collect();
    (panes, arranged.dividers.into_iter().map(|divider| divider.line).collect())
}

/// One terminal's share of the terminal rect.
struct Share {
    pane: PaneId,
    /// The band its selection rule takes, in a split.
    rule: Option<Rect>,
    rect: Rect,
}

fn rect_of(bounds: Bounds<Pixels>) -> Rect {
    Rect {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        width: f32::from(bounds.size.width),
        height: f32::from(bounds.size.height),
    }
}

/// What the window draws around and over its terminals.
struct Around {
    ink: Ink,
    backdrop: u32,
    hole: Option<Rect>,
    rules: Vec<Rect>,
    dividers: Vec<Rect>,
    /// The link hint, where it hangs from.
    tip: Option<(Point<Pixels>, SharedString)>,
    /// Where the hint was drawn: a hole in the terminal's surface.
    tip_drawn: Rc<Cell<Option<Bounds<Pixels>>>>,
}

/// The window: what is around the terminals, and the views it holds — the
/// chrome and the inspector's panel.
struct Scene {
    around: Around,
    chrome: AnyView,
    inspector: Option<(Rect, AnyView)>,
}

impl Render for Scene {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let around = &self.around;
        let ink = around.ink;
        let separator = rgb(ink.separator).opacity(ink.separator_alpha);
        div()
            .relative()
            .size_full()
            .bg(rgb(ink.surface))
            .children(around.hole.map(|rect| at(rect).bg(rgb(around.backdrop))))
            .children(around.rules.iter().map(|rect| at(*rect).bg(rgb(ink.accent))))
            .children(around.dividers.iter().map(|rect| at(*rect).bg(separator)))
            .children(self.inspector.as_ref().map(|(rect, view)| {
                at(*rect).overflow_hidden().bg(rgb(ink.surface)).child(view.clone())
            }))
            .child(self.chrome.clone())
            .children(around.tip.clone().map(|(at, text)| tip(ink, at, text, &around.tip_drawn)))
    }
}

/// The hint as a terminal of the workspace shows it (`tip_card`), hung
/// from the pointer and measured where it is drawn.
fn tip(
    ink: Ink,
    at: Point<Pixels>,
    text: SharedString,
    drawn: &Rc<Cell<Option<Bounds<Pixels>>>>,
) -> impl IntoElement {
    let drawn = Rc::clone(drawn);
    let measured = canvas(move |bounds, _, _| drawn.set(Some(bounds)), |_, _, _, _| {})
        .absolute()
        .top_0()
        .left_0()
        .size_full();
    deferred(
        anchored()
            .position(at)
            .snap_to_window_with_margin(px(EDGE_MARGIN))
            .child(div().relative().child(cordis_ui_gpui::tip_card(ink, &text)).child(measured)),
    )
}

pub(super) fn at(rect: Rect) -> gpui::Div {
    div().absolute().left(px(rect.x)).top(px(rect.y)).w(px(rect.width)).h(px(rect.height))
}
