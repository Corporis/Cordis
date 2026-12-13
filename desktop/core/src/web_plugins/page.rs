//! The page runner. One JavaScript context on the page's own thread:
//! Boa's context is not `Send`. The only way out is `__cordis_call`.
//! HTML is read for its scripts; it is not laid out.

use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;

use boa_engine::{Context, JsResult, JsString, JsValue, NativeFunction, Source, js_string};
use serde_json::{Value, json};

use super::gateway::Bridge;

const MAX_HTML: u64 = 1024 * 1024;
const MAX_SCRIPT: usize = 256 * 1024;
const MAX_SCRIPTS: usize = 32;
/// Turns of one loop before the script is stopped. The page thread has no other clock.
const MAX_LOOP: u64 = 1_000_000;

const PRELUDE: &str = r#"
var cordis = {
  onEvent: null,
  _event: function (message) {
    if (typeof this.onEvent === "function") {
      this.onEvent(message);
    }
  },
  call: function (method, payload) {
    var text = JSON.stringify(payload === undefined ? null : payload);
    var raw = __cordis_call(String(method), text);
    var message = JSON.parse(raw);
    if (!message.ok) {
      throw new Error(message.error || "rejected");
    }
    return message.value;
  }
};
"#;

thread_local! {
    static BRIDGE: RefCell<Option<Arc<Bridge>>> = const { RefCell::new(None) };
}

pub enum Event {
    Press(String),
    Command(String),
}

pub struct Session {
    context: Context,
}

impl Session {
    pub fn start(root: &Path, entry: &Path, bridge: Arc<Bridge>) -> Result<Self, &'static str> {
        let _entered = enter(&bridge);
        let mut context = Context::default();
        context.runtime_limits_mut().set_loop_iteration_limit(MAX_LOOP);
        context
            .register_global_builtin_callable(
                js_string!("__cordis_call"),
                2,
                NativeFunction::from_fn_ptr(cordis_call),
            )
            .map_err(|_| "script failed")?;
        eval(&mut context, PRELUDE)?;
        for script in scripts(root, entry)? {
            eval(&mut context, &script)?;
        }
        Ok(Self { context })
    }

    pub fn event(&mut self, bridge: &Arc<Bridge>, message: &Value) -> Result<(), &'static str> {
        let _entered = enter(bridge);
        let text = serde_json::to_string(message).unwrap_or_else(|_| "null".to_owned());
        eval(&mut self.context, &format!("cordis._event({})", super::script_safe(&text)))
    }
}

pub fn serve(root: &Path, entry: &Path, bridge: Arc<Bridge>, rx: std::sync::mpsc::Receiver<Event>) {
    let mut session = match Session::start(root, entry, Arc::clone(&bridge)) {
        Ok(session) => session,
        Err(error) => {
            bridge.fail(shown(error));
            return;
        }
    };
    while let Ok(event) = rx.recv() {
        let message = match event {
            Event::Press(id) => json!({"type": "panel", "id": id}),
            Event::Command(id) => json!({"type": "command", "id": id}),
        };
        if let Err(error) = session.event(&bridge, &message) {
            bridge.fail(shown(error));
            return;
        }
    }
}

fn shown(error: &str) -> &str {
    match error {
        "forbidden" | "missing" | "too large" | "malformed" | "unreadable" => error,
        _ => "script failed",
    }
}

fn eval(context: &mut Context, source: &str) -> Result<(), &'static str> {
    context.eval(Source::from_bytes(source)).map(|_| ()).map_err(|_| "script failed")
}

struct Entered;

impl Drop for Entered {
    fn drop(&mut self) {
        BRIDGE.with(|slot| *slot.borrow_mut() = None);
    }
}

fn enter(bridge: &Arc<Bridge>) -> Entered {
    BRIDGE.with(|slot| *slot.borrow_mut() = Some(Arc::clone(bridge)));
    Entered
}

fn cordis_call(_this: &JsValue, args: &[JsValue], _context: &mut Context) -> JsResult<JsValue> {
    let method = args
        .first()
        .and_then(JsValue::as_string)
        .map(|text| text.to_std_string_lossy())
        .unwrap_or_default();
    let payload = match args.get(1).and_then(JsValue::as_string) {
        Some(text) => text.to_std_string_lossy(),
        None => "null".to_owned(),
    };
    let raw = BRIDGE.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|_| !method.starts_with(crate::plugins::HOST_KEYS))
            .map(|bridge| bridge.call(&method, &payload))
            .unwrap_or_else(|| r#"{"ok":false,"error":"unavailable"}"#.to_owned())
    });
    Ok(JsString::from(raw.as_str()).into())
}

fn scripts(root: &Path, entry: &Path) -> Result<Vec<String>, &'static str> {
    let html = read_html(entry)?;
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    let mut found = Vec::new();
    while let Some(at) = lower[from..].find("<script") {
        let start = from + at;
        let end = start + lower[start..].find('>').ok_or("malformed")?;
        let header = &lower[start..end];
        let original = &html[start..end];
        from = end + 1;
        if !runnable(header) {
            if !header.trim_end().ends_with('/') {
                from = skip_close(&lower, from)?;
            }
            continue;
        }
        if let Some(src) = attr(original, header, "src") {
            found.push(read_script(root, entry, src)?);
            if !header.trim_end().ends_with('/') {
                from = skip_close(&lower, from)?;
            }
        } else {
            let close = lower[from..].find("</script>").ok_or("malformed")?;
            let body = &html[from..from + close];
            if body.len() > MAX_SCRIPT {
                return Err("too large");
            }
            found.push(body.to_owned());
            from += close + "</script>".len();
        }
        if found.len() > MAX_SCRIPTS {
            return Err("too large");
        }
    }
    Ok(found)
}

fn runnable(header: &str) -> bool {
    match attr(header, header, "type") {
        None => true,
        Some(
            "text/javascript"
            | "application/javascript"
            | "text/ecmascript"
            | "application/ecmascript",
        ) => true,
        Some(_) => false,
    }
}

fn attr<'a>(original: &'a str, lower: &str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=");
    let mut search = 0;
    while let Some(at) = lower[search..].find(&needle) {
        let abs = search + at;
        let boundary = abs == 0
            || lower.as_bytes()[abs - 1].is_ascii_whitespace()
            || lower.as_bytes()[abs - 1] == b'<';
        search = abs + needle.len();
        if !boundary {
            continue;
        }
        return Some(value(&original[search..]));
    }
    None
}

fn value(after_equals: &str) -> &str {
    let bytes = after_equals.as_bytes();
    if bytes.first().is_some_and(|byte| *byte == b'"' || *byte == b'\'') {
        let quote = bytes[0] as char;
        let rest = &after_equals[1..];
        let end = rest.find(quote).unwrap_or(rest.len());
        &rest[..end]
    } else {
        let end = after_equals.find(char::is_whitespace).unwrap_or(after_equals.len());
        &after_equals[..end]
    }
}

fn skip_close(lower: &str, from: usize) -> Result<usize, &'static str> {
    let close = lower[from..].find("</script>").ok_or("malformed")?;
    Ok(from + close + "</script>".len())
}

fn read_html(entry: &Path) -> Result<String, &'static str> {
    let meta = std::fs::symlink_metadata(entry).map_err(|_| "missing")?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("missing");
    }
    if meta.len() > MAX_HTML {
        return Err("too large");
    }
    let bytes = std::fs::read(entry).map_err(|_| "unreadable")?;
    if bytes.len() > MAX_HTML as usize {
        return Err("too large");
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn read_script(root: &Path, entry: &Path, src: &str) -> Result<String, &'static str> {
    if src.is_empty()
        || src.starts_with('/')
        || src.starts_with('\\')
        || src.contains('\\')
        || src.contains(':')
        || src.contains('?')
        || src.contains('#')
    {
        return Err("forbidden");
    }
    let mut path = entry.parent().unwrap_or(root).to_path_buf();
    for part in src.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err("forbidden");
        }
        path.push(part);
    }
    if !path.starts_with(root) {
        return Err("forbidden");
    }
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if !matches!(ext, "js" | "mjs") {
        return Err("forbidden");
    }
    let meta = std::fs::symlink_metadata(&path).map_err(|_| "missing")?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("forbidden");
    }
    if meta.len() > MAX_SCRIPT as u64 {
        return Err("too large");
    }
    let bytes = std::fs::read(&path).map_err(|_| "unreadable")?;
    if bytes.len() > MAX_SCRIPT {
        return Err("too large");
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use cordis_plugin::Tab;
    use cordis_plugin::testing::{Blank, FakeHost};
    use cordis_ui::panel::Item;

    use super::*;
    use crate::web_plugins::manifest::{Contribution, Kind, Manifest};

    fn open_bridge() -> Arc<Bridge> {
        let host = Arc::new(FakeHost::default());
        let manifest = Manifest {
            id: "dev.example.jobs".into(),
            name: "Jobs".into(),
            symbol: "puzzlepiece.extension".into(),
            summary: String::new(),
            entrypoint: "web/index.html".into(),
            storage: true,
            network_urls: Vec::new(),
            network_writes: false,
            settings_url: None,
            companion: false,
            devices: false,
            standalone_status_panel: false,
            contributions: vec![Contribution { id: "panel/jobs".into(), kind: Kind::Panel }],
        };
        let tab = Tab {
            host_id: "host.1".into(),
            host_label: "Build".into(),
            lease: None,
            host,
            surface: Blank::shared(),
            files: None,
        };
        Bridge::open(
            &manifest,
            tab.host.clone(),
            Some(&tab),
            Default::default(),
            Default::default(),
        )
    }

    fn page(html: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let root = crate::web_plugins::package::scratch();
        std::fs::create_dir_all(root.join("web")).unwrap();
        let entry = root.join("web/index.html");
        std::fs::write(&entry, html).unwrap();
        (root, entry)
    }

    #[test]
    fn a_script_sets_the_panel_and_a_module_is_not_run() {
        let (root, entry) = page(
            r#"<script type="module">throw new Error("no");</script>
               <script src="app.js"></script>"#,
        );
        std::fs::write(
            root.join("web/app.js"),
            r#"cordis.call("panel.set", {rows:[[{type:"text", text:"ok"}]]});"#,
        )
        .unwrap();
        let bridge = open_bridge();
        Session::start(&root, &entry, Arc::clone(&bridge)).unwrap();
        let Item::Text { text, .. } = &bridge.panel().rows[0][0] else { panic!("text") };
        assert_eq!(text, "ok");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_thrown_script_and_a_remote_source_are_one_warning() {
        let (root, entry) = page(r#"<script>throw new Error("nope");</script>"#);
        let bridge = open_bridge();
        let (_tx, rx) = std::sync::mpsc::channel();
        serve(&root, &entry, Arc::clone(&bridge), rx);
        let Item::Text { text, .. } = &bridge.panel().rows[0][1] else { panic!("warning") };
        assert_eq!(text, "script failed");
        let _ = std::fs::remove_dir_all(&root);

        let (root, entry) = page(r#"<script src="https://example.com/a.js"></script>"#);
        let bridge = open_bridge();
        let (_tx, rx) = std::sync::mpsc::channel();
        serve(&root, &entry, Arc::clone(&bridge), rx);
        let Item::Text { text, .. } = &bridge.panel().rows[0][1] else { panic!("warning") };
        assert_eq!(text, "forbidden");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_loop_that_never_ends_is_stopped_and_the_host_word_is_refused() {
        let (root, entry) = page("<script>while (true) {}</script>");
        let bridge = open_bridge();
        assert_eq!(Session::start(&root, &entry, bridge).err(), Some("script failed"));
        let _ = std::fs::remove_dir_all(&root);

        let (root, entry) = page(
            r#"<script>
                try { cordis.call("@host.shown", true); } catch (error) {}
                try { cordis.call("host.copyText", {text: "taken"}); } catch (error) {
                    cordis.call("panel.set", {rows:[[{type:"text", text:error.message}]]});
                }
            </script>"#,
        );
        let bridge = open_bridge();
        Session::start(&root, &entry, Arc::clone(&bridge)).unwrap();
        let Item::Text { text, .. } = &bridge.panel().rows[0][0] else { panic!("text") };
        assert_eq!(text, "permissionDenied");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dropping_the_sender_ends_the_page_thread() {
        let (root, entry) = page("<p></p>");
        let kept = root.clone();
        let bridge = open_bridge();
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || serve(&root, &entry, bridge, rx));
        drop(tx);
        handle.join().unwrap();
        let _ = std::fs::remove_dir_all(kept);
    }
}
