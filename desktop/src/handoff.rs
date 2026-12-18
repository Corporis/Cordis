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
//! What the phone's plugins run beside the shell — a command, the `sftp`
//! subsystem, a forwarded port — arrives on the same connection and is run
//! where the served terminal's shell is (`handoff_relay`), so they see the
//! machine that terminal is on, as they would on this Mac.

use std::net::{Ipv6Addr, SocketAddr};

use cordis_core::ssh::{Relayed, Request, Served, Server};
use cordis_desktop_core::handoff::{self, LoginKey, Offer};
use cordis_desktop_core::known_hosts;
use cordis_desktop_core::quick::Preferences;
use cordis_desktop_core::split::PaneId;
use gpui::{Context, Window};
use serde_json::{Value, json};

use crate::platform::{self, secrets};
use crate::workspace::Desktop;

const NOT_SHARED: &str = "Could Not Share Terminals";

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

    /// A device arrived: it is shown the terminal in front, unless another
    /// device has it, and keeps it until it leaves.
    fn serve_device(&mut self, served: Served, cx: &mut Context<Self>) {
        let open: Vec<PaneId> = self.terminals.lives().map(|(id, _)| id).collect();
        let in_front = self.shown();
        let Some(serving) = self.devices.as_mut() else { return };
        let pane = handoff::choose(&open, in_front, &serving.taken).or(in_front);
        let session =
            pane.and_then(|pane| Some((pane, self.terminals.live(pane)?.session.clone())));
        let Some((pane, session)) = session else {
            let to_client = served.to_client.clone();
            self.runtime.spawn(async move {
                let _ = to_client.send(b"No terminal is open on this Mac.\r\n".to_vec()).await;
                to_client.end(1).await;
            });
            return;
        };
        let client = served.client;
        if let Some(serving) = self.devices.as_mut() {
            serving.taken.push(pane);
            serving.clients.push((client, pane));
        }
        let attached = self.runtime.spawn(handoff::attach(session.share(), served));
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
        let serving = self.devices.as_ref()?;
        serving.server.as_ref()?;
        let shown = self.shown().filter(|id| self.is_live(*id))?;
        let machine = self.local_machine()?.to_owned();
        let tunnel = Some(Preferences::load().handoff_tunnel).filter(|tunnel| !tunnel.is_empty());
        Some(Offer {
            tunnel,
            name: self.computer_name().unwrap_or_else(|| machine.trim_end_matches(".local").into()),
            machine,
            port: handoff::PORT,
            user: std::env::var("USER").ok().filter(|user| !user.is_empty())?,
            host_key: serving.fingerprint.clone(),
            title: self.title_of(shown).unwrap_or_default(),
            place: self.terminals.host(shown).and_then(|id| {
                self.hosts.iter().find(|host| host.id == id).map(|host| host.display_name())
            }),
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
        let host = offer.host();
        if let Err(problem) = pin(offer).and_then(|()| keep_login(offer, &host.id)) {
            let title = format!("Could Not Continue from {}", offer.name);
            return self.notice(&title, &problem, window);
        }
        self.continued.retain(|old| old.id != host.id);
        self.continued.push(host.clone());
        self.hosts = self.listed();
        self.choose_host(&host.id, window, cx);
    }

    /// A Mac continued from goes from the list with its last terminal,
    /// and its login key from the keychain.
    pub(crate) fn release_continued(&mut self) {
        let (kept, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.continued)
            .into_iter()
            .partition(|host| self.terminals.on_host(&host.id).next().is_some());
        self.continued = kept;
        if gone.is_empty() {
            return;
        }
        for host in gone {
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
