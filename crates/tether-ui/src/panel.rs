//! A plugin's panel as data: what a plugin hands the host for the
//! inspector, and the host draws (`PanelView`).
//!
//! The vocabulary is the one the Mac's plugin panels are made of: a bar of
//! controls over a list of rows, and a quiet mark when the list is empty.
//! Symbols are SF Symbol names; a host without them draws the bundled mark
//! for the names it has ([`crate::Icon::named`]) and leaves the rest out.

use crate::form::Tone;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Panel {
    /// Trailing controls over the list: refresh, a problem's mark.
    pub toolbar: Vec<Item>,
    /// The list, leading to trailing in each row.
    pub rows: Vec<Vec<Item>>,
    /// What an empty list shows (`QuietMark`).
    pub empty: Option<Empty>,
}

/// An empty list's mark: a large symbol, named on hover.
#[derive(Clone, Debug, PartialEq)]
pub struct Empty {
    pub title: String,
    pub symbol: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextStyle {
    /// `UIStyle.detail`.
    #[default]
    Body,
    /// `UIStyle.detail`, monospaced: a port, a path.
    Mono,
    /// `UIStyle.detail` in `Theme.subtle`.
    Subtle,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// Text; with `press`, a plain button that reports it.
    Text { text: String, style: TextStyle, press: Option<String>, help: Option<String> },
    /// A single-line editor, focused with the initial value selected.
    Edit { id: String, initial: String },
    /// A mark that is not a control: a problem, named on hover.
    Symbol { name: String, tone: Tone, help: Option<String> },
    /// A round mark in a colour of the plugin's own (`0xRRGGBB`): a state
    /// the plugin names, as the status meter's segments do. Named on hover.
    Dot { color: u32, help: Option<String> },
    /// An icon-only button, named on hover.
    Button { id: String, symbol: String, help: String, enabled: bool },
    /// Work in progress where a control would be (`ProgressView`, mini).
    Busy,
    /// Pushes what follows to the trailing edge.
    Spacer,
    /// A section's name, leading its row: what follows it in the list
    /// belongs to it (`header`). A header row is not pressed.
    Header(String),
    /// A hairline across the list between two sections, alone in its row.
    Divider,
    /// One level in, leading a row: an outline's child under the row it
    /// belongs to. As wide as a button.
    Indent,
}

impl Item {
    pub fn text(text: impl Into<String>, style: TextStyle) -> Self {
        Self::Text { text: text.into(), style, press: None, help: None }
    }

    pub fn button(
        id: impl Into<String>,
        symbol: impl Into<String>,
        help: impl Into<String>,
    ) -> Self {
        Self::Button { id: id.into(), symbol: symbol.into(), help: help.into(), enabled: true }
    }
}

/// What a click on a panel reports: the id the item carried.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelEvent {
    Press(String),
    /// Return or blur commits a value. Escape cancels.
    Edited {
        id: String,
        value: Option<String>,
    },
    /// A secondary click on a row, by the id its pressable text carried:
    /// the plugin may show that row's menu.
    Menu(String),
}
