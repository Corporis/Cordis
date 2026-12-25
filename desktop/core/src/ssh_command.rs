//! The command line of an `ssh` a person started: where it goes, for a
//! saved login to be matched to it (`terminal_ssh`).
//!
//! Only a command whose every option is known here is read. One that points
//! `ssh` at another configuration, changes how the host's key is checked, or
//! gives it a proxy of its own could send a saved password elsewhere under
//! the host's name: it is left to the person, as is an option nobody listed.

/// Options that take no value (`ssh(1)`).
const SWITCHES: &str = "46AaCfgKkMNnqsTtVvXxYy";
/// Options with a value that changes neither the destination nor its trust.
const IGNORED: &str = "BbcDEeiLmORSWw";
/// Options with a value `ssh -G` needs to say where the command goes.
const ROUTE: &str = "JlPp";
/// What `-o` may set: how a session behaves, and what `scp`, `sftp`, `git`
/// and `rsync` add.
const SETTINGS: [&str; 24] = [
    "addkeystoagent",
    "addressfamily",
    "batchmode",
    "clearallforwardings",
    "compression",
    "connectionattempts",
    "connecttimeout",
    "controlmaster",
    "controlpath",
    "controlpersist",
    "exitonforwardfailure",
    "forwardagent",
    "forwardx11",
    "identitiesonly",
    "identityfile",
    "loglevel",
    "numberofpasswordprompts",
    "permitlocalcommand",
    "preferredauthentications",
    "remotecommand",
    "requesttty",
    "sendenv",
    "serveralivecountmax",
    "serveraliveinterval",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshCommand {
    /// The destination as typed: an alias, `user@host`, or an `ssh://` URL.
    pub target: String,
    /// The options that decide where it leads.
    pub route: Vec<String>,
}

impl SshCommand {
    /// Reads the arguments after `ssh` itself, as its `getopt` does: options
    /// go before the destination and right after it, and what follows is
    /// the remote command.
    pub fn parse(args: &[String]) -> Option<Self> {
        let mut rest = args.iter();
        let mut route = Vec::new();
        let mut target = None;
        while let Some(arg) = rest.next() {
            if arg == "--" {
                target = target.or_else(|| rest.next().cloned());
                break;
            }
            match arg.strip_prefix('-').filter(|letters| !letters.is_empty()) {
                Some(letters) => route.extend(options(letters, &mut rest)?),
                None if target.is_none() => target = Some(arg.clone()),
                None => break,
            }
        }
        // `ssh` refuses a destination that reads as an option.
        let target = target.filter(|target| !target.is_empty() && !target.starts_with('-'))?;
        Some(Self { target, route })
    }
}

/// One argument's option letters, `vN` or `p22`, and the part of them that
/// decides the route. `None` for an option that is not known here.
fn options<'a>(letters: &str, rest: &mut impl Iterator<Item = &'a String>) -> Option<Vec<String>> {
    for (at, letter) in letters.char_indices() {
        if SWITCHES.contains(letter) {
            continue;
        }
        let attached = &letters[at + letter.len_utf8()..];
        let value = if attached.is_empty() { rest.next()?.clone() } else { attached.to_owned() };
        return match letter {
            'o' => setting(&value).then(Vec::new),
            _ if ROUTE.contains(letter) => Some(vec![format!("-{letter}"), value]),
            _ if IGNORED.contains(letter) => Some(Vec::new()),
            _ => None,
        };
    }
    Some(Vec::new())
}

/// Whether `-o` sets one of [`SETTINGS`]: `Name=value` or `Name value`.
fn setting(text: &str) -> bool {
    let name = text.trim_start().split(['=', ' ', '\t']).next().unwrap_or_default();
    SETTINGS.contains(&name.to_ascii_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Option<SshCommand> {
        SshCommand::parse(&line.split(' ').map(str::to_owned).collect::<Vec<_>>())
    }

    fn read(target: &str, route: &[&str]) -> Option<SshCommand> {
        Some(SshCommand {
            target: target.into(),
            route: route.iter().map(|part| (*part).to_owned()).collect(),
        })
    }

    #[test]
    fn the_destination_is_found_among_the_options() {
        assert_eq!(parse("lab"), read("lab", &[]));
        assert_eq!(parse("-N lab"), read("lab", &[]));
        assert_eq!(parse("-vN -p2222 -l ada lab"), read("lab", &["-p", "2222", "-l", "ada"]));
        assert_eq!(parse("-NL 80:web:80 ada@lab"), read("ada@lab", &[]));
        // After the destination too; the remote command's own are not ssh's.
        assert_eq!(parse("lab -p 22 ls -F /"), read("lab", &["-p", "22"]));
        assert_eq!(parse("-- lab -F x"), read("lab", &[]));
        assert_eq!(parse("ssh://ada@lab:2222"), read("ssh://ada@lab:2222", &[]));
    }

    #[test]
    fn what_other_programs_add_is_understood() {
        let scp = "-x -oPermitLocalCommand=no -oClearAllForwardings=yes -oRemoteCommand=none \
                   -oRequestTTY=no -oForwardAgent=no -l ada -s -- lab sftp";
        assert_eq!(parse(scp), read("lab", &["-l", "ada"]));
        assert_eq!(parse("-o SendEnv=GIT_PROTOCOL git@lab git-upload-pack"), read("git@lab", &[]));
        // The `ssh` a ProxyJump starts for the hop.
        assert_eq!(parse("-W [lab]:22 gate"), read("gate", &[]));
    }

    #[test]
    fn a_command_that_could_lead_elsewhere_is_not_read() {
        for line in [
            "-F other lab",
            "-Fother lab",
            "-vF other lab",
            "-I lib lab",
            "-o ProxyCommand=evil lab",
            "-o StrictHostKeyChecking=no lab",
            "-oUserKnownHostsFile=/dev/null lab",
            "-o HostKeyAlias=x lab",
            "-o Hostname=evil lab",
            "lab -o ProxyCommand=evil",
            "-Z lab",
        ] {
            assert_eq!(parse(line), None, "{line}");
        }
        assert_eq!(parse("-V"), None);
        assert_eq!(parse("-p"), None);
        assert_eq!(parse("-- -oProxyCommand=evil"), None);
        assert_eq!(SshCommand::parse(&[]), None);
    }
}
