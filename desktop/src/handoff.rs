//! Handoff on the Mac (Decisions/0032): this Mac's terminals, reached from
//! the person's other devices as an ordinary host in their library. When it
//! is on, the Mac is listed under its network name with a key of its own —
//! a synced key, so the phone has it — and a device that logs in with that
//! key is shown a terminal open here: a second window on the same shell.

use std::net::{Ipv6Addr, SocketAddr};

use gpui::Context;
use tether_core::ssh::{Served, Server};
use tether_desktop_core::handoff;
use tether_desktop_core::library::{HostEdit, KeyChoice};
use tether_desktop_core::quick::Preferences;

use crate::platform::DeviceKeychain;
use tether_desktop_core::split::PaneId;

use crate::workspace::Desktop;

/// Serving, while it is on: the listener, and the terminals devices have.
#[derive(Default)]
pub(crate) struct Serving {
    server: Option<Server>,
    /// One entry per device attached, so two on one terminal count twice.
    taken: Vec<PaneId>,
    /// Which start this is: a listener that arrives after Handoff was turned
    /// off and on again is not the one wanted.
    generation: u64,
}

impl Desktop {
    /// Serves while Settings says so, and stops when it does not. Asked at
    /// launch, when the Apple services first name this Mac, and when the
    /// setting changes; once settled it does nothing.
    pub(crate) fn follow_handoff(&mut self, cx: &mut Context<Self>) {
        let wanted = cfg!(target_os = "macos") && Preferences::load().handoff;
        if !wanted {
            self.devices = None;
            return;
        }
        if self.devices.is_some() {
            return;
        }
        let Some(name) = self.local_machine().map(str::to_owned) else { return };
        match self.mac_host_key(&name, cx) {
            Ok(key) => self.listen_for_devices(key, cx),
            Err(error) => {
                self.fail("Could Not Share Terminals", &error, cx);
            }
        }
    }

    /// This Mac in the library, made once: under its network name, at the
    /// port it serves on, with a synced key. Its public half is what logs in.
    fn mac_host_key(&mut self, name: &str, cx: &mut Context<Self>) -> Result<String, String> {
        let library = self.library.as_mut().ok_or("The host library is unavailable.")?;
        let existing = library
            .hosts()
            .into_iter()
            .find(|host| host.hostname.eq_ignore_ascii_case(name) && host.port == handoff::PORT);
        let id = match existing {
            Some(host) => host.id,
            None => {
                let edit = HostEdit {
                    id: None,
                    original: None,
                    label: name.trim_end_matches(".local").to_owned(),
                    hostname: name.to_owned(),
                    username: std::env::var("USER").unwrap_or_default(),
                    port: handoff::PORT,
                    key: KeyChoice::None,
                    password: None,
                    identity: None,
                    confirmation: None,
                    otp_prompt: None,
                    jumps: None,
                    method: None,
                    tunnel: None,
                };
                library.save(&edit, &DeviceKeychain)?
            }
        };
        let key = match library.public_key(&id) {
            Some(key) => key,
            None => library.generate_key(&id, &DeviceKeychain)?,
        };
        self.refresh_hosts(cx);
        Ok(key)
    }

    fn listen_for_devices(&mut self, key: String, cx: &mut Context<Self>) {
        let folder = match tether_desktop_core::storage::support_dir() {
            Some(folder) => folder,
            None => return self.fail("Could Not Share Terminals", "No app folder.", cx),
        };
        let identity = match handoff::host_identity(&folder) {
            Ok(identity) => identity,
            Err(error) => return self.fail("Could Not Share Terminals", &error, cx),
        };
        let generation = self.devices_generation + 1;
        self.devices_generation = generation;
        self.devices = Some(Serving { generation, ..Serving::default() });
        let (sender, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
        // Every address, IPv4 included: the phone reaches `<name>.local`.
        let address = SocketAddr::from((Ipv6Addr::UNSPECIFIED, handoff::PORT));
        let listening = self
            .runtime
            .spawn(async move { Server::listen(address, identity, &[key], sender).await });
        cx.spawn(async move |this, cx| {
            let server = match listening.await {
                Ok(Ok(server)) => server,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.devices = None;
                        this.fail("Could Not Share Terminals", &error.to_string(), cx);
                    });
                    return;
                }
                Err(_) => return,
            };
            let kept = this.update(cx, |this, _| match &mut this.devices {
                Some(serving) if serving.generation == generation => {
                    serving.server = Some(server);
                    true
                }
                _ => false,
            });
            if !matches!(kept, Ok(true)) {
                return;
            }
            while let Some(served) = arrivals.recv().await {
                if this.update(cx, |this, cx| this.serve_device(served, cx)).is_err() {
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
        if let Some(serving) = self.devices.as_mut() {
            serving.taken.push(pane);
        }
        let attached = self.runtime.spawn(handoff::attach(session.share(), served));
        cx.spawn(async move |this, cx| {
            let _ = attached.await;
            let _ = this.update(cx, |this, _| {
                if let Some(serving) = this.devices.as_mut()
                    && let Some(at) = serving.taken.iter().position(|taken| *taken == pane)
                {
                    serving.taken.remove(at);
                }
            });
        })
        .detach();
    }
}
