//! Which rows are chosen (`FilesTab.selection`): one by a click, more with
//! ⌘ (one at a time) and ⇧ (a run of rows). Each change is a new value.

/// The chosen rows, by path, in the order they were chosen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Selection {
    paths: Vec<String>,
    /// Where a ⇧-click's run starts: the last row chosen on its own or with ⌘.
    anchor: Option<String>,
}

impl Selection {
    /// `path` alone.
    pub(crate) fn only(path: &str) -> Self {
        Self { paths: vec![path.to_owned()], anchor: Some(path.to_owned()) }
    }

    /// The row the keys move from: the one chosen last.
    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn lead(&self) -> Option<&str> {
        self.paths.last().map(String::as_str)
    }

    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn contains(&self, path: &str) -> bool {
        self.paths.iter().any(|chosen| chosen == path)
    }

    #[cfg(test)]
    pub(crate) fn paths(&self) -> &[String] {
        &self.paths
    }

    /// The rows still chosen that `keep` says are still there.
    pub(crate) fn retained(&self, keep: impl Fn(&str) -> bool) -> Self {
        let paths: Vec<String> = self.paths.iter().filter(|path| keep(path)).cloned().collect();
        let anchor = self.anchor.clone().filter(|anchor| paths.contains(anchor));
        Self { paths, anchor }
    }

    /// ⌘-click: `path` joins, or leaves when it was chosen. The next run starts there.
    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn toggled(&self, path: &str) -> Self {
        let mut paths: Vec<String> =
            self.paths.iter().filter(|chosen| *chosen != path).cloned().collect();
        if paths.len() == self.paths.len() {
            paths.push(path.to_owned());
        }
        Self { paths, anchor: Some(path.to_owned()) }
    }

    /// ⇧-click: every row on screen from the anchor to `path`, in `listed`
    /// order, with `path` last. No anchor on screen is `path` alone.
    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn extended(&self, path: &str, listed: &[String]) -> Self {
        let position = |wanted: &str| listed.iter().position(|listed| listed == wanted);
        let anchor = self.anchor.as_deref().and_then(|anchor| Some((anchor, position(anchor)?)));
        let (Some((anchor, from)), Some(to)) = (anchor, position(path)) else {
            return Self::only(path);
        };
        let run = if from <= to { &listed[from..=to] } else { &listed[to..=from] };
        let mut paths: Vec<String> = run.iter().filter(|row| *row != path).cloned().collect();
        paths.push(path.to_owned());
        Self { paths, anchor: Some(anchor.to_owned()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed() -> Vec<String> {
        ["/a", "/b", "/c", "/d"].map(str::to_owned).to_vec()
    }

    #[test]
    fn a_command_click_adds_or_removes_one_row() {
        let chosen = Selection::only("/a").toggled("/c");
        assert_eq!(chosen.paths(), ["/a", "/c"]);
        assert_eq!(chosen.lead(), Some("/c"));
        let chosen = chosen.toggled("/a");
        assert_eq!(chosen.paths(), ["/c"]);
        assert!(!chosen.contains("/a"));
        assert!(chosen.toggled("/c").paths().is_empty());
    }

    #[test]
    fn a_shift_click_takes_the_run_from_the_anchor_either_way() {
        let chosen = Selection::only("/b").extended("/d", &listed());
        assert_eq!(chosen.paths(), ["/b", "/c", "/d"]);
        // The anchor stays, so a second ⇧-click moves the run's far end.
        assert_eq!(chosen.extended("/a", &listed()).paths(), ["/b", "/a"]);
        assert_eq!(Selection::default().extended("/c", &listed()), Selection::only("/c"));
        assert_eq!(Selection::only("/gone").extended("/c", &listed()), Selection::only("/c"));
    }

    #[test]
    fn rows_that_left_the_listing_leave_the_selection() {
        let chosen = Selection::only("/a").toggled("/b").retained(|path| path != "/b");
        assert_eq!(chosen.paths(), ["/a"]);
        assert_eq!(chosen.lead(), Some("/a"));
    }
}
