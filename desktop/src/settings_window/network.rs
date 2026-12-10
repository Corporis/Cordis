//! Settings ▸ Network's two controls: the proxy menu and the manual address.

use cordis_desktop_core::cloudflare::API_TOKEN_ITEM;
use cordis_desktop_core::cloudflare::api::{Client, Curl};
use cordis_desktop_core::network::{Network, Proxy, system_rules};
use gpui::Context;

use crate::platform::secrets;
use crate::workspace::Desktop;

/// What the keychain item is called where a person can see it.
const TOKEN_LABEL: &str = "Cordis — Cloudflare API token";

impl Desktop {
    /// Automatic, Manual or None. Manual keeps the address typed before.
    pub(super) fn pick_proxy(&mut self, cx: &mut Context<Self>) {
        let current = Network::load().proxy;
        let entries = Proxy::LABELS
            .iter()
            .map(|label| ((*label).to_owned(), *label == current.label()))
            .collect();
        self.pick_from_menu("proxy", entries, cx, move |this, chosen, cx| {
            let proxy = match chosen {
                0 => Proxy::Automatic,
                1 => match &current {
                    Proxy::Manual(address) => Proxy::Manual(address.clone()),
                    _ => Proxy::Manual(String::new()),
                },
                _ => Proxy::Off,
            };
            this.save_network(|network| network.proxy = proxy);
            this.show_settings(cx);
        });
    }

    /// The SSH client the person chose for direct connections.
    pub(super) fn pick_ssh_client(&mut self, cx: &mut Context<Self>) {
        use cordis_desktop_core::openssh::{self, Engine};
        let network = Network::load();
        let available = cordis_desktop_core::home::reachable().is_some()
            && openssh::available(&cordis_core::SshClient::system_program());
        let current = Engine::chosen(network.ssh, available);
        let entries = Engine::ALL
            .iter()
            .map(|engine| (engine.label().to_owned(), *engine == current))
            .collect();
        self.pick_from_menu("ssh-client", entries, cx, move |this, chosen, cx| {
            let engine = Engine::ALL.get(chosen).copied();
            this.save_network(|network| network.ssh = engine);
            this.show_settings(cx);
        });
    }

    /// Changes what is on disk and writes it back. One that cannot be
    /// written is said where Cordis logs, and the page shows what is there.
    pub(super) fn save_network(&mut self, change: impl FnOnce(&mut Network)) {
        let mut network = Network::load();
        change(&mut network);
        if let Err(error) = network.save() {
            eprintln!("cordis-desktop: network settings: {error}");
        }
    }

    /// Whether the API token is kept; why that cannot be told, when not.
    pub(super) fn cloudflare_saved(&self) -> Result<bool, String> {
        secrets::read(secrets::CREDENTIALS, API_TOKEN_ITEM).map(|token| token.is_some())
    }

    /// Save Token: asked of Cloudflare first, kept only when it answers.
    pub(super) fn save_cloudflare_token(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = &mut self.settings else { return };
        let token = settings.cloudflare.draft.trim().to_owned();
        if token.is_empty() {
            return;
        }
        settings.cloudflare.checking = true;
        settings.cloudflare.problem = None;
        let environment = cordis_tunnel::ProxyRules::from_environment();
        let proxy = Network::load()
            .proxy_for("api.cloudflare.com", &environment, &system_rules)
            .ok()
            .flatten()
            .map(|(server, _)| server.url());
        let check = self.runtime.spawn_blocking(move || {
            Client::new(token.clone(), &Curl { proxy })
                .verify()
                .map(|()| token)
                .map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let checked = check.await.unwrap_or_else(|error| Err(error.to_string()));
            let kept = checked.and_then(|token| {
                secrets::write(secrets::CREDENTIALS, API_TOKEN_ITEM, TOKEN_LABEL, &token)
            });
            let _ = this.update(cx, |this, cx| {
                if let Some(settings) = &mut this.settings {
                    settings.cloudflare.checking = false;
                    match kept {
                        Ok(()) => {
                            settings.cloudflare.draft.clear();
                            settings.cloudflare.inventory = None;
                        }
                        Err(problem) => settings.cloudflare.problem = Some(problem),
                    }
                }
                this.show_settings(cx);
            });
        })
        .detach();
    }

    pub(super) fn forget_cloudflare_token(&mut self) {
        let forgotten = secrets::forget(secrets::CREDENTIALS, API_TOKEN_ITEM);
        if let Some(settings) = &mut self.settings {
            settings.cloudflare.inventory = None;
        }
        if let (Err(problem), Some(settings)) = (forgotten, &mut self.settings) {
            settings.cloudflare.problem = Some(problem);
        }
    }
}
