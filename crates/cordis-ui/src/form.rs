//! A Settings form as data: the sections, the page, its groups and rows.
//!
//! No toolkit type: the host builds these, a plugin builds its own rows
//! with them, and `settings` draws them.

use crate::icon::Icon;

/// One section in the sidebar.
#[derive(Clone, Debug, PartialEq)]
pub struct SectionRow {
    pub title: String,
    pub icon: Icon,
    /// The badge's colour.
    pub tint: u32,
    /// A section this device has nothing to put in — a phone's General
    /// (no shell here) and Key Bindings (no keyboard) — is not listed.
    pub hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Secondary,
    /// What is in order: a host that connects.
    Success,
    Warning,
    Danger,
}

/// One row of a group.
///
/// The view lays a group out by kind: its rows sit in a rounded card;
/// [`Row::Note`]s are the group's footer, set small under the card; and the
/// [`Row::Button`]s that end a group stand in a row of their own under the
/// card, at its trailing edge, as a Mac form's buttons do.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// Opens a page (`NavigationLink`): a title, a mark after it, a chevron.
    Link {
        id: String,
        title: String,
        icon: Option<Icon>,
        mark: Option<(Icon, Tone)>,
        help: Option<String>,
    },
    /// `LabeledContent`: a name and what it is, read only.
    Value { label: String, value: String },
    /// A name and a pop-up-style button showing what is chosen: the
    /// editor's Key. A click is a [`SettingsEvent::Link`].
    Press { id: String, label: String, value: String },
    /// A value with icon-only actions after it (`SettingsAction`), each named on hover.
    Actions { label: String, value: String, actions: Vec<RowAction> },
    /// A name and a value with one push button at the row's end — the
    /// action that changes or acts on that value. A click is a
    /// [`SettingsEvent::Button`].
    Command { label: String, value: String, id: String, title: String, destructive: bool },
    /// A name over a detail in a monospaced caption that wraps rather than
    /// truncates — a fingerprint is checked character by character — with
    /// icon-only actions after both.
    Detail { title: String, detail: String, actions: Vec<RowAction> },
    /// A push button. At a group's end it stands under the card.
    Button { id: String, title: String, destructive: bool },
    /// A labelled text field, drawn as a field.
    Field { id: String, label: String, value: String, placeholder: String, secure: bool },
    /// A field across the whole row, for finding things in the page under it.
    Search { id: String, value: String, placeholder: String },
    /// A labelled segmented control: one of a few choices, each named.
    Choice { id: String, label: String, options: Vec<(Icon, String)>, selected: usize },
    /// A labelled pop-up: the host shows the menu.
    Picker { id: String, label: String, value: String },
    /// A labelled number with a step down and a step up
    /// ([`SettingsEvent::Step`]): a size, a padding, an opacity.
    Stepper { id: String, label: String, value: String },
    /// A percentage within inclusive bounds.
    Percentage { id: String, label: String, value: u8, min: u8, max: u8 },
    /// Text that explains or warns: the group's footer, under its card.
    Note { text: String, tone: Tone },
    /// A switch (`Toggle`, `.switch`), a symbol before its label when one
    /// is named. A flip is a [`SettingsEvent::Toggled`].
    Toggle { id: String, label: String, symbol: Option<String>, on: bool, help: Option<String> },
    /// A command and its two shortcuts, each a well that records the next
    /// chord when clicked ([`SettingsEvent::Action`] with the slot's id),
    /// and a reset when the command was changed from its default.
    Shortcut { title: String, slots: [Slot; 2], reset: Option<String> },
}

/// One of a command's shortcut wells.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Slot {
    /// The action a click sends.
    pub id: String,
    /// The chord as the platform writes it (`⇧⌘T`); empty when unset.
    pub chord: String,
    /// Waiting for the next chord.
    pub listening: bool,
    /// Another command has the same chord, so it reaches only one.
    pub conflict: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RowAction {
    pub id: String,
    pub icon: Icon,
    pub help: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Group {
    pub header: Option<String>,
    pub rows: Vec<Row>,
}

/// A button under the form: Cancel, Save.
#[derive(Clone, Debug, PartialEq)]
pub struct Footer {
    pub id: String,
    pub title: String,
    /// Return's, and drawn in the accent.
    pub default: bool,
    pub enabled: bool,
}

/// What the detail column shows.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Page {
    /// Identifies the page: its fields are kept while it stays the same.
    pub key: String,
    pub title: String,
    pub subtitle: String,
    /// Pushed over the list: a back button, and the title under the toolbar.
    pub back: bool,
    pub groups: Vec<Group>,
    pub buttons: Vec<Footer>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsEvent {
    Section(usize),
    Back,
    /// Settings is put away: a phone's Done, where no window has a close button.
    Close,
    Link(String),
    Action(String),
    Button(String),
    /// A field's text after an edit.
    Changed(String, String),
    Chose(String, usize),
    /// A switch flipped, and where it is now.
    Toggled(String, bool),
    Picker(String),
    /// A stepper's step: up when `true`.
    Step(String, bool),
    SetPercentage(String, u8),
    /// An unsaved drag value, or None when the drag was cancelled.
    PreviewPercentage(String, Option<u8>),
    /// Return in a field: the default button.
    Submit,
    /// Escape in a field.
    Cancel,
}
