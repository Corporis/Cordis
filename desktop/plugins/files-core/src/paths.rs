//! Paths on the far side, as strings: joined, split, and guessed at.

use cordis_plugin::text;

/// `directory` and `name` joined the way a POSIX path joins.
pub fn join(directory: &str, name: &str) -> String {
    format!("{}/{name}", directory.trim_end_matches('/'))
}

/// The directory that contains `path`. `/` contains itself.
pub fn parent(path: &str) -> String {
    match path.rfind('/') {
        Some(0) | None => "/".into(),
        Some(index) => path[..index].into(),
    }
}

/// The last component of a local path, cleaned (`cordis_plugin::text`).
pub fn file_name(source: &str) -> String {
    std::path::Path::new(source)
        .file_name()
        .and_then(|name| name.to_str())
        .map_or_else(|| text::FALLBACK_FILE_NAME.to_owned(), text::file_name)
}

/// `name` when nobody has it, otherwise the first free `name 2`, `name 3`…
/// with the extension kept after the number (`Names.free`).
pub fn free_name(name: &str, taken: &[&str]) -> String {
    if !taken.contains(&name) {
        return name.to_owned();
    }
    (2..10_000)
        .map(|number| numbered(name, number))
        .find(|candidate| !taken.contains(&candidate.as_str()))
        .unwrap_or_else(|| name.to_owned())
}

/// `name` with `number` before its extension: `plot 2.png`.
pub fn numbered(name: &str, number: u32) -> String {
    let (stem, suffix) = split_extension(name);
    format!("{stem} {number}{suffix}")
}

/// `plot.png` → (`plot`, `.png`). A leading dot is part of the stem.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(index) if index > 0 => name.split_at(index),
        _ => (name, ""),
    }
}

/// Where a printed path could be. A relative one is the terminal's when its
/// directory is known — the program printed it from there — and only
/// otherwise guessed at: the browser's folder, then home.
pub fn candidates(
    path: &str,
    terminal: Option<&str>,
    browser: Option<&str>,
    home: Option<&str>,
) -> Vec<String> {
    if path.starts_with('/') {
        return vec![path.to_owned()];
    }
    if path == "~" {
        return home.map(|home| vec![home.to_owned()]).unwrap_or_default();
    }
    if let Some(rest) = path.strip_prefix("~/") {
        return home.map(|home| vec![join(home, rest)]).unwrap_or_default();
    }
    let relative = path.strip_prefix("./").unwrap_or(path);
    if let Some(terminal) = terminal {
        return vec![join(terminal, relative)];
    }
    let mut bases = Vec::new();
    for base in [browser, home].into_iter().flatten() {
        if !bases.iter().any(|have: &String| have == base) {
            bases.push((*base).to_owned());
        }
    }
    bases.into_iter().map(|base| join(&base, relative)).collect()
}

/// A relative printed path in each folder printed around it (`Pointed::nearby`):
/// `build/brochure.py` for `brochure.py` beside `build/build.sh`. An absolute
/// path, or one from home, is only where it says.
pub fn beside<'a>(path: &'a str, folders: &'a [String]) -> impl Iterator<Item = String> + 'a {
    let relative = (!path.starts_with(['/', '~'])).then(|| path.strip_prefix("./").unwrap_or(path));
    relative
        .into_iter()
        .flat_map(|relative| folders.iter().map(move |folder| join(folder, relative)))
}

/// What the find field holds (`FindQuery`): a slash or a leading `~` is a
/// place to go; anything else is a name already on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Query {
    Name(String),
    Path(String),
}

impl Query {
    pub fn classify(raw: &str) -> Option<Self> {
        let text = raw.trim();
        if text.is_empty() {
            None
        } else if text.starts_with('~') || text.contains('/') {
            Some(Self::Path(text.to_owned()))
        } else {
            Some(Self::Name(text.to_owned()))
        }
    }

    /// More than one character arrived at once: a paste, not typing.
    pub fn pasted(previous: &str, next: &str) -> bool {
        next.chars().count() > previous.chars().count() + 1
    }

    /// Where what was typed is looked up (`FindQuery.symbol`).
    pub fn base(&self) -> Base {
        match self {
            Self::Name(_) => Base::Here,
            Self::Path(text) if text.starts_with('~') => Base::Home,
            Self::Path(_) => Base::Shell,
        }
    }
}

/// What the find field's glyph shows: a name among the rows here, a `~`
/// path from home, any other path from where the shell is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base {
    Here,
    Home,
    Shell,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_name_keeps_the_extension_after_the_number() {
        assert_eq!(free_name("plot.png", &[]), "plot.png");
        assert_eq!(free_name("plot.png", &["plot.png"]), "plot 2.png");
        assert_eq!(free_name("plot.png", &["plot.png", "plot 2.png"]), "plot 3.png");
        assert_eq!(free_name(".env", &[".env"]), ".env 2");
        assert_eq!(free_name("untitled folder", &["untitled folder"]), "untitled folder 2");
    }

    #[test]
    fn a_relative_path_is_the_shell_s_when_it_is_known_and_guessed_only_when_not() {
        assert_eq!(
            candidates("/etc/hosts", Some("/home"), Some("/other"), Some("/home")),
            ["/etc/hosts".to_owned()]
        );
        // The terminal's directory is where the program printed it from.
        assert_eq!(
            candidates("src/a.rs", Some("/work"), Some("/other"), Some("/home")),
            ["/work/src/a.rs".to_owned()]
        );
        assert_eq!(candidates("./a.rs", Some("/work"), None, None), ["/work/a.rs".to_owned()]);
        // Not known: the browser's folder, then home.
        assert_eq!(
            candidates("src/a.rs", None, Some("/work"), Some("/home")),
            ["/work/src/a.rs".to_owned(), "/home/src/a.rs".to_owned()]
        );
        assert_eq!(candidates("~/x", None, None, Some("/home")), ["/home/x".to_owned()]);
    }

    #[test]
    fn a_relative_path_is_tried_in_each_printed_folder() {
        let folders = ["build".to_owned(), "/tmp/prev".to_owned()];
        let tried: Vec<_> = beside("./brochure.py", &folders).collect();
        assert_eq!(tried, ["build/brochure.py", "/tmp/prev/brochure.py"]);
        assert_eq!(beside("/etc/hosts", &folders).count(), 0);
        assert_eq!(beside("~/a.txt", &folders).count(), 0);
    }

    #[test]
    fn a_slash_or_a_tilde_is_a_place_and_anything_else_a_name() {
        assert_eq!(Query::classify("  "), None);
        assert_eq!(Query::classify(" notes "), Some(Query::Name("notes".into())));
        assert_eq!(Query::classify("src/a.rs"), Some(Query::Path("src/a.rs".into())));
        assert_eq!(Query::classify("~"), Some(Query::Path("~".into())));
        assert!(Query::pasted("", "/etc"));
        assert!(!Query::pasted("/et", "/etc"));
    }

    #[test]
    fn the_find_glyph_says_where_a_path_is_looked_up() {
        let base = |text| Query::classify(text).map(|query| query.base());
        assert_eq!(base("notes"), Some(Base::Here));
        assert_eq!(base("~/src"), Some(Base::Home));
        assert_eq!(base("src/a.rs"), Some(Base::Shell));
        assert_eq!(base("/etc/hosts"), Some(Base::Shell));
        assert_eq!(base(" "), None);
    }

    #[test]
    fn a_number_goes_before_the_extension() {
        assert_eq!(numbered("plot.png", 2), "plot 2.png");
        assert_eq!(numbered("src", 3), "src 3");
    }
}
