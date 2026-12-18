//! The workspace on a phone, as data: the same terminals and hosts the
//! window shows, one screen at a time.
//!
//! It follows the phone app this replaced, which followed UIKit: the host
//! list is the first screen, under a bar holding Settings and Add; opening a
//! host pushes its terminal, full width, under a navigation bar with the way
//! back, the terminal's title (which switches terminals) and the commands.
//! A row of the keys a software keyboard does not have sits over the
//! keyboard. A split is not a second column here: it is another terminal,
//! switched from the title.
//!
//! The safe area — the status bar, the home indicator, a keyboard — is the
//! host's to report ([`Insets`]); the bars are filled under it and keep
//! their controls out of it.

use crate::frame::{Frame, Hit, Kind, Rect, Region};

/// Where the system draws over the window, in points: the status bar above,
/// the home indicator or the keyboard below, the sensor housing at a side.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

/// The one screen a phone shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Screen {
    /// The host list: where a terminal is opened from, and where going
    /// back from one leaves it running.
    #[default]
    Hosts,
    /// The selected terminal, filling the screen.
    Terminal,
}

/// A phone's state the layout reads.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Phone {
    pub screen: Screen,
    pub insets: Insets,
    /// The software keyboard is up.
    pub keyboard: bool,
    /// A keyboard is connected: its own keys stand in for the bar's, which
    /// is left out while the software keyboard is down.
    pub hardware_keyboard: bool,
}

impl Phone {
    /// A phone on its side with the keyboard up has a handful of rows left;
    /// the navigation bar gives its height to the terminal until the
    /// keyboard goes down, and then comes back with the way back on it.
    pub fn immersive(&self, width: f32, height: f32) -> bool {
        self.screen == Screen::Terminal && self.keyboard && width > height
    }
}

/// The modifiers the key bar's latches hold for the next key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub control: bool,
    pub option: bool,
}

/// One of the keys the bar over the keyboard carries, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarKey {
    Escape,
    /// A latch: the next key is sent with Control.
    Control,
    /// A latch: the next key is sent with Option, which is Meta.
    Option,
    Tab,
    /// Shift-Tab: back a field, or a mode, in many a program's own UI.
    BackTab,
    Left,
    Down,
    Up,
    Right,
    /// Characters a phone's keyboard keeps a page away.
    Pipe,
    Tilde,
    Slash,
    Dash,
    /// Shows or hides the software keyboard. Pinned at the trailing end.
    Keyboard,
}

impl BarKey {
    /// The row, the keyboard key last. Tab beside Esc: after Esc it is the
    /// key a shell is given most — completion — and a phone's own
    /// keyboard has neither.
    pub const ROW: [Self; 14] = [
        Self::Escape,
        Self::Tab,
        Self::Control,
        Self::Option,
        Self::Left,
        Self::Down,
        Self::Up,
        Self::Right,
        Self::BackTab,
        Self::Pipe,
        Self::Tilde,
        Self::Slash,
        Self::Dash,
        Self::Keyboard,
    ];

    /// What the key is kept as in a saved order: never shown, never changed.
    pub fn name(self) -> &'static str {
        match self {
            Self::Escape => "escape",
            Self::Control => "control",
            Self::Option => "option",
            Self::Tab => "tab",
            Self::BackTab => "backTab",
            Self::Left => "left",
            Self::Down => "down",
            Self::Up => "up",
            Self::Right => "right",
            Self::Pipe => "pipe",
            Self::Tilde => "tilde",
            Self::Slash => "slash",
            Self::Dash => "dash",
            Self::Keyboard => "keyboard",
        }
    }

    fn named(name: &str) -> Option<Self> {
        Self::ROW.into_iter().find(|key| key.name() == name)
    }

    /// The character the key types, for the ones that type one.
    pub fn character(self) -> Option<char> {
        Some(match self {
            Self::Pipe => '|',
            Self::Tilde => '~',
            Self::Slash => '/',
            Self::Dash => '-',
            _ => return None,
        })
    }

    /// What the key shows: a short name, or an SF Symbol ([`Self::symbol`]).
    pub fn label(self) -> &'static str {
        match self {
            Self::Escape => "esc",
            Self::Control => "ctrl",
            Self::Option => "opt",
            Self::Tab => "tab",
            Self::BackTab => "⇧tab",
            Self::Pipe => "|",
            Self::Tilde => "~",
            Self::Slash => "/",
            Self::Dash => "-",
            Self::Left => "Left",
            Self::Down => "Down",
            Self::Up => "Up",
            Self::Right => "Right",
            Self::Keyboard => "Keyboard",
        }
    }

    /// The symbol drawn instead of the label, for the arrows and the keyboard.
    pub fn symbol(self) -> Option<&'static str> {
        Some(match self {
            Self::Tab => "arrow.right.to.line",
            Self::Left => "arrow.left",
            Self::Down => "arrow.down",
            Self::Up => "arrow.up",
            Self::Right => "arrow.right",
            Self::Keyboard => "keyboard.chevron.compact.down",
            _ => return None,
        })
    }

    /// Ctrl and Opt are held for the next key rather than pressed.
    pub fn latches(self) -> bool {
        matches!(self, Self::Control | Self::Option)
    }

    /// An arrow, which a finger dragged from sends more of.
    pub fn is_arrow(self) -> bool {
        matches!(self, Self::Left | Self::Down | Self::Up | Self::Right)
    }
}

/// A finger's travel, in points, for each arrow a drag from an arrow key
/// sends: the cursor follows the finger, as Termius and ShellFish do with
/// a held space bar.
pub const ARROW_TRAVEL: f32 = 14.0;

/// The arrows a drag sends going from `from` to `to`, and the point the
/// next count starts from: travel short of a whole arrow is carried over.
pub fn arrow_steps(from: (f32, f32), to: (f32, f32)) -> (Vec<BarKey>, (f32, f32)) {
    let whole = |delta: f32| (delta / ARROW_TRAVEL).trunc();
    let (across, down) = (whole(to.0 - from.0), whole(to.1 - from.1));
    let repeat = |count: f32, more: BarKey, less: BarKey| {
        let key = if count > 0.0 { more } else { less };
        std::iter::repeat_n(key, count.abs() as usize)
    };
    let keys = repeat(across, BarKey::Right, BarKey::Left)
        .chain(repeat(down, BarKey::Down, BarKey::Up))
        .collect();
    (keys, (from.0 + across * ARROW_TRAVEL, from.1 + down * ARROW_TRAVEL))
}

/// The commands a phone's ⋯ menu holds, in sections, by the id the
/// workspace's command table knows them by.
///
/// Not the Mac's menu bar laid flat: only what applies to the terminal in
/// front. What the screen already shows as a control — the way back to the
/// hosts, the terminal list under the title — is not repeated, and neither
/// is anything that needs a keyboard or a second column (palettes, splits,
/// the inspector). Close is the last section, alone.
pub const COMMANDS: &[&[&str]] = &[
    &["find", "renameTerminal", "reconnect", "keepInBackground"],
    &["manageHosts"],
    &["closeTerminal"],
];

/// The id among [`COMMANDS`] drawn as destructive.
pub const DESTRUCTIVE: &str = "closeTerminal";

/// The id of the command the title menu ends with: a new tab. A phone
/// shows one terminal at a time, so a new one is a tab of its own rather
/// than a split of the one in front.
pub const NEW_TERMINAL: &str = "newTab";

/// Metrics of a phone screen, in points: UIKit's.
pub struct Touch;

impl Touch {
    /// The navigation bar under the status bar.
    pub const NAV_BAR: f32 = 56.0;
    pub const NAV_MARGIN: f32 = 12.0;
    /// The smallest target a finger is given.
    pub const TARGET: f32 = 44.0;
    /// The large title the host list opens with.
    pub const LARGE_TITLE: f32 = 52.0;
    /// The search field under the large title, and the gap around it.
    pub const SEARCH: f32 = 56.0;
    pub const SEARCH_GAP: f32 = 12.0;
    pub const DOCK_MARGIN: f32 = 20.0;
    pub const KEY_INSET: f32 = 12.0;
    pub const SHEET_RADIUS: f32 = 34.0;
    pub const SHEET_MARGIN: f32 = 10.0;
    /// A host's row: a tile, its name and its address.
    pub const HOST_ROW: f32 = 74.0;
    pub const HOST_TILE: f32 = 20.0;
    /// A list row of one line, and a row's detail under its title.
    pub const ROW: f32 = 52.0;
    pub const DETAIL: f32 = 14.0;
    /// A section's quiet name over its card, the gap under it, and the
    /// gap above a section.
    pub const SECTION_HEADER: f32 = 15.0;
    pub const SECTION_HEADER_GAP: f32 = 10.0;
    pub const SECTION_GAP: f32 = 18.0;
    /// What the home indicator takes at the screen's foot, where the
    /// system has not said.
    pub const HOME_INDICATOR: f32 = 34.0;
    /// The margin of an inset grouped list, and its corners.
    pub const MARGIN: f32 = 16.0;
    pub const CARD_RADIUS: f32 = 24.0;
    /// The key bar's row and the gap around its keys.
    pub const KEY_BAR: f32 = 60.0;
    pub const KEY_GAP: f32 = 1.0;
    /// The narrowest a bar key gets before the row scrolls instead.
    pub const KEY_MIN: f32 = 38.0;
    pub const KEY_RADIUS: f32 = 22.0;
    /// A pull-down menu.
    pub const MENU_WIDTH: f32 = 250.0;
    pub const MENU_ROW: f32 = 44.0;
    pub const MENU_SECTION_GAP: f32 = 8.0;
    pub const MENU_RADIUS: f32 = 13.0;
    /// Text sizes: body, the inline title, the large title, a caption.
    pub const BODY: f32 = 17.0;
    pub const TITLE: f32 = 17.0;
    pub const LARGE: f32 = 34.0;
    pub const CAPTION: f32 = 13.0;
    /// A key's label on the bar.
    pub const KEY_TEXT: f32 = 15.0;

    /// A separator, at half a point, and how much stronger than the
    /// chrome's separator a list's is.
    pub const SEPARATOR: f32 = 0.5;
    pub const SEPARATOR_STRENGTH: f32 = 2.0;
    /// A row held down: the text colour this faint.
    pub const PRESSED: f32 = 0.08;
    /// A row that cannot be used, and a text button held down.
    pub const DIMMED: f32 = 0.35;
    /// A footer's words and a bar button that cannot be pressed: the subtle
    /// ink at this much of its own.
    pub const QUIET: f32 = 0.6;
    /// What darkens the screen under an open menu.
    pub const SCRIM: f32 = 0.3;
    /// A menu row held down: grey this faint, as UIKit's.
    pub const MENU_PRESSED: (u32, f32) = (0x808080, 0.2);
    /// The gap between a row's tile and its words.
    pub const ROW_GAP: f32 = 12.0;
    /// A bar button's inset from its edges.
    pub const BAR_INSET: f32 = 4.0;
    /// Settings' footer: its inset above and below, and the app's icon.
    pub const FOOTER_INSET: f32 = 10.0;
    pub const FOOTER_ICON: f32 = 22.0;
    /// The search field's capsule: its inset and corners.
    pub const SEARCH_INSET: f32 = 16.0;
    pub const SEARCH_RADIUS: f32 = 28.0;
    /// A status ribbon on the bar: its width, height and corners.
    pub const RIBBON_WIDTH: f32 = 28.0;
    pub const RIBBON_HEIGHT: f32 = 4.0;
    pub const RIBBON_RADIUS: f32 = 2.0;
    /// The text field's edit menu (Cut, Copy, Paste): its height, each
    /// item's inset, its type, how far over the field it stands, and its
    /// least distance from the screen's edge.
    pub const EDIT_MENU: f32 = 38.0;
    pub const EDIT_MENU_INSET: f32 = 14.0;
    pub const EDIT_MENU_TEXT: f32 = 15.0;
    pub const EDIT_MENU_LIFT: f32 = 6.0;
    pub const EDIT_MENU_MARGIN: f32 = 8.0;
}

/// Fixed below the host list, above the keyboard or home indicator.
pub fn host_dock(list: Rect, insets: Insets) -> Rect {
    let margin = Touch::DOCK_MARGIN;
    let height = Touch::SEARCH;
    Rect::new(
        insets.left + margin,
        (list.y + list.height - insets.bottom - height - margin).max(list.y),
        (list.width - insets.left - insets.right - 2.0 * margin).max(height),
        height,
    )
}

/// Lay out a phone's screen. The bars are filled from the window's edges,
/// under the system's insets; what they hold stays inside them.
/// `plugin`: a plugin's panel is open (the workspace's inspector). On a
/// phone it takes the screen, under a bar with its name and Close, as a
/// full-screen cover; the terminal waits under it.
pub(crate) fn layout(width: f32, height: f32, phone: &Phone, plugin: bool) -> Frame {
    let insets = phone.insets;
    let mut frame = Frame { regions: Vec::new(), hits: Vec::new() };
    let plugin = plugin && phone.screen == Screen::Terminal;
    let immersive = !plugin && phone.immersive(width, height);
    let bar_bottom = if immersive { insets.top } else { (insets.top + Touch::NAV_BAR).min(height) };
    if !immersive {
        push(&mut frame, Kind::NavBar, Rect::new(0.0, 0.0, width, bar_bottom));
    }
    let inner = Rect::new(
        insets.left,
        insets.top,
        (width - insets.left - insets.right).max(0.0),
        Touch::NAV_BAR.min(height - insets.top).max(0.0),
    );
    let y = inner.y + (inner.height - Touch::TARGET).max(0.0) / 2.0;
    let lead = Rect::new(inner.x + Touch::NAV_MARGIN, y, Touch::TARGET, Touch::TARGET);
    let trail = Rect::new(
        inner.x + inner.width - Touch::NAV_MARGIN - Touch::TARGET,
        y,
        Touch::TARGET,
        Touch::TARGET,
    );
    let below = Rect::new(0.0, bar_bottom, width, (height - bar_bottom).max(0.0));
    match phone.screen {
        Screen::Hosts => {
            frame.hits.push((Hit::Settings, lead));
            let dock = host_dock(below, insets);
            frame.hits.push((
                Hit::AddHost,
                Rect::new(dock.x + dock.width - dock.height, dock.y, dock.height, dock.height),
            ));
            frame.hits.push((Hit::Sync, trail));
            push(&mut frame, Kind::HostList, below);
        }
        Screen::Terminal if plugin => {
            frame.hits.push((Hit::ClosePlugin, trail));
            push(&mut frame, Kind::Plugin, below);
        }
        Screen::Terminal => {
            if !immersive {
                frame.hits.push((Hit::Back, lead));
                frame.hits.push((Hit::Commands, trail));
                let title = Rect::new(
                    inner.x + Touch::TARGET * 2.0,
                    inner.y,
                    (inner.width - Touch::TARGET * 4.0).max(0.0),
                    inner.height,
                );
                frame.hits.push((Hit::Title, title));
            }
            let bar = !phone.hardware_keyboard || phone.keyboard;
            let keys_top = if bar {
                (height - insets.bottom - Touch::KEY_BAR).max(bar_bottom)
            } else {
                (height - insets.bottom).max(bar_bottom)
            };
            let terminal =
                Rect::new(insets.left, bar_bottom, inner.width, (keys_top - bar_bottom).max(0.0));
            push(&mut frame, Kind::Terminal, terminal);
            if bar {
                let keys = Rect::new(0.0, keys_top, width, (height - keys_top).max(0.0));
                push(&mut frame, Kind::KeyBar, keys);
            }
        }
    }
    frame
}

/// The bar's keys, laid out ([`bar_keys`]).
#[derive(Clone, Debug, PartialEq)]
pub struct BarKeys {
    /// Where the row is seen: the bar inside the safe area, less the
    /// keyboard's key. The row scrolls in it when it is longer.
    pub strip: Rect,
    /// Every key but the keyboard's, from the strip's leading edge; past
    /// its end when they do not all fit.
    pub keys: Vec<(BarKey, Rect)>,
    /// The keyboard's own key, pinned at the trailing end.
    pub keyboard: Rect,
}

impl BarKeys {
    /// How long the row is: what the strip scrolls over.
    pub fn row_width(&self) -> f32 {
        self.keys.last().map_or(0.0, |(_, rect)| rect.x + rect.width - self.strip.x)
    }
}

/// The keys of the bar at `bar`: the row shares the width inside the safe
/// area, each key at least [`Touch::KEY_MIN`] wide — on a narrow phone the
/// row runs on and scrolls — and the keyboard's key stays put at the end.
/// The bar's keys in the order a person saved, by [`BarKey::name`]: each
/// once, the keyboard's key never among them (it stays at the end), and a
/// key the saved order does not name — one added since — after the rest.
pub fn bar_order(saved: &[String]) -> Vec<BarKey> {
    let mut order: Vec<BarKey> = Vec::new();
    let named = saved.iter().filter_map(|name| BarKey::named(name));
    for key in named.chain(BarKey::ROW) {
        if key != BarKey::Keyboard && !order.contains(&key) {
            order.push(key);
        }
    }
    order
}

/// `order` with `key` a place earlier, or later.
pub fn bar_moved(order: &[BarKey], key: BarKey, earlier: bool) -> Vec<BarKey> {
    let mut order = order.to_vec();
    let Some(at) = order.iter().position(|other| *other == key) else { return order };
    let to = if earlier { at.checked_sub(1) } else { Some(at + 1).filter(|to| *to < order.len()) };
    if let Some(to) = to {
        order.swap(at, to);
    }
    order
}

pub fn bar_keys(bar: Rect, insets: Insets, order: &[BarKey]) -> BarKeys {
    let gap = Touch::KEY_GAP;
    let left = insets.left + Touch::KEY_INSET;
    let usable = (bar.width - insets.left - insets.right - Touch::KEY_INSET * 2.0).max(0.0);
    let top = bar.y + 8.0;
    let height = Touch::TARGET;
    let count = (order.len() + 1) as f32;
    let fair = ((usable - gap * (count - 1.0)) / count).max(0.0);
    let width = fair.max(((usable - gap * 8.0) / 9.0).clamp(Touch::KEY_MIN, Touch::TARGET));
    let keyboard = Rect::new(left + usable - width, top, width, height);
    let strip = Rect::new(left, bar.y, (usable - width - gap).max(0.0), Touch::KEY_BAR);
    let keys = order
        .iter()
        .filter(|key| **key != BarKey::Keyboard)
        .enumerate()
        .map(|(index, key)| {
            let x = left + (width + gap) * index as f32;
            (*key, Rect::new(x, top, width, height))
        })
        .collect();
    BarKeys { strip, keys, keyboard }
}

fn push(frame: &mut Frame, kind: Kind, rect: Rect) {
    if rect.width > 0.0 && rect.height > 0.0 {
        frame.regions.push(Region { kind, rect });
    }
}

/// The frame a phone `workspace` has on `screen`: while the stack moves,
/// both of its pages are laid out. A desk has one page, its own.
pub fn page(workspace: &crate::frame::Workspace, screen: Screen) -> Frame {
    let crate::frame::Form::Phone(phone) = workspace.form else {
        return crate::frame::layout(workspace, &[]);
    };
    let on = crate::frame::Workspace {
        form: crate::frame::Form::Phone(Phone { screen, ..phone }),
        ..workspace.clone()
    };
    crate::frame::layout(&on, &[])
}

/// Where a navigation stack stands between its two pages: 0 is the host
/// list, 1 the terminal pushed over it, and a push or a pop — or a finger
/// on the edge — is every value between. The terminal page comes in from
/// the trailing edge over the list, which moves a third of its own width
/// toward the leading edge and darkens a little, as UIKit's stack does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Depth(pub f32);

impl Depth {
    /// How far the list under the terminal moves, as a share of the width.
    pub const PARALLAX: f32 = 0.3;
    /// How dark the list is with the terminal all the way over it.
    pub const DIM: f32 = 0.1;

    /// The resting depth of `screen`.
    pub fn of(screen: Screen) -> Self {
        Self(match screen {
            Screen::Hosts => 0.0,
            Screen::Terminal => 1.0,
        })
    }

    /// Clamped to the stack: a finger past either end goes no further.
    pub fn value(self) -> f32 {
        if self.0.is_finite() { self.0.clamp(0.0, 1.0) } else { 0.0 }
    }

    /// Whether both pages are on the screen.
    pub fn moving(self) -> bool {
        let value = self.value();
        value > 0.0 && value < 1.0
    }

    /// The terminal page's leading edge, across a screen `width` wide.
    pub fn top(self, width: f32) -> f32 {
        (1.0 - self.value()) * width
    }

    /// The host list's leading edge, under the terminal page.
    pub fn under(self, width: f32) -> f32 {
        -Self::PARALLAX * width * self.value()
    }

    /// How dark the host list is.
    pub fn dim(self) -> f32 {
        Self::DIM * self.value()
    }

    /// `from` toward `to`, `t` of the way along a stack's curve: quick to
    /// start, settling slowly, never overshooting.
    pub fn between(from: Self, to: Self, t: f32) -> Self {
        let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 1.0 };
        let eased = 1.0 - (1.0 - t).powi(4);
        Self(from.value() + (to.value() - from.value()) * eased)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An iPhone in portrait: the status bar and the home indicator.
    fn portrait(screen: Screen) -> Frame {
        let insets = Insets { top: 62.0, bottom: 34.0, ..Insets::default() };
        layout(402.0, 874.0, &Phone { screen, insets, ..Phone::default() }, false)
    }

    #[test]
    fn the_host_list_is_under_its_bar_with_settings_and_add() {
        let frame = portrait(Screen::Hosts);
        let bar = frame.region(Kind::NavBar).unwrap();
        assert_eq!((bar.y, bar.height), (0.0, 62.0 + Touch::NAV_BAR));
        let list = frame.region(Kind::HostList).unwrap();
        assert_eq!(list.y, bar.height);
        assert_eq!(frame.region(Kind::Terminal), None);
        assert_eq!(frame.hit_test(20.0, 80.0), Some(Hit::Settings));
        assert_eq!(frame.hit_test(354.0, 792.0), Some(Hit::AddHost));
        // The status bar is the system's: nothing there is a control.
        assert_eq!(frame.hit_test(20.0, 30.0), None);
    }

    #[test]
    fn a_terminal_fills_the_screen_between_its_bar_and_the_keys() {
        let frame = portrait(Screen::Terminal);
        let bar = frame.region(Kind::NavBar).unwrap();
        let terminal = frame.region(Kind::Terminal).unwrap();
        let keys = frame.region(Kind::KeyBar).unwrap();
        assert_eq!(terminal.y, bar.height);
        assert_eq!(terminal.y + terminal.height, keys.y);
        assert_eq!(terminal.width, 402.0);
        // The key bar sits on the home indicator and is filled under it.
        assert_eq!(keys.y, 874.0 - 34.0 - Touch::KEY_BAR);
        assert_eq!(keys.y + keys.height, 874.0);
        assert_eq!(frame.hit_test(20.0, 80.0), Some(Hit::Back));
        assert_eq!(frame.hit_test(201.0, 80.0), Some(Hit::Title));
        assert_eq!(frame.hit_test(380.0, 80.0), Some(Hit::Commands));
    }

    #[test]
    fn the_keyboard_pushes_the_keys_up_and_the_terminal_gives_way() {
        let insets = Insets { top: 62.0, bottom: 336.0, ..Insets::default() };
        let phone = Phone { screen: Screen::Terminal, insets, keyboard: true, ..Phone::default() };
        let frame = layout(402.0, 874.0, &phone, false);
        let keys = frame.region(Kind::KeyBar).unwrap();
        // Upright, the bar stays with the keyboard up.
        assert!(frame.region(Kind::NavBar).is_some());
        assert_eq!(keys.y, 874.0 - 336.0 - Touch::KEY_BAR);
        let terminal = frame.region(Kind::Terminal).unwrap();
        assert_eq!(terminal.y + terminal.height, keys.y);
    }

    #[test]
    fn a_phone_on_its_side_keeps_the_terminal_out_of_the_sensor_housing() {
        let insets = Insets { top: 0.0, left: 62.0, right: 62.0, bottom: 21.0 };
        let frame = layout(
            874.0,
            402.0,
            &Phone { screen: Screen::Terminal, insets, ..Phone::default() },
            false,
        );
        let terminal = frame.region(Kind::Terminal).unwrap();
        assert_eq!((terminal.x, terminal.width), (62.0, 874.0 - 124.0));
        assert_eq!(frame.hit_test(70.0, 20.0), None);
        assert_eq!(
            frame.hit_test(62.0 + Touch::NAV_MARGIN + Touch::TARGET / 2.0, 20.0),
            Some(Hit::Back)
        );
    }

    #[test]
    fn on_its_side_with_the_keyboard_up_the_bar_gives_way_to_the_terminal() {
        let insets = Insets { top: 0.0, left: 62.0, right: 62.0, bottom: 200.0 };
        let phone = Phone { screen: Screen::Terminal, insets, keyboard: true, ..Phone::default() };
        let frame = layout(874.0, 402.0, &phone, false);
        assert_eq!(frame.region(Kind::NavBar), None);
        assert_eq!(frame.region(Kind::Terminal).unwrap().y, 0.0);
        assert!(frame.region(Kind::KeyBar).is_some());
    }

    #[test]
    fn a_connected_keyboard_leaves_the_bar_out_until_the_software_one_is_up() {
        let insets = Insets { top: 62.0, bottom: 34.0, ..Insets::default() };
        let phone = Phone { screen: Screen::Terminal, insets, ..Phone::default() };
        let attached = Phone { hardware_keyboard: true, ..phone };
        let frame = layout(402.0, 874.0, &attached, false);
        assert_eq!(frame.region(Kind::KeyBar), None);
        let terminal = frame.region(Kind::Terminal).unwrap();
        assert_eq!(terminal.y + terminal.height, 874.0 - insets.bottom);
        let typing = Phone { keyboard: true, ..attached };
        assert!(layout(402.0, 874.0, &typing, false).region(Kind::KeyBar).is_some());
        assert!(layout(402.0, 874.0, &phone, false).region(Kind::KeyBar).is_some());
    }

    #[test]
    fn a_plugin_takes_the_screen_under_its_own_bar() {
        let insets = Insets { top: 62.0, bottom: 34.0, ..Insets::default() };
        let phone = Phone { screen: Screen::Terminal, insets, keyboard: true, ..Phone::default() };
        let frame = layout(402.0, 874.0, &phone, true);
        let plugin = frame.region(Kind::Plugin).unwrap();
        assert_eq!(plugin.y, frame.region(Kind::NavBar).unwrap().height);
        assert_eq!(frame.region(Kind::Terminal), None);
        assert_eq!(frame.region(Kind::KeyBar), None);
        assert_eq!(frame.hit_test(380.0, 80.0), Some(Hit::ClosePlugin));
    }

    #[test]
    fn sync_stays_in_the_bar_while_add_moves_above_the_home_indicator() {
        let frame = portrait(Screen::Hosts);
        assert_eq!(frame.hit_test(354.0, 792.0), Some(Hit::AddHost));
        assert_eq!(frame.hit_test(380.0, 80.0), Some(Hit::Sync));
    }

    #[test]
    fn every_key_is_on_the_row_in_order_and_inside_the_safe_area() {
        let insets = Insets { left: 62.0, right: 62.0, ..Insets::default() };
        let bar = Rect::new(0.0, 300.0, 874.0, Touch::KEY_BAR);
        let laid = bar_keys(bar, insets, &bar_order(&[]));
        let mut order: Vec<BarKey> = laid.keys.iter().map(|(key, _)| *key).collect();
        order.push(BarKey::Keyboard);
        assert_eq!(order, BarKey::ROW);
        let first = laid.keys.first().unwrap().1;
        let last = laid.keys.last().unwrap().1;
        assert!(first.x >= 62.0);
        // On its side the whole row fits beside the keyboard's key.
        assert!(last.x + last.width <= laid.keyboard.x);
        assert!(laid.keyboard.x + laid.keyboard.width <= 874.0 - 62.0 + 0.01);
        assert!(laid.keys.windows(2).all(|pair| pair[0].1.x + pair[0].1.width <= pair[1].1.x));
    }

    #[test]
    fn a_narrow_phone_scrolls_the_row_and_keeps_the_keyboard_key() {
        let bar = Rect::new(0.0, 600.0, 390.0, Touch::KEY_BAR);
        let laid = bar_keys(bar, Insets::default(), &bar_order(&[]));
        assert!(laid.keys.iter().all(|(_, rect)| rect.width >= Touch::KEY_MIN));
        assert!(laid.row_width() > laid.strip.width, "the row runs on");
        assert!(laid.strip.x + laid.strip.width <= laid.keyboard.x);
        assert!(laid.keyboard.x + laid.keyboard.width <= 390.0);
    }

    #[test]
    fn the_menu_ends_with_close_alone() {
        assert_eq!(COMMANDS.last(), Some(&[DESTRUCTIVE].as_slice()));
        assert!(BarKey::ROW.iter().filter(|key| key.latches()).count() == 2);
    }

    #[test]
    fn a_push_brings_the_terminal_over_a_list_that_moves_aside() {
        let width = 400.0;
        let hosts = Depth::of(Screen::Hosts);
        let terminal = Depth::of(Screen::Terminal);
        assert_eq!((hosts.top(width), hosts.under(width), hosts.dim()), (400.0, 0.0, 0.0));
        assert_eq!(terminal.top(width), 0.0);
        assert!((terminal.under(width) + 120.0).abs() < 1e-3);
        assert!(!hosts.moving() && !terminal.moving());
        let half = Depth::between(hosts, terminal, 0.5);
        assert!(half.moving());
        // Most of the way there by half the time: a stack settles, it does not ramp.
        assert!(half.value() > 0.9, "{half:?}");
        assert_eq!(Depth::between(terminal, hosts, 1.0), hosts);
        assert_eq!(Depth::between(hosts, terminal, f32::NAN), terminal);
        assert_eq!(Depth(1.7).value(), 1.0);
        assert_eq!(Depth(f32::NAN).value(), 0.0);
    }

    #[test]
    fn a_drag_from_an_arrow_sends_an_arrow_per_step_and_carries_the_rest() {
        let (keys, next) = arrow_steps((0.0, 0.0), (ARROW_TRAVEL * 2.5, -ARROW_TRAVEL));
        assert_eq!(keys, [BarKey::Right, BarKey::Right, BarKey::Up]);
        assert_eq!(next, (ARROW_TRAVEL * 2.0, -ARROW_TRAVEL));
        assert!(arrow_steps((0.0, 0.0), (ARROW_TRAVEL * 0.9, 0.0)).0.is_empty());
        assert_eq!(arrow_steps((10.0, 0.0), (10.0 - ARROW_TRAVEL, 0.0)).0, [BarKey::Left]);
        assert!(BarKey::Up.is_arrow() && !BarKey::Tab.is_arrow());
    }

    #[test]
    fn the_bar_is_in_the_saved_order_with_new_keys_after() {
        assert_eq!(bar_order(&[]), BarKey::ROW[..13]);
        let saved = ["up", "escape", "nonsense", "up", "keyboard"].map(String::from);
        let order = bar_order(&saved);
        assert_eq!(order[..2], [BarKey::Up, BarKey::Escape]);
        assert_eq!(order.len(), 13);
        assert!(!order.contains(&BarKey::Keyboard));
        let moved = bar_moved(&order, BarKey::Escape, true);
        assert_eq!(moved[..2], [BarKey::Escape, BarKey::Up]);
        assert_eq!(bar_moved(&moved, BarKey::Escape, true), moved, "already first");
        let names: Vec<String> = moved.iter().map(|key| key.name().to_owned()).collect();
        assert_eq!(bar_order(&names), moved);
    }
}
