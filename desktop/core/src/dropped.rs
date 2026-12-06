//! Files dropped on a terminal from outside it.
//!
//! On this machine a terminal types their paths, as every terminal does and
//! as a local shell needs: each one a word (`cordis_plugin::text`), and no
//! Return. Anywhere else a path here means nothing there.

use std::path::Path;

use cordis_plugin::text::shell_words;

/// What a local shell is given for `paths`: each one as one word, a space
/// between them and after the last. `None` when there is nothing to type.
pub fn typed(paths: &[&Path]) -> Option<String> {
    let texts: Vec<String> = paths.iter().map(|path| path.to_string_lossy().into_owned()).collect();
    Some(shell_words(&texts)).filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_paths_are_typed_as_words_with_a_space_after() {
        let paths = [Path::new("/tmp/a"), Path::new("/tmp/b c"), Path::new("/tmp/it's")];
        assert_eq!(typed(&paths).as_deref(), Some(r"/tmp/a '/tmp/b c' '/tmp/it'\''s' "));
        assert_eq!(typed(&[]), None);
    }
}
