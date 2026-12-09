//! The chrome on a phone (`cordis_ui::phone`): one screen at a time, as
//! UIKit draws it, in the system's own colours. The host list under a bar
//! with Settings, Sync and Add; a terminal under a navigation bar with the
//! way back, the plugins' lamps, its title — which switches terminals — and
//! its commands; the keys a software keyboard lacks over the keyboard; a
//! plugin given the whole screen, under its name and Close.
//!
//! Every press is the same [`ChromeEvent`] the window's chrome sends: a
//! host row is [`ChromeEvent::PickHost`], a plugin is
//! [`ChromeEvent::Accessory`], a command is the workspace's command by its
//! id. The menus and the search are this view's own state, as the host
//! picker's are.

mod hosts;
mod keys;
mod menus;
#[cfg(all(test, feature = "test-support"))]
mod tests;

use cordis_ui::phone::{Depth, Held, Phone, Screen, Touch};
use cordis_ui::{Chrome, Icon, Kind, Rect, layout};
use gpui::{
    BackGestureEvent, BackGesturePhase, ClickEvent, Context, Entity, FontWeight, IntoElement,
    Stateful, Subscription, Window, div, prelude::*, px,
};

use super::{ChromeEvent, ChromeView, Mark};
use crate::field::TextField;
use crate::icons::{Style, symbol_or};
use crate::paint::{SYSTEM_FONT, at, hairline, paint};

/// What a phone's chrome is told beyond the window's: the ⋯ menu's
/// commands, every terminal by host and the latched keys — whether the
/// keyboard is up is the [`Phone`]'s. The open menu and the search are the view's own.
#[derive(Default)]
pub struct PhoneChrome {
    /// The ⋯ menu, in sections, as the host's command table names them.
    pub commands: Vec<Vec<PhoneCommand>>,
    /// The title menu's last row: a new terminal.
    pub new_terminal: Option<PhoneCommand>,
    /// Every terminal open, by host, for the title's menu.
    pub groups: Vec<TerminalGroup>,
    /// The modifiers the key bar holds for the next key.
    pub held: Held,
    /// The bar's keys in the order a person put them, the keyboard's key
    /// apart; empty is the bar as it comes.
    pub key_order: Vec<cordis_ui::phone::BarKey>,
    /// The library is being brought up to date: the sync button turns.
    pub syncing: bool,
    /// The system's surfaces, as the host resolved them.
    pub colors: PhoneColors,
    /// Whether pages slide, menus grow and rows settle. The host sets it
    /// from the system, off where Reduce Motion is on; unset, nothing moves.
    pub motion: bool,
    menu: Option<Menu>,
    search: Option<(Entity<TextField>, Subscription)>,
    query: String,
    /// A finger dragging from an arrow key: the key it started on, the
    /// point the next arrow is counted from, and whether any was sent.
    arrow_drag: Option<(cordis_ui::phone::BarKey, (f32, f32), bool)>,
    /// The host row swiped open to its action.
    swiped: Option<usize>,
    /// A host row under a horizontal pan: its index, and how far the
    /// finger has gone across and down since it began.
    swiping: Option<(usize, f32, f32)>,
    /// The terminal's menu, pressed and held, as the host gave it.
    terminal_menu: Vec<Vec<MenuItem>>,
    /// Where the open menu's card was last laid out.
    card: Option<gpui::Bounds<gpui::Pixels>>,
    /// The navigation stack's motion between the list and a terminal.
    stack: crate::motion::Stack,
    /// A host row let go of, settling open or shut.
    settle: Option<hosts::Settle>,
    /// Cancel beside the search field, sliding in or out.
    cancel: Option<hosts::Reveal>,
}

/// One item of the terminal's menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub title: String,
    /// An SF Symbol at its trailing edge.
    pub symbol: Option<String>,
    pub enabled: bool,
    pub checked: bool,
    pub destructive: bool,
    pub pick: Pick,
}

/// What an item of the terminal's menu does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// The word pressed and held, selected.
    SelectText,
    /// Its line, selected.
    SelectLine,
    Copy,
    Paste,
    /// One of the terminal's own entries, by the index its menu answers with.
    Entry(usize),
}

/// The terminals on one host, under its name, in the title's menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalGroup {
    pub host: String,
    pub terminals: Vec<TerminalChoice>,
}

/// One terminal in the title's menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalChoice {
    /// What [`ChromeEvent::ShowTerminal`] carries back.
    pub key: u64,
    pub title: String,
    /// The one on screen: checked.
    pub current: bool,
}

/// A phone's surfaces in the system's colours (UIKit's semantic colours,
/// resolved by the host): what the ink's roles do not name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhoneColors {
    /// A grouped list's cells (`secondarySystemGroupedBackground`).
    pub cell: u32,
    /// A navigation bar over content (`systemBackground`).
    pub bar: u32,
    /// A menu's card (`tertiarySystemBackground`).
    pub menu: u32,
    /// The key bar, as the keyboard under it is drawn.
    pub keys: u32,
    /// One key on it.
    pub key: u32,
    /// A row or key while pressed.
    pub pressed: u32,
    /// `tertiaryLabel`: a placeholder, a disclosure chevron.
    pub tertiary: (u32, f32),
    /// `tertiarySystemFill`: a search field.
    pub fill: (u32, f32),
}

impl Default for PhoneColors {
    /// UIKit's light values, for a host that resolves none.
    fn default() -> Self {
        Self {
            cell: 0xFFFFFF,
            bar: 0xF9F9F9,
            menu: 0xFFFFFF,
            keys: 0xD1D3D9,
            key: 0xFFFFFF,
            pressed: 0xD1D1D6,
            tertiary: (0x3C3C43, 0.3),
            fill: (0x767680, 0.12),
        }
    }
}

/// One command in a phone's menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhoneCommand {
    /// The command table's id: what [`ChromeEvent::Command`] carries.
    pub id: &'static str,
    pub title: String,
    pub enabled: bool,
    /// Drawn in the danger colour, with its mark: Close.
    pub destructive: bool,
}

/// The menu open over a phone's screen.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Menu {
    /// Under the title: the terminals, and a new one.
    Title,
    /// Under ⋯: the plugins, then the terminal's commands.
    Commands,
    /// A host row pressed and held: what can be done with it, beside the row
    /// whose top is at this height.
    Host(usize, f32),
    /// The terminal pressed and held at this height.
    Terminal(f32),
}

impl ChromeView {
    /// The phone this view is laid out for, when it is one.
    pub fn phone(&self) -> Option<Phone> {
        match self.workspace.form {
            cordis_ui::Form::Phone(phone) => Some(phone),
            cordis_ui::Form::Desk => None,
        }
    }

    /// Where the navigation stack stands now: what the host moves the
    /// terminal's surface by. Nothing on a desk.
    pub fn stack_depth(&self) -> Option<cordis_ui::phone::Depth> {
        let phone = self.phone()?;
        Some(self.phone.stack.depth(Depth::of(phone.screen), std::time::Instant::now()))
    }

    /// How long until the navigation stack rests: an alert waits it out.
    pub fn stack_settles_in(&self) -> std::time::Duration {
        let Some(phone) = self.phone() else { return std::time::Duration::ZERO };
        self.phone.stack.remaining(Depth::of(phone.screen), std::time::Instant::now())
    }

    /// Shows `screen`, closing any menu over the one it replaces.
    pub fn show_screen(&mut self, screen: Screen, cx: &mut Context<Self>) {
        if let cordis_ui::Form::Phone(phone) = &mut self.workspace.form
            && phone.screen != screen
        {
            if self.phone.motion {
                self.phone.stack.set_off(Depth::of(phone.screen), std::time::Instant::now());
            }
            phone.screen = screen;
            self.phone.menu = None;
            self.phone.swiped = None;
            cx.notify();
        }
    }

    fn toggle_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.phone.menu = if self.phone.menu == Some(menu) { None } else { Some(menu) };
        cx.notify();
    }

    /// Closes the menu and tells the host, as every other press does.
    fn choose(&mut self, event: ChromeEvent, cx: &mut Context<Self>) {
        self.phone.menu = None;
        self.phone.swiped = None;
        self.send(event, cx);
    }

    /// The terminal's menu, pressed and held at height `y`, in sections.
    pub fn show_terminal_menu(
        &mut self,
        y: f32,
        sections: Vec<Vec<MenuItem>>,
        cx: &mut Context<Self>,
    ) {
        self.phone.terminal_menu = sections;
        self.phone.menu = Some(Menu::Terminal(y));
        cx.notify();
    }

    /// The open menu's card, as last laid out: the terminal's surface is
    /// drawn over the window, so it leaves a hole there.
    pub fn phone_menu_frame(&self) -> Option<Rect> {
        let card = self.phone.menu.and(self.phone.card)?;
        Some(Rect {
            x: f32::from(card.origin.x),
            y: f32::from(card.origin.y),
            width: f32::from(card.size.width),
            height: f32::from(card.size.height),
        })
    }

    /// The plugin whose panel has the screen, by its name.
    fn open_plugin(&self) -> Option<&str> {
        self.workspace
            .inspector
            .then(|| self.accessories.iter().find(|button| button.showing))
            .flatten()
            .map(|button| button.name.as_str())
    }
}

/// The phone's screen: its bars, the list or the hole the terminal fills,
/// and an open menu over them.
pub(super) fn render(
    view: &mut ChromeView,
    phone: Phone,
    window: &Window,
    cx: &mut Context<ChromeView>,
) -> gpui::Stateful<gpui::Div> {
    let frame = layout(&view.workspace, &view.tabs);
    let ink = view.ink(cx);
    let now = std::time::Instant::now();
    view.phone.stack.frame(now);
    let depth = view.phone.stack.depth(Depth::of(phone.screen), now);
    let settling = view.phone.settle.is_some_and(|settle| settle.moving(now));
    if view.phone.stack.moving(Depth::of(phone.screen), now) || settling {
        window.request_animation_frame();
    }
    let root = div()
        .id("phone")
        .relative()
        .w(px(view.workspace.width))
        .h(px(view.workspace.height))
        .font_family(SYSTEM_FONT)
        .text_color(paint(ink.text, ink.text_alpha));
    let root = if phone.screen == Screen::Terminal && frame.region(Kind::Plugin).is_none() {
        // The edge swipe back, as a navigation stack has it: the page
        // follows the finger, and goes or comes back when it lets go.
        root.on_back_gesture(cx.listener(|this, event: &BackGestureEvent, _, cx| {
            match event.phase {
                BackGesturePhase::Started | BackGesturePhase::Progressed => {
                    this.phone.stack.hold(event.progress);
                }
                BackGesturePhase::Committed => {
                    this.phone.stack.let_go(Depth::of(Screen::Terminal), this.phone.motion);
                    this.choose(ChromeEvent::Back, cx);
                }
                BackGesturePhase::Cancelled => {
                    this.phone.stack.let_go(Depth::of(Screen::Terminal), this.phone.motion);
                }
            }
            cx.notify();
        }))
    } else {
        root
    };
    let hosts = (depth.value() < 1.0).then(|| hosts_page(view, phone, depth, window, cx));
    let terminal = (depth.value() > 0.0).then(|| terminal_page(view, phone, depth, cx));
    let bar = frame.region(Kind::NavBar);
    let menu = view.phone.menu.zip(bar).filter(|_| !depth.moving());
    root.children(hosts)
        .children(terminal)
        .children(menu.map(|(menu, bar)| menus::over(view, menu, bar, phone, cx)))
}

/// The host list, under a terminal coming or going: moved aside by the
/// stack's parallax, darkened, and cut off where the terminal page begins.
fn hosts_page(
    view: &mut ChromeView,
    phone: Phone,
    depth: Depth,
    window: &Window,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let width = view.workspace.width;
    let phone = Phone { screen: Screen::Hosts, ..phone };
    let frame = cordis_ui::phone::page(&view.workspace, Screen::Hosts);
    let list = frame.region(Kind::HostList).map(|rect| hosts::list(view, rect, window, cx));
    let bar = frame.region(Kind::NavBar).map(|rect| hosts::bar(view, rect, phone, cx));
    let page = div()
        .absolute()
        .top_0()
        .left(px(depth.under(width)))
        .w(px(width))
        .h_full()
        .children(list)
        .children(bar);
    div()
        .absolute()
        .top_0()
        .left_0()
        .w(px(depth.top(width)))
        .h_full()
        .overflow_hidden()
        .child(page)
        .when(depth.dim() > 0.0, |clip| {
            clip.child(div().absolute().size_full().bg(gpui::black().opacity(depth.dim())))
        })
}

/// The terminal's bars, sliding with its surface: the host moves the
/// surface by the same [`Depth`].
fn terminal_page(
    view: &mut ChromeView,
    phone: Phone,
    depth: Depth,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let phone = Phone { screen: Screen::Terminal, ..phone };
    let frame = cordis_ui::phone::page(&view.workspace, Screen::Terminal);
    let nav = frame.region(Kind::NavBar);
    let page = div()
        .absolute()
        .top_0()
        .left(px(depth.top(view.workspace.width)))
        .w(px(view.workspace.width))
        .h_full();
    if frame.region(Kind::Plugin).is_some() {
        return page.children(nav.map(|rect| plugin_bar(view, rect, phone, cx)));
    }
    page.children(nav.map(|rect| terminal_bar(view, rect, phone, cx)))
        .children(frame.region(Kind::KeyBar).map(|rect| keys::bar(view, rect, phone, cx)))
}

/// Above a terminal: back to the hosts and the plugins' lamps, the title
/// and its menu, the commands. A terminal that is down offers to
/// reconnect beside them.
fn terminal_bar(
    view: &ChromeView,
    rect: Rect,
    phone: Phone,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    // A search takes the bar, as it takes the host cluster on a Mac.
    if let Some(finding) = &view.finding {
        let find = super::find::find_bar(view, finding, Touch::NAV_BAR, None, cx);
        return nav_bar(view, rect, phone, view.phone.colors.bar, true, cx)
            .child(row(phone).justify_center().child(find));
    }
    let ink = view.ink(cx);
    let back = bar_button("phone-back", "Hosts", cx, |this, cx| {
        this.choose(ChromeEvent::Back, cx);
    })
    .gap(px(Chrome::SPACE_TIGHT + 1.0))
    .child(glyph(view, "chevron.left", Some(Icon::ChevronLeft), "‹", ink.accent, 1.0))
    .child(div().text_size(px(Touch::BODY)).text_color(paint(ink.accent, 1.0)).child("Hosts"));
    let lamps = lamps(view, cx);
    let commands = bar_button("phone-commands", "Commands", cx, |this, cx| {
        this.toggle_menu(Menu::Commands, cx);
    })
    .child(glyph(view, "ellipsis.circle", None, "⋯", ink.accent, 1.0));
    let reconnect = matches!(view.mark, Some(Mark::Reconnect | Mark::Disconnected)).then(|| {
        bar_button("phone-reconnect", "Reconnect", cx, |this, cx| {
            this.choose(ChromeEvent::Reconnect, cx);
        })
        .child(glyph(
            view,
            "arrow.clockwise",
            Some(Icon::Reconnect),
            "↻",
            ink.accent,
            1.0,
        ))
    });
    // The shell picker is its own button, beside the commands (Shell).
    let shell =
        view.accessories.iter().position(|button| button.shell && !button.hidden).map(|index| {
            bar_button("phone-shell", "Shell", cx, move |this, cx| {
                this.choose(ChromeEvent::Accessory(index), cx);
            })
            .child(glyph(
                view,
                "plus.rectangle.on.rectangle",
                None,
                "⧉",
                ink.accent,
                1.0,
            ))
        });
    let leading = div().flex().flex_row().items_center().child(back).children(lamps);
    let trailing =
        div().flex().flex_row().items_center().children(reconnect).child(commands).children(shell);
    nav_bar(view, rect, phone, view.phone.colors.bar, true, cx)
        .child(centred(rect, phone, title(view, cx)))
        .child(row(phone).child(leading).child(div().flex_1()).child(trailing))
}

/// The plugins' status lamps, as the status bar shows them: a press gives
/// that plugin the screen.
pub(super) fn lamps(view: &ChromeView, cx: &mut Context<ChromeView>) -> Vec<gpui::AnyElement> {
    view.accessories
        .iter()
        .enumerate()
        .filter(|(_, button)| button.status_meter && !button.hidden && !button.shell)
        .map(|(index, button)| {
            let segments: Vec<gpui::Div> = if button.segments.is_empty() {
                let idle = button.ribbon_idle_color.unwrap_or(view.ink(cx).subtle);
                vec![div().flex_1().h_full().bg(paint(idle, Touch::DIMMED))]
            } else {
                button
                    .segments
                    .iter()
                    .map(|(color, share)| {
                        div()
                            .flex_none()
                            .w(px(Touch::RIBBON_WIDTH * share))
                            .h_full()
                            .bg(paint(*color, 1.0))
                    })
                    .collect()
            };
            let ribbon = div()
                .w(px(Touch::RIBBON_WIDTH))
                .h(px(Touch::RIBBON_HEIGHT))
                .rounded(px(Touch::RIBBON_RADIUS))
                .overflow_hidden()
                .flex()
                .flex_row()
                .children(segments);
            div()
                .id(("phone-lamp", index))
                .debug_selector(move || format!("phone-lamp-{index}"))
                .role(gpui::Role::Button)
                .aria_label(button.name.clone())
                .flex_none()
                .w(px(Touch::TARGET))
                .h(px(Touch::TARGET))
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.choose(ChromeEvent::Accessory(index), cx);
                }))
                .child(ribbon)
                .into_any_element()
        })
        .collect()
}

/// Over a plugin given the screen: Close, and the plugin's name.
fn plugin_bar(
    view: &ChromeView,
    rect: Rect,
    phone: Phone,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let ink = view.ink(cx);
    let close = bar_button("phone-close-plugin", "Close", cx, |this, cx| {
        this.choose(ChromeEvent::ClosePlugin, cx);
    })
    .child(glyph(view, "xmark", Some(Icon::Close), "✕", ink.accent, 1.0));
    let name = view.open_plugin().unwrap_or_default().to_owned();
    let title = div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .truncate()
                .text_size(px(Touch::TITLE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
        .into_any_element();
    nav_bar(view, rect, phone, view.phone.colors.bar, true, cx)
        .child(centred(rect, phone, title))
        .child(row(phone).child(close))
}

/// The terminal's name, a press away from the others. A rename puts its
/// field here, where the name was. While it connects, the spinner is over
/// the terminal, not here.
fn title(view: &ChromeView, cx: &mut Context<ChromeView>) -> gpui::AnyElement {
    let ink = view.ink(cx);
    if let Some(rename) = &view.renaming {
        return div()
            .size_full()
            .flex()
            .items_center()
            .text_size(px(Touch::TITLE))
            .child(rename.field.clone())
            .into_any_element();
    }
    let name = view.tabs.iter().find(|tab| tab.selected).map_or("Cordis", |tab| tab.title.as_str());
    // With nothing to switch to, a chevron would open a menu of only New.
    let switches = !view.phone.groups.is_empty();
    let chevron = switches.then(|| {
        glyph_in(
            view,
            "chevron.down",
            Some(Icon::ChevronDown),
            "⌄",
            Style::Caption,
            ink.subtle,
            ink.subtle_alpha,
        )
    });
    let label = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_SMALL))
        .max_w_full()
        .child(
            div()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(Touch::TITLE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(name.to_owned()),
        )
        .children(chevron);
    let mut title = div()
        .id("phone-title")
        .role(gpui::Role::Button)
        .aria_label(name.to_owned())
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(label);
    if switches {
        title = title.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.toggle_menu(Menu::Title, cx);
        }));
    }
    title.into_any_element()
}

/// A bar filled from the window's top edge, under the status bar. `line`:
/// the hairline under it, which the host list's large title goes without.
fn nav_bar(
    view: &ChromeView,
    rect: Rect,
    _phone: Phone,
    fill: u32,
    line: bool,
    cx: &gpui::App,
) -> gpui::Div {
    let ink = view.ink(cx);
    let line = line.then(|| hairline(rect.width, false, paint(ink.separator, ink.separator_alpha)));
    at(rect).bg(paint(fill, 1.0)).children(line)
}

/// The bar's row of buttons, inside the safe area.
fn row(phone: Phone) -> gpui::Div {
    let insets = phone.insets;
    div()
        .absolute()
        .left(px(insets.left + SIDE))
        .right(px(insets.right + SIDE))
        .top(px(insets.top))
        .h(px(Touch::NAV_BAR))
        .flex()
        .flex_row()
        .items_center()
}

/// The title, centred on the bar whatever its buttons take, as UIKit centres it.
fn centred(rect: Rect, phone: Phone, title: gpui::AnyElement) -> gpui::Div {
    let room = Touch::TARGET * 3.0;
    div()
        .absolute()
        .left(px(phone.insets.left + room))
        .right(px(phone.insets.right + room))
        .top(px(phone.insets.top))
        .h(px(Touch::NAV_BAR.min(rect.height)))
        .child(title)
}

/// UIKit's margin at the ends of a bar.
const SIDE: f32 = 8.0;

/// A bar button: a finger-sized target, named for VoiceOver.
fn bar_button(
    id: &'static str,
    name: &'static str,
    cx: &mut Context<ChromeView>,
    press: impl Fn(&mut ChromeView, &mut Context<ChromeView>) + 'static,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(name)
        .debug_selector(move || id.to_owned())
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .justify_center()
        .min_w(px(Touch::TARGET))
        .h(px(Touch::TARGET))
        .px(px(Touch::BAR_INSET))
        .active(|style| style.opacity(Touch::DIMMED))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            press(this, cx);
        }))
}

/// An SF Symbol where the platform draws them, the bundled mark where it
/// does not, and `text` where neither has one.
fn glyph(
    view: &ChromeView,
    name: &str,
    fallback: Option<Icon>,
    text: &str,
    color: u32,
    alpha: f32,
) -> gpui::AnyElement {
    glyph_in(view, name, fallback, text, Style::Bar, color, alpha)
}

fn glyph_in(
    view: &ChromeView,
    name: &str,
    fallback: Option<Icon>,
    text: &str,
    style: Style,
    color: u32,
    alpha: f32,
) -> gpui::AnyElement {
    let symbols = view.symbols.as_deref();
    let drawn = symbols.and_then(|symbols| symbols.draw(name, style, color, alpha));
    if drawn.is_some() || fallback.is_some() {
        return symbol_or(symbols, name, fallback, style, color, alpha);
    }
    div()
        .flex_none()
        .text_size(px(style.points() + 2.0))
        .text_color(paint(color, alpha))
        .child(text.to_owned())
        .into_any_element()
}

/// How light `rgb` is, from 0 to 1: light or dark mode, from the surface.
fn luminance(rgb: u32) -> f32 {
    let channel = |shift: u32| ((rgb >> shift) & 0xFF) as f32 / 255.0;
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}
