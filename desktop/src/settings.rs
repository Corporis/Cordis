//! Where Settings is open: the Mac `AppSettings.Section` and `SettingsRoute`.
//!
//! Hosts are managed in one place, Settings ▸ Identities. Every way in —
//! the host picker's list and add buttons, Edit… on a host, Manage Hosts —
//! opens that window at that page and pushes what it asked for over the
//! host list. None of them is a window of its own.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    General,
    Appearance,
    History,
    KeyBindings,
    Security,
    Identities,
    /// Which proxy a tunnel goes through. Not a Mac section yet.
    Network,
    Extensions,
    /// Not a Mac section: there the same rows sit under Extensions ▸ Files.
    Files,
}

impl Section {
    pub const ALL: [Section; 9] = [
        Section::General,
        Section::Appearance,
        Section::History,
        Section::KeyBindings,
        Section::Security,
        Section::Identities,
        Section::Extensions,
        Section::Files,
        Section::Network,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Section::General => "General",
            Section::Appearance => "Appearance",
            Section::History => "Session History",
            Section::KeyBindings => "Key Bindings",
            Section::Security => "Security",
            Section::Identities => "Identities",
            Section::Network => "Network",
            Section::Extensions => "Extensions",
            Section::Files => "Files",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Section::General => "What opens when Tether launches",
            Section::Appearance => "Window, terminal, and drawing",
            Section::History => "Terminal content saved on this device",
            Section::KeyBindings => "Two shortcuts for every command",
            Section::Security => "Host keys and saved passwords",
            Section::Identities => "Hosts, keys, iCloud, and SSH configuration",
            Section::Network => "Tunnels: their proxy and Cloudflare account",
            Section::Extensions => "Accessories on a terminal tab",
            Section::Files => "Copies of remote files on this device",
        }
    }

    /// The SF Symbol on its badge.
    pub fn symbol(self) -> &'static str {
        match self {
            Section::General => "gearshape.fill",
            Section::Appearance => "paintpalette.fill",
            Section::History => "clock.arrow.circlepath",
            Section::KeyBindings => "keyboard.fill",
            Section::Security => "lock.shield.fill",
            Section::Identities => "person.badge.key.fill",
            Section::Network => "network",
            Section::Extensions => "puzzlepiece.extension.fill",
            Section::Files => "folder.fill",
        }
    }

    /// The badge's system colour, by name.
    pub fn tint(self) -> &'static str {
        match self {
            Section::General => "gray",
            Section::Appearance => "indigo",
            Section::History | Section::KeyBindings | Section::Files => "blue",
            Section::Security => "orange",
            Section::Identities | Section::Network => "teal",
            Section::Extensions => "purple",
        }
    }
}

/// What is pushed over the host list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    /// A host's identity and authentication.
    Host(String),
    /// Its address, account and secret.
    Edit(String),
    NewHost,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub section: Section,
    /// The pages over the host list, deepest last.
    pub pages: Vec<Page>,
}

impl Default for Route {
    fn default() -> Self {
        Self { section: Section::General, pages: Vec::new() }
    }
}

impl Route {
    /// Settings at the host list, with `page` over it (`SettingsRoute.show`).
    pub fn showing(page: Option<Page>) -> Self {
        Self { section: Section::Identities, pages: page.into_iter().collect() }
    }

    /// Back to whatever was under the page that finished.
    pub fn popped(&self) -> Self {
        let mut pages = self.pages.clone();
        pages.pop();
        Self { section: self.section, pages }
    }

    pub fn pushed(&self, page: Page) -> Self {
        let mut pages = self.pages.clone();
        pages.push(page);
        Self { section: self.section, pages }
    }

    /// Another section; only Identities keeps pages.
    pub fn choosing(&self, section: Section) -> Self {
        Self { section, pages: Vec::new() }
    }

    /// Closed, it opens next time on the list, not the page left open.
    pub fn closed(&self) -> Self {
        Self { section: self.section, pages: Vec::new() }
    }

    pub fn top(&self) -> Option<&Page> {
        self.pages.last()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_way_in_opens_identities_with_its_page_over_the_list() {
        let route = Route::showing(Some(Page::Edit("A".into())));
        assert_eq!(route.section, Section::Identities);
        assert_eq!(route.top(), Some(&Page::Edit("A".into())));
        let deeper = Route::showing(Some(Page::Host("A".into()))).pushed(Page::Edit("A".into()));
        assert_eq!(deeper.popped().top(), Some(&Page::Host("A".into())));
        assert_eq!(deeper.closed().pages, []);
        assert_eq!(deeper.choosing(Section::General), Route::default());
    }

    #[test]
    fn sections_read_as_on_a_mac() {
        assert_eq!(Section::ALL.map(Section::title)[5], "Identities");
        assert_eq!(Section::Identities.symbol(), "person.badge.key.fill");
    }

    /// The Mac's seven keep their order; Files and Network, their own pages
    /// here, are after them.
    #[test]
    fn files_is_a_section_after_the_macs() {
        assert_eq!(Section::ALL.len(), 9);
        assert_eq!(Section::ALL[7], Section::Files);
        assert_eq!(Section::ALL[8], Section::Network);
        assert_eq!(Section::Files.title(), "Files");
        assert_eq!(Section::Files.symbol(), "folder.fill");
        assert_eq!(Section::Files.tint(), "blue");
        for section in Section::ALL {
            assert!(!section.title().is_empty() && !section.subtitle().is_empty());
            assert_eq!(Section::ALL.iter().filter(|other| **other == section).count(), 1);
        }
    }
}
