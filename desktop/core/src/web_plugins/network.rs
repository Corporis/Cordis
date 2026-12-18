//! The native page host's HTTP transport. A request gets a single system curl
//! process, an exact consented URL and no browser cookies or redirects.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use url::Url;
use uuid::Uuid;

const MAX_EVENT: u64 = 256 * 1024;
const MAX_PROCESSES: usize = 16;
static RUNNING: AtomicUsize = AtomicUsize::new(0);

struct Slot;

impl Slot {
    fn take() -> Result<Self, &'static str> {
        RUNNING
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                (count < MAX_PROCESSES).then_some(count + 1)
            })
            .map(|_| Self)
            .map_err(|_| "unavailable")
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct Network {
    stream: Arc<Mutex<Option<Arc<Stream>>>>,
}

struct Stream {
    id: Uuid,
    url: Url,
    pending: AtomicBool,
    /// The page worker that asked. Each view has its own, and starts what it asked for.
    owner: std::thread::ThreadId,
    cancelled: AtomicBool,
    child: Mutex<Option<Child>>,
    _slot: Slot,
}

impl Network {
    pub(super) fn write(url: &Url, method: &str, body: Option<&Value>) -> Result<(), &'static str> {
        let _slot = Slot::take()?;
        let output = curl(url, Some((method, body)))
            .and_then(Child::wait_with_output)
            .map_err(|_| "unavailable")?;
        if output.status.success()
            && std::str::from_utf8(&output.stdout)
                .ok()
                .and_then(|code| code.parse::<u16>().ok())
                .is_some_and(|code| (200..300).contains(&code))
        {
            Ok(())
        } else {
            Err("unavailable")
        }
    }

    pub(super) fn prepare(&self, url: Url) -> Result<Uuid, &'static str> {
        let mut stream = self.stream.lock().unwrap();
        if stream.as_ref().is_some_and(|stream| !stream.orphaned()) {
            return Err("streamLimit");
        }
        let id = Uuid::new_v4();
        *stream = Some(Arc::new(Stream {
            id,
            url,
            pending: AtomicBool::new(true),
            owner: std::thread::current().id(),
            cancelled: AtomicBool::new(false),
            child: Mutex::default(),
            _slot: Slot::take()?,
        }));
        Ok(id)
    }

    pub(super) fn close(&self, id: Option<Uuid>) -> bool {
        let mut state = self.stream.lock().unwrap();
        if !state.as_ref().is_some_and(|stream| id.is_none_or(|id| id == stream.id)) {
            return false;
        }
        if let Some(stream) = state.take() {
            stream.cancel();
        }
        true
    }

    pub(super) fn reply_queued(
        &self,
        allowed: impl Fn(&str) -> bool + Send + 'static,
        event: impl Fn(Value, bool) -> bool + Send + 'static,
    ) {
        let stream = {
            let mut state = self.stream.lock().unwrap();
            let Some(stream) = state.clone() else { return };
            if stream.orphaned() {
                *state = None;
                return;
            }
            stream
        };
        if !stream.pending.swap(false, Ordering::Relaxed) {
            return;
        }
        let state = self.stream.clone();
        let id = stream.id;
        let task =
            std::thread::Builder::new().name("cordis-plugin-stream".into()).spawn(move || {
                let deliver = |value| {
                    allowed(stream.url.as_str())
                        && !stream.cancelled.load(Ordering::Acquire)
                        && event(json!({"stream":id,"type":"data","payload":value}), false)
                };
                let result = if allowed(stream.url.as_str()) {
                    stream.read(deliver)
                } else {
                    Err(invalid())
                };
                let mut active = state.lock().unwrap();
                if active.as_ref().is_some_and(|stream| stream.id == id) {
                    let kind = if result.is_ok() { "end" } else { "error" };
                    event(json!({"stream":id,"type":kind}), true);
                    *active = None;
                }
            });
        if task.is_err() {
            self.close(Some(id));
        }
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        self.close(None);
    }
}

impl Stream {
    /// Asked for by a view that closed before its reply went out. The view
    /// that opened since never heard this stream's id.
    fn orphaned(&self) -> bool {
        self.pending.load(Ordering::Relaxed) && self.owner != std::thread::current().id()
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(child) = &mut *self.child.lock().unwrap() {
            let _ = child.kill();
        }
    }

    fn read(&self, deliver: impl Fn(Value) -> bool) -> io::Result<()> {
        let output: ChildStdout = {
            let mut slot = self.child.lock().unwrap();
            if self.cancelled.load(Ordering::Acquire) {
                return Err(invalid());
            }
            let mut child = curl(&self.url, None)?;
            let output = child.stdout.take().ok_or_else(invalid)?;
            *slot = Some(child);
            output
        };
        let mut reader = BufReader::new(output);
        let result = headers(&mut reader).and_then(|()| events(&mut reader, deliver));
        if result.is_err() {
            self.cancel();
        }
        let child = self.child.lock().unwrap().take();
        let status = child.ok_or_else(invalid)?.wait()?;
        result.and_then(|()| status.success().then_some(()).ok_or_else(invalid))
    }
}

/// An event stream's: unbuffered, its headers read, and a peer that is
/// gone found by TCP keepalive. Never by its pace: a stream is quiet
/// between events, and a server's keep-alive comment every 15 s is far
/// under any byte rate curl would hold it to (`--speed-limit`), which ended
/// a quiet stream every minute and made the plugin reconnect.
const STREAM_ARGS: [&str; 6] =
    ["--no-buffer", "--include", "--header", "Accept: text/event-stream", "--keepalive-time", "30"];

fn curl(url: &Url, write: Option<(&str, Option<&Value>)>) -> io::Result<Child> {
    let stream = write.is_none();
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("/usr/bin/curl");
        command.env_clear();
        command
    };
    #[cfg(windows)]
    let mut command = {
        use std::{os::windows::process::CommandExt, path::PathBuf};
        let system = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| io::Error::other("Windows system directory is unavailable."))?;
        let mut command = Command::new(system.join("System32").join("curl.exe"));
        command.env_clear().env("SystemRoot", system).creation_flags(0x08000000);
        command
    };
    command.args([
        "--disable",
        "--silent",
        "--no-location",
        "--globoff",
        "--noproxy",
        "*",
        "--proto",
        if url.scheme() == "https" { "=https" } else { "=http" },
        "--connect-timeout",
        "5",
        "--max-time",
        if stream { "86400" } else { "5" },
        "--config",
        "-",
    ]);
    if stream {
        command.args(STREAM_ARGS);
    } else if let Some((method, body)) = write {
        let discard = if cfg!(windows) { "NUL" } else { "/dev/null" };
        command.args(["--request", method, "--output", discard, "--write-out", "%{http_code}"]);
        if body.is_some() {
            command.args(["--header", "Content-Type: application/json"]);
        }
    }
    let mut child =
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    // Pass the endpoint over stdin to keep query values out of process arguments.
    let url = url.as_str().replace('\\', "\\\\").replace('"', "\\\"");
    let written = (|| {
        let mut input = child.stdin.take().ok_or_else(invalid)?;
        writeln!(input, "url = \"{url}\"")?;
        if let Some((_, Some(body))) = write {
            let body = body.to_string().replace('\\', "\\\\").replace('"', "\\\"");
            writeln!(input, "data-binary = \"{body}\"")?;
        }
        Ok(())
    })();
    if let Err(error) = written {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(child)
}

fn invalid() -> io::Error {
    io::Error::other("Invalid plugin network response.")
}

fn line(reader: &mut impl BufRead, buffer: &mut Vec<u8>, limit: u64) -> io::Result<usize> {
    buffer.clear();
    let read = reader.take(limit + 1).read_until(b'\n', buffer)?;
    if read as u64 > limit {
        return Err(invalid());
    }
    if buffer.last() == Some(&b'\n') {
        buffer.pop();
    }
    if buffer.last() == Some(&b'\r') {
        buffer.pop();
    }
    Ok(read)
}

fn headers(reader: &mut impl BufRead) -> io::Result<()> {
    let mut buffer = Vec::new();
    let mut left = 64 * 1024;
    loop {
        let read = line(reader, &mut buffer, left)?;
        left -= read as u64;
        let status = std::str::from_utf8(&buffer)
            .ok()
            .and_then(|line| {
                let (version, rest) = line.split_once(' ')?;
                version
                    .starts_with("HTTP/")
                    .then(|| rest.split(' ').next()?.parse::<u16>().ok())
                    .flatten()
            })
            .ok_or_else(invalid)?;
        let mut sse = false;
        loop {
            let read = line(reader, &mut buffer, left)?;
            if read == 0 {
                return Err(invalid());
            }
            left -= read as u64;
            if buffer.is_empty() {
                break;
            }
            if let Ok(header) = std::str::from_utf8(&buffer)
                && let Some((key, value)) = header.split_once(':')
                && key.eq_ignore_ascii_case("content-type")
            {
                sse = value
                    .split(';')
                    .next()
                    .is_some_and(|value| value.trim().eq_ignore_ascii_case("text/event-stream"));
            }
        }
        if !(100..200).contains(&status) {
            return (status == 200 && sse).then_some(()).ok_or_else(invalid);
        }
    }
}

fn events(reader: &mut impl BufRead, deliver: impl Fn(Value) -> bool) -> io::Result<()> {
    let mut buffer = Vec::new();
    let mut data = String::new();
    let mut kind = String::new();
    while line(reader, &mut buffer, MAX_EVENT)? != 0 {
        if buffer.is_empty() {
            if !data.is_empty() {
                data.pop();
                let name = if kind.is_empty() { "message" } else { &kind };
                if !deliver(json!({"event":name,"data":data})) {
                    return Err(invalid());
                }
            }
            data.clear();
            kind.clear();
        } else {
            let text = String::from_utf8_lossy(&buffer);
            let (field, value) = text.split_once(':').unwrap_or((&text, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" => kind = value.to_owned(),
                "data" => {
                    if data.len() + value.len() + 1 > MAX_EVENT as usize {
                        return Err(invalid());
                    }
                    data.push_str(value);
                    data.push('\n');
                }
                _ => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A quiet stream stays open: only its peer's death ends it.
    #[test]
    fn a_stream_is_never_held_to_a_pace() {
        assert!(!STREAM_ARGS.iter().any(|arg| arg.starts_with("--speed")));
        assert!(STREAM_ARGS.contains(&"--keepalive-time"));
    }

    #[test]
    fn accepts_sse_only_after_a_successful_response() {
        let mut source = &b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\n\r\n: heartbeat\r\nevent: queue\r\ndata: one\r\ndata: two\r\n\r\n"[..];
        headers(&mut source).unwrap();
        let found = RefCell::new(Vec::new());
        events(&mut source, |event| {
            found.borrow_mut().push(event);
            true
        })
        .unwrap();
        assert_eq!(found.into_inner(), [json!({"event":"queue","data":"one\ntwo"})]);
        let mut redirect = &b"HTTP/1.1 302 Found\r\nContent-Type: text/event-stream\r\n\r\n"[..];
        assert!(headers(&mut redirect).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_curl_sends_a_registered_loopback_request() {
        use std::{io::BufReader, net::TcpListener, time::Duration};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/events", listener.local_addr().unwrap())).unwrap();
        let mut child = curl(&url, Some(("POST", Some(&json!({"state":"ready"}))))).unwrap();
        listener.set_nonblocking(true).unwrap();
        let start = std::time::Instant::now();
        let (mut socket, _) = loop {
            match listener.accept() {
                Ok(accepted) => break accepted,
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        && start.elapsed() < Duration::from_secs(5) =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("curl did not connect: {error}"),
            }
        };
        // An accepted Windows socket inherits the listener's nonblocking mode.
        socket.set_nonblocking(false).unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut input = BufReader::new(&socket);
        let mut header = String::new();
        input.read_line(&mut header).unwrap();
        assert_eq!(header, "POST /events HTTP/1.1\r\n");
        loop {
            header.clear();
            assert_ne!(input.read_line(&mut header).unwrap(), 0);
            if header == "\r\n" {
                break;
            }
        }
        let mut body = [0; 17];
        input.read_exact(&mut body).unwrap();
        assert_eq!(&body, br#"{"state":"ready"}"#);
        socket.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").unwrap();
        let mut status = String::new();
        child.stdout.take().unwrap().read_to_string(&mut status).unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(status, "204");
    }

    #[test]
    fn a_stream_asked_for_by_a_closed_view_is_not_started_by_the_next() {
        let network = Network::default();
        let url = Url::parse("http://127.0.0.1:9/events").unwrap();
        // The old view's worker was still inside `network.stream` when the view closed.
        std::thread::scope(|scope| {
            scope.spawn(|| network.prepare(url.clone()).unwrap());
        });
        network.reply_queued(
            |_| -> bool { panic!("started") },
            |_, _| -> bool { panic!("delivered") },
        );
        assert!(network.stream.lock().unwrap().is_none());

        std::thread::scope(|scope| {
            scope.spawn(|| network.prepare(url.clone()).unwrap());
        });
        let id = network.prepare(url.clone()).unwrap();
        assert_eq!(network.prepare(url), Err("streamLimit"));
        assert!(network.close(Some(id)));
    }
}
