//! One HTTPS request through the system's curl, with every secret — a
//! header, a body, a proxy's password — handed over on its standard input
//! as a configuration, never on its command line, where every account on
//! the machine could read it.
//!
//! Redirects are not followed: a redirect is an answer the caller reads.

use std::io::Write as _;
use std::process::{Command, Stdio};

/// What came back. The headers are the final response's, names lowercased.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Answer {
    /// The first header of that name.
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers.iter().find(|(key, _)| *key == name).map(|(_, value)| value.as_str())
    }
}

/// A request to send.
#[derive(Debug, Clone, Default)]
pub struct Request<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: Vec<(&'a str, &'a str)>,
    pub body: Option<&'a str>,
    /// `http://[user:password@]host:port`, or none to go direct.
    pub proxy: Option<&'a str>,
    /// Seconds before curl gives up on the whole request.
    pub max_time: u32,
}

/// Marks where the headers curl wrote end and the status line it was told
/// to add begins. Never part of an HTTP response.
const TRAILER: &str = "\n--cordis-status--";

pub fn send(request: &Request<'_>) -> Result<Answer, String> {
    let mut config = String::new();
    for (name, value) in &request.headers {
        config.push_str(&format!("header = \"{}: {}\"\n", quoted(name), quoted(value)));
    }
    if let Some(body) = request.body {
        config.push_str(&format!("data = \"{}\"\n", quoted(body)));
    }
    if let Some(proxy) = request.proxy {
        config.push_str(&format!("proxy = \"{}\"\n", quoted(proxy)));
    }
    let max_time = request.max_time.max(1).to_string();
    let head = request.method.eq_ignore_ascii_case("HEAD");
    // By path on a Mac: its sandbox runs only Apple's own programs, and a
    // `curl` earlier on `PATH` (Homebrew's) would be refused.
    let mut command =
        Command::new(if cfg!(target_os = "macos") { "/usr/bin/curl" } else { "curl" });
    command.args(["-sS", "--max-time", &max_time, "--suppress-connect-headers", "-i"]);
    if head {
        command.arg("-I");
    } else {
        command.args(["-X", request.method]);
    }
    let format = format!("{TRAILER}%{{http_code}}");
    command.args(["-w", &format, "--config", "-", request.url]);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("curl: {error}"))?;
    child
        .stdin
        .take()
        .ok_or("curl took no input")?
        .write_all(config.as_bytes())
        .map_err(|error| error.to_string())?;
    let output = child.wait_with_output().map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    parse(&output.stdout)
}

/// A curl configuration value: backslash and quote escaped, and no line
/// break — which would start a setting of its own.
pub(super) fn quoted(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"").replace(['\n', '\r'], "")
}

/// `-i` output: header blocks (an interim `100 Continue` among them), the
/// body, then the status `-w` wrote.
fn parse(output: &[u8]) -> Result<Answer, String> {
    let at = rfind(output, TRAILER.as_bytes()).ok_or("no status")?;
    let status: u16 = std::str::from_utf8(&output[at + TRAILER.len()..])
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .ok_or("no status")?;
    let mut rest = &output[..at];
    let mut headers = Vec::new();
    // Each block starts with a status line; the last one is the answer's.
    while rest.starts_with(b"HTTP/") {
        let (block, after) = match find(rest, b"\r\n\r\n") {
            Some(end) => (&rest[..end], &rest[end + 4..]),
            None => (rest, &rest[rest.len()..]),
        };
        headers = String::from_utf8_lossy(block)
            .lines()
            .skip(1)
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
            .collect();
        rest = after;
    }
    Ok(Answer { status, headers, body: rest.to_vec() })
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configuration_value_cannot_start_a_setting_of_its_own() {
        assert_eq!(quoted("a\"b\\c\nheader = x"), "a\\\"b\\\\cheader = x");
    }

    #[test]
    fn the_final_answer_is_read_past_an_interim_one() {
        let output = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/2 200\r\nService-Public-Key: abc\r\ncontent-type: text/plain\r\n\r\nbody\nmore\n--cordis-status--200";
        let answer = parse(output).unwrap();
        assert_eq!(answer.status, 200);
        assert_eq!(answer.header("service-public-key"), Some("abc"));
        assert_eq!(answer.body, b"body\nmore");
        let head =
            parse(b"HTTP/2 302\r\nlocation: https://x\r\n\r\n\n--cordis-status--302").unwrap();
        assert_eq!((head.status, head.header("Location")), (302, Some("https://x")));
        assert!(parse(b"nothing").is_err());
    }
}
