//! Find (`FindQuery`): a name narrows the rows on screen; a path — one
//! with a slash, or a leading `~` — is looked up where the shell is, and
//! the browser goes there.

use std::sync::Arc;

use tether_plugin::Pointed;

use crate::model::{Inner, lock};
use crate::paths::Query;
use crate::selection::Selection;

impl Inner {
    /// ⌃F: the field opens, or takes the keyboard again.
    pub(crate) fn begin_find(&self) {
        let mut state = lock(&self.state);
        state.query.get_or_insert_with(String::new);
        state.find_ticket += 1;
        drop(state);
        self.host.refresh();
    }

    pub(crate) fn close_find(&self) {
        lock(&self.state).query = None;
        self.host.refresh();
    }

    /// The field changed. A pasted path goes at once; a typed slash does
    /// not, so a path is not looked up once per character. A name keeps a
    /// match selected.
    pub(crate) fn set_query(self: &Arc<Self>, raw: &str) {
        let text = raw.replace(['\n', '\r'], "");
        let previous = {
            let mut state = lock(&self.state);
            if state.query.is_none() {
                return;
            }
            state.query.replace(text.clone()).unwrap_or_default()
        };
        match Query::classify(&text) {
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
    pub(crate) fn commit_find(self: &Arc<Self>) {
        let query = lock(&self.state).query.as_deref().and_then(Query::classify);
        match query {
            Some(Query::Path(text)) => {
                self.spawn(|this| Box::pin(async move { this.reveal_query(text).await }));
            }
            Some(Query::Name(_)) => {
                self.open_selected();
                self.close_find();
            }
            None => {}
        }
    }

    pub(crate) async fn reveal_query(self: &Arc<Self>, text: String) {
        let pointed = Pointed { path: text, directory: self.surface.directory() };
        let Some(entry) = self.resolve(&pointed).await else {
            self.fail("No such file.");
            return;
        };
        self.reveal(entry).await;
        self.close_find();
    }
}
