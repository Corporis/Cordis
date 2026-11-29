//! A Cloudflare Tunnel as a host's route (Decisions/0024, 0025): the API
//! calls that make one, and what runs on the far machine to keep it up.
//!
//! The SDK knows a WebSocket route and nothing of Cloudflare; this is the
//! desktop host's own business. The API token is the person's, kept in this
//! device's keychain; the far machine is only ever given a connector token
//! for its own tunnel.

pub mod access;
pub mod admin;
pub mod api;
pub mod curl;
pub mod remote;
#[cfg(test)]
mod testing;

/// The keychain item the API token is kept in, under `CREDENTIALS`.
pub const API_TOKEN_ITEM: &str = "cloudflare-api-token";
