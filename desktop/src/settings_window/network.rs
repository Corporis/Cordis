//! Settings ▸ Network's two controls: the proxy menu and the manual address.

use gpui::Context;
use tether_desktop::cloudflare::API_TOKEN_ITEM;
use tether_desktop::cloudflare::api::{Client, Curl};
use tether_desktop::network::{Network, Proxy, system_rules};

use crate::platform::secrets;
use crate::workspace::Desktop;

/// What the keychain item is called where a person can see it.
const TOKEN_LABEL: &str = "Tether — Cloudflare API token";

impl Desktop {
    /// Automatic, Manual or None. Manual keeps the address typed before.
    pub(super) fn pick_proxy(&mut self, cx: &mut Context<Self>) {
        let current = Network::load().proxy;
        let entries = Proxy::LABELS
            .iter()
            .map(|label| ((*label).to_owned(), *label == current.label()))
            .collect();
        self.pick_from_menu(entries, cx, move |this, chosen, cx| {
            let proxy = match chosen {
                0 => Proxy::Automatic,
                1 => match &current {
                    Proxy::Manual(address) => Proxy::Manual(address.clone()),
                    _ => Proxy::Manual(String::new()),
                },
                _ => Proxy::Off,
            };
            this.save_network(proxy);
            this.show_settings(cx);
        });
    }

    /// Writes the choice. One that cannot be written is said where Tether
    /// logs, and the page shows what is on disk.
    pub(super) fn save_network(&mut self, proxy: Proxy) {
        if let Err(error) = (Network { proxy }).save() {
            eprintln!("tether-desktop: network settings: {error}");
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
        let environment = tether_tunnel::ProxyRules::from_environment();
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
