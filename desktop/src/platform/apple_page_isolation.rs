//! What keeps a page off the network: the policy its files are served
//! with, the constructors taken away before its scripts run, and WebKit's
//! content rule list, which blocks network-scheme loads whatever starts them.
//!
//! The list compiles asynchronously, once a process. A page's first
//! navigation waits for it, and a page whose list did not compile is never
//! navigated at all. The same on a Mac and an iPhone: both are WebKit.
//! Beside it, where a page's view goes that wry does not put it: out of
//! the window, and on an iPhone, at its frame.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_foundation::{NSError, NSString};
use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore};
#[cfg(target_os = "ios")]
use wry::WebViewExtIOS as _;
#[cfg(target_os = "macos")]
use wry::WebViewExtMacOS as _;

/// Sent with every response the page's scheme answers, the page itself
/// included. `frame-src 'none'` refuses a frame loaded from any URL; an
/// `about:blank` or `srcdoc` frame loads nothing and inherits this policy.
pub(super) const CSP: &str = "default-src 'none'; script-src plugin: 'unsafe-inline'; \
style-src plugin: 'unsafe-inline'; img-src plugin:; font-src plugin:; \
connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; \
form-action 'none'";

/// The content rule list a plugin page runs under. It names the network
/// schemes; `plugin:`, `about:`, `data:` and `blob:` match none.
const RULES: &str = r#"[{"trigger":{"url-filter":"^https?://"},"action":{"type":"block"}},{"trigger":{"url-filter":"^wss?://"},"action":{"type":"block"}},{"trigger":{"url-filter":"^ftp://"},"action":{"type":"block"}}]"#;
const RULES_ID: &str = "CordisPluginNetworkIsolation-v1";

const LOG: &str = "cordis-desktop: plugin page";

/// One compilation a process, and whoever is waiting on it.
#[derive(Debug, PartialEq)]
enum Gate<T, W> {
    Idle,
    Compiling(Vec<W>),
    Ready(T),
    /// For the rest of the process: the list is a constant, so a second try
    /// would fail the same way.
    Failed(String),
}

#[derive(Debug, PartialEq)]
enum Step<T, W> {
    /// The first to ask: the caller starts the compilation. `waiter` is held.
    Compile,
    /// Held until the compilation settles.
    Wait,
    Go(T, W),
    Refuse(String),
}

impl<T: Clone, W> Gate<T, W> {
    fn ask(&mut self, waiter: W) -> Step<T, W> {
        match self {
            Self::Idle => {
                *self = Self::Compiling(vec![waiter]);
                Step::Compile
            }
            Self::Compiling(waiting) => {
                waiting.push(waiter);
                Step::Wait
            }
            Self::Ready(list) => Step::Go(list.clone(), waiter),
            Self::Failed(error) => Step::Refuse(error.clone()),
        }
    }

    /// Everyone who waited, to be let through or turned away with `result`.
    /// A gate that is not compiling keeps the answer it has.
    fn settle(&mut self, result: Result<T, String>) -> Vec<W> {
        if !matches!(self, Self::Compiling(_)) {
            return Vec::new();
        }
        let next = match result {
            Ok(list) => Self::Ready(list),
            Err(error) => Self::Failed(error),
        };
        match std::mem::replace(self, next) {
            Self::Compiling(waiting) => waiting,
            _ => Vec::new(),
        }
    }
}

type Rules = Retained<WKContentRuleList>;
/// Weak: a view closed while the list compiles is simply not there to load.
type Waiter = (Weak<wry::WebView>, String);

thread_local! {
    /// The main thread's: every caller holds its marker, and WebKit answers there.
    static GATE: RefCell<Gate<Rules, Waiter>> = const { RefCell::new(Gate::Idle) };
}

/// Navigates `view`, which has loaded nothing yet, to `url` with the rule
/// list on it: now when the list is compiled, otherwise when it is. An
/// error means the view will never load.
pub(super) fn load(
    view: &Rc<wry::WebView>,
    url: String,
    mtm: MainThreadMarker,
) -> Result<(), String> {
    let step = GATE.with_borrow_mut(|gate| gate.ask((Rc::downgrade(view), url)));
    match step {
        // The borrow is over: WebKit may answer before `compile` returns.
        Step::Compile => compile(mtm),
        Step::Wait => Ok(()),
        Step::Go(rules, (_, url)) => start(view, &rules, &url),
        Step::Refuse(error) => Err(error),
    }
}

/// Whether no page will load in this process: a view that waited on a list
/// that failed stays hidden.
pub(super) fn refused() -> bool {
    GATE.with_borrow(|gate| matches!(gate, Gate::Failed(_)))
}

fn compile(mtm: MainThreadMarker) -> Result<(), String> {
    // The block owns nothing: no view, so no cycle through WebKit's copy.
    let done = RcBlock::new(|rules: *mut WKContentRuleList, error: *mut NSError| {
        if MainThreadMarker::new().is_none() {
            // WebKit answers on the main thread. Anywhere else the gate
            // cannot be reached, and the pages stay unloaded.
            eprintln!("{LOG}: content rule list answered off the main thread");
            return;
        }
        // SAFETY: each pointer is nil or an object alive for this call;
        // `retain` keeps the list past it.
        let result = unsafe { Retained::retain(rules) }.ok_or_else(|| {
            let reason = unsafe { error.as_ref() }.map_or_else(
                || "none".to_owned(),
                |error| error.localizedDescription().to_string(),
            );
            format!("content rule list: {reason}")
        });
        settled(result);
    });
    // SAFETY: on the main thread (`mtm`), with non-nil arguments. The store
    // copies the block, whose signature is the one the method declares.
    let store = unsafe { WKContentRuleListStore::defaultStore(mtm) };
    let Some(store) = store else {
        let error = "content rule list: no store".to_owned();
        // Only the caller waits: it asked first, on this thread, just now.
        drop(GATE.with_borrow_mut(|gate| gate.settle(Err(error.clone()))));
        return Err(error);
    };
    unsafe {
        store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
            Some(&NSString::from_str(RULES_ID)),
            Some(&NSString::from_str(RULES)),
            Some(&done),
        );
    }
    Ok(())
}

fn settled(result: Result<Rules, String>) {
    let waiting = GATE.with_borrow_mut(|gate| gate.settle(result.clone()));
    for (view, url) in waiting {
        let Some(view) = view.upgrade() else { continue };
        let started =
            result.as_ref().map_err(Clone::clone).and_then(|rules| start(&view, rules, &url));
        if let Err(error) = started {
            eprintln!("{LOG}: {error}");
            let _ = view.set_visible(false);
        }
    }
}

/// Main thread only: both callers hold or have checked its marker.
fn start(view: &wry::WebView, rules: &WKContentRuleList, url: &str) -> Result<(), String> {
    // SAFETY: on the main thread; the web view's own content controller and
    // a compiled list, both retained for the call.
    unsafe { view.manager().addContentRuleList(rules) };
    view.load_url(url).map_err(|error| error.to_string())
}

/// Takes a page nobody sees out of the window. A web view in a window is
/// tied to its display: each change of the window's state — in front or
/// behind, the display asleep or another one plugged in — has WebKit start
/// and stop that display's refresh callbacks for it, though an unseen page
/// draws nothing. Out of the window it is tied to none, and its scripts,
/// calls and replies go on as before. Main thread only.
pub(super) fn detach(view: &wry::WebView) {
    let webview = view.webview();
    // SAFETY: on the main thread (the caller's); `removeFromSuperview` is
    // the view's own method, and wry keeps the view alive after it.
    unsafe {
        let _: () = objc2::msg_send![&*webview, removeFromSuperview];
    }
}

/// Puts the page at `rect`, in the points of the view it is a child of.
/// wry places a child only on a Mac: on an iPhone it fills its parent and
/// follows its size, over the whole window. Main thread only.
#[cfg(target_os = "ios")]
pub(super) fn set_frame(view: &wry::WebView, rect: cordis_ui::Rect) {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    let frame = CGRect::new(
        CGPoint::new(f64::from(rect.x), f64::from(rect.y)),
        CGSize::new(f64::from(rect.width.max(0.0)), f64::from(rect.height.max(0.0))),
    );
    let webview = view.webview();
    // SAFETY: on the main thread (the caller's); UIView's own methods, with
    // an NSUInteger mask (none) and a CGRect.
    unsafe {
        let _: () = objc2::msg_send![&*webview, setAutoresizingMask: 0usize];
        let _: () = objc2::msg_send![&*webview, setFrame: frame];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `url-filter` of the kind the list uses: an anchor, literals, `?`.
    fn matches(filter: &str, url: &str) -> bool {
        let filter: Vec<char> = filter.strip_prefix('^').expect("anchored").chars().collect();
        fn rest(filter: &[char], url: &[char]) -> bool {
            match filter {
                [] => true,
                [c, '?', tail @ ..] => {
                    (url.first() == Some(c) && rest(tail, &url[1..])) || rest(tail, url)
                }
                [c, tail @ ..] => url.first() == Some(c) && rest(tail, &url[1..]),
            }
        }
        rest(&filter, &url.to_ascii_lowercase().chars().collect::<Vec<_>>())
    }

    fn filters() -> Vec<String> {
        let rules: serde_json::Value = serde_json::from_str(RULES).expect("valid JSON");
        rules
            .as_array()
            .expect("an array of rules")
            .iter()
            .map(|rule| {
                assert_eq!(rule["action"], serde_json::json!({ "type": "block" }));
                assert_eq!(rule["trigger"].as_object().map(|trigger| trigger.len()), Some(1));
                rule["trigger"]["url-filter"].as_str().expect("a url filter").to_owned()
            })
            .collect()
    }

    #[test]
    fn the_rules_block_the_network_and_nothing_a_page_is_made_of() {
        let filters = filters();
        assert_eq!(filters, ["^https?://", "^wss?://", "^ftp://"]);
        let blocked = |url: &str| filters.iter().any(|filter| matches(filter, url));
        for url in [
            "http://example.com/",
            "https://example.com/a.js",
            "HTTPS://EXAMPLE.COM/",
            "ws://example.com/",
            "wss://example.com/socket",
            "ftp://example.com/file",
        ] {
            assert!(blocked(url), "{url}");
        }
        for url in [
            "plugin://localhost/index.html",
            "about:blank",
            "about:srcdoc",
            "data:text/plain,https://example.com/",
            "blob:plugin://localhost/5f0c",
        ] {
            assert!(!blocked(url), "{url}");
        }
    }

    #[test]
    fn the_policy_refuses_every_frame_and_connection() {
        let directives: Vec<&str> = CSP.split(';').map(str::trim).collect();
        for directive in ["default-src 'none'", "connect-src 'none'", "frame-src 'none'"] {
            assert!(directives.contains(&directive), "{directive}");
        }
    }

    #[test]
    fn the_first_page_compiles_and_the_rest_wait_for_it() {
        let mut gate = Gate::<u8, &str>::Idle;
        assert_eq!(gate.ask("first"), Step::Compile);
        assert_eq!(gate.ask("second"), Step::Wait);
        assert_eq!(gate.ask("third"), Step::Wait);
        assert_eq!(gate.settle(Ok(7)), ["first", "second", "third"]);
        assert_eq!(gate.ask("fourth"), Step::Go(7, "fourth"));
        assert_eq!(gate, Gate::Ready(7));
    }

    #[test]
    fn a_failed_compilation_turns_every_page_away() {
        let mut gate = Gate::<u8, &str>::Idle;
        assert_eq!(gate.ask("first"), Step::Compile);
        assert_eq!(gate.ask("second"), Step::Wait);
        assert_eq!(gate.settle(Err("bad".to_owned())), ["first", "second"]);
        assert_eq!(gate.ask("third"), Step::Refuse("bad".to_owned()));
        assert_eq!(gate.ask("fourth"), Step::Refuse("bad".to_owned()));
        assert_eq!(gate, Gate::Failed("bad".to_owned()));
    }

    #[test]
    fn a_second_answer_changes_nothing() {
        let mut gate = Gate::<u8, &str>::Idle;
        assert!(gate.settle(Ok(1)).is_empty());
        assert_eq!(gate, Gate::Idle);
        assert_eq!(gate.ask("first"), Step::Compile);
        assert_eq!(gate.settle(Ok(2)), ["first"]);
        assert!(gate.settle(Err("late".to_owned())).is_empty());
        assert_eq!(gate, Gate::Ready(2));
    }
}
