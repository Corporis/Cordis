//! Find (`FindQuery`): a name narrows the rows on screen; a path — one
//! with a slash, or a leading `~` — is looked up where the shell is, and
//! the browser goes there.

use std::sync::Arc;

use cordis_plugin::Pointed;

use crate::model::{Inner, lock};
use crate::paths::Query;
use crate::selection::Selection;

impl Inner {
    /// ⌃F: the field opens, or takes the keyboard again.
    pub fn begin_find(&self) {
        let mut state = lock(&self.state);
        state.query.get_or_insert_with(String::new);
        state.find_ticket += 1;
        drop(state);
        self.host.refresh();
    }

    pub fn close_find(&self) {
        let mut state = lock(&self.state);
        state.query = None;
        state.find_base = None;
        drop(state);
        self.host.refresh();
    }

    /// The field changed. A pasted path goes at once; a typed slash does
    /// not, so a path is not looked up once per character. A name keeps a
    /// match selected.
    pub fn set_query(self: &Arc<Self>, raw: &str) {
        let text = raw.replace(['\n', '\r'], "");
        let query = self.find_query(&text);
        let previous = {
            let mut state = lock(&self.state);
            if state.query.is_none() {
                return;
            }
            state.find_base = query.as_ref().map(Query::base);
            state.query.replace(text.clone()).unwrap_or_default()
        };
        match query {
            Some(Query::Path(_)) if raw.contains('\n') || Query::pasted(&previous, &text) => {
                self.commit_find();
            }
            Some(Query::Name(_)) => self.keep_a_match_selected(),
            _ => self.host.refresh(),
        }
    }

    fn keep_a_match_selected(&self) {
        let mut state = lock(&self.state);
        let matches: Vec<String> = state.listed().map(|entry| entry.path.clone()).collect();
        let lead = state.selection.lead();
        if !lead.is_some_and(|lead| matches.iter().any(|path| path == lead)) {
            state.selection =
                matches.first().map_or_else(Selection::default, |path| Selection::only(path));
        }
        drop(state);
        self.host.refresh();
    }

    /// Return in the field: a path is looked up, a name opens its match.
    pub fn commit_find(self: &Arc<Self>) {
        let text = lock(&self.state).query.clone();
        let query = text.as_deref().and_then(|text| self.find_query(text));
        match query {
            Some(Query::Path(text)) => {
                self.spawn(|this| Box::pin(async move { this.reveal_query(text).await }));
            }
            Some(Query::Name(_)) => {
                if self.open_selected() || !cfg!(windows) {
                    self.close_find();
                }
            }
            None => {}
        }
    }

    fn find_query(&self, text: &str) -> Option<Query> {
        self.shelf()
            .and_then(|shelf| shelf.browser_path(text.trim()))
            .map(Query::Path)
            .or_else(|| Query::classify(text))
    }

    pub async fn reveal_query(self: &Arc<Self>, text: String) {
        let pointed = Pointed { path: text, directory: self.surface.working_directory().await };
        let Some(entry) = self.resolve(&pointed).await else {
            self.fail("No such file.");
            return;
        };
        self.reveal(entry).await;
        self.close_find();
    }
}
