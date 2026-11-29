//! Sign In for a tunnel behind Cloudflare Access (Decisions/0026): asked
//! when a login's only way left is a tunnel whose Access wants to know who
//! is coming. The browser signs in; the token it leaves is kept in this
//! device's keychain for that hostname, and the login is tried again.

use tether_desktop_core::cloudflare::access;

use crate::connect::{self, Asker};
use crate::platform::{self, secrets};

/// How a Sign In ended.
pub(crate) enum SignedIn {
    /// A token is kept: dial again.
    Kept,
    /// The person said no; their no ends quietly.
    Declined,
    /// Why there is no token.
    Failed(String),
}

/// Asks, then signs in through the browser. Runs on the window's thread,
/// which is where the browser is opened from; the waiting is done off it.
pub(crate) async fn sign_in(asker: &Asker, display: &str, hostname: &str) -> SignedIn {
    if asker.ask(tether_desktop_core::login::sign_in(display)).await.is_none() {
        return SignedIn::Declined;
    }
    let proxy = connect::tunnel_proxy(hostname);
    let (name, through) = (hostname.to_owned(), proxy.clone());
    let pending = match asker
        .runtime
        .spawn_blocking(move || access::begin(&name, through.as_deref()))
        .await
    {
        Ok(Ok(pending)) => pending,
        Ok(Err(reason)) => return SignedIn::Failed(reason),
        Err(error) => return SignedIn::Failed(error.to_string()),
    };
    if !platform::open_external(&pending.url) {
        return SignedIn::Failed("The browser could not be opened.".into());
    }
    let token = match asker.runtime.spawn_blocking(move || pending.finish(proxy.as_deref())).await {
        Ok(Ok(token)) => token,
        Ok(Err(reason)) => return SignedIn::Failed(reason),
        Err(error) => return SignedIn::Failed(error.to_string()),
    };
    let label = format!("Tether — Cloudflare Access ({hostname})");
    match secrets::write(secrets::CREDENTIALS, &access::app_token_item(hostname), &label, &token) {
        Ok(()) => SignedIn::Kept,
        Err(reason) => SignedIn::Failed(reason),
    }
}
