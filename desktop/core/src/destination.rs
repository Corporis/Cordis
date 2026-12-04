//! What a person pastes where a host's address goes, split into the
//! host's fields: `ssh -p 2222 ada@hpc.example`, `ada@hpc.example:2222`,
//! `ssh://ada@hpc.example:2222`. A bare address is left as it is.

/// An address pasted with the rest of a login in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
}

/// `ssh` options that take a value, so the value is not the destination.
const VALUED: &str = "BbcDEeFIiJLlmOoPpQRSWw";

/// `text` split, or `None` when there is nothing to split: a bare host,
/// or nothing that reads as one.
pub fn split(text: &str) -> Option<Destination> {
    let text = text.trim();
    let words: Vec<&str> = text.split_whitespace().collect();
    let parsed = match words.as_slice() {
        ["ssh", rest @ ..] => command(rest)?,
        [one] => target(one)?,
        _ => return None,
    };
    let bare = parsed.user.is_none() && parsed.port.is_none() && parsed.host == text;
    (!bare).then_some(parsed)
}

/// The words after `ssh`: options on either side of the destination, as
/// `ssh` reads them, up to the command it would run.
fn command(words: &[&str]) -> Option<Destination> {
    let (mut user, mut port, mut found) = (None, None, None);
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let Some(flags) = word.strip_prefix('-').filter(|flags| !flags.is_empty()) else {
            if found.is_some() {
                break;
            }
            found = Some(target(word)?);
            continue;
        };
        // Flags run together (`-4A`); the first that takes a value takes
        // the rest of the word, or the next word.
        for (at, flag) in flags.char_indices() {
            if !VALUED.contains(flag) {
                continue;
            }
            let attached = &flags[at + flag.len_utf8()..];
            let value = if attached.is_empty() { words.next().copied()? } else { attached };
            match flag {
                'p' => port = Some(value.parse().ok()?),
                'l' => user = Some(value.to_owned()),
                _ => {}
            }
            break;
        }
    }
    let mut found = found?;
    found.user = found.user.or(user);
    found.port = found.port.or(port);
    Some(found)
}

/// `[ssh://][user@]host[:port]`, the host bracketed when it is IPv6.
fn target(word: &str) -> Option<Destination> {
    // A link spells what a URL cannot hold with `%`: a host's name with a space.
    let decoded = word.strip_prefix("ssh://").map(|rest| {
        percent_encoding::percent_decode_str(rest.trim_end_matches('/'))
            .decode_utf8_lossy()
            .into_owned()
    });
    let word = decoded.as_deref().unwrap_or(word);
    let (user, place) = match word.rsplit_once('@') {
        Some((user, place)) if !user.is_empty() => (Some(user.to_owned()), place),
        Some(_) => return None,
        None => (None, word),
    };
    let (host, port) = if let Some(bracketed) = place.strip_prefix('[') {
        let (host, after) = bracketed.split_once(']')?;
        match after.strip_prefix(':') {
            Some(port) => (host, Some(port.parse().ok()?)),
            None if after.is_empty() => (host, None),
            None => return None,
        }
    } else {
        match place.split_once(':') {
            // One colon is a port; more is an IPv6 address on its own.
            Some((host, port)) if !port.contains(':') => (host, Some(port.parse().ok()?)),
            _ => (place, None),
        }
    };
    let valid = !host.is_empty() && !host.contains(['/', '@', '[', ']']);
    valid.then(|| Destination { host: host.to_owned(), user, port })
}

/// `tether://run?host=<name>&command=<line>`, a Shortcut's Run Command:
/// the host it names — as an `ssh://` link names one — and the command
/// line. Either missing or empty is no request.
pub fn run_request(url: &str) -> Option<(Destination, String)> {
    let query = url.strip_prefix("tether://run?")?;
    let field = |name: &str| {
        query.split('&').find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key == name).then(|| {
                percent_encoding::percent_decode_str(value).decode_utf8_lossy().trim().to_owned()
            })
        })
    };
    let (host, command) = (field("host")?, field("command")?);
    if command.is_empty() {
        return None;
    }
    Some((named(&host)?, command))
}

/// A host as a Shortcut names it: `lab`, `ada@lab`, `lab:2222`, read as an
/// `ssh://` link reads it, or the bare name. `None` for nothing at all.
pub fn named(host: &str) -> Option<Destination> {
    let host = host.trim();
    split(&format!("ssh://{}", host.replace('%', "%25"))).or_else(|| {
        (!host.is_empty()).then(|| Destination { host: host.to_owned(), user: None, port: None })
    })
}

/// Asked before a link's command runs on `place`: anything on this device
/// can open a link, so nothing runs that the person has not seen.
pub fn run_question(place: &str, command: &str) -> crate::dialog::Dialog {
    crate::dialog::Dialog::confirm(
        format!("Run on {place}?"),
        Some(command.to_owned()),
        "Run",
        crate::dialog::Role::Confirm,
        Vec::new(),
    )
}

impl Destination {
    /// Whether this names `host`: one of its addresses, with the user and
    /// port when given — or, given neither, the host's own name, which is
    /// how a shortcut says `ssh://lab`.
    pub fn names(&self, host: &crate::hosts::Host) -> bool {
        let at = host.addresses().iter().any(|address| address.eq_ignore_ascii_case(&self.host))
            && self.user.as_ref().is_none_or(|user| *user == host.username)
            && self.port.is_none_or(|port| port == host.port);
        let named = self.user.is_none()
            && self.port.is_none()
            && host.label.eq_ignore_ascii_case(&self.host);
        at || named
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_names_a_host_by_an_address_or_by_its_name() {
        use crate::hosts::Host;
        let host = Host {
            label: "Lab".into(),
            hostname: "a.example, b.example".into(),
            port: 2222,
            username: "ada".into(),
            ..Host::local()
        };
        assert!(to("b.example", Some("ada"), Some(2222)).unwrap().names(&host));
        assert!(to("lab", None, None).unwrap().names(&host));
        let spaced = Host { label: "My Lab".into(), ..host.clone() };
        assert!(split("ssh://My%20Lab").unwrap().names(&spaced));
        assert!(!to("lab", Some("ada"), None).unwrap().names(&host));
        assert!(!to("b.example", Some("bob"), None).unwrap().names(&host));
        assert!(!to("c.example", None, None).unwrap().names(&host));
    }

    #[test]
    fn a_run_request_names_its_host_and_carries_its_command() {
        let (to_lab, command) =
            run_request("tether://run?host=My%20Lab&command=tail%20-f%20log%20%26%26%20ls")
                .unwrap();
        assert_eq!(to_lab, Destination { host: "My Lab".into(), user: None, port: None });
        assert_eq!(command, "tail -f log && ls");
        let (with_user, _) = run_request("tether://run?command=ls&host=ada%40lab%3A2222").unwrap();
        assert_eq!(with_user, to("lab", Some("ada"), Some(2222)).unwrap());
        assert_eq!(run_request("tether://run?host=lab&command="), None);
        assert_eq!(run_request("tether://run?host=&command=ls"), None);
        assert_eq!(run_request("tether://run?host=lab"), None);
        assert_eq!(run_request("tether://plugin/ports"), None);
    }

    fn to(host: &str, user: Option<&str>, port: Option<u16>) -> Option<Destination> {
        Some(Destination { host: host.into(), user: user.map(str::to_owned), port })
    }

    #[test]
    fn a_pasted_command_is_split_into_the_fields() {
        assert_eq!(
            split("ssh ada@hpc.example -p 2222"),
            to("hpc.example", Some("ada"), Some(2222))
        );
        assert_eq!(
            split("ssh -p2222 -l ada hpc.example"),
            to("hpc.example", Some("ada"), Some(2222))
        );
        assert_eq!(
            split(" ssh -A -i ~/.ssh/id -o ServerAliveInterval=30 ada@lumi.csc.fi "),
            to("lumi.csc.fi", Some("ada"), None)
        );
        assert_eq!(split("ssh -4p 2200 lumi"), to("lumi", None, Some(2200)));
    }

    #[test]
    fn user_at_host_port_and_links_are_split() {
        assert_eq!(split("ada@hpc.example:2222"), to("hpc.example", Some("ada"), Some(2222)));
        assert_eq!(
            split("ssh://ada@hpc.example:2222/"),
            to("hpc.example", Some("ada"), Some(2222))
        );
        assert_eq!(split("hpc.example:2222"), to("hpc.example", None, Some(2222)));
        assert_eq!(split("ada@[fe80::1]:22"), to("fe80::1", Some("ada"), Some(22)));
    }

    #[test]
    fn a_bare_address_or_nonsense_is_left_alone() {
        assert_eq!(split("hpc.example"), None);
        assert_eq!(split("fe80::1"), None);
        assert_eq!(split("ssh"), None);
        assert_eq!(split("ada@host:notaport"), None);
        assert_eq!(split("@host"), None);
        assert_eq!(split("two words"), None);
        assert_eq!(split("ssh -p"), None);
    }
}
