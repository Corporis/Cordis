//! Which files of a package a page may read, and the script the web view
//! runs before the page. Nothing here opens a view.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use super::PageCall;
use serde_json::{Value, json};

use super::package::MAX_FILE;

pub const MAX_IPC: usize = 1024 * 1024;
const MAX_ID: usize = 64;

/// The host tells a page's call whether its view is on screen: `"true"` or `"false"`.
pub const PAGE_SHOWN: &str = "@host.shown";

/// The host asks a page's call for the tab the page is opened against, as
/// `host.context` answers it. A host word, so it is answered without waiting:
/// the thread that opens the view asks it.
pub const PAGE_CONTEXT: &str = "@host.context";

/// The page's half of the bridge. `cordis.call` returns a promise; the host
/// resolves it with [`dispatch`]. [`bridge_script`] completes it.
const BRIDGE_SCRIPT: &str = r#"
(function () {
  var pending = {};
  var seq = 0;
  var inFlight = 0;
  var eventHandler = null;
  var earlyEvents = [];
  window.cordis = {
    background: false,
    context: null,
    get onEvent() { return eventHandler; },
    set onEvent(handler) {
      eventHandler = handler;
      if (typeof handler !== "function") return;
      var queued = earlyEvents;
      earlyEvents = [];
      for (var i = 0; i < queued.length; i++) this._event(queued[i]);
    },
    _event: function (message) {
      if (typeof eventHandler === "function") eventHandler.call(this, message);
      else if (earlyEvents.length < 64) earlyEvents.push(message);
    },
    _reply: function (message) {
      var item = pending[message.id];
      if (!item) return;
      delete pending[message.id];
      inFlight--;
      if (message.ok) item.resolve(message.payload);
      else item.reject(new Error(message.error || "rejected"));
    },
    call: function (method, payload) {
      if (inFlight >= 32) return Promise.reject(new Error("unavailable"));
      var id = String(++seq);
      var body = JSON.stringify({
        id: id,
        method: String(method),
        payload: payload == null ? null : payload
      });
      if (new TextEncoder().encode(body).length > 1024 * 1024) {
        return Promise.reject(new Error("malformed"));
      }
      return new Promise(function (resolve, reject) {
        pending[id] = { resolve: resolve, reject: reject };
        inFlight++;
        try {
          window.ipc.postMessage(body);
        } catch (error) {
          delete pending[id];
          inFlight--;
          reject(error);
        }
      });
    },
    notify: function (title, body) {
      var id = "notify-" + Date.now().toString(36) + "-" + Math.random().toString(36).slice(2);
      return window.cordis.call("host.notify", { id: id, title: title, body: body || "" });
    },
    ask: function (prompt) { return window.cordis.call("host.ask", prompt); },
    storage: {
      get: function (key) {
        return window.cordis.call("storage.plugin.get", { key: key }).then(function (payload) {
          return payload.value;
        });
      },
      set: function (key, value) {
        return window.cordis.call("storage.plugin.set", { key: key, value: value });
      }
    },
    stream: function (url) { return window.cordis.call("network.stream", { url: url }); },
    closeStream: function (stream) {
      return window.cordis.call("network.closeStream", { stream: stream });
    },
    status: function (item) { return window.cordis.call("host.status", item); },
    reconnect: function () {
      return window.cordis.call("host.reconnect", {}).then(function (payload) {
        window.cordis.context = payload;
        return payload;
      });
    }
  };
  window.ipc.postMessage("cordis.ready");
})();
"#;

/// Installed in the page before its own scripts: the bridge, whether the page
/// is a background one or a popup, and `cordis.context` — the tab it is opened
/// against, or `null` when `call` does not say.
pub fn bridge_script(call: &dyn PageCall, background: bool, popup: bool) -> String {
    let context = settled(&call.call(PAGE_CONTEXT, "null")).unwrap_or(Value::Null);
    let mut script = String::from(BRIDGE_SCRIPT);
    if background {
        script.push_str("window.cordis.background = true;\n");
    }
    if popup {
        script.push_str("window.cordis.panelPopup = true;\n");
    }
    script.push_str(&format!(
        "window.cordis.context = {};\n",
        super::script_safe(&context.to_string())
    ));
    script
}

/// `plugin://localhost/` plus the entry's path inside `root`.
pub fn page_url(root: &Path, entry: &Path) -> Option<String> {
    let relative = entry.strip_prefix(root).ok()?;
    if relative.as_os_str().is_empty() {
        return None;
    }
    let mut url = String::from("plugin://localhost");
    for component in relative.components() {
        let Component::Normal(part) = component else { return None };
        let text = part.to_str()?;
        if !ordinary(text) {
            return None;
        }
        url.push('/');
        for byte in text.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.') {
                url.push(byte as char);
            } else {
                url.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    Some(url)
}

/// A navigation the page is allowed to start. Only this package's scheme.
pub fn navigation_allowed(url: &str) -> bool {
    relative_path(url).is_some()
}

/// The bytes at `uri`, when `uri` names a regular file inside `root`.
pub fn read_asset(root: &Path, uri: &str) -> Option<(&'static str, Vec<u8>)> {
    let relative = relative_path(uri)?;
    let mut path = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else { return None };
        path.push(part);
        let meta = std::fs::symlink_metadata(&path).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
    }
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    let root = std::fs::canonicalize(root).ok()?;
    let file = std::fs::canonicalize(&path).ok()?;
    if !file.starts_with(&root) {
        return None;
    }
    let opened = std::fs::File::open(&path).ok()?;
    let mut bytes = Vec::new();
    opened.take(MAX_FILE + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_FILE {
        return None;
    }
    Some((mime(&path), bytes))
}

/// Turns one `postMessage` body into the script that settles its promise.
/// `None` when the body names no call to answer.
pub fn dispatch(body: &str, call: &dyn PageCall) -> Option<String> {
    if body.len() > MAX_IPC {
        return None;
    }
    let value: Value = serde_json::from_str(body).ok()?;
    let id = value.get("id").and_then(Value::as_str)?;
    if !reply_id(id) {
        return None;
    }
    let Some(method) = value.get("method").and_then(Value::as_str) else {
        return Some(reply(id, &json!({"ok": false, "error": "malformed"}).to_string()));
    };
    if method.len() > MAX_ID {
        return Some(reply(id, &json!({"ok": false, "error": "malformed"}).to_string()));
    }
    // Methods under the host's prefix are the host's: a page that sends one is refused.
    if method.starts_with(crate::plugins::HOST_KEYS) {
        return Some(reply(id, &json!({"ok": false, "error": "unknown method"}).to_string()));
    }
    let payload = match value.get("payload") {
        None | Some(Value::Null) => "null".to_owned(),
        Some(payload) => serde_json::to_string(payload).unwrap_or_else(|_| "null".to_owned()),
    };
    if payload.len() > MAX_IPC {
        return Some(reply(id, &json!({"ok": false, "error": "malformed"}).to_string()));
    }
    Some(reply(id, &call.call(method, &payload)))
}

/// A reply of `unavailable` when the call could not be started. It does not
/// enter the host: the thread that draws the window may be the caller.
pub fn unavailable(body: &str) -> Option<String> {
    if body.len() > MAX_IPC {
        return None;
    }
    let value: Value = serde_json::from_str(body).ok()?;
    let id = value.get("id").and_then(Value::as_str)?;
    if !reply_id(id) {
        return None;
    }
    Some(reply(id, r#"{"ok":false,"error":"unavailable"}"#))
}

/// `cordis._event` for one JSON value the host already serialised.
pub fn event_script(message: &str) -> String {
    format!("window.cordis&&window.cordis._event({})", super::script_safe(message))
}

fn reply(id: &str, gateway: &str) -> String {
    let message = match settled(gateway) {
        Ok(payload) => json!({"id": id, "ok": true, "payload": payload}),
        Err(error) => json!({"id": id, "ok": false, "error": error}),
    };
    format!("window.cordis&&window.cordis._reply({})", super::script_safe(&message.to_string()))
}

/// What a gateway answer (`{ok, value|error}`) settles to.
fn settled(gateway: &str) -> Result<Value, String> {
    let parsed: Value = serde_json::from_str(gateway).unwrap_or(Value::Null);
    if parsed.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        return Ok(parsed.get("value").cloned().unwrap_or(Value::Null));
    }
    Err(parsed.get("error").and_then(Value::as_str).unwrap_or("malformed").to_owned())
}

fn reply_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && !id.chars().any(char::is_control)
}

fn ordinary(text: &str) -> bool {
    !text.is_empty() && text != "." && text != ".." && !text.contains('\0') && !text.contains('\\')
}

/// The path inside the package, with the query and fragment removed.
fn relative_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("plugin://localhost")?;
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let decoded = percent_decode(rest)?;
    if decoded.contains('\0') || decoded.contains('\\') {
        return None;
    }
    let trimmed = decoded.trim_start_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let mut path = PathBuf::new();
    for component in Path::new(trimmed).components() {
        match component {
            Component::Normal(part) => {
                let text = part.to_str()?;
                if !ordinary(text) {
                    return None;
                }
                path.push(part);
            }
            _ => return None,
        }
    }
    (!path.as_os_str().is_empty()).then_some(path)
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = from_hex(*bytes.get(index + 1)?)?;
            let low = from_hex(*bytes.get(index + 2)?)?;
            out.push((high << 4) | low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn from_hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    struct Echo;

    impl PageCall for Echo {
        fn call(&self, method: &str, payload: &str) -> String {
            if method == "bad" {
                return r#"{"ok":false,"error":"refused"}"#.to_owned();
            }
            json!({"ok": true, "value": {"method": method, "payload": payload}}).to_string()
        }
    }

    fn scratch() -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cordis-serve-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_page_url_is_the_only_navigation_and_it_reads_the_file() {
        let root = scratch();
        std::fs::create_dir(root.join("web")).unwrap();
        std::fs::write(root.join("web/app.js"), "cordis.call('host.context')").unwrap();
        let entry = root.join("web/app.js");
        let url = page_url(&root, &entry).unwrap();
        assert_eq!(url, "plugin://localhost/web/app.js");
        assert!(navigation_allowed(&url));
        assert!(!navigation_allowed("https://example.com/"));
        assert!(!navigation_allowed("plugin://localhost/%2e%2e/secret"));
        assert!(!navigation_allowed("plugin://localhost/web/../../etc/passwd"));
        assert!(!navigation_allowed("file:///etc/passwd"));
        let (kind, bytes) = read_asset(&root, &url).unwrap();
        assert_eq!(kind, "text/javascript; charset=utf-8");
        assert_eq!(bytes, b"cordis.call('host.context')");
        assert!(read_asset(&root, "plugin://localhost/missing.js").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_symlink_a_dot_and_an_oversize_file_are_refused() {
        let root = scratch();
        std::fs::write(root.join("note.txt"), "ok").unwrap();
        let huge = root.join("huge.bin");
        std::fs::File::create(&huge).unwrap().set_len(MAX_FILE + 1).unwrap();
        assert!(read_asset(&root, "plugin://localhost/huge.bin").is_none());
        assert!(read_asset(&root, "plugin://localhost/./note.txt").is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("note.txt"), root.join("link.txt")).unwrap();
            assert!(read_asset(&root, "plugin://localhost/link.txt").is_none());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_call_comes_back_as_a_reply_and_a_tag_is_escaped() {
        let script =
            dispatch(r#"{"id":"1","method":"host.context","payload":{"name":"<b>"}}"#, &Echo)
                .unwrap();
        assert!(script.starts_with("window.cordis&&window.cordis._reply("));
        assert!(script.contains(r#"\u003cb>"#));
        assert!(!script.contains("<b>"));
        assert!(script.contains("host.context"));
        let refused = dispatch(r#"{"id":"2","method":"bad","payload":null}"#, &Echo).unwrap();
        assert!(refused.contains(r#""ok":false"#));
        assert!(refused.contains("refused"));
        assert!(dispatch("[]", &Echo).is_none());
        let forged = dispatch(r#"{"id":"3","method":"@host.shown","payload":true}"#, &Echo);
        assert!(forged.unwrap().contains("unknown method"));
        assert!(bridge_script(&Echo, false, false).contains("window.ipc.postMessage"));
        let event = event_script(r#"{"type":"command","id":"a<b"}"#);
        assert!(event.contains(r#"\u003c"#));
        assert!(!event.contains("<b"));
        let asked = dispatch(r#"{"id":"4","method":"@host.context","payload":null}"#, &Echo);
        assert!(asked.unwrap().contains("unknown method"));
    }

    /// A call that answers the host's context question, or refuses it.
    struct Opened(Option<Value>);

    impl PageCall for Opened {
        fn call(&self, method: &str, _payload: &str) -> String {
            match (&self.0, method == PAGE_CONTEXT) {
                (Some(context), true) => json!({"ok": true, "value": context}).to_string(),
                _ => json!({"ok": false, "error": "unknown method"}).to_string(),
            }
        }
    }

    #[test]
    fn the_bridge_starts_with_the_tab_the_page_was_opened_against() {
        let tab =
            Opened(Some(json!({"hostID": "h", "hostLabel": "<b>lab</b>", "connected": true})));
        let script = bridge_script(&tab, false, false);
        assert!(script.contains(r#""hostLabel":"\u003cb>lab\u003c/b>""#), "{script}");
        assert!(!script.contains("<b>"));
        assert!(!script.contains("window.cordis.background = true"));
        assert!(!script.contains("panelPopup"));
        assert!(bridge_script(&tab, true, false).contains("window.cordis.background = true;"));
        assert!(bridge_script(&tab, false, true).contains("window.cordis.panelPopup = true;"));
        assert!(
            bridge_script(&Opened(None), false, false).contains("window.cordis.context = null;")
        );
    }

    /// The script run as a page would run it: a resolved reconnect replaces
    /// the context, a refused one leaves it.
    #[test]
    fn reconnecting_replaces_the_context_the_page_reads() {
        use boa_engine::{Context, Source};

        const PAGE: &str = r#"
            var window = this;
            var posted = [];
            window.ipc = { postMessage: function (body) { posted.push(body); } };
            function TextEncoder() {}
            TextEncoder.prototype.encode = function (text) { return { length: text.length }; };
        "#;
        let mut js = Context::default();
        let mut run = |source: &str| {
            let value = js.eval(Source::from_bytes(source)).unwrap();
            js.run_jobs().unwrap();
            value.to_string(&mut js).unwrap().to_std_string_escaped()
        };
        run(PAGE);
        let tab = Opened(Some(json!({"hostLabel": "lab", "connected": false})));
        run(&bridge_script(&tab, false, false));
        assert_eq!(
            run("window.cordis.context.hostLabel + window.cordis.context.connected"),
            "labfalse"
        );
        run("window.cordis.reconnect();
             window.cordis._reply({id: '1', ok: true, payload: {hostLabel: 'lab', connected: true}})");
        assert_eq!(run("String(window.cordis.context.connected)"), "true");
        run("window.cordis.reconnect().catch(function () {});
             window.cordis._reply({id: '2', ok: false, error: 'unavailable'})");
        assert_eq!(run("String(window.cordis.context.connected)"), "true");
        assert_eq!(run("JSON.parse(posted[1]).method"), "host.reconnect");
    }
}
