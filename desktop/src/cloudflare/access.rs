//! Getting through Cloudflare Access to a tunnel (Decisions/0026): what a
//! WebSocket to a tunnel's hostname carries, and the browser sign-in that
//! gives a device without a service token something to carry.
//!
//! The sign-in is cloudflared's own (`token/transfer.go`): a key pair made
//! for this one sign-in, the browser sent to the hostname's
//! `/cdn-cgi/access/cli` with the public half, and Cloudflare's transfer
//! service asked until it holds the token — sealed to that key, so nobody
//! who reads the poll can use it.
//!
//! Tokens are secrets: none is logged, shown, or put on a command line.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::curl::{self, Request};

/// The keychain item (under `CREDENTIALS`) holding this device's service
/// tokens, one per Cloudflare account, as JSON.
pub const DEVICE_ITEM: &str = "cloudflare-access-device";
/// The keychain item a signed-in token for `hostname` is kept in.
pub fn app_token_item(hostname: &str) -> String {
    format!("cloudflare-access-app:{hostname}")
}

/// The headers Access reads.
const TOKEN_HEADER: &str = "cf-access-token";
const CLIENT_ID_HEADER: &str = "CF-Access-Client-Id";
const CLIENT_SECRET_HEADER: &str = "CF-Access-Client-Secret";
/// Asks the edge which Access application guards a hostname.
const METADATA_REQUEST: &str = "cf-access-metadata-request";
const METADATA_ANSWER: &str = "cf-access-metadata";
const ACCESS_DOMAIN: &str = ".cloudflareaccess.com";
const FED_DOMAIN: &str = ".fed.cloudflareaccess.com";
const TRANSFER: &str = "https://login.cloudflareaccess.org/transfer/";
const FED_TRANSFER: &str = "https://login.fed.cloudflareaccess.org/transfer/";
/// cloudflared asks ten times, each a minute-long poll.
const POLLS: usize = 10;
const POLL_SECONDS: u32 = 60;
/// A token this close to its end is not sent: it would end mid-login.
const SLACK_SECONDS: i64 = 60;
/// How old the edge's answer about an application may be.
const METADATA_AGE: i64 = 24 * 60 * 60;
const METADATA_SKEW: i64 = 5 * 60;

/// A service token this device carries for one account. The secret is
/// Cloudflare's to give once; it is kept nowhere but the keychain.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceToken {
    pub account: String,
    pub id: String,
    pub client_id: String,
    pub client_secret: String,
}

impl std::fmt::Debug for DeviceToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceToken")
            .field("account", &self.account)
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// The keychain item's text, read; anything unreadable is no tokens.
pub fn parse_devices(text: &str) -> Vec<DeviceToken> {
    serde_json::from_str(text).unwrap_or_default()
}

pub fn devices_text(tokens: &[DeviceToken]) -> String {
    serde_json::to_string(tokens).unwrap_or_else(|_| "[]".into())
}

/// What a WebSocket to a tunnel carries: a signed-in token that has not
/// ended, else this device's service token for the tunnel's account, else
/// nothing — and Access asks for a sign-in. A sign-in comes first because
/// it is the newer word: one made after Access refused the service token
/// (revoked from another device) must not be passed over for it. A service
/// token goes only to a tunnel in the account it was made in.
pub fn headers(
    account: Option<&str>,
    devices: &[DeviceToken],
    app_token: Option<&str>,
    now: i64,
) -> Vec<(String, String)> {
    if let Some(token) = app_token.filter(|token| usable(token, now)) {
        return vec![(TOKEN_HEADER.into(), token.to_owned())];
    }
    match account.and_then(|a| devices.iter().find(|d| d.account == a)) {
        Some(device) => vec![
            (CLIENT_ID_HEADER.into(), device.client_id.clone()),
            (CLIENT_SECRET_HEADER.into(), device.client_secret.clone()),
        ],
        None => Vec::new(),
    }
}

/// A JWT's claims, unverified. Only the edge checks a token; this reads
/// one to know when not to bother sending it.
fn claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// When a token ends, in seconds since the epoch.
pub fn expires(token: &str) -> Option<i64> {
    claims(token)?["exp"].as_i64()
}

/// Whether a token is worth sending: it says when it ends, and that is not
/// about to happen.
pub fn usable(token: &str, now: i64) -> bool {
    expires(token).is_some_and(|end| end > now + SLACK_SECONDS)
}

/// The Access application that guards a hostname, as the edge describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppInfo {
    pub aud: String,
    pub auth_domain: String,
    /// Behind Cloudflare's FedRAMP edge, whose transfer service is its own.
    pub fedramp: bool,
}

/// Reads the edge's `cf-access-metadata` answer for `hostname`.
///
/// It arrived over TLS from `hostname` itself, which the system verified.
/// cloudflared also checks its signature against the account's keys; here
/// the TLS is what is relied on, and what it says is still checked: the
/// same hostname, a match, an audience, a sign-in domain that is Access's,
/// and a time that is now.
pub fn app_info(metadata: &str, hostname: &str, now: i64) -> Result<AppInfo, String> {
    let unreadable =
        || "Cloudflare described the sign-in in a way Tether does not read.".to_owned();
    let claims = claims(metadata).ok_or_else(unreadable)?;
    let text = |key: &str| claims[key].as_str().unwrap_or_default().to_owned();
    if !text("hostname").eq_ignore_ascii_case(hostname) || text("type") != "match" {
        return Err(unreadable());
    }
    let aud = text("aud");
    let auth_domain = text("auth_domain").to_ascii_lowercase();
    let issued = claims["iat"].as_i64().unwrap_or_default();
    let valid_domain = auth_domain.ends_with(ACCESS_DOMAIN)
        && auth_domain.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    if aud.is_empty()
        || !valid_domain
        || issued < now - METADATA_AGE
        || issued > now + METADATA_SKEW
    {
        return Err(unreadable());
    }
    Ok(AppInfo { aud, fedramp: auth_domain.ends_with(FED_DOMAIN), auth_domain })
}

/// One sign-in's key pair. Made fresh each time and never kept: its public
/// half is what the transfer service hands the token to.
pub struct SignIn {
    secret: [u8; 32],
    public: String,
}

impl SignIn {
    pub fn new() -> Self {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).expect("the system's random source");
        Self::from_secret(secret)
    }

    fn from_secret(secret: [u8; 32]) -> Self {
        let public = curve25519_dalek::MontgomeryPoint::mul_base_clamped(secret);
        Self { secret, public: URL_SAFE.encode(public.to_bytes()) }
    }

    /// Where the browser goes: the hostname's own sign-in, told to hand the
    /// token to this key (cloudflared's `buildRequestURL`).
    pub fn browser_url(&self, hostname: &str, aud: &str) -> String {
        let encode = |pairs: &[(&str, &str)]| {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            for (key, value) in pairs {
                query.append_pair(key, value);
            }
            query.finish()
        };
        let redirect =
            format!("https://{hostname}?{}", encode(&[("aud", aud), ("token", &self.public)]));
        let query = encode(&[
            ("aud", aud),
            ("close_interstitial", "true"),
            ("edge_token_transfer", "true"),
            ("redirect_url", &redirect),
            ("send_org_token", "true"),
            ("token", &self.public),
        ]);
        format!("https://{hostname}/cdn-cgi/access/cli?{query}")
    }

    /// Where the token is collected from.
    pub fn transfer_url(&self, fedramp: bool) -> String {
        format!("{}{}", if fedramp { FED_TRANSFER } else { TRANSFER }, self.public)
    }

    /// The application's token, from what the transfer service gave: the
    /// sealed message (base64), and the key it was sealed with.
    pub fn open(&self, body: &[u8], sender: &str) -> Result<String, String> {
        let refused = || "The sign-in came back in a form Tether cannot open.".to_owned();
        let sealed = STANDARD.decode(body.trim_ascii()).map_err(|_| refused())?;
        let sender: [u8; 32] = URL_SAFE
            .decode(sender.trim())
            .ok()
            .and_then(|key| key.try_into().ok())
            .ok_or_else(refused)?;
        if sealed.len() < 24 {
            return Err(refused());
        }
        let (nonce, message) = sealed.split_at(24);
        let opened = open_box(&self.secret, &sender, nonce, message).ok_or_else(refused)?;
        let tokens: Value = serde_json::from_slice(&opened).map_err(|_| refused())?;
        tokens["app_token"]
            .as_str()
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
            .ok_or_else(refused)
    }
}

/// NaCl's `crypto_box_open` (curve25519xsalsa20poly1305), as Go's
/// `nacl/box.Open` reads what `box.Seal` wrote: the key is HSalsa20 of the
/// X25519 secret; XSalsa20's first 32 bytes key Poly1305, whose tag leads
/// the message, and the rest of its stream is the message's. The tag is
/// checked before anything is decrypted.
fn open_box(secret: &[u8; 32], sender: &[u8; 32], nonce: &[u8], message: &[u8]) -> Option<Vec<u8>> {
    use poly1305::Poly1305;
    use poly1305::universal_hash::KeyInit;
    use salsa20::XSalsa20;
    use salsa20::cipher::consts::U10;
    use salsa20::cipher::{KeyIvInit, StreamCipher};

    if nonce.len() != 24 || message.len() < 16 {
        return None;
    }
    let shared = curve25519_dalek::MontgomeryPoint(*sender).mul_clamped(*secret).to_bytes();
    let key = salsa20::hsalsa::<U10>(&shared.into(), &[0u8; 16].into());
    let mut stream = XSalsa20::new(&key, nonce.try_into().ok()?);
    let mut mac_key = [0u8; 32];
    stream.apply_keystream(&mut mac_key);
    let (tag, ciphertext) = message.split_at(16);
    let computed = Poly1305::new(&mac_key.into()).compute_unpadded(ciphertext);
    // Every byte compared, whatever the first difference.
    let differs = computed.iter().zip(tag).fold(0u8, |acc, (a, b)| acc | (a ^ b));
    if std::hint::black_box(differs) != 0 {
        return None;
    }
    let mut plain = ciphertext.to_vec();
    stream.apply_keystream(&mut plain);
    Some(plain)
}

impl Default for SignIn {
    fn default() -> Self {
        Self::new()
    }
}

/// A browser sign-in under way: where the browser goes, and where the
/// token will be collected from.
pub struct Pending {
    sign_in: SignIn,
    /// The page to open in the browser.
    pub url: String,
    transfer: String,
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending").field("url", &self.url).finish_non_exhaustive()
    }
}

/// Starts signing in to the Access application guarding `hostname`: asks
/// the edge which application it is. Blocking.
pub fn begin(hostname: &str, proxy: Option<&str>) -> Result<Pending, String> {
    let url = format!("https://{hostname}/");
    let answer = curl::send(&Request {
        method: "HEAD",
        url: &url,
        headers: vec![(METADATA_REQUEST, "true")],
        proxy,
        max_time: 15,
        ..Request::default()
    })
    .map_err(|cause| format!("{hostname} could not be reached: {cause}"))?;
    let metadata = answer
        .header(METADATA_ANSWER)
        .ok_or_else(|| format!("{hostname} is not behind Cloudflare Access."))?;
    let app = app_info(metadata, hostname, chrono::Utc::now().timestamp())?;
    let sign_in = SignIn::new();
    Ok(Pending {
        url: sign_in.browser_url(hostname, &app.aud),
        transfer: sign_in.transfer_url(app.fedramp),
        sign_in,
    })
}

impl Pending {
    /// Once the browser is open: waits for the person to sign in, and
    /// gives back the application's token. Blocking, for minutes.
    pub fn finish(self, proxy: Option<&str>) -> Result<String, String> {
        for _ in 0..POLLS {
            let answer = curl::send(&Request {
                method: "GET",
                url: &self.transfer,
                proxy,
                max_time: POLL_SECONDS + 5,
                ..Request::default()
            });
            // A poll that times out is a person still signing in.
            let Ok(answer) = answer else { continue };
            match answer.status {
                200 => {
                    let sender = answer.header("service-public-key").unwrap_or_default();
                    return self.sign_in.open(&answer.body, sender);
                }
                500.. => {
                    return Err(format!(
                        "Cloudflare's sign-in failed with HTTP {}.",
                        answer.status
                    ));
                }
                _ => {}
            }
        }
        Err("The sign-in was not finished in time.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jwt(claims: Value) -> String {
        let part = |value: &Value| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value.to_string())
        };
        format!("{}.{}.sig", part(&serde_json::json!({"alg": "RS256"})), part(&claims))
    }

    fn device(account: &str) -> DeviceToken {
        DeviceToken {
            account: account.into(),
            id: "T".into(),
            client_id: "id.access".into(),
            client_secret: "very-secret".into(),
        }
    }

    #[test]
    fn a_sign_in_comes_first_and_a_service_token_goes_only_to_its_account() {
        let devices = [device("A")];
        let fresh = jwt(serde_json::json!({"exp": 10_000}));
        let names = |headers: Vec<(String, String)>| {
            headers.into_iter().map(|(name, _)| name).collect::<Vec<_>>()
        };
        assert_eq!(
            names(headers(Some("A"), &devices, None, 0)),
            ["CF-Access-Client-Id", "CF-Access-Client-Secret"]
        );
        assert_eq!(
            names(headers(Some("A"), &devices, Some(&fresh), 0)),
            ["cf-access-token"],
            "a sign-in is newer than the service token"
        );
        assert_eq!(names(headers(Some("B"), &devices, None, 0)), Vec::<String>::new());
        assert_eq!(names(headers(None, &devices, None, 0)), Vec::<String>::new());
        assert!(!format!("{:?}", devices[0]).contains("very-secret"));
        assert_eq!(parse_devices(&devices_text(&devices)), devices);
        assert!(parse_devices("not json").is_empty());
    }

    #[test]
    fn a_token_about_to_end_is_not_sent() {
        let token = jwt(serde_json::json!({"exp": 1_000}));
        assert_eq!(expires(&token), Some(1_000));
        assert!(usable(&token, 900));
        assert!(!usable(&token, 960), "within a minute of its end");
        assert!(!usable("not-a-jwt", 0));
        assert!(headers(None, &[], Some(&token), 2_000).is_empty());
    }

    #[test]
    fn the_edge_answer_is_believed_only_for_the_hostname_asked() {
        let now = 1_700_000_000;
        let good = serde_json::json!({
            "type": "match", "hostname": "box.example.org", "aud": "AUD",
            "auth_domain": "team.cloudflareaccess.com", "iat": now - 10,
        });
        let info = app_info(&jwt(good.clone()), "BOX.example.org", now).unwrap();
        assert_eq!(info.aud, "AUD");
        assert!(!info.fedramp);
        for (key, value) in [
            ("hostname", serde_json::json!("other.example.org")),
            ("type", serde_json::json!("deny")),
            ("aud", serde_json::json!("")),
            ("auth_domain", serde_json::json!("evil.example.com")),
            ("auth_domain", serde_json::json!("x\".cloudflareaccess.com")),
            ("iat", serde_json::json!(now - 2 * 24 * 3600)),
            ("iat", serde_json::json!(now + 3600)),
        ] {
            let mut bad = good.clone();
            bad[key] = value;
            assert!(app_info(&jwt(bad), "box.example.org", now).is_err(), "{key}");
        }
        let mut fed = good;
        fed["auth_domain"] = "team.fed.cloudflareaccess.com".into();
        assert!(app_info(&jwt(fed), "box.example.org", now).unwrap().fedramp);
    }

    #[test]
    fn the_browser_is_sent_to_the_hostnames_sign_in_with_this_key() {
        let sign_in = SignIn::new();
        let url = url::Url::parse(&sign_in.browser_url("box.example.org", "AUD")).unwrap();
        assert_eq!(url.host_str(), Some("box.example.org"));
        assert_eq!(url.path(), "/cdn-cgi/access/cli");
        let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(query["token"], sign_in.public);
        assert_eq!(query["aud"], "AUD");
        assert_eq!(query["send_org_token"], "true");
        assert_eq!(query["edge_token_transfer"], "true");
        let redirect = url::Url::parse(&query["redirect_url"]).unwrap();
        assert_eq!(redirect.host_str(), Some("box.example.org"));
        assert!(redirect.query_pairs().any(|(k, v)| k == "token" && v == sign_in.public));
        assert_eq!(
            sign_in.transfer_url(false),
            format!("https://login.cloudflareaccess.org/transfer/{}", sign_in.public)
        );
        assert!(sign_in.transfer_url(true).starts_with("https://login.fed."));
    }

    /// Sealed by Go's `golang.org/x/crypto/nacl/box`, as Cloudflare's
    /// transfer service seals it: the receiver's secret is 1, 2, … 32.
    #[test]
    fn a_token_sealed_by_nacl_box_is_opened() {
        let secret: [u8; 32] = std::array::from_fn(|i| i as u8 + 1);
        let sign_in = SignIn::from_secret(secret);
        assert_eq!(sign_in.public, "B6N8vBQgk8i3VdwbEOhstCY3StFqqFPtC9_AsrhtHHw=");
        let body = "AAcOFRwjKjE4P0ZNVFtiaXB3foWMk5qh+HNS0r/8DDYQ5CvYtTrF4CaPs79XRgBHUu8Nsy+/rXJvt0vob3M0ZKH39pyJBxDN3Vq6JGR8hDRX6QSjkCXybDxSFTSP\n";
        let sender = "ja_P7q6QRe6aeNeKmfzzLneB5EHrBzCWw0K44tzDthI=";
        assert_eq!(sign_in.open(body.as_bytes(), sender).unwrap(), "aaa.bbb.ccc");
        // Another key, a broken body: refused, and nothing of it said.
        assert!(SignIn::new().open(body.as_bytes(), sender).is_err());
        assert!(sign_in.open(b"AAAA", sender).is_err());
        // One bit changed anywhere past the nonce fails the tag.
        let mut sealed = STANDARD.decode(body.trim()).unwrap();
        for at in [24, 40, sealed.len() - 1] {
            sealed[at] ^= 1;
            assert!(sign_in.open(STANDARD.encode(&sealed).as_bytes(), sender).is_err(), "{at}");
            sealed[at] ^= 1;
        }
        assert!(sign_in.open(body.as_bytes(), "short").is_err());
    }
}
