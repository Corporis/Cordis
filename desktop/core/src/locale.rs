//! The `LANG` a shell is given, here and on a host.
//!
//! A shell with no `LANG` runs in the C locale: `ls` prints a Chinese file
//! name as `?` or octal escapes, and the line editor deletes half a
//! character. A Mac app opened from Finder has none in its own environment,
//! so the person's language is asked of the system instead, as Terminal and
//! iTerm2 do when they set it on startup.
//!
//! OpenSSH on a Mac forwards `LANG LC_*` as they are, and a Debian server
//! accepts them; the Mac's own `LC_CTYPE=UTF-8` then names a locale Linux
//! does not have, and every login warns. Only a whole name —
//! `language_REGION.UTF-8` — is given; anything else gives none.

/// `LANG` for a shell: this process's own when it is a UTF-8 locale a Linux
/// host can name, else one made from the system's first language. `None`
/// when neither makes one.
pub fn lang() -> Option<String> {
    std::env::var("LANG")
        .ok()
        .filter(|value| is_portable(value))
        .or_else(|| sys_locale::get_locale().as_deref().and_then(from_language_tag))
}

/// `zh-Hans-CN` → `zh_CN.UTF-8`. A tag with no region gives none, except
/// Chinese, whose script says it: a Linux locale always names a region.
pub fn from_language_tag(tag: &str) -> Option<String> {
    let mut parts = tag.split(['-', '_']).take_while(|part| !part.contains('.'));
    let language = parts.next()?.to_ascii_lowercase();
    if !(2..=3).contains(&language.len()) || !language.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let mut script = None;
    let mut region = None;
    for part in parts {
        match part.len() {
            4 if script.is_none() && region.is_none() => script = Some(part.to_ascii_lowercase()),
            2 if region.is_none() && part.bytes().all(|b| b.is_ascii_alphabetic()) => {
                region = Some(part.to_ascii_uppercase());
            }
            _ => {}
        }
    }
    let region = region.or_else(|| match (language.as_str(), script.as_deref()) {
        ("zh", Some("hant")) => Some("TW".into()),
        ("zh", _) => Some("CN".into()),
        _ => None,
    })?;
    let value = format!("{language}_{region}.UTF-8");
    is_portable(&value).then_some(value)
}

/// `language_REGION.UTF-8`, the form every Linux names its locales in.
/// `UTF-8` alone, `C`, and a legacy charset are not.
pub fn is_portable(value: &str) -> bool {
    let Some((name, charset)) = value.split_once('.') else { return false };
    let charset = charset.split('@').next().unwrap_or_default();
    if !charset.eq_ignore_ascii_case("utf-8") && !charset.eq_ignore_ascii_case("utf8") {
        return false;
    }
    let Some((language, region)) = name.split_once('_') else { return false };
    (2..=3).contains(&language.len())
        && language.bytes().all(|b| b.is_ascii_lowercase())
        && region.len() == 2
        && region.bytes().all(|b| b.is_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_language_becomes_a_locale_a_linux_host_names() {
        assert_eq!(from_language_tag("zh-Hans-CN").as_deref(), Some("zh_CN.UTF-8"));
        assert_eq!(from_language_tag("en-US").as_deref(), Some("en_US.UTF-8"));
        assert_eq!(from_language_tag("ja_JP").as_deref(), Some("ja_JP.UTF-8"));
        assert_eq!(from_language_tag("zh-Hant").as_deref(), Some("zh_TW.UTF-8"));
        assert_eq!(from_language_tag("zh-Hans").as_deref(), Some("zh_CN.UTF-8"));
        assert_eq!(from_language_tag("de-DE-u-co-phonebk").as_deref(), Some("de_DE.UTF-8"));
        assert_eq!(from_language_tag("en"), None, "no region, no guess");
        assert_eq!(from_language_tag("C"), None);
        assert_eq!(from_language_tag(""), None);
    }

    /// What OpenSSH would forward from a Mac, and what a host can use.
    #[test]
    fn only_a_whole_utf8_locale_is_given() {
        assert!(is_portable("en_US.UTF-8"));
        assert!(is_portable("zh_CN.utf8"));
        assert!(is_portable("sr_RS.UTF-8@latin"));
        assert!(!is_portable("UTF-8"), "the Mac's own LC_CTYPE");
        assert!(!is_portable("C"));
        assert!(!is_portable("C.UTF-8"), "absent from older hosts");
        assert!(!is_portable("zh_CN.GBK"));
        assert!(!is_portable("en_US"));
    }
}
