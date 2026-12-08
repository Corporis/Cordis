//! The chrome's marks, named. Pure data: the
//! bundled SVGs are bytes, and drawing is `icons`.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Audio,
    Video,
    Archive,
    Table,
    Document,
    Code,
    Photo,

    Terminal,
    Bell,
    Close,
    Plus,
    ChevronDown,
    Settings,
    /// The status bar's mark for a shell that ended.
    Ended,
    /// Needs authentication.
    Key,
    /// A down terminal's way back.
    Reconnect,
    /// An SSH session that has disconnected.
    Disconnected,
    /// The current host in the picker.
    Check,
    /// Connecting. No SF Symbol: drawn from the bundle and turned.
    Spinner,
    /// Settings ▸ General's badge.
    General,
    Appearance,
    History,
    KeyBindings,
    Security,
    Identities,
    Extensions,
    /// A host that cannot be reached as it is.
    Warning,
    /// A row that opens a page.
    ChevronRight,
    /// Back to the page under this one.
    ChevronLeft,
    /// Password authentication.
    Lock,
    /// Key authentication.
    KeyOutline,
    /// Import SSH Configuration.
    Import,
    /// The host picker's Manage Hosts.
    List,
    /// Ports' mark.
    Network,
    /// Open in the browser.
    Safari,
    /// Forward a port.
    ArrowRight,
    /// Settings ▸ Files' badge.
    Files,
    Home,
    Eye,
    EyeOff,
    SplitPanes,
    /// Clear what can be fetched again.
    Trash,
    /// Open in Finder.
    OpenOutside,
    /// A pop-up button's mark: it opens a menu of choices.
    ChevronUpDown,
    /// Copy to the clipboard.
    Copy,
    /// A stepper's step down.
    Minus,
    /// Earlier in a list.
    ChevronUp,
    /// Find in the terminal.
    Search,
    /// To the other side.
    ArrowLeftRight,
    /// What is typed goes to every terminal in the tab.
    Broadcast,
    Menu,
}

impl Icon {
    pub const ALL: [Self; 51] = [
        Self::Audio,
        Self::Video,
        Self::Archive,
        Self::Table,
        Self::Document,
        Self::Code,
        Self::Photo,
        Self::Terminal,
        Self::Bell,
        Self::Close,
        Self::Plus,
        Self::ChevronDown,
        Self::Settings,
        Self::Ended,
        Self::Key,
        Self::Reconnect,
        Self::Disconnected,
        Self::Check,
        Self::Spinner,
        Self::General,
        Self::Appearance,
        Self::History,
        Self::KeyBindings,
        Self::Security,
        Self::Identities,
        Self::Extensions,
        Self::Warning,
        Self::ChevronRight,
        Self::ChevronLeft,
        Self::Lock,
        Self::KeyOutline,
        Self::Import,
        Self::List,
        Self::Network,
        Self::Safari,
        Self::ArrowRight,
        Self::Files,
        Self::Home,
        Self::Eye,
        Self::EyeOff,
        Self::SplitPanes,
        Self::Trash,
        Self::OpenOutside,
        Self::ChevronUpDown,
        Self::Copy,
        Self::Minus,
        Self::ChevronUp,
        Self::Search,
        Self::ArrowLeftRight,
        Self::Broadcast,
        Self::Menu,
    ];

    /// The mark a symbol name stands for, when one is bundled: how a host
    /// without SF Symbols draws a name a plugin gave.
    pub fn named(name: &str) -> Option<Self> {
        if name == "folder" {
            return Some(Self::Files);
        }
        Self::ALL.into_iter().find(|icon| !name.is_empty() && icon.system_name() == name)
    }

    /// The SF Symbol a Mac draws for this mark.
    pub fn system_name(self) -> &'static str {
        match self {
            Self::Audio => "music.note",
            Self::Video => "film",
            Self::Archive => "archivebox",
            Self::Table => "tablecells",
            Self::Document => "doc",
            Self::Code => "chevron.left.forwardslash.chevron.right",
            Self::Photo => "photo",
            Self::Terminal => "terminal",
            Self::Bell => "bell",
            Self::Close => "xmark",
            Self::Plus => "plus",
            Self::ChevronDown => "chevron.down",
            Self::Settings => "gearshape",
            Self::Ended => "stop.circle",
            Self::Key => "key.fill",
            Self::Reconnect => "arrow.clockwise",
            Self::Disconnected => "bolt.slash.fill",
            Self::Check => "checkmark",
            Self::Spinner => "",
            Self::General => "gearshape.fill",
            Self::Appearance => "paintpalette.fill",
            Self::History => "clock.arrow.circlepath",
            Self::KeyBindings => "keyboard.fill",
            Self::Security => "lock.shield.fill",
            Self::Identities => "person.badge.key.fill",
            Self::Extensions => "puzzlepiece.extension.fill",
            Self::Warning => "exclamationmark.triangle",
            Self::ChevronRight => "chevron.right",
            Self::ChevronLeft => "chevron.left",
            Self::Lock => "lock",
            Self::KeyOutline => "key",
            Self::Import => "square.and.arrow.down",
            Self::List => "list.bullet",
            Self::Network => "network",
            Self::Safari => "safari",
            Self::ArrowRight => "arrow.right",
            Self::Files => "folder.fill",
            Self::Home => "house",
            Self::Eye => "eye",
            Self::EyeOff => "eye.slash",
            Self::SplitPanes => "rectangle.3.offgrid",
            Self::Trash => "trash",
            Self::OpenOutside => "arrow.up.right.square",
            Self::ChevronUpDown => "chevron.up.chevron.down",
            Self::Copy => "doc.on.doc",
            Self::Minus => "minus",
            Self::ChevronUp => "chevron.up",
            Self::Search => "magnifyingglass",
            Self::ArrowLeftRight => "arrow.left.arrow.right",
            Self::Broadcast => "dot.radiowaves.left.and.right",
            Self::Menu => "line.3.horizontal",
        }
    }

    pub fn path(self) -> &'static str {
        match self {
            Self::Audio => "icons/audio.svg",
            Self::Video => "icons/video.svg",
            Self::Archive => "icons/archive.svg",
            Self::Table => "icons/table.svg",
            Self::Document => "icons/document.svg",
            Self::Code => "icons/code.svg",
            Self::Photo => "icons/photo.svg",
            Self::Terminal => "icons/terminal.svg",
            Self::Bell => "icons/bell.svg",
            Self::Close => "icons/close.svg",
            Self::Plus => "icons/plus.svg",
            Self::ChevronDown => "icons/chevron-down.svg",
            Self::Settings => "icons/settings.svg",
            Self::Ended => "icons/ended.svg",
            Self::Key => "icons/key.svg",
            Self::Reconnect => "icons/reconnect.svg",
            Self::Disconnected => "icons/disconnected.svg",
            Self::Check => "icons/check.svg",
            Self::Spinner => "icons/spinner.svg",
            Self::General => "icons/general.svg",
            Self::Appearance => "icons/appearance.svg",
            Self::History => "icons/history.svg",
            Self::KeyBindings => "icons/keyboard.svg",
            Self::Security => "icons/security.svg",
            Self::Identities => "icons/identities.svg",
            Self::Extensions => "icons/extensions.svg",
            Self::Warning => "icons/warning.svg",
            Self::ChevronRight => "icons/chevron-right.svg",
            Self::ChevronLeft => "icons/chevron-left.svg",
            Self::Lock => "icons/lock.svg",
            Self::KeyOutline => "icons/key-outline.svg",
            Self::Import => "icons/import.svg",
            Self::List => "icons/list.svg",
            Self::Network => "icons/network.svg",
            Self::Safari => "icons/safari.svg",
            Self::ArrowRight => "icons/arrow-right.svg",
            Self::Files => "icons/folder.svg",
            Self::Home => "icons/home.svg",
            Self::Eye => "icons/eye.svg",
            Self::EyeOff => "icons/eye-off.svg",
            Self::SplitPanes => "icons/split-panes.svg",
            Self::Trash => "icons/trash.svg",
            Self::OpenOutside => "icons/open-outside.svg",
            Self::ChevronUpDown => "icons/chevron-up-down.svg",
            Self::Copy => "icons/copy.svg",
            Self::Minus => "icons/minus.svg",
            Self::ChevronUp => "icons/chevron-up.svg",
            Self::Search => "icons/search.svg",
            Self::ArrowLeftRight => "icons/arrow-left-right.svg",
            Self::Broadcast => "icons/broadcast.svg",
            Self::Menu => "icons/menu.svg",
        }
    }

    /// The bundled SVG.
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Self::Audio => include_bytes!("../icons/audio.svg"),
            Self::Video => include_bytes!("../icons/video.svg"),
            Self::Archive => include_bytes!("../icons/archive.svg"),
            Self::Table => include_bytes!("../icons/table.svg"),
            Self::Document => include_bytes!("../icons/document.svg"),
            Self::Code => include_bytes!("../icons/code.svg"),
            Self::Photo => include_bytes!("../icons/photo.svg"),
            Self::Terminal => include_bytes!("../icons/terminal.svg"),
            Self::Bell => include_bytes!("../icons/bell.svg"),
            Self::Close => include_bytes!("../icons/close.svg"),
            Self::Plus => include_bytes!("../icons/plus.svg"),
            Self::ChevronDown => include_bytes!("../icons/chevron-down.svg"),
            Self::Settings => include_bytes!("../icons/settings.svg"),
            Self::Ended => include_bytes!("../icons/ended.svg"),
            Self::Key => include_bytes!("../icons/key.svg"),
            Self::Reconnect => include_bytes!("../icons/reconnect.svg"),
            Self::Disconnected => include_bytes!("../icons/disconnected.svg"),
            Self::Check => include_bytes!("../icons/check.svg"),
            Self::Spinner => include_bytes!("../icons/spinner.svg"),
            Self::General => include_bytes!("../icons/general.svg"),
            Self::Appearance => include_bytes!("../icons/appearance.svg"),
            Self::History => include_bytes!("../icons/history.svg"),
            Self::KeyBindings => include_bytes!("../icons/keyboard.svg"),
            Self::Security => include_bytes!("../icons/security.svg"),
            Self::Identities => include_bytes!("../icons/identities.svg"),
            Self::Extensions => include_bytes!("../icons/extensions.svg"),
            Self::Warning => include_bytes!("../icons/warning.svg"),
            Self::ChevronRight => include_bytes!("../icons/chevron-right.svg"),
            Self::ChevronLeft => include_bytes!("../icons/chevron-left.svg"),
            Self::Lock => include_bytes!("../icons/lock.svg"),
            Self::KeyOutline => include_bytes!("../icons/key-outline.svg"),
            Self::Import => include_bytes!("../icons/import.svg"),
            Self::List => include_bytes!("../icons/list.svg"),
            Self::Network => include_bytes!("../icons/network.svg"),
            Self::Safari => include_bytes!("../icons/safari.svg"),
            Self::ArrowRight => include_bytes!("../icons/arrow-right.svg"),
            Self::Files => include_bytes!("../icons/folder.svg"),
            Self::Home => include_bytes!("../icons/home.svg"),
            Self::Eye => include_bytes!("../icons/eye.svg"),
            Self::EyeOff => include_bytes!("../icons/eye-off.svg"),
            Self::SplitPanes => include_bytes!("../icons/split-panes.svg"),
            Self::Trash => include_bytes!("../icons/trash.svg"),
            Self::OpenOutside => include_bytes!("../icons/open-outside.svg"),
            Self::ChevronUpDown => include_bytes!("../icons/chevron-up-down.svg"),
            Self::Copy => include_bytes!("../icons/copy.svg"),
            Self::Minus => include_bytes!("../icons/minus.svg"),
            Self::ChevronUp => include_bytes!("../icons/chevron-up.svg"),
            Self::Search => include_bytes!("../icons/search.svg"),
            Self::ArrowLeftRight => include_bytes!("../icons/arrow-left-right.svg"),
            Self::Broadcast => include_bytes!("../icons/broadcast.svg"),
            Self::Menu => include_bytes!("../icons/menu.svg"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_symbol_name_finds_its_bundled_mark() {
        assert_eq!(Icon::named("network"), Some(Icon::Network));
        assert_eq!(Icon::named("xmark"), Some(Icon::Close));
        assert_eq!(Icon::named("folder.fill"), Some(Icon::Files));
        assert_eq!(Icon::named("trash"), Some(Icon::Trash));
        assert_eq!(Icon::named("no.such.symbol"), None);
        assert_eq!(Icon::named(""), None);
        for icon in Icon::ALL {
            assert!(std::str::from_utf8(icon.bytes()).unwrap().starts_with("<svg"), "{icon:?}");
        }
    }
}
