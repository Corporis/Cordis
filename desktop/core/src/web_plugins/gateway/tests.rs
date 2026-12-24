use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cordis_plugin::testing::{Blank, FakeHost};
use cordis_plugin::{BoxFuture, Host, Status, Tab, TerminalTarget};
use serde_json::{Value, json};

use super::{Bridge, INTERACTION_WINDOW, Indicators};
use crate::web_plugins::manifest::{Contribution, Kind, Manifest};

fn manifest(storage: bool) -> Manifest {
    Manifest {
        id: "dev.example.jobs".into(),
        name: "Jobs".into(),
        symbol: "puzzlepiece.extension".into(),
        summary: String::new(),
        entrypoint: "web/index.html".into(),
        storage,
        network_urls: Vec::new(),
        network_writes: false,
        settings_url: None,
        companion: false,
        devices: false,
        standalone_status_panel: false,
        contributions: vec![Contribution { id: "panel/jobs".into(), kind: Kind::Panel }],
    }
}

fn open_bridge(storage: bool) -> (Arc<Bridge>, Arc<FakeHost>, Arc<Blank>) {
    let host = Arc::new(FakeHost::default());
    let surface = Blank::shared();
    let tab = Tab {
        host_id: "host.1".into(),
        host_label: "Build".into(),
        lease: None,
        host: host.clone(),
        surface: surface.clone(),
        files: None,
    };
    (
        Bridge::open(
            &manifest(storage),
            tab.host.clone(),
            Some(&tab),
            Default::default(),
            Default::default(),
        ),
        host,
        surface,
    )
}

fn value_of(raw: &str) -> Value {
    let parsed: Value = serde_json::from_str(raw).unwrap();
    assert!(parsed["ok"].as_bool().unwrap(), "{raw}");
    parsed["value"].clone()
}

#[test]
fn standalone_panel_gets_the_latest_snapshot_and_only_subscribed_updates() {
    use crate::web_plugins::PageCall;
    let host = Arc::new(FakeHost::default());
    let manifest = manifest(false);
    let shared = Arc::default();
    let background =
        Bridge::open(&manifest, host.clone(), None, Default::default(), Default::default())
            .share_status_panel(Arc::clone(&shared), false);
    let panel = Bridge::open(&manifest, host, None, Default::default(), Default::default())
        .share_status_panel(shared, true);
    let publish = |revision| {
        let payload = json!({"frame":{"revision":revision}}).to_string();
        value_of(&background.call("host.panelState", &payload))
    };
    publish(1);
    assert!(panel.take_events().is_empty());
    assert_eq!(value_of(&panel.call("host.panelState", "null"))["frame"]["revision"], 1);
    publish(2);
    publish(3);
    assert_eq!(panel.take_events(), [r#"{"type":"panelState"}"#]);
    assert_eq!(value_of(&panel.call("host.panelState", "null"))["frame"]["revision"], 3);
    panel.activate("task-7");
    assert_eq!(serde_json::from_str::<Value>(&panel.take_events()[0]).unwrap()["token"], "task-7");
    assert_eq!(value_of(&panel.call("host.retryPanel", "null")), Value::Null);
    assert_eq!(
        serde_json::from_str::<Value>(&background.take_events()[0]).unwrap()["type"],
        "retryPanel"
    );
    panel.page_closed();
    publish(4);
    assert!(panel.take_events().is_empty());
    assert_eq!(value_of(&panel.call("host.panelState", "null"))["frame"]["revision"], 4);
    publish(5);
    assert_eq!(panel.take_events(), [r#"{"type":"panelState"}"#]);
    assert_eq!(value_of(&panel.call("host.panelState", "null"))["frame"]["revision"], 5);
}

#[test]
fn native_notification_schedules_a_receipt_without_asking_a_question() {
    let host = Arc::new(FakeHost::default());
    let mut manifest = manifest(false);
    manifest.contributions.push(Contribution { id: "status/jobs".into(), kind: Kind::StatusBar });
    let bridge =
        Bridge::open(&manifest, host.clone(), None, Default::default(), Default::default());
    let payload =
        r#"{"id":"hub-note","activation":"job-1","title":"Jobs","body":"Ready","sound":false}"#;
    assert_eq!(value_of(&bridge.call("host.notify", payload)), Value::Null);
    assert_eq!(host.spawned.load(Ordering::SeqCst), 1);
    assert!(host.asked.lock().unwrap().is_empty());
    assert!(host.notices.lock().unwrap().is_empty(), "a notification is not also a note");
    let unnamed = r#"{"title":"Jobs","body":"Ready"}"#;
    assert!(bridge.call("host.notify", unnamed).contains("malformed"));
}

#[test]
fn status_requires_its_contribution_and_keeps_the_last_valid_meter() {
    let (bridge, host, _) = open_bridge(false);
    let payload = r#"{"label":"Build queue","ribbon":{"width":61,"thickness":7,"sweep":true},"segments":[{"color":16777215,"weight":2},{"color":42,"weight":1}]}"#;
    assert!(bridge.call("host.status", payload).contains("permissionDenied"));
    let mut manifest = manifest(false);
    manifest.contributions.push(Contribution { id: "status/jobs".into(), kind: Kind::StatusBar });
    let state: Arc<Mutex<Option<Status>>> = Arc::default();
    let bridge = Bridge::open(&manifest, host, None, state.clone(), Default::default());
    assert_eq!(value_of(&bridge.call("host.status", payload)), Value::Null);
    assert!(
        bridge
            .call("host.status", r#"{"segments":[{"color":42,"weight":-1}]}"#)
            .contains("malformed")
    );
    assert_eq!(
        *state.lock().unwrap(),
        Some(Status {
            label: "Build queue".into(),
            segments: vec![(16777215, 1.0), (42, 0.5)],
            ribbon_size: Some((61.0, 7.0)),
            ribbon_sweep: true,
            ribbon_transition: false,
            ribbon_idle_color: None,
            ribbon_pulses: vec![(0.0, 0.0); 2],
            hidden: false,
        })
    );
}

#[test]
fn tab_indicators_require_a_contribution_and_belong_to_the_reporting_page() {
    let (bridge, host, _) = open_bridge(false);
    let payload = r#"[{"target":{"host":"test.local","terminal":"/dev/ttys001"},"color":42,"label":"Running"}]"#;
    assert!(bridge.call("host.tabIndicators", payload).contains("permissionDenied"));
    let mut manifest = manifest(false);
    manifest.contributions.push(Contribution { id: "tabs/jobs".into(), kind: Kind::TabIndicator });
    let state = Indicators::default();
    let bridge = Bridge::open(&manifest, host.clone(), None, Default::default(), state.clone());
    let other = Bridge::open(&manifest, host, None, Default::default(), state.clone());
    assert_eq!(value_of(&bridge.call("host.tabIndicators", payload)), Value::Null);
    assert_eq!(value_of(&other.call("host.tabIndicators", payload)), Value::Null);
    assert!(
        bridge.call("host.tabIndicators", &payload.replace("42", "16777216")).contains("malformed")
    );
    assert_eq!(state.lock().unwrap().len(), 2);
    drop(bridge);
    let marks = state.lock().unwrap();
    assert_eq!(marks.len(), 1);
    assert_eq!(
        marks.values().next().unwrap()[&TerminalTarget::new("test.local", "s001")].color,
        42
    );
}

#[test]
fn a_panel_can_request_focus_but_a_background_page_cannot() {
    let (bridge, host, _) = open_bridge(false);
    let payload = r#"{"target":{"host":"test.local","terminal":"/dev/ttys001"}}"#;
    assert!(bridge.call("host.focus", payload).contains("permissionDenied"));
    bridge.interacted();
    assert_eq!(value_of(&bridge.call("host.focus", payload)), json!({"focused":"none"}));
    assert!(bridge.call("host.focus", r#"{"directory":"/tmp/../etc"}"#).contains("malformed"));
    let background =
        Bridge::open(&manifest(false), host, None, Default::default(), Default::default());
    assert!(background.call("host.focus", payload).contains("permissionDenied"));
    assert!(bridge.call("host.openSettings", "{}").contains("permissionDenied"));
    assert!(background.call("host.panelHeight", r#"{"height":96}"#).contains("permissionDenied"));
    assert!(background.call("host.dismissPanel", "{}").contains("permissionDenied"));
    assert_eq!(value_of(&bridge.call("host.panelHeight", r#"{"height":96}"#)), Value::Null);
    assert!(bridge.call("host.panelHeight", r#"{"height":721}"#).contains("malformed"));
    assert_eq!(crate::web_plugins::PageCall::panel_height(&*bridge), Some(96.0));
    assert_eq!(value_of(&bridge.call("host.dismissPanel", "{}")), Value::Null);
}

/// A host that records what a page had it copy and show, and keeps two keys.
#[derive(Default)]
struct Desk {
    inner: FakeHost,
    copied: Mutex<Vec<String>>,
    revealed: Mutex<Vec<String>>,
}

impl Host for Desk {
    fn spawn(&self, task: BoxFuture<()>) {
        self.inner.spawn(task);
    }
    fn sleep(&self, duration: Duration) -> BoxFuture<()> {
        self.inner.sleep(duration)
    }
    fn refresh(&self) {
        self.inner.refresh();
    }
    fn open_url(&self, url: &str) -> Result<(), String> {
        self.inner.open_url(url)
    }
    fn get(&self, key: &str) -> Option<String> {
        self.inner.get(key)
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        let kept = self.inner.kept.lock().unwrap();
        let room = kept.len() < 2 || kept.contains_key(key);
        drop(kept);
        if room { self.inner.set(key, value) } else { Err("full".into()) }
    }
    fn confirm(&self, title: &str, verb: &str) -> BoxFuture<bool> {
        self.inner.confirm(title, verb)
    }
    fn copy_text(&self, text: String) {
        self.copied.lock().unwrap().push(text);
    }
    fn reveal_file(&self, path: String) -> BoxFuture<bool> {
        self.revealed.lock().unwrap().push(path);
        Box::pin(async { false })
    }
}

fn desk_bridge(panel: bool) -> (Arc<Bridge>, Arc<Desk>) {
    let host = Arc::new(Desk::default());
    let tab = Tab {
        host_id: "host.1".into(),
        host_label: "Build".into(),
        lease: None,
        host: host.clone(),
        surface: Blank::shared(),
        files: None,
    };
    let bridge = Bridge::open(
        &manifest(true),
        host.clone(),
        panel.then_some(&tab),
        Default::default(),
        Default::default(),
    );
    (bridge, host)
}

#[test]
fn the_clipboard_and_the_finder_answer_only_a_press_the_person_made() {
    let (bridge, host) = desk_bridge(true);
    let copy = r#"{"text":"job\u001b]52;c;x\u0007 one\r\n\tdone"}"#;
    let reveal = r#"{"path":"/tmp/job.log"}"#;
    assert!(bridge.call("host.copyText", copy).contains("permissionDenied"));
    assert!(bridge.call("host.revealFile", reveal).contains("permissionDenied"));

    // A press the host delivered opens a short window.
    bridge.interacted();
    assert_eq!(value_of(&bridge.call("host.copyText", copy)), Value::Null);
    assert_eq!(*host.copied.lock().unwrap(), ["job]52;c;x one\n\tdone"]);
    *bridge.web.pressed.lock().unwrap() =
        Instant::now().checked_sub(INTERACTION_WINDOW + Duration::from_secs(1));
    assert!(bridge.call("host.copyText", copy).contains("permissionDenied"));

    // A click inside a page on screen never passes through the host.
    assert_eq!(value_of(&bridge.call(crate::web_plugins::PAGE_SHOWN, "true")), Value::Null);
    assert_eq!(value_of(&bridge.call("host.copyText", copy)), Value::Null);
    // The answer is the same whether or not the file is there.
    assert_eq!(value_of(&bridge.call("host.revealFile", reveal)), Value::Null);
    assert_eq!(*host.revealed.lock().unwrap(), ["/tmp/job.log"]);
    for path in ["/tmp/../etc/passwd", "/tmp/..", "relative.log"] {
        let payload = json!({ "path": path }).to_string();
        assert!(bridge.call("host.revealFile", &payload).contains("malformed"));
    }
    assert_eq!(host.revealed.lock().unwrap().len(), 1);
    bridge.call(crate::web_plugins::PAGE_SHOWN, "false");
    assert!(bridge.call("host.revealFile", reveal).contains("permissionDenied"));

    // A background page has no view of its own to be at.
    let (background, host) = desk_bridge(false);
    background.call(crate::web_plugins::PAGE_SHOWN, "true");
    assert!(background.call("host.copyText", copy).contains("permissionDenied"));
    assert!(background.call("host.revealFile", reveal).contains("permissionDenied"));
    assert!(host.copied.lock().unwrap().is_empty());
    // A press on the list the host draws for it is the person at the pointer.
    background.interacted();
    assert_eq!(value_of(&background.call("host.copyText", copy)), Value::Null);
    assert_eq!(host.copied.lock().unwrap().len(), 1);
}

#[test]
fn a_string_the_host_would_not_keep_is_refused() {
    let (bridge, host) = desk_bridge(true);
    let set = |key: &str| {
        bridge.call("storage.plugin.set", &json!({"key": key, "value": "v"}).to_string())
    };
    assert!(set("one").contains("true"));
    assert!(set("two").contains("true"));
    assert!(set("three").contains("refused"));
    assert_eq!(host.get("three"), None);
    assert!(set("one").contains("true"));
    // The host's word is the answer, not what a read finds afterwards: a
    // refused write of the value already kept is still refused.
    *host.inner.refuse.lock().unwrap() = Some("The disk is full.".into());
    assert!(set("one").contains("refused"));
}

#[test]
fn a_companion_needs_its_permission_and_the_persons_grant() {
    let host = Arc::new(FakeHost::default());
    let open = |companion: bool| {
        let manifest = Manifest {
            settings_url: Some("example-app://settings".into()),
            companion,
            ..manifest(false)
        };
        Bridge::open(&manifest, host.clone(), None, Default::default(), Default::default())
    };
    let undeclared = open(false);
    assert!(undeclared.call("host.settingsSnapshot", "null").contains("permissionDenied"));
    let declared = open(true);
    assert!(declared.call("host.settingsSnapshot", "null").contains("consentDenied"));
    host.granted.lock().unwrap().push("example-app://settings".into());
    assert_eq!(value_of(&declared.call("host.settingsSnapshot", "null")), Value::Null);
    assert!(undeclared.call("host.settingsSnapshot", "null").contains("permissionDenied"));
    {
        assert!(undeclared.call("host.ensureCompanion", "null").contains("permissionDenied"));
        assert_eq!(value_of(&declared.call("host.ensureCompanion", "null")), Value::Null);
        host.granted.lock().unwrap().clear();
        assert!(declared.call("host.ensureCompanion", "null").contains("consentDenied"));
    }
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_page_writes_only_when_its_manifest_declares_writing() {
    let url = "http://127.0.0.1:9/jobs";
    let host = Arc::new(FakeHost::default());
    host.granted.lock().unwrap().push(url.into());
    let open = |network_writes: bool| {
        let manifest =
            Manifest { network_urls: vec![url.into()], network_writes, ..manifest(false) };
        Bridge::open(&manifest, host.clone(), None, Default::default(), Default::default())
    };
    let post = json!({"url": url, "body": {}}).to_string();
    let reader = open(false);
    assert!(reader.call("network.post", &post).contains("permissionDenied"));
    assert!(reader.call("network.put", &post).contains("permissionDenied"));
    // Declared, and the grant withdrawn: the person said no.
    let writer = open(true);
    host.granted.lock().unwrap().clear();
    assert!(writer.call("network.post", &post).contains("consentDenied"));
}

#[test]
fn reconnect_returns_the_new_terminal_context_only_when_the_surface_recovers() {
    let (bridge, _, surface) = open_bridge(false);
    assert!(bridge.call("host.reconnect", "{}").contains("unavailable"));
    assert_eq!(value_of(&bridge.call("host.context", "{}"))["connected"], false);
    *surface.tty.lock().unwrap() = Some("/dev/ttys021".into());
    surface.reconnects.store(true, Ordering::SeqCst);
    let context = value_of(&bridge.call("host.reconnect", "{}"));
    assert_eq!(context["connected"], true);
    assert_eq!(context["shellLabel"], "/dev/ttys021");
}

#[test]
fn the_host_reads_the_pages_context_and_a_page_without_a_tab_has_no_host() {
    let (bridge, _, surface) = open_bridge(false);
    *surface.tty.lock().unwrap() = Some("pts/1".into());
    let read = value_of(&bridge.call(crate::web_plugins::PAGE_CONTEXT, "null"));
    assert_eq!(read, value_of(&bridge.call("host.context", "null")));
    assert_eq!(
        read,
        json!({"hostID": "host.1", "hostLabel": "Build", "shellLabel": "pts/1", "connected": false})
    );
    let background = Bridge::open(
        &manifest(false),
        Arc::new(FakeHost::default()),
        None,
        Default::default(),
        Default::default(),
    );
    assert_eq!(
        value_of(&background.call("host.context", "null")),
        json!({"hostLabel": "", "shellLabel": "", "connected": false})
    );
}

#[test]
fn storage_notify_ask_and_context_stay_inside_the_grant() {
    let (bridge, _host, _surface) = open_bridge(false);
    let refused = bridge.call("storage.plugin.get", r#"{"key":"token"}"#);
    assert!(refused.contains("refused"), "{refused}");

    let (bridge, host, surface) = open_bridge(true);
    assert!(
        bridge.call("storage.plugin.set", r#"{"key":"token","value":"native"}"#).contains("true")
    );
    assert_eq!(
        value_of(&bridge.call("storage.plugin.get", r#"{"key":"token"}"#))["value"],
        "native"
    );
    assert_eq!(host.get("token").as_deref(), Some("native"));

    // A note in the window is not the system's notification, and asks nothing.
    let note = r#"{"title":"Done","body":"Built","activation":"job-1"}"#;
    assert_eq!(value_of(&bridge.call("host.notice", note)), Value::Null);
    assert_eq!(
        host.notices.lock().unwrap()[0],
        cordis_plugin::Notice {
            title: "Done".into(),
            body: "Built".into(),
            activation: Some("job-1".into())
        }
    );
    assert!(bridge.call("host.notice", r#"{"body":"no title"}"#).contains("malformed"));
    // The system's notification is for a status contribution, and names itself.
    assert!(bridge.call("host.notify", r#"{"title":"Done"}"#).contains("permissionDenied"));

    host.allow.store(true, Ordering::SeqCst);
    let answer = value_of(&bridge.call("host.ask", r#"{"title":"End?","verb":"End"}"#));
    assert_eq!(answer["action"], 1);
    assert_eq!(host.asked.lock().unwrap()[0].1, "End");

    *surface.tty.lock().unwrap() = Some("pts/1".into());
    let context = value_of(&bridge.call("host.context", "null"));
    assert_eq!(context["hostID"], "host.1");
    assert_eq!(context["hostLabel"], "Build");
    assert_eq!(context["shellLabel"], "pts/1");
    assert_eq!(context["connected"], false);
    bridge.set_connected(true);
    assert_eq!(value_of(&bridge.call("host.context", "null"))["connected"], true);

    // No host grants documents: the method is not there to call.
    assert!(bridge.call("document.read", r#"{"handle":"doc-1"}"#).contains("unknown method"));

    let denied =
        if cfg!(any(target_os = "macos", windows)) { "permissionDenied" } else { "unavailable" };
    assert!(bridge.call("network.stream", r#"{"url":"https://example.com"}"#).contains(denied));
    assert!(bridge.call("host.reconnect", "null").contains("unavailable"));
    assert!(bridge.call("no.such", "null").contains("unknown method"));
}

#[test]
fn panel_set_replaces_the_inspector_and_a_bad_one_does_not() {
    let (bridge, host, _) = open_bridge(false);
    let raw = bridge.call("panel.set", r#"{"rows":[[{"type":"text","text":"one"}]],"toolbar":[]}"#);
    assert!(raw.contains("true"), "{raw}");
    assert_eq!(bridge.panel().rows.len(), 1);
    assert_eq!(host.refreshed(), 1);
    let bad = bridge.call("panel.set", r#"{"rows":[[{"type":"widget"}]]}"#);
    assert!(bad.contains("malformed"), "{bad}");
    assert_eq!(bridge.panel().rows.len(), 1);
    let nested = format!(r#"{{"rows":{}}}"#, "[".repeat(20) + &"]".repeat(20));
    assert!(bridge.call("panel.set", &nested).contains("malformed"));
}

/// `host.notifyDevices`: refused without the permission, refused when
/// malformed, and limited per page so a loop does not flood the phone.
#[test]
fn notices_for_other_devices_need_the_permission_and_are_limited() {
    let notice = |id: &str| json!({"id": id, "title": "Turn complete", "body": ""}).to_string();
    let error = |raw: String| serde_json::from_str::<Value>(&raw).unwrap()["error"].clone();
    let host = Arc::new(FakeHost::default());
    let refused =
        Bridge::open(&manifest(false), host.clone(), None, Default::default(), Default::default());
    assert_eq!(error(refused.call("host.notifyDevices", &notice("n-1"))), "permissionDenied");

    let allowed = Manifest { devices: true, ..manifest(false) };
    let bridge = Bridge::open(&allowed, host.clone(), None, Default::default(), Default::default());
    assert_eq!(error(bridge.call("host.notifyDevices", r#"{"title":"no id"}"#)), "malformed");
    let aimed = |target: Value| json!({"id":"t","title":"Ask","target":target}).to_string();
    let bad_target = json!({"host":"arrhenius","terminal":"pts/3"});
    assert_eq!(error(bridge.call("host.notifyDevices", &aimed(bad_target))), "malformed");
    for n in 0..super::host_calls::DEVICE_NOTICES {
        value_of(&bridge.call("host.notifyDevices", &notice(&format!("n-{n}"))));
    }
    assert_eq!(error(bridge.call("host.notifyDevices", &notice("one-too-many"))), "tooMany");
    let sent = host.device_notices.lock().unwrap();
    assert_eq!(sent.len(), super::host_calls::DEVICE_NOTICES);
    assert!(sent.iter().all(|(_, target)| target.is_none()));
    let later = Instant::now() + super::host_calls::DEVICE_NOTICE_SPAN;
    assert!(bridge.room_for_device_notice(later), "the span passed: room again");
}

/// A notice names the terminal a tap on the phone opens, as `host.focus`
/// names one.
#[test]
fn a_notice_for_other_devices_carries_the_terminal_it_opens() {
    let host = Arc::new(FakeHost::default());
    let allowed = Manifest { devices: true, ..manifest(false) };
    let bridge = Bridge::open(&allowed, host.clone(), None, Default::default(), Default::default());
    let target = json!({"host":"arrhenius","terminal":"/dev/pts/3"});
    value_of(
        &bridge.call(
            "host.notifyDevices",
            &json!({"id":"n","title":"Ask","target":target}).to_string(),
        ),
    );
    let sent = host.device_notices.lock().unwrap();
    assert_eq!(sent[0].1, Some(TerminalTarget::new("arrhenius", "/dev/pts/3")));
}

/// What the Mac writes into a notice, the phone reads back as the same
/// terminal; anything else opens nothing.
#[test]
fn a_notice_s_terminal_survives_the_trip_to_the_phone() {
    use crate::web_plugins::{notice_mac, notice_target, notice_target_json};
    for (host, terminal) in [("arrhenius", "/dev/pts/3"), ("mac-mini.local", "/dev/ttys004")] {
        let target = TerminalTarget::new(host, terminal);
        let raw = notice_target_json(&target, None);
        assert_eq!((notice_target(&raw), notice_mac(&raw)), (Some(target.clone()), None));
        let raw = notice_target_json(&target, Some("studio.local"));
        assert_eq!(notice_target(&raw), Some(target));
        assert_eq!(notice_mac(&raw).as_deref(), Some("studio.local"));
    }
    assert_eq!(notice_target(r#"{"host":"arrhenius","terminal":"pts/3"}"#), None);
    assert_eq!(notice_target(r#"{"host":"Arr Henius","terminal":"/dev/pts/3"}"#), None);
    assert_eq!(notice_target("not json"), None);
    assert_eq!(notice_mac(r#"{"mac":"-oProxyCommand=x"}"#), None);
}
