//! Folders the person chose in an open panel, kept for the next launch.
//!
//! A sandboxed Mac app reaches a folder outside its container only while
//! the person's choice of it stands: a security-scoped bookmark, made when
//! the panel answered and resolved again at every launch. This is where
//! those bookmarks are kept, by path — the home folder (`home`) and a
//! plugin's chosen folder alike — and whether the person turned the home
//! folder down, so it is asked for once. What a bookmark holds, and
//! resolving it, is the platform's. Kept in `folders.json`, beside the
//! window's file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grants {
    /// Each chosen folder's bookmark, by its path.
    pub bookmarks: BTreeMap<PathBuf, Vec<u8>>,
    /// The person said no to the home folder; Settings can still ask.
    pub home_declined: bool,
}

impl Grants {
    /// What is kept; nothing when there is no file or it cannot be read.
    pub fn load() -> Self {
        path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    pub fn parse(text: &str) -> Self {
        let value: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        let bookmarks = value["bookmarks"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(path, data)| {
                let data = STANDARD.decode(data.as_str()?).ok()?;
                Some((PathBuf::from(path), data))
            })
            .collect();
        Self { bookmarks, home_declined: value["homeDeclined"] == true }
    }

    pub fn to_json(&self) -> String {
        let bookmarks: serde_json::Map<String, Value> = self
            .bookmarks
            .iter()
            .map(|(path, data)| (path.to_string_lossy().into_owned(), json!(STANDARD.encode(data))))
            .collect();
        json!({"bookmarks": bookmarks, "homeDeclined": self.home_declined}).to_string()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = path().ok_or("The settings folder is unavailable.")?;
        crate::storage::write_atomically(&path, self.to_json().as_bytes())
            .map_err(|error| error.to_string())
    }

    /// Whether a kept folder holds `path`, or is it.
    pub fn covers(&self, path: &Path) -> bool {
        self.bookmarks.keys().any(|folder| path.starts_with(folder))
    }

    /// Whether launch asks for `home`: it is not kept, and was not refused.
    pub fn asks_for(&self, home: &Path) -> bool {
        !self.home_declined && !self.covers(home)
    }
}

fn path() -> Option<PathBuf> {
    crate::storage::support_dir().map(|dir| dir.join("folders.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_read_back_as_they_were_kept() {
        let mut grants = Grants::default();
        grants.bookmarks.insert("/Users/ada".into(), vec![0, 1, 2, 255]);
        grants.bookmarks.insert("/Volumes/Data/Downloads".into(), b"book".to_vec());
        grants.home_declined = true;
        assert_eq!(Grants::parse(&grants.to_json()), grants);
        assert_eq!(Grants::parse("not json"), Grants::default());
        let damaged = r#"{"bookmarks": {"/a": "%%%", "/b": 7, "/c": "AQI="}}"#;
        let read = Grants::parse(damaged);
        assert_eq!(read.bookmarks.len(), 1);
        assert_eq!(read.bookmarks[Path::new("/c")], [1, 2]);
    }

    #[test]
    fn the_home_folder_is_asked_for_until_it_is_kept_or_refused() {
        let home = Path::new("/Users/ada");
        let mut grants = Grants::default();
        assert!(grants.asks_for(home));
        grants.bookmarks.insert("/Users/ada/Downloads".into(), Vec::new());
        assert!(grants.asks_for(home), "a folder inside it is not the home folder");
        grants.bookmarks.insert("/Users".into(), Vec::new());
        assert!(!grants.asks_for(home) && grants.covers(&home.join(".ssh/config")));
        let refused = Grants { home_declined: true, ..Grants::default() };
        assert!(!refused.asks_for(home) && !refused.covers(home));
    }
}
