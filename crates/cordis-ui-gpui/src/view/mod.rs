//! GPUI paint of the chrome [`cordis_ui::layout`] produced.
//!
//! The drawing follows the Mac workspace: a content-sized tab chip, a 2pt
//! accent rule, the host bar, and the semantic colours the host passes in.
//! [`Role::Terminal`](cordis_ui::Role::Terminal), a plugin surface and the host's
//! traffic-light reserve stay empty. This view does not open a window.
//!
//! Clicks stay on the painted controls. The fixed hit map in [`cordis_ui::layout`]
//! is the geometry check; it is not what the pointer hits.
//!
//! The view does not own the workspace. A click is a [`ChromeEvent`]; the
//! host applies it to its model and hands the view the tabs it should show.
//! Only the host picker's open state is the view's own.

mod drag;
mod find;
mod host_picker;
mod notes;
mod phone;
mod status;
mod tab_shape;
mod tabs;
#[cfg(all(test, feature = "test-support"))]
mod tests;

use gpui::{
    Context, Entity, EventEmitter, IntoElement, MouseButton, MouseDownEvent, Render, ScrollHandle,
    Subscription, Window, div, prelude::*, px,
};

use std::sync::Arc;

use crate::field::{FieldEvent, TextField};
use crate::icons::Symbols;
use crate::paint::{SYSTEM_FONT, at, bar, drag_strip, hairline, paint};
use cordis_ui::{Chrome, Kind, Placement, Rect, Side, Tab, Workspace, layout};
pub use drag::Dragging;
use drag::{canvas_target, column_handles, follow_columns};
use host_picker::host_picker;
pub use host_picker::{Picker, host_picker_frame};
pub use notes::{Note, Notes, notes_frame};
pub use phone::{
    MenuItem, PhoneChrome, PhoneColors, PhoneCommand, Pick, TerminalChoice, TerminalGroup,
};
use status::status;
use tab_shape::{Opening, strip_ground};
use tabs::{chips, plus, tab_row};

/// Ink the host supplies. Chrome follows the platform's semantic colours, so
/// this crate does not freeze a light or dark palette of its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    pub text: u32,
    pub subtle: u32,
    pub separator: u32,
    pub accent: u32,
    pub surface: u32,
    pub presence: u32,
    /// `Theme.warning`: a terminal that is down.
    pub warning: u32,
    /// `Theme.danger`: what failed, and a destructive verb.
    pub danger: u32,
    pub text_alpha: f32,
    pub subtle_alpha: f32,
    pub separator_alpha: f32,
}

impl Ink {
    /// Shared chrome roles for the appearance reported by the window.
    pub fn for_appearance(appearance: gpui::WindowAppearance) -> Self {
        Self::for_dark(is_dark(appearance))
    }

    /// The same roles drawn on `surface`: a workspace's chrome sits on its
    /// theme's background, so its bars, menus and notices are the terminal's
    /// colours rather than the system's grey.
    pub fn on(self, surface: u32) -> Self {
        Self { surface, ..self }
    }

    /// Shared chrome roles, light or dark.
    pub fn for_dark(dark: bool) -> Self {
        let foreground = if dark { 0xFFFFFF } else { 0x000000 };
        Self {
            text: foreground,
            subtle: foreground,
            separator: foreground,
            accent: 0x007AFF,
            surface: if dark { 0x1E1E1E } else { 0xF5F5F7 },
            presence: if dark { 0x30D158 } else { 0x20823B },
            warning: if dark { 0xFF9F0A } else { 0x9A5500 },
            danger: if dark { 0xFF453A } else { 0xBB211B },
            text_alpha: 0.85,
            subtle_alpha: if dark { 0.55 } else { 0.62 },
            separator_alpha: 0.10,
        }
    }

    /// A tone's colour and opacity: secondary, green, orange and red.
    pub fn tone(&self, tone: cordis_ui::Tone) -> (u32, f32) {
        use cordis_ui::Tone;
        match tone {
            Tone::Secondary => (self.subtle, self.subtle_alpha),
            Tone::Success => (self.presence, 1.0),
            Tone::Warning => (self.warning, 1.0),
            Tone::Danger => (self.danger, 1.0),
        }
    }
}

/// Whether the window draws dark.
pub fn is_dark(appearance: gpui::WindowAppearance) -> bool {
    matches!(appearance, gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark)
}

/// What a click on the chrome asks the host to do. Indices are into the
/// `tabs` and `hosts` the view was given.
#[derive(Clone, Debug, PartialEq)]
pub enum ChromeEvent {
    Select(usize),
    /// A right click on a chip: the host opens that terminal's menu.
    Menu(usize),
    Close(usize),
    NewTab,
    PickHost(usize),
    /// The picker's add button: a new host, in Settings.
    AddHost,
    /// The picker's list button: Settings ▸ Identities.
    ManageHosts,
    /// A plugin's toggle on the status bar: its panel in the inspector.
    Accessory(usize),
    StatusAccessory(usize, Rect),
    Settings,
    /// A chip's rename finished with this text. Empty clears the name.
    Renamed(usize, String),
    /// A chip's rename was abandoned.
    RenameCancelled,
    /// The find field holds this text now; empty looks for nothing.
    Find(String),
    /// The next match: toward older output, or toward newer.
    FindStep {
        older: bool,
    },
    /// The find field was put away.
    FindEnded,
    /// The status bar's reconnect button: the selected terminal is down.
    Reconnect,
    /// Chip `from` dropped beside chip `to`, before it or after it.
    Reorder {
        from: usize,
        to: usize,
        before: bool,
    },
    /// Chip `from` dropped on the terminal at this point of the window.
    DropOnCanvas {
        from: usize,
        x: f32,
        y: f32,
    },
    /// A column's edge was dragged to this width, already in its range.
    ColumnWidth {
        side: Side,
        width: f32,
    },
    /// A double click on the titlebar: the host does what the system says.
    TitlebarDoubleClick,
    /// The host picker closed without a choice: the keyboard goes back.
    HostPickerClosed,
    /// A plugin's note was clicked: open that plugin.
    /// A notice was clicked: its plugin, and the activation it carried.
    OpenNote(String, Option<String>),
    /// A phone's way back: the host list, the terminal left running.
    Back,
    /// A command from a phone's menu, by the id the command table knows.
    Command(&'static str),
    /// A key on a phone's key bar.
    Key(cordis_ui::phone::BarKey),
    /// A phone's sync button: the library through iCloud, both ways.
    Sync,
    /// A host row's long-press or swipe action on a phone.
    HostAction(usize, HostAction),
    /// A terminal chosen from a phone's title menu, on any host, by the
    /// key the host gave it ([`TerminalChoice::key`]).
    ShowTerminal(u64),
    /// A phone's Close over a plugin's screen.
    ClosePlugin,
    /// An item of the terminal's menu on a phone, pressed and held.
    TerminalMenu(phone::Pick),
}

/// What a host row's menu does on a phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostAction {
    Connect,
    /// Identity and Authentication: the host's page in Settings.
    Identity,
    /// Edit: the same page — a host is managed in one place.
    Edit,
    /// Delete Host…: asks first.
    Delete,
}

/// The selected terminal's state, as the host bar shows it (`statusMark`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Connecting,
    /// A question is waiting on the person.
    Asking,
    /// Secure keyboard entry is on: the terminal waits at a password prompt.
    Guarded,
    /// What is typed goes to every terminal in the tab.
    Broadcasting,
    /// Down: a button that reconnects ("Restart" on this machine).
    Reconnect,
    /// A remote session ended or lost its connection; clicking reconnects.
    Disconnected,
    Ended,
}

/// The dot before the host's name: live, down, or neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Presence {
    Live,
    Down,
    #[default]
    Idle,
}

/// One row of the host picker, in the order it is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostRow {
    pub name: String,
    /// What the row's tooltip says: `Local machine`, or the address.
    pub caption: String,
    pub live: bool,
    pub current: bool,
    /// The chord that switches to it, as the menu bar writes it (`⌃⌘1`),
    /// when one does. The host owns the key bindings, so it says which.
    pub shortcut: Option<String>,
    /// A hairline above: live hosts, then the idle ones.
    pub divider_above: bool,
}

/// A plugin's toggle beside Settings (`inspectorButton`): its panel in the
/// inspector column. `symbol` is an SF Symbol name.
#[derive(Clone, Debug, PartialEq)]
pub struct AccessoryButton {
    pub symbol: String,
    pub name: String,
    /// The inspector is open on this plugin.
    pub showing: bool,
    pub segments: Vec<(u32, f32)>,
    /// Status contributions sit beside the host picker even before data arrives.
    pub status_meter: bool,
    pub ribbon_size: Option<(f32, f32)>,
    pub ribbon_sweep: bool,
    pub ribbon_transition: bool,
    pub ribbon_idle_color: Option<u32>,
    pub ribbon_pulses: Vec<(f32, f32)>,
    pub hidden: bool,
    /// Beside the host cluster rather than beside Settings. The bar draws
    /// each group in the order the buttons are given.
    pub leading: bool,
    /// The terminal's shell picker: a phone's Shell button, not a row
    /// under its commands.
    pub shell: bool,
}

/// A chip being renamed in place.
pub struct Rename {
    index: usize,
    field: Entity<TextField>,
    _events: Subscription,
}

#[derive(Default)]
pub struct TabScroll {
    handle: ScrollHandle,
    selected: Option<(Placement, usize)>,
}

/// The workspace chrome. Mount it in the window the host opened.
///
/// `hosts` is the list the host cluster shows. This crate does not read the
/// host library. `host_open` is the cluster's selected state, and the one
/// piece of state the view changes itself. `settings_open` is the gear's
/// selected state; the host opens its own settings window.
pub struct ChromeView {
    pub status_ribbons: StatusRibbons,
    pub workspace: Workspace,
    pub tabs: Vec<Tab>,
    pub tab_scroll: TabScroll,
    pub host: String,
    pub hosts: Vec<HostRow>,
    pub presence: Presence,
    pub host_open: bool,
    pub settings_open: bool,
    pub ink: Ink,
    /// Frosted Glass: the bars leave their fill clear so the window's one
    /// backdrop shows through (`WorkspaceMaterial`). The host decides it,
    /// Reduce Transparency and Increase Contrast included.
    pub glass: bool,
    /// Over glass, how much of the terminal's own background the grid
    /// paints (`window.backgroundOpacity`): what a popover is filled with,
    /// so it is the window's material and not a slab on it.
    pub glass_opacity: f32,
    /// The platform's symbols. `None` draws the bundled stand-ins.
    pub symbols: Option<Arc<dyn Symbols>>,
    /// The selected terminal's state on the host bar.
    pub mark: Option<Mark>,
    /// How the selected terminal reached its host, when it was not the
    /// host's own address — through a jump host, or a tunnel. A mark after
    /// the name, with this in its tooltip; `None` shows nothing.
    pub route: Option<String>,
    /// The chip whose name is being edited. Set by [`ChromeView::begin_rename`].
    pub renaming: Option<Rename>,
    /// A search on the host bar. Set by [`ChromeView::begin_find`].
    pub finding: Option<find::Finding>,
    /// Plugins' inspector toggles, beside Settings.
    pub accessories: Vec<AccessoryButton>,
    /// The host picker's search and highlight, while it is open.
    pub picker: Picker,
    /// What a drag in the chrome is over.
    pub dragging: Dragging,
    /// Plugins' notes at the top right ([`ChromeView::post_note`]).
    pub notes: Notes,
    /// What a phone's screen shows beyond the window's chrome.
    pub phone: PhoneChrome,
}

impl EventEmitter<ChromeEvent> for ChromeView {}

pub struct StatusRibbons {
    anchors: std::rc::Rc<std::cell::RefCell<std::collections::BTreeMap<usize, Rect>>>,
    widths: std::cell::RefCell<std::collections::BTreeMap<usize, RibbonWidth>>,
    clock: std::time::Instant,
}

impl Default for StatusRibbons {
    fn default() -> Self {
        Self {
            anchors: Default::default(),
            widths: Default::default(),
            clock: std::time::Instant::now(),
        }
    }
}

struct RibbonWidth {
    from: f32,
    to: f32,
    changed_at: f32,
}

impl RibbonWidth {
    fn position(&self, now: f32) -> f32 {
        let t = ((now - self.changed_at) / 0.28).clamp(0.0, 1.0);
        self.from + (self.to - self.from) * t * t * (3.0 - 2.0 * t)
    }
}

impl ChromeView {
    /// What the titlebar, the tab column and the status bar are filled
    /// with: the surface, or nothing over glass.
    pub(crate) fn bar_fill(&self) -> gpui::Rgba {
        paint(self.ink.surface, if self.glass { 0.0 } else { 1.0 })
    }

    /// What the selected horizontal tab is filled with: the terminal's own
    /// background, as translucent over glass as the grid paints it.
    pub(crate) fn terminal_fill(&self) -> gpui::Rgba {
        paint(self.ink.surface, if self.glass { self.glass_opacity } else { 1.0 })
    }

    /// What a popover — the host picker, a note — is filled with: the
    /// surface, as translucent over glass as the terminal's background, so
    /// the window's backdrop shows through it as it does through the grid.
    pub fn popover_fill(&self) -> gpui::Rgba {
        crate::menu::menu_fill(self.ink, self.glass, self.glass_opacity)
    }

    pub fn status_anchor(&self, index: usize) -> Option<Rect> {
        self.status_ribbons.anchors.borrow().get(&index).copied()
    }

    /// The chip at `index` becomes a field holding `seed`, selected
    /// (`beginRenamingTerminal`). Its answer is a [`ChromeEvent`].
    pub fn begin_rename(
        &mut self,
        index: usize,
        seed: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (text, accent) = (self.ink.text, self.ink.accent);
        let field = cx.new(|cx| TextField::new(seed, text, accent, window, cx));
        let events = cx.subscribe_in(&field, window, move |this, _, event: &FieldEvent, _, cx| {
            // A rename reports when it ends, not as it is typed.
            let ended = match event {
                // Where the chip is now: the strip may have changed under it.
                FieldEvent::Submit(text) => ChromeEvent::Renamed(
                    this.renaming.as_ref().map_or(index, |rename| rename.index),
                    text.clone(),
                ),
                FieldEvent::Cancel => ChromeEvent::RenameCancelled,
                FieldEvent::Changed(_) => return,
            };
            this.renaming = None;
            cx.emit(ended);
            cx.notify();
        });
        self.renaming = Some(Rename { index, field, _events: events });
        cx.notify();
    }

    /// The strip changed while a chip is being renamed: the field follows
    /// its chip to `index`, or ends unanswered when the chip is gone (`None`).
    pub fn move_rename(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let Some(rename) = &mut self.renaming else { return };
        match index {
            Some(index) if rename.index == index => return,
            Some(index) => rename.index = index,
            None => self.renaming = None,
        }
        cx.notify();
    }

    /// Close the picker and tell the host. Every click but the cluster's own does this.
    pub(crate) fn send(&mut self, event: ChromeEvent, cx: &mut Context<Self>) {
        self.host_open = false;
        self.picker = Picker::default();
        cx.emit(event);
        cx.notify();
    }

    /// A press on the empty titlebar moves the window; a second one is the
    /// system's double click (`TitlebarPress`).
    fn titlebar_press(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.click_count >= 2 {
            self.send(ChromeEvent::TitlebarDoubleClick, cx);
        } else {
            window.start_window_move();
        }
    }
}

impl Render for ChromeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(phone) = self.phone() {
            return phone::render(self, phone, window, cx).into_any_element();
        }
        let frame = layout(&self.workspace, &self.tabs);
        let ink = self.ink;
        let width = self.workspace.width;
        let show = self.workspace.tab_bar && !self.workspace.zen;
        let horizontal = show && self.workspace.placement == Placement::Horizontal;
        let selected = self
            .tabs
            .iter()
            .position(|tab| tab.selected)
            .filter(|_| show)
            .map(|index| (self.workspace.placement, index));
        if self.tab_scroll.selected != selected {
            self.tab_scroll.selected = selected;
            if let Some((_, index)) = selected {
                self.tab_scroll.handle.scroll_to_item(index);
            }
        }
        let top = frame.region(Kind::TabStrip).or_else(|| frame.region(Kind::DragStrip));
        let picker = self.host_open && !self.hosts.is_empty();
        follow_columns(div(), cx)
            .relative()
            .w(px(width))
            .h(px(self.workspace.height))
            .font_family(SYSTEM_FONT)
            .text_color(paint(ink.text, ink.text_alpha))
            .children(top.map(|strip| titlebar(self, strip.height, horizontal, cx)))
            .children(frame.region(Kind::TabSidebar).map(|column| sidebar(self, column, cx)))
            .children(
                frame
                    .regions_of(Kind::Divider)
                    .map(|rect| at(rect).bg(paint(ink.separator, ink.separator_alpha))),
            )
            .children(frame.region(Kind::Status).map(|rect| status(self, rect, window, cx)))
            .children(column_handles(&frame))
            .children(canvas_target(&frame, cx))
            .children(notes::note_stack(self, cx))
            .when(picker, |root| root.child(host_picker(self, cx)))
            .into_any_element()
    }
}

fn titlebar(
    view: &ChromeView,
    height: f32,
    horizontal: bool,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let ink = view.ink;
    let width = view.workspace.width;
    view.status_ribbons.anchors.borrow_mut().clear();
    let mut row = div()
        .absolute()
        .left(px(0.0))
        .top(px(0.0))
        .w(px(width))
        .h(px(height))
        .flex()
        .flex_row()
        .items_center()
        .child(div().flex_none().w(px(view.workspace.leading_reserve)).h(px(height)));
    let line = paint(ink.separator, ink.separator_alpha);
    // Tabs stand on the strip's bottom line; without them it is a plain hairline.
    let ground = if horizontal {
        let opening = Opening::default();
        row = row
            .child(tab_row(view, &opening, cx))
            .child(plus(view, Chrome::TAB - Chrome::TAB_LIFT, cx).self_end());
        strip_ground(&opening, paint(ink.text, Chrome::TAB_STRIP_WASH), line).into_any_element()
    } else {
        hairline(width, false, line).into_any_element()
    };
    bar(0.0, width, height).bg(view.bar_fill()).child(ground).child(row.child(
        drag_strip(height).on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                this.titlebar_press(event, window, cx)
            }),
        ),
    ))
}

fn sidebar(view: &ChromeView, column: Rect, cx: &mut Context<ChromeView>) -> gpui::Div {
    at(column)
        .bg(view.bar_fill())
        .flex()
        .flex_col()
        .child(
            div()
                .id("vertical-tabs")
                .min_h(px(0.0))
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(&view.tab_scroll.handle)
                .children(chips(view, false, column.width, None, cx)),
        )
        .child(plus(view, Chrome::TAB_SIDEBAR_ROW, cx))
}
