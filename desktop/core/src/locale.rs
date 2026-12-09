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
//! `language_REGION.UTF-8` — is given.
//!
//! A language and a region need not make a locale: `en-SE` is a Mac's
//! English in Sweden, and no system has `en_SE.UTF-8`. A name this machine
//! cannot load leaves its shell in C as surely as none, so each candidate is
//! loaded here first, and `en_US.UTF-8` is the last one.

/// The locale every system that has locales has.
const FALLBACK: &str = "en_US.UTF-8";

/// `LANG` for a shell: this process's own when it is a UTF-8 locale a Linux
/// host can name, else the first that this machine has among those made from
/// the system's languages, in order, else [`FALLBACK`]. `None` only when
/// this machine loads none of them.
pub fn lang() -> Option<String> {
    let own = std::env::var("LANG").ok().filter(|value| is_portable(value));
    let preferred = sys_locale::get_locales().flat_map(|tag| from_language_tag(&tag));
    own.into_iter().chain(preferred).chain([FALLBACK.to_owned()]).find(|name| exists_here(name))
}

/// What this process's locale variables become once [`lang`] has chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settled {
    /// The value `LANG` is set to.
    pub lang: String,
    /// The variables taken out, in the order they were inherited.
    pub remove: Vec<String>,
}

/// Which inherited locale variables give way to `lang`.
///
/// Everything started here inherits this process's environment — a local
/// shell (`portable-pty` copies all of it), `ssh` and every command — and an
/// app started from a terminal brings that terminal's. `LC_ALL` outranks
/// `LANG` and every category, so it goes, whatever it names. A category
/// (`LC_CTYPE`, `LC_TIME`, …) outranks `LANG` for its part, and stays only
/// when it is a whole UTF-8 name ([`is_portable`]) that this machine
/// `loads`: the Mac's own `LC_CTYPE=UTF-8` makes Linux warn at every login
/// OpenSSH forwards it to, and `LC_ALL=C` leaves the shell in C. A person's
/// `LC_TIME=de_DE.UTF-8` is theirs, and is kept.
pub fn settle<'a>(
    lang: &str,
    inherited: impl IntoIterator<Item = (&'a str, &'a str)>,
    loads: impl Fn(&str) -> bool,
) -> Settled {
    let remove = inherited
        .into_iter()
        .filter(|(name, value)| {
            name.starts_with("LC_") && (*name == "LC_ALL" || !is_portable(value) || !loads(value))
        })
        .map(|(name, _)| name.to_owned())
        .collect();
    Settled { lang: lang.to_owned(), remove }
}

/// [`settle`] for this process: its environment, and what this machine loads.
/// `None` when [`lang`] chose nothing, and nothing should change.
pub fn settled() -> Option<Settled> {
    let lang = lang()?;
    let inherited: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(name, value)| {
            // A name that is not text names no locale category; a value
            // that is not text is no locale, and goes.
            Some((name.into_string().ok()?, value.to_string_lossy().into_owned()))
        })
        .collect();
    Some(settle(
        &lang,
        inherited.iter().map(|(name, value)| (name.as_str(), value.as_str())),
        exists_here,
    ))
}

/// The locales a language tag may name, the most exact first:
/// `zh-Hans-SE` → `zh_SE.UTF-8`, then `zh_CN.UTF-8`. The second is the
/// language's own region — Chinese by its script, English the US, another
/// the region its code spells (`de` → `DE`) — for a region it has no
/// locale in.
pub fn from_language_tag(tag: &str) -> Vec<String> {
    let mut parts = tag.split(['-', '_']).take_while(|part| !part.contains('.'));
    let Some(language) = parts.next().map(str::to_ascii_lowercase) else { return Vec::new() };
    if !(2..=3).contains(&language.len()) || !language.bytes().all(|b| b.is_ascii_lowercase()) {
        return Vec::new();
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
    let home = match (language.as_str(), script.as_deref()) {
        ("zh", Some("hant")) => "TW".to_owned(),
        ("zh", _) => "CN".to_owned(),
        ("en", _) => "US".to_owned(),
        _ => language.to_ascii_uppercase(),
    };
    let mut names: Vec<String> = region
        .into_iter()
        .chain([home])
        .map(|region| format!("{language}_{region}.UTF-8"))
        .filter(|name| is_portable(name))
        .collect();
    names.dedup();
    names
}

/// Whether this machine can load `name`, as a shell started here would.
#[cfg(unix)]
fn exists_here(name: &str) -> bool {
    let Ok(name) = std::ffi::CString::new(name) else { return false };
    // SAFETY: `name` is a valid C string for the call; a locale it returns
    // is ours and freed at once.
    unsafe {
        let locale = libc::newlocale(libc::LC_CTYPE_MASK, name.as_ptr(), std::ptr::null_mut());
        if locale.is_null() {
            return false;
        }
        libc::freelocale(locale);
    }
    true
}

/// A Windows shell takes no `LANG`; the name goes to a host unchecked.
#[cfg(not(unix))]
fn exists_here(_name: &str) -> bool {
    true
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
        assert_eq!(from_language_tag("zh-Hans-CN"), ["zh_CN.UTF-8"]);
        assert_eq!(from_language_tag("en-US"), ["en_US.UTF-8"]);
        assert_eq!(
            from_language_tag("ja_JP")[0],
            "ja_JP.UTF-8",
            "ja_JA follows, and loads nowhere"
        );
        assert_eq!(from_language_tag("zh-Hant"), ["zh_TW.UTF-8"]);
        assert_eq!(from_language_tag("zh-Hans"), ["zh_CN.UTF-8"]);
        assert_eq!(from_language_tag("de-DE-u-co-phonebk"), ["de_DE.UTF-8"]);
        assert_eq!(from_language_tag("en"), ["en_US.UTF-8"]);
        assert!(from_language_tag("C").is_empty());
        assert!(from_language_tag("").is_empty());
    }

    /// A Mac set to English in Sweden: `en_SE` is no locale anywhere.
    #[test]
    fn a_region_the_language_has_no_locale_in_falls_back_to_its_own() {
        assert_eq!(from_language_tag("en-SE"), ["en_SE.UTF-8", "en_US.UTF-8"]);
        assert_eq!(from_language_tag("zh-Hans-SE"), ["zh_SE.UTF-8", "zh_CN.UTF-8"]);
        assert_eq!(from_language_tag("de-AT"), ["de_AT.UTF-8", "de_DE.UTF-8"]);
    }

    /// What a shell here would load. Every Mac and every glibc system with
    /// locales installed has the fallback.
    #[cfg(target_os = "macos")]
    #[test]
    fn only_a_locale_this_machine_has_is_given() {
        assert!(exists_here(FALLBACK));
        assert!(exists_here("zh_CN.UTF-8"));
        assert!(!exists_here("en_SE.UTF-8"));
        assert!(!exists_here("en_US.UTF-8\0"));
        assert!(lang().is_some_and(|name| exists_here(&name)));
    }

    /// Started from a terminal that set `LC_ALL=C` or the Mac's
    /// `LC_CTYPE=UTF-8`, the shell would ignore `LANG`, and OpenSSH would
    /// forward a name Linux warns about. A person's own valid category stays.
    #[test]
    fn only_a_category_a_host_can_use_survives_the_chosen_lang() {
        let inherited = [
            ("LC_ALL", "C"),
            ("LC_CTYPE", "UTF-8"),
            ("LC_TIME", "de_DE.UTF-8"),
            ("LC_MESSAGES", "en_SE.UTF-8"),
            ("LC_NUMERIC", "fr_FR.ISO8859-1"),
            ("LANG", "C"),
            ("LANGUAGE", "fr"),
            ("PATH", "/usr/bin"),
        ];
        let loads = |name: &str| name != "en_SE.UTF-8";
        let settled = settle("zh_CN.UTF-8", inherited, loads);
        assert_eq!(settled.lang, "zh_CN.UTF-8");
        assert_eq!(settled.remove, ["LC_ALL", "LC_CTYPE", "LC_MESSAGES", "LC_NUMERIC"]);
    }

    /// A valid `LC_ALL` still overrides every category the person set, and
    /// the `LANG` chosen here: it goes too.
    #[test]
    fn lc_all_goes_even_when_it_names_a_locale() {
        let settled = settle("en_US.UTF-8", [("LC_ALL", "de_DE.UTF-8")], |_| true);
        assert_eq!(settled.remove, ["LC_ALL"]);
        assert!(settle("en_US.UTF-8", [("LC_TIME", "de_DE.UTF-8")], |_| true).remove.is_empty());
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
