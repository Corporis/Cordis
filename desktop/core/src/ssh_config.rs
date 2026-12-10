//! An OpenSSH client configuration, read for the hosts it describes: the
//! Mac `SSHConfig`.
//!
//! Almost none of the file is this app's to understand — `ControlMaster`,
//! `ForwardAgent`, a comment reminding them which machine is which. Import
//! only reads it, the way `ssh` does: the same host, the same user, the
//! same key, because an answer that differs from ssh's is worse than none.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

/// One host, with every setting this app understands already resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub alias: String,
    pub host_name: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    /// The file whose `Host` line names it.
    pub file: Option<String>,
    /// The hosts this one is reached through, first to last, by the alias
    /// this file gives each ([`SshConfig::jump_aliases`]). Empty when it
    /// has none, or when its `ProxyJump` is one no library host can name.
    pub jumps: Vec<String>,
}

/// A file an `Include` names, read.
pub struct Source {
    pub path: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Directive {
    keyword: String,
    value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Host(Vec<String>),
    /// Criteria this reader does not evaluate; its settings are never
    /// applied, only looked at by `import_limitations`.
    Match,
}

/// A stanza, as ssh sees it once every `Include` has been read.
#[derive(Clone, Debug)]
struct Block {
    kind: Kind,
    /// The host patterns of every stanza an `Include` was read from.
    conditions: Vec<Vec<String>>,
    file: Option<String>,
    /// Opened by this reader rather than written by a person: never a host.
    implied: bool,
    settings: Vec<Directive>,
}

impl Block {
    fn new(kind: Kind, conditions: Vec<Vec<String>>, file: Option<String>, implied: bool) -> Self {
        Self { kind, conditions, file, implied, settings: Vec::new() }
    }

    fn applies(&self, alias: &str) -> bool {
        let Kind::Host(patterns) = &self.kind else { return false };
        patterns_match(patterns, alias) && self.conditions.iter().all(|c| patterns_match(c, alias))
    }
}

/// Settings under which ssh reaches another machine, or runs another thing.
const DIVERGENT: [&str; 6] = [
    "proxyjump",
    "proxycommand",
    "hostkeyalias",
    "canonicalizehostname",
    "remotecommand",
    "sessiontype",
];
/// What a `Match` block could also say that would change the import.
const DECISIVE: [&str; 5] = ["hostname", "user", "port", "identityfile", "include"];
/// ssh follows includes this deep and no deeper.
const MAX_DEPTH: usize = 16;
/// More hops than this is a mistake, not a route.
const MAX_JUMPS: usize = 16;

pub struct SshConfig {
    blocks: Vec<Block>,
}

impl SshConfig {
    /// `include` answers one `Include` argument with every file it names, in
    /// the order ssh reads them. `file` is where `text` came from.
    pub fn parse(text: &str, file: Option<&str>, include: &dyn Fn(&str) -> Vec<Source>) -> Self {
        // Whatever comes before the first `Host` applies to every host.
        let file = file.map(str::to_owned);
        let mut reader = Reader {
            include,
            blocks: vec![Block::new(Kind::Host(vec!["*".into()]), Vec::new(), file.clone(), true)],
        };
        reader.read(text, file, 0);
        Self { blocks: reader.blocks }
    }

    /// Reads `path` and everything it includes. A relative `Include` is
    /// relative to the config's directory; `skipping` names files not to follow.
    pub fn read(path: &Path, skipping: &[PathBuf]) -> std::io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        Ok(Self::parse_at(&text, path, skipping))
    }

    /// `text` as though it were what `path` contains now, includes and all.
    pub fn parse_at(text: &str, path: &Path, skipping: &[PathBuf]) -> Self {
        let base = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let skipped: HashSet<PathBuf> =
            skipping.iter().map(|p| p.canonicalize().unwrap_or_else(|_| p.clone())).collect();
        let include = |argument: &str| -> Vec<Source> {
            let expanded = expand_tilde(argument);
            let pattern = if expanded.starts_with('/') {
                expanded
            } else {
                base.join(expanded).to_string_lossy().into_owned()
            };
            let Ok(paths) = glob::glob(&pattern) else { return Vec::new() };
            paths
                .filter_map(Result::ok)
                .filter(|p| !skipped.contains(&p.canonicalize().unwrap_or_else(|_| p.clone())))
                .filter_map(|p| {
                    let text = std::fs::read_to_string(&p).ok()?;
                    Some(Source { path: p.to_string_lossy().into_owned(), text })
                })
                .collect()
        };
        Self::parse(text, Some(&path.to_string_lossy()), &include)
    }

    /// Every file this configuration was read from, the included ones too.
    pub fn files(&self) -> BTreeSet<String> {
        self.blocks.iter().filter_map(|b| b.file.clone()).collect()
    }

    /// Every host the files name, in order. Only stanzas whose first pattern
    /// is a literal name: `Host *` is settings for other hosts.
    pub fn entries(&self) -> Vec<Entry> {
        let mut seen = HashSet::new();
        self.blocks
            .iter()
            .filter_map(|block| {
                let Kind::Host(patterns) = &block.kind else { return None };
                let alias = patterns.first()?;
                if block.implied
                    || !is_literal(alias)
                    || !block.applies(alias)
                    || !seen.insert(alias.clone())
                {
                    return None;
                }
                let settings = self.resolved(alias);
                let get =
                    |key: &str| settings.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
                Some(Entry {
                    alias: alias.clone(),
                    host_name: get("hostname").unwrap_or_else(|| alias.clone()),
                    user: get("user"),
                    port: get("port").and_then(|p| p.parse().ok()),
                    identity_file: get("identityfile"),
                    file: block.file.clone(),
                    jumps: self.jump_aliases(alias).unwrap_or_default(),
                })
            })
            .collect()
    }

    /// The jump hosts `alias` is reached through, first to last, as the
    /// aliases of other hosts this file names — what a library host's
    /// `jumpHosts` can say. Each hop's own `ProxyJump` is visited first, a
    /// comma separates hops, and `none` is no jump (Decisions/0019).
    ///
    /// `None` when ssh would go some way a library host cannot name: a hop
    /// with its own user or port, a hop no `Host` line names, a cycle, the
    /// same hop twice. Such a host keeps `proxyjump` as a limitation.
    pub fn jump_aliases(&self, alias: &str) -> Option<Vec<String>> {
        let named = self.literal_aliases();
        let chain = self.expand(alias, &mut Vec::new(), &named)?;
        let unique: HashSet<&String> = chain.iter().collect();
        (unique.len() == chain.len() && chain.len() <= MAX_JUMPS).then_some(chain)
    }

    fn literal_aliases(&self) -> HashSet<String> {
        self.blocks
            .iter()
            .filter(|block| !block.implied)
            .filter_map(|block| match &block.kind {
                Kind::Host(patterns) => patterns.first().filter(|first| is_literal(first)).cloned(),
                Kind::Match => None,
            })
            .collect()
    }

    fn expand(
        &self,
        alias: &str,
        visiting: &mut Vec<String>,
        named: &HashSet<String>,
    ) -> Option<Vec<String>> {
        if visiting.iter().any(|seen| seen == alias) || visiting.len() > MAX_JUMPS {
            return None;
        }
        // The whole value: a comma-separated list is one setting.
        let Some(directive) = self.applicable(alias).find(|d| d.keyword == "proxyjump") else {
            return Some(Vec::new());
        };
        let value = directive.value.trim();
        if value.is_empty() {
            return None;
        }
        if value.eq_ignore_ascii_case("none") {
            return Some(Vec::new());
        }
        visiting.push(alias.to_owned());
        let mut chain = Vec::new();
        for piece in value.split(',') {
            let hop = piece.trim();
            let plain = !hop.is_empty() && !hop.contains(['@', ':', '[', ']', '"', ' ', '\t']);
            let inner =
                (plain && named.contains(hop)).then(|| self.expand(hop, visiting, named)).flatten();
            let Some(inner) = inner else {
                visiting.pop();
                return None;
            };
            chain.extend(inner);
            chain.push(hop.to_owned());
        }
        visiting.pop();
        Some(chain)
    }

    fn applicable(&self, alias: &str) -> impl Iterator<Item = &Directive> {
        self.blocks.iter().filter(move |b| b.applies(alias)).flat_map(|b| &b.settings)
    }

    /// Every setting that applies to `alias`, first value winning.
    fn resolved(&self, alias: &str) -> Vec<(String, String)> {
        let mut settings: Vec<(String, String)> = Vec::new();
        for directive in self.applicable(alias) {
            if settings.iter().any(|(k, _)| *k == directive.keyword) {
                continue;
            }
            if let Some(first) = tokens(&directive.value).into_iter().next() {
                settings.push((directive.keyword.clone(), first));
            }
        }
        settings
    }

    /// What ssh would do for this host that a profile made from its
    /// hostname, user, port and key would not: where a connection goes,
    /// which machine answers, what runs there. Sorted.
    pub fn import_limitations(&self, alias: &str) -> Vec<String> {
        let mut issues = BTreeSet::new();
        // A jump chain made of this file's own hosts is one a library host
        // can follow (`jumpHosts`); any other is not.
        let follows_jumps = self.jump_aliases(alias).is_some();
        for directive in self.applicable(alias) {
            if directive.keyword == "proxyjump" && follows_jumps {
                continue;
            }
            if DIVERGENT.contains(&directive.keyword.as_str()) {
                issues.insert(directive.keyword.clone());
            }
        }
        let unknowable = self.blocks.iter().any(|block| {
            block.kind == Kind::Match
                && block.conditions.iter().all(|c| patterns_match(c, alias))
                && block.settings.iter().any(|s| {
                    DIVERGENT.contains(&s.keyword.as_str())
                        || DECISIVE.contains(&s.keyword.as_str())
                })
        });
        if unknowable {
            issues.insert("match".to_owned());
        }
        let settings = self.resolved(alias);
        let expands = settings.iter().any(|(key, value)| {
            ["hostname", "user", "identityfile"].contains(&key.as_str())
                && (value.contains('%') || value.contains("${"))
        });
        if expands {
            issues.insert("variable expansion".to_owned());
        }
        issues.into_iter().collect()
    }
}

/// Turns text into blocks, following `Include` where ssh would.
struct Reader<'a> {
    include: &'a dyn Fn(&str) -> Vec<Source>,
    blocks: Vec<Block>,
}

impl Reader<'_> {
    fn read(&mut self, text: &str, file: Option<String>, depth: usize) {
        for line in text.split(['\n', '\r']) {
            let Some(directive) = directive(line) else { continue };
            let current = self.blocks.last().cloned().expect("the implied first block");
            match directive.keyword.as_str() {
                "host" => self.blocks.push(Block::new(
                    Kind::Host(tokens(&directive.value)),
                    current.conditions,
                    file.clone(),
                    false,
                )),
                "match" => self.blocks.push(Block::new(
                    Kind::Match,
                    current.conditions,
                    file.clone(),
                    false,
                )),
                "include" => {
                    let Kind::Host(patterns) = &current.kind else {
                        // Read or not depending on a `Match` this reader cannot evaluate.
                        self.push(directive);
                        continue;
                    };
                    if depth >= MAX_DEPTH {
                        continue;
                    }
                    for argument in tokens(&directive.value) {
                        for source in (self.include)(&argument) {
                            // Its own `Host` lines apply only where the stanza
                            // that included it does.
                            let mut conditions = current.conditions.clone();
                            conditions.push(patterns.clone());
                            self.blocks.push(Block::new(
                                current.kind.clone(),
                                conditions,
                                Some(source.path.clone()),
                                true,
                            ));
                            self.read(&source.text, Some(source.path), depth + 1);
                        }
                    }
                    // The lines after `Include` still belong to the stanza it interrupted.
                    self.blocks.push(Block::new(
                        current.kind.clone(),
                        current.conditions,
                        file.clone(),
                        true,
                    ));
                }
                _ => self.push(directive),
            }
        }
    }

    fn push(&mut self, directive: Directive) {
        if let Some(last) = self.blocks.last_mut() {
            last.settings.push(directive);
        }
    }
}

/// `Keyword value` and `Keyword=value` are the same line to ssh; a blank
/// line or a comment is none.
fn directive(line: &str) -> Option<Directive> {
    let blank = |c: char| c == ' ' || c == '\t';
    let separator = |c: char| c == ' ' || c == '\t' || c == '=';
    let trimmed = line.trim_matches(blank);
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let Some(split) = trimmed.find(separator) else {
        return Some(Directive { keyword: trimmed.to_lowercase(), value: String::new() });
    };
    Some(Directive {
        keyword: trimmed[..split].to_lowercase(),
        value: trimmed[split..].trim_matches(separator).to_owned(),
    })
}

/// Splits a value into words, keeping a quoted one whole.
fn tokens(value: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quoting = false;
    for character in value.chars() {
        if character == '"' {
            quoting = !quoting;
        } else if !quoting && (character == ' ' || character == '\t') {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(character);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn is_literal(pattern: &str) -> bool {
    !pattern.contains(['*', '?', '!'])
}

/// ssh's own rule: any pattern may match, and a negated one that matches
/// takes the whole list away again.
pub fn patterns_match(patterns: &[String], alias: &str) -> bool {
    let mut matched = false;
    for pattern in patterns {
        if let Some(negated) = pattern.strip_prefix('!') {
            if wildcard(negated, alias) {
                return false;
            }
        } else if wildcard(pattern, alias) {
            matched = true;
        }
    }
    matched
}

/// `*` and `?`, which is all ssh has.
fn wildcard(pattern: &str, text: &str) -> bool {
    let (pattern, text): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), text.chars().collect());
    // matched[t]: the pattern so far matches text[..t].
    let mut matched = vec![false; text.len() + 1];
    matched[0] = true;
    for p in &pattern {
        let mut next = vec![false; text.len() + 1];
        for t in 0..=text.len() {
            next[t] = match p {
                '*' => matched[t] || (t > 0 && next[t - 1]),
                '?' => t > 0 && matched[t - 1],
                c => t > 0 && matched[t - 1] && text[t - 1] == *c,
            };
        }
        matched = next;
    }
    matched[text.len()]
}

/// `~/.ssh/id_ed25519` is a path a person can read; this app has to open it.
pub fn expand_tilde(path: &str) -> String {
    let Some(home) = crate::home::folder() else { return path.to_owned() };
    if path == "~" {
        home.to_string_lossy().into_owned()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home.join(rest).to_string_lossy().into_owned()
    } else {
        path.to_owned()
    }
}

/// `~/.ssh/config` rather than the home directory spelled out.
pub fn abbreviate(path: &str) -> String {
    if path == "~" || path.starts_with("~/") {
        return path.to_owned();
    }
    let Some(home) = crate::home::folder() else { return path.to_owned() };
    let home = home.to_string_lossy().trim_end_matches('/').to_owned();
    if path == home {
        return "~".to_owned();
    }
    match path.strip_prefix(&format!("{home}/")) {
        Some(rest) => format!("~/{rest}"),
        None => path.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> SshConfig {
        SshConfig::parse(text, None, &|_| Vec::new())
    }

    const SAMPLE: &str = "Host lab\n  HostName 10.0.0.4\n  Port 2222\n  IdentityFile ~/.ssh/id_lab\n  ControlMaster auto\n\nHost cluster gateway\n  HostName hpc.example.org\n  User grace\n\n# Everything, everywhere\nHost *\n  ForwardAgent no\n  User ada\n";

    #[test]
    fn a_wildcard_stanza_supplies_what_a_host_leaves_unsaid() {
        let entries = config(SAMPLE).entries();
        assert_eq!(
            entries.iter().map(|e| e.alias.as_str()).collect::<Vec<_>>(),
            ["lab", "cluster"]
        );
        assert_eq!(entries[0].user.as_deref(), Some("ada"));
        assert_eq!(entries[0].port, Some(2222));
        assert_eq!(entries[0].identity_file.as_deref(), Some("~/.ssh/id_lab"));
        assert_eq!(entries[1].user.as_deref(), Some("grace"));
        assert_eq!(entries[1].host_name, "hpc.example.org");
    }

    #[test]
    fn the_first_stanza_to_answer_wins_wherever_it_is() {
        let entries =
            config("Host *\n  User everyone\n\nHost lab\n  HostName 10.0.0.4\n  User ada\n")
                .entries();
        assert_eq!(entries[0].user.as_deref(), Some("everyone"));
    }

    #[test]
    fn an_include_is_read_where_it_stands() {
        let include = |argument: &str| -> Vec<Source> {
            let text = match argument {
                "orb/*" => "Host orb\n  HostName 127.0.0.1\n  Port 32222\n",
                "common" => "User shared\n",
                _ => return Vec::new(),
            };
            vec![Source { path: argument.to_owned(), text: text.to_owned() }]
        };
        let config = SshConfig::parse(
            "Include orb/*\nInclude common\n\nHost lab\n  HostName 10.0.0.4\n",
            None,
            &include,
        );
        let entries = config.entries();
        assert_eq!(entries.iter().map(|e| e.alias.as_str()).collect::<Vec<_>>(), ["orb", "lab"]);
        assert_eq!(entries[0].port, Some(32222));
        assert_eq!(entries[1].user.as_deref(), Some("shared"));
    }

    #[test]
    fn files_are_read_from_beside_the_config_without_the_skipped() {
        let dir = std::env::temp_dir().join(format!("cordis-sshconfig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("config.d")).unwrap();
        std::fs::write(dir.join("config.d/2-b"), "Host b\n  HostName b.example\n").unwrap();
        std::fs::write(dir.join("config.d/1-a"), "Host a\n  HostName a.example\n").unwrap();
        let exported = dir.join("cordis_config");
        std::fs::write(&exported, "Host managed\n  HostName m.example\n").unwrap();
        let path = dir.join("config");
        let text =
            format!("Include \"{}\"\nInclude config.d/*\nInclude missing/*\n", exported.display());
        std::fs::write(&path, text).unwrap();
        let entries = SshConfig::read(&path, &[exported]).unwrap().entries();
        assert_eq!(entries.iter().map(|e| e.alias.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        let files: Vec<_> = entries
            .iter()
            .map(|e| {
                Path::new(e.file.as_deref().unwrap())
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(files, ["1-a", "2-b"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_include_does_not_stop_a_host_being_imported() {
        let config =
            config("Include \"/Users/ada/.ssh/cordis_config\"\n\nHost lab\n  HostName 10.0.0.4\n");
        assert!(config.import_limitations("lab").is_empty());
    }

    #[test]
    fn a_route_or_a_command_stops_only_the_hosts_it_applies_to() {
        let config = config(
            "Host inside\n  HostName 10.0.0.9\n  ProxyJump bastion\n\nHost lab\n  HostName 10.0.0.4\n\nMatch host inside exec \"true\"\n  User nobody\n",
        );
        assert_eq!(config.import_limitations("inside"), ["match", "proxyjump"]);
        assert_eq!(config.import_limitations("lab"), ["match"]);
        let tuning = self::config("Host lab\n  HostName x\nMatch all\n  ServerAliveInterval 5\n");
        assert!(tuning.import_limitations("lab").is_empty());
    }

    /// The same cases as `SSHConfigTests.jumpChains` on the Mac: the two
    /// readers must agree, since both write the same library.
    #[test]
    fn a_jump_chain_of_this_files_hosts_is_followed_and_any_other_is_not() {
        let config = config(concat!(
            "Host box\n  HostName 10.0.0.9\n  ProxyJump inner\n",
            "Host inner\n  HostName 10.0.0.2\n  ProxyJump outer\n",
            "Host outer\n  HostName bastion.example.org\n",
            "Host pair\n  ProxyJump outer,inner\n",
            "Host direct\n  ProxyJump none\n",
            "Host named\n  ProxyJump admin@outer\n",
            "Host ported\n  ProxyJump outer:2222\n",
            "Host stranger\n  ProxyJump elsewhere.example.org\n",
            "Host loop\n  ProxyJump loop\n",
            "Host twice\n  ProxyJump outer,outer\n",
            "Host *\n  User ada\n",
        ));
        let jumps = |alias: &str| config.jump_aliases(alias);
        assert_eq!(jumps("box"), Some(vec!["outer".to_owned(), "inner".to_owned()]));
        assert_eq!(jumps("outer"), Some(Vec::new()));
        assert_eq!(jumps("direct"), Some(Vec::new()));
        // `inner` brings its own hop: visited first, then not twice.
        assert_eq!(jumps("pair"), None);
        for unfollowable in ["named", "ported", "stranger", "loop", "twice"] {
            assert_eq!(jumps(unfollowable), None, "{unfollowable}");
        }

        let entries = config.entries();
        let entry = |alias: &str| entries.iter().find(|e| e.alias == alias).unwrap().clone();
        assert_eq!(entry("box").jumps, ["outer", "inner"]);
        assert!(entry("named").jumps.is_empty());
        assert!(config.import_limitations("box").is_empty());
        assert!(config.import_limitations("direct").is_empty());
        assert_eq!(config.import_limitations("named"), ["proxyjump"]);
        assert_eq!(config.import_limitations("stranger"), ["proxyjump"]);
    }

    #[test]
    fn keyword_equals_value_and_patterns_read_as_ssh_reads_them() {
        let entries =
            config("Host=web web-*\n  HostName=w.example\nHost !bad *\n  User u\n").entries();
        assert_eq!(entries[0].host_name, "w.example");
        assert_eq!(entries[0].user.as_deref(), Some("u"));
        assert!(patterns_match(&["web-*".into()], "web-1"));
        assert!(!patterns_match(&["*".into(), "!bad".into()], "bad"));
        assert!(patterns_match(&["h?st".into()], "host"));
    }
}
