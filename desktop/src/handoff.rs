//! Handoff (Decisions/0033): a terminal open on this Mac, continued on
//! another of the person's devices as Safari continues a page.
//!
//! The Mac advertises the terminal in front as a user activity, and serves
//! it over SSH to whoever holds the key the activity carries. Handoff hands
//! an activity only to devices on the same Apple ID, so no device is paired
//! or approved. The Mac is never a host in the library.
//!
//! The phone hears the activity when the person taps it where the system
//! shows Handoff, asks whether to connect, and dials the Mac as a host of
//! this run alone: never saved, gone with its last terminal, its key with it.
//!
//! A notice this Mac sends its person's phone carries the same offer through
//! their iCloud, encrypted (Decisions/0042): a tap there names the terminal it
//! is about, and is shown that one rather than the one in front.
//!
//! What the phone's plugins run beside the shell — a command, the `sftp`
//! subsystem, a forwarded port — arrives on the same connection and is run
//! where the served terminal's shell is (`handoff_relay`), so they see the
//! machine that terminal is on, as they would on this Mac.

use std::net::{Ipv6Addr, SocketAddr};
use std::time::Instant;

use cordis_core::ssh::{Relayed, Request, Served, Server};
use cordis_desktop_core::handoff::{self, LoginKey, Offer, Step};
use cordis_desktop_core::hosts::Host;
use cordis_desktop_core::known_hosts;
use cordis_desktop_core::quick::Preferences;
use cordis_desktop_core::split::PaneId;
use cordis_plugin::FocusRequest;
use gpui::{Context, Window};
use serde_json::{Value, json};

use crate::platform::{self, secrets};
use crate::workspace::Desktop;

/// A Mac this phone continues from, and the terminal it asks for there when
/// a notice named one: `handoff::TERMINAL`'s value.
pub(crate) struct Continued {
    pub(crate) host: Host,
    pub(crate) terminal: Option<String>,
}

const NOT_SHARED: &str = "Could Not Share Terminals";
/// Said in a device's own terminal, which then ends.
const NONE_OPEN: &str = "No terminal is open on this Mac.\r\n";
const NOT_OPEN: &str = "That terminal is not open in Cordis on this Mac.\r\n";
const OPENING: &str = "Opening that session on this Mac\u{2026}\r\n";
/// Clears [`OPENING`] before the terminal's own screen is drawn.
const CLEAR: &str = "\x1b[H\x1b[2J";

/// A device waiting for a terminal no tab here shows, a tmux session's say,
/// and the tab opened to reach it.
struct Waiting {
    served: Served,
    /// [`handoff::TERMINAL`]'s value.
    wanted: String,
    tab: Option<PaneId>,
    since: Instant,
}

/// Serving, while it is on: the listener, the terminals devices have, and
/// what is advertised.
#[derive(Default)]
pub(crate) struct Serving {
    server: Option<Server>,
    /// The one key let in, which the offer carries.
    login: Option<LoginKey>,
    /// The host key a device checks, `SHA256:…`.
    fingerprint: String,
    /// One entry per device attached, so two on one terminal count twice.
    taken: Vec<PaneId>,
    /// Each attached device's connection, and the terminal it was shown:
    /// where what it runs beside the shell is run.
    clients: Vec<(u64, PaneId)>,
    waiting: Vec<Waiting>,
    /// Which start this is: a listener that arrives after Handoff was turned
    /// off and on again is not the one wanted.
    generation: u64,
    /// The activity's `userInfo` as last handed to the Apple services.
    advertised: Option<Value>,
}

impl Desktop {
    /// Serves while Settings says so, and stops when it does not. Asked at
    /// launch, when the Apple services first name this Mac, and when the
    /// setting changes.
    pub(crate) fn follow_handoff(&mut self, cx: &mut Context<Self>) {
        let wanted = cfg!(target_os = "macos") && Preferences::load().handoff;
        if !wanted {
            if self.devices.take().is_some_and(|serving| serving.advertised.is_some()) {
                advertise(None);
            }
            return;
        }
        if self.devices.is_none() && self.local_machine().is_some() {
            self.listen_for_devices(cx);
        }
    }

    fn listen_for_devices(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = cordis_desktop_core::storage::support_dir() else {
            return self.fail(NOT_SHARED, "No app folder.", cx);
        };
        let identity = match handoff::host_identity(&folder) {
            Ok(identity) => identity,
            Err(error) => return self.fail(NOT_SHARED, &error, cx),
        };
        let login = match LoginKey::generate() {
            Ok(login) => login,
            Err(error) => return self.fail(NOT_SHARED, &error, cx),
        };
        let keys = [login.authorized_key()];
        let generation = self.devices_generation + 1;
        self.devices_generation = generation;
        self.devices = Some(Serving {
            generation,
            login: Some(login),
            fingerprint: identity.fingerprint(),
            ..Serving::default()
        });
        let (sender, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
        // Every address, IPv4 included: the phone reaches `<name>.local`.
        let address = SocketAddr::from((Ipv6Addr::UNSPECIFIED, handoff::PORT));
        let listening = self
            .runtime
            .spawn(async move { Server::listen(address, identity, &keys, sender).await });
        cx.spawn(async move |this, cx| {
            let server = match listening.await {
                Ok(Ok(server)) => server,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.devices = None;
                        this.fail(NOT_SHARED, &error.to_string(), cx);
                    });
                    return;
                }
                Err(_) => return,
            };
            let kept = this.update(cx, |this, cx| match &mut this.devices {
                Some(serving) if serving.generation == generation => {
                    serving.server = Some(server);
                    this.sync(cx);
                    true
                }
                _ => false,
            });
            if !matches!(kept, Ok(true)) {
                return;
            }
            while let Some(request) = arrivals.recv().await {
                let handled = this.update(cx, |this, cx| match request {
                    Request::Shell(served) => this.serve_device(served, cx),
                    Request::Relay(relayed) => this.relay_for_device(relayed),
                });
                if handled.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// A device arrived: it is shown the terminal it names, or the one in
    /// front unless another device has it, and keeps it until it leaves.
    fn serve_device(&mut self, served: Served, cx: &mut Context<Self>) {
        if self.devices.is_none() {
            return;
        }
        let named = served.environment.iter().find(|(name, _)| name == handoff::TERMINAL);
        if let Some(wanted) = named.map(|(_, raw)| raw.clone()) {
            // Looked for as the window polls: a tab may have to open first.
            if let Some(serving) = self.devices.as_mut() {
                let since = Instant::now();
                serving.waiting.push(Waiting { served, wanted, tab: None, since });
            }
            return;
        }
        match self.free_terminal() {
            Some(pane) => self.show_device(pane, served, cx),
            None => self.refuse_device(served, NONE_OPEN, 1),
        }
    }

    /// Ends a device's shell with what it is told.
    fn refuse_device(&self, served: Served, why: &'static str, status: u32) {
        self.runtime.spawn(async move {
            let _ = served.to_client.send(why.as_bytes().to_vec()).await;
            served.to_client.end(status).await;
        });
    }

    /// The devices waiting for a terminal by name: each is shown it once it
    /// is found, as a jump on this Mac finds it. One no tab shows has a tab
    /// opened behind the one in front, which a plugin that knows the
    /// terminal takes there (`Attachment::claim_terminal`).
    pub(crate) fn land_waiting_devices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(serving) = self.devices.as_mut() else { return };
        for mut device in std::mem::take(&mut serving.waiting) {
            if device.served.from_client.is_closed() {
                self.close_opened(device.tab, cx);
                continue;
            }
            let target = cordis_desktop_core::web_plugins::notice_target(&device.wanted);
            let here = platform::local_shell()
                && target.as_ref().is_some_and(|target| {
                    self.local_machine().is_some_and(|name| name.eq_ignore_ascii_case(&target.host))
                });
            let found = target.and_then(|target| {
                let target = Some(target);
                self.find_terminal(&FocusRequest { target, directory: None, url: None })
            });
            let opened = device.tab.is_some();
            match handoff::step(found.is_some(), here, opened, device.since.elapsed()) {
                Step::Show => {
                    let Some(pane) = found else { continue };
                    if device.tab != Some(pane) {
                        self.close_opened(device.tab, cx);
                    }
                    self.show_device(pane, device.served, cx);
                    continue;
                }
                Step::Refuse => {
                    self.close_opened(device.tab, cx);
                    self.refuse_device(device.served, NOT_OPEN, handoff::NOT_THERE);
                    continue;
                }
                Step::Open => {
                    device.tab = self.open_behind(window, cx);
                    let to_client = device.served.to_client.clone();
                    self.runtime.spawn(async move {
                        let _ = to_client.send(OPENING.as_bytes().to_vec()).await;
                    });
                }
                Step::Wait => {}
            }
            if let Some(serving) = self.devices.as_mut() {
                serving.waiting.push(device);
            }
        }
    }

    /// Closes a tab opened for a device that it did not come to use.
    fn close_opened(&mut self, tab: Option<PaneId>, cx: &mut Context<Self>) {
        if let Some(tab) = tab {
            self.discard_terminal(tab);
            self.sync(cx);
        }
    }

    /// `served` joined to `pane`, until either goes.
    fn show_device(&mut self, pane: PaneId, served: Served, cx: &mut Context<Self>) {
        let Some(session) = self.terminals.live(pane).map(|pane| pane.session.clone()) else {
            return self.refuse_device(served, NONE_OPEN, 1);
        };
        let client = served.client;
        if let Some(serving) = self.devices.as_mut() {
            serving.taken.push(pane);
            serving.clients.push((client, pane));
        }
        let attached = self.runtime.spawn(async move {
            if served.to_client.send(CLEAR.as_bytes().to_vec()).await.is_ok() {
                handoff::attach(session.share(), served).await;
            }
        });
        cx.spawn(async move |this, cx| {
            let _ = attached.await;
            let _ = this.update(cx, |this, _| {
                if let Some(serving) = this.devices.as_mut() {
                    if let Some(at) = serving.taken.iter().position(|taken| *taken == pane) {
                        serving.taken.remove(at);
                    }
                    serving.clients.retain(|held| *held != (client, pane));
                }
            });
        })
        .detach();
    }

    /// The terminal in front, or the first no other device has.
    fn free_terminal(&self) -> Option<PaneId> {
        let open: Vec<PaneId> = self.terminals.lives().map(|(id, _)| id).collect();
        let in_front = self.shown();
        let taken = self.devices.as_ref().map(|serving| serving.taken.as_slice());
        handoff::choose(&open, in_front, taken.unwrap_or_default()).or(in_front)
    }

    /// A device's command, subsystem or port: run on the connection of the
    /// terminal that device was shown, or ended at once when it was shown
    /// none, or that terminal has nothing beside its shell.
    fn relay_for_device(&mut self, relayed: Relayed) {
        let pane = self.devices.as_ref().and_then(|serving| {
            serving.clients.iter().rev().find(|(client, _)| *client == relayed.client)
        });
        let connection = pane
            .and_then(|(_, pane)| self.terminals.live(*pane))
            .and_then(|live| live.session.connection());
        self.runtime.spawn(cordis_desktop_core::handoff_relay::relay(connection, relayed));
    }

    /// The terminal in front, advertised while it is served; nothing is
    /// advertised otherwise. Asked on every `sync`,
    /// and handed on only when it changed.
    pub(crate) fn advertise_terminal(&mut self) {
        let _doing = cordis_desktop_core::stall::doing("handoff");
        if self.devices.is_none() {
            return;
        }
        let offer = self.terminal_offer().map(|offer| offer.user_info());
        let Some(serving) = self.devices.as_mut() else { return };
        if serving.advertised != offer {
            advertise(offer.as_ref());
            serving.advertised = offer;
        }
    }

    fn terminal_offer(&self) -> Option<Offer> {
        let shown = self.shown().filter(|id| self.is_live(*id))?;
        Some(Offer {
            title: self.title_of(shown).unwrap_or_default(),
            place: self.terminals.host(shown).and_then(|id| {
                self.hosts.iter().find(|host| host.id == id).map(|host| host.display_name())
            }),
            ..self.mac_offer()?
        })
    }

    /// This Mac, offered with no terminal named; `None` while it serves none.
    pub(crate) fn mac_offer(&self) -> Option<Offer> {
        let serving = self.devices.as_ref()?;
        serving.server.as_ref()?;
        let machine = self.local_machine()?.to_owned();
        let tunnel = Some(Preferences::load().handoff_tunnel).filter(|tunnel| !tunnel.is_empty());
        Some(Offer {
            tunnel,
            name: self.computer_name().unwrap_or_else(|| machine.trim_end_matches(".local").into()),
            machine,
            port: handoff::PORT,
            user: std::env::var("USER").ok().filter(|user| !user.is_empty())?,
            host_key: serving.fingerprint.clone(),
            title: String::new(),
            place: None,
            key: serving.login.clone()?,
        })
    }

    /// An offer tapped on this device: asked about, naming the Mac, and
    /// connected to only on a yes. It came through Handoff, so from a
    /// device on this one's Apple ID: nothing is paired or approved.
    pub(crate) fn offered(&mut self, info: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let offer = match Offer::from_user_info(info) {
            Ok(offer) => offer,
            Err(problem) => return self.notice("Could Not Continue", &problem, window),
        };
        let question = offer.question();
        let asker = self.asker(None);
        cx.spawn_in(window, async move |this, cx| {
            if asker.ask(question).await.is_none() {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| this.continue_from(&offer, window, cx));
        })
        .detach();
    }

    /// Connect: the Mac's host key, as the offer names it, is the one
    /// trusted at its address, and its login key is kept for the host; the
    /// Mac is listed for this run; a terminal on it opens, or the one
    /// already open there is shown.
    fn continue_from(&mut self, offer: &Offer, window: &mut Window, cx: &mut Context<Self>) {
        let mac = Continued { host: offer.host(), terminal: None };
        self.continue_on(offer, mac, window, cx);
    }

    /// The terminal a notice named, on the Mac that sent it: the one
    /// already open there, dialled again when it went, or a new one. Not
    /// asked about: the notice was the person's own Mac's, and they tapped it.
    #[cfg(target_os = "ios")]
    pub(crate) fn continue_noticed(
        &mut self,
        offer: &Offer,
        target: &cordis_plugin::TerminalTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let terminal = cordis_desktop_core::web_plugins::notice_target_json(target, None);
        let mac = Continued { host: offer.host_for(target), terminal: Some(terminal) };
        let host = mac.host.clone();
        self.continue_on(offer, mac, window, cx);
        // Another host's is in front when the offer could not be kept.
        let Some(shown) = self.shown().filter(|id| self.terminals.host(*id) == Some(&host.id))
        else {
            return;
        };
        if self.offers_reconnect(shown) {
            self.redial(vec![shown], host, window, cx);
        }
        self.show_terminal(window, cx);
    }

    fn continue_on(
        &mut self,
        offer: &Offer,
        mac: Continued,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = mac.host.id.clone();
        if let Err(problem) = self.trust(offer, mac) {
            let title = format!("Could Not Continue from {}", offer.name);
            return self.notice(&title, &problem, window);
        }
        self.choose_host(&host, window, cx);
    }

    /// `mac` as `offer` has it now, listed: its host key and login key kept.
    pub(crate) fn trust(&mut self, offer: &Offer, mac: Continued) -> Result<(), String> {
        pin(offer).and_then(|()| keep_login(offer, &mac.host.id))?;
        self.continued.retain(|old| old.host.id != mac.host.id);
        self.continued.push(mac);
        self.hosts = self.listed();
        Ok(())
    }

    /// A Mac continued from goes from the list with its last terminal,
    /// and its login key from the keychain.
    pub(crate) fn release_continued(&mut self) {
        let (kept, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.continued)
            .into_iter()
            .partition(|mac| self.terminals.on_host(&mac.host.id).next().is_some());
        self.continued = kept;
        if gone.is_empty() {
            return;
        }
        for Continued { host, .. } in gone {
            if let Err(error) = secrets::forget(secrets::CREDENTIALS, &host.id) {
                eprintln!("cordis-desktop: handoff: {error}");
            }
        }
        self.hosts = self.listed();
    }
}

/// The user activity, current while `offer` is one, and invalidated when
/// it is `None`. A Mac's Apple services hold it; elsewhere nothing does.
fn advertise(offer: Option<&Value>) {
    let request = json!({"action": "advertise", "type": handoff::ACTIVITY, "offer": offer});
    if let Some(Err(error)) = platform::apple_service(&request) {
        eprintln!("cordis-desktop: handoff: {error}");
    }
}

/// The offer's login key, kept where the phone's host reads its key from.
fn keep_login(offer: &Offer, account: &str) -> Result<(), String> {
    let label = format!("Cordis Handoff: {}", offer.name);
    secrets::write(secrets::CREDENTIALS, account, &label, &offer.key.openssh()?)
}

/// The offer's host key, pinned at the Mac's address in place of any
/// other: it came from the person's own Mac through Handoff, and the Mac
/// made a new one only if its folder was lost.
fn pin(offer: &Offer) -> Result<(), String> {
    let Some(path) = known_hosts::pins_path() else { return Ok(()) };
    let pins = known_hosts::load_pins(&path).map_err(|error| error.to_string())?;
    let endpoint = known_hosts::endpoint(&offer.machine, offer.port);
    for old in known_hosts::pins(&pins) {
        let same = old.algorithm == "ssh-ed25519" && old.fingerprint == offer.host_key;
        if old.endpoint == endpoint && !same {
            known_hosts::forget(&path, &old).map_err(|error| error.to_string())?;
        }
    }
    known_hosts::remember(&path, &offer.machine, offer.port, "ssh-ed25519", &offer.host_key)
        .map_err(|error| error.to_string())
}
