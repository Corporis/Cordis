//! A Settings form as data: the sections, the page, its groups and rows.
//!
//! No toolkit type: the host builds these, a plugin builds its own rows
//! with them, and `settings` draws them behind the `gpui` feature.

use crate::icon::Icon;

/// One section in the sidebar.
#[derive(Clone, Debug, PartialEq)]
pub struct SectionRow {
    pub title: String,
    pub icon: Icon,
    /// The badge's colour.
    pub tint: u32,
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
    /// `LabeledContent`: a name and what it is.
    Value { label: String, value: String },
    /// A `LabeledContent` that is a button: the editor's Key. A click is a
    /// [`SettingsEvent::Link`].
    Press { id: String, label: String, value: String },
    /// A value with icon-only actions after it (`SettingsAction`), each named on hover.
    Actions { label: String, value: String, actions: Vec<RowAction> },
    /// A name over a detail in a monospaced caption that wraps rather than
    /// truncates — a fingerprint is checked character by character — with
    /// icon-only actions after both.
    Detail { title: String, detail: String, actions: Vec<RowAction> },
    /// A push button.
    Button { id: String, title: String, destructive: bool },
    /// A labelled text field.
    Field { id: String, label: String, value: String, placeholder: String, secure: bool },
    /// Icon-only choices with a hairline under the chosen one.
    Choice { id: String, options: Vec<(Icon, String)>, selected: usize },
    /// A labelled pop-up: the host shows the menu.
    Picker { id: String, label: String, value: String },
    /// Text standing alone: a problem.
    Note { text: String, tone: Tone },
    /// A switch (`Toggle`, `.switch`), a symbol before its label when one
    /// is named. A flip is a [`SettingsEvent::Toggled`].
    Toggle { id: String, label: String, symbol: Option<String>, on: bool, help: Option<String> },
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
    Link(String),
    Action(String),
    Button(String),
    /// A field's text after an edit.
    Changed(String, String),
    Chose(String, usize),
    /// A switch flipped, and where it is now.
    Toggled(String, bool),
    Picker(String),
    /// Return in a field: the default button.
    Submit,
    /// Escape in a field.
    Cancel,
}
