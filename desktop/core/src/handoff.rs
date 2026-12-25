//! Handoff: a terminal open on this Mac, continued on another of the
//! person's devices (Decisions/0033). The phone is a second window on it —
//! the same shell, the same screen — not a copy.
//!
//! As Safari offers a page: the Mac advertises the terminal in front as a
//! user activity ([`ACTIVITY`], an [`Offer`]), the phone shows it where the
//! system shows Handoff, and a tap asks whether to connect. The Mac is never
//! a host in the library. It serves over SSH and lets in one key, a
//! [`LoginKey`] made when it starts serving and handed out only inside the
//! offer: Handoff carries an activity, encrypted, only to devices signed in
//! to the same Apple ID, so holding the key is being one of them. The phone
//! logs in with it and checks the Mac's host key against the offer's. A
//! notice sent to the person's phone takes the same offer through their
//! iCloud, encrypted (Decisions/0042).
//!
//! What draws nothing lives here: the offer, the keys, which terminal a
//! newcomer is shown, and the pump between a served shell and the
//! terminal's [`Share`]. Listening, advertising and asking are the app's.

use std::path::Path;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cordis_core::Share;
use cordis_core::ssh::{FromClient, HostIdentity, Served, WindowSize};
use cordis_core::terminal::ScreenSize;
use serde_json::{Value, json};

use crate::hosts::{Confirmation, ConnectionMethod, Host};

/// Where this Mac listens for its other devices.
pub const PORT: u16 = 2223;

/// The file the host key is kept in, under the app's own folder.
const HOST_KEY: &str = "handoff_host_ed25519";

/// The user activity a terminal is advertised as. Declared in both apps'
/// `NSUserActivityTypes`; Handoff matches it within the signing team.
pub const ACTIVITY: &str = "Roy-Kid.Cordis.terminal";

/// The variable a phone's shell on a Mac names the terminal it wants with,
/// as a notice names one (`web_plugins::notice_target_json`). Without it the
/// Mac shows the terminal in front.
pub const TERMINAL: &str = "CORDIS_TERMINAL";

/// The status a phone's shell ends with when the Mac has no such terminal:
/// `EX_UNAVAILABLE`, which nothing else here ends with, so the phone says so
/// rather than offer a Reconnect that would be answered the same.
pub const NOT_THERE: u32 = 69;

/// How long a tab opened for a device has to come to the terminal it wants:
/// a shell started, and its plugins' first reading of what runs here.
const OPENING_WAIT: Duration = Duration::from_secs(20);

/// What is done next for a device that named a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// It is open here: shown.
    Show,
    /// A tab is opened to look for it with.
    Open,
    Wait,
    Refuse,
}

/// The next step for a device whose terminal is `found` here or not, `here`
/// when it names this machine, with a tab `opened` for it or not, `waited`
/// since it asked.
pub fn step(found: bool, here: bool, opened: bool, waited: Duration) -> Step {
    match (found, here, opened) {
        (true, ..) => Step::Show,
        (_, false, _) => Step::Refuse,
        (_, _, false) => Step::Open,
        _ if waited >= OPENING_WAIT => Step::Refuse,
        _ => Step::Wait,
    }
}

/// What a phone's host for a continued Mac is called: never a library id.
const HOST_PREFIX: &str = "handoff-";

/// The one key a Mac lets in while it serves: an Ed25519 seed, made when
/// serving starts and gone when it stops, travelling only in the offer.
#[derive(Clone, PartialEq, Eq)]
pub struct LoginKey([u8; 32]);

impl LoginKey {
    /// A new one, from the system's random source.
    pub fn generate() -> Result<Self, String> {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).map_err(|error| error.to_string())?;
        Ok(Self(seed))
    }

    /// The line the server lets in.
    pub fn authorized_key(&self) -> String {
        HostIdentity::ed25519(&self.0).public_key()
    }

    /// The private key a device logs in with, as OpenSSH text.
    pub fn openssh(&self) -> Result<String, String> {
        HostIdentity::ed25519(&self.0).to_openssh().map_err(|error| error.to_string())
    }

    fn encode(&self) -> String {
        STANDARD.encode(self.0)
    }

    fn decode(text: &str) -> Option<Self> {
        Some(Self(STANDARD.decode(text).ok()?.try_into().ok()?))
    }
}

/// Never printed: it opens a shell on the Mac.
impl std::fmt::Debug for LoginKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LoginKey(..)")
    }
}

/// Whether `name` is a host name and nothing a command line could misread.
pub(crate) fn is_network_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && !name.starts_with(['-', '.'])
        && name.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
}

/// A terminal on a Mac, as its activity offers it. Every field is a string
/// in the activity, and checked again on arrival: the activity is the
/// person's own, but what it says is still read as data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// The Mac's name, as its owner named it, for the question.
    pub name: String,
    /// Where it is reached: `<LocalHostName>.local`.
    pub machine: String,
    /// A tunnel hostname that reaches its server, tried when `machine` does
    /// not answer: one the person serves with their own `cloudflared`.
    pub tunnel: Option<String>,
    pub port: u16,
    /// The Mac's user, logged in as.
    pub user: String,
    /// The server's host key, `SHA256:…`: the one the phone accepts.
    pub host_key: String,
    /// The terminal in front, as its chip names it.
    pub title: String,
    /// The host that terminal is on, as the Mac names it: what the phone
    /// calls the Mac's host while it is listed, since what its plugins run
    /// beside the shell runs there. An older Mac names none.
    pub place: Option<String>,
    /// What the phone logs in with.
    pub key: LoginKey,
}

impl Offer {
    /// The activity's `userInfo`.
    pub fn user_info(&self) -> Value {
        json!({
            "name": self.name, "machine": self.machine, "port": self.port.to_string(),
            "user": self.user, "hostKey": self.host_key, "title": self.title,
            "key": self.key.encode(),
            "tunnel": self.tunnel.clone().unwrap_or_default(),
            "place": self.place.clone().unwrap_or_default(),
        })
    }

    /// An activity's `userInfo`, or why it is not an offer.
    pub fn from_user_info(info: &Value) -> Result<Self, String> {
        let text = |field: &str, most: usize| -> Result<String, String> {
            let value = info[field].as_str().unwrap_or_default().trim();
            if value.is_empty()
                || value.chars().count() > most
                || value.chars().any(char::is_control)
            {
                return Err(format!("The offer's {field} is not valid."));
            }
            Ok(value.to_owned())
        };
        let machine = text("machine", 253)?;
        let user = text("user", 64)?;
        let host_key = text("hostKey", 64)?;
        let named = |value: &str, extra: &str| {
            value.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
        };
        let fingerprint = host_key.strip_prefix("SHA256:").unwrap_or_default();
        let valid = is_network_name(&machine)
            && named(&user, "._-")
            && fingerprint.len() == 43
            && named(fingerprint, "+/");
        let port = info["port"].as_str().and_then(|port| port.parse::<u16>().ok());
        let key = info["key"].as_str().and_then(LoginKey::decode);
        let (Some(port), Some(key), true) = (port.filter(|port| *port != 0), key, valid) else {
            return Err("The offer does not name a terminal.".into());
        };
        // A title is only words for the question: cut, not refused. So is
        // the host's name, which only names.
        let words = |field: &str| -> String {
            let cut: String = info[field]
                .as_str()
                .unwrap_or_default()
                .chars()
                .filter(|c| !c.is_control())
                .take(128)
                .collect();
            cut.trim().to_owned()
        };
        let name = text("name", 128)?;
        let title = words("title");
        let place = Some(words("place")).filter(|place| !place.is_empty());
        // Added since 0033: an offer from an older Mac has none.
        let tunnel = info["tunnel"].as_str().map(str::trim).filter(|tunnel| !tunnel.is_empty());
        if !tunnel.is_none_or(is_network_name) {
            return Err("The offer's tunnel is not valid.".into());
        }
        let tunnel = tunnel.map(str::to_owned);
        Ok(Self { name, machine, port, user, host_key, title, place, key, tunnel })
    }

    /// The question a tap on the offer asks: a title and a verb.
    pub fn question(&self) -> crate::dialog::Dialog {
        let what = if self.title.is_empty() { "Terminal" } else { &self.title };
        crate::dialog::Dialog::confirm(
            format!("Continue {what} from {}?", self.name),
            None,
            "Connect",
            crate::dialog::Role::Confirm,
            Vec::new(),
        )
    }

    /// The Mac as a phone dials it: a host for this run alone, never in the
    /// library, logging in with the offer's key, which the phone keeps in
    /// its keychain under the host's own id while the host is listed.
    pub fn host(&self) -> Host {
        let id = format!("{HOST_PREFIX}{}", self.machine.to_ascii_lowercase());
        Host {
            id: id.clone(),
            label: self.place.clone().unwrap_or_else(|| self.name.clone()),
            hostname: self.machine.clone(),
            port: self.port,
            username: self.user.clone(),
            key_path: None,
            key_secret: Some(id.clone()),
            default_keys: false,
            password_id: id,
            otp: None,
            confirmation: Confirmation::Automatic,
            requires_otp: false,
            cross_device_otp: false,
            otp_prompt: None,
            jumps: Vec::new(),
            method: Some(ConnectionMethod::Direct),
            tunnel: self.tunnel.clone(),
            tunnel_account: None,
            problem: None,
            device_keys: Vec::new(),
        }
    }

    /// The Mac as a phone dials it for the one terminal a notice names: a
    /// host of its own, so what runs beside that shell runs where it is
    /// and a second tap finds it, whatever else is continued from the Mac.
    /// It is called what the terminal's machine is: the Mac, or a host the
    /// Mac is on.
    pub fn host_for(&self, target: &cordis_plugin::TerminalTarget) -> Host {
        let host = self.host();
        let id = format!("{}-{}-{}", host.id, target.host, target.terminal.replace('/', "-"));
        let here = target.host.eq_ignore_ascii_case(&self.machine);
        Host {
            label: if here { self.name.clone() } else { target.host.clone() },
            key_secret: Some(id.clone()),
            password_id: id.clone(),
            id,
            ..host
        }
    }
}

/// This Mac's host key, made the first time and kept after, readable by this
/// user alone: a device that trusted it once is not asked again.
pub fn host_identity(folder: &Path) -> Result<HostIdentity, String> {
    let path = folder.join(HOST_KEY);
    if let Ok(text) = std::fs::read_to_string(&path) {
        return HostIdentity::parse(&text).map_err(|error| error.to_string());
    }
    let identity = HostIdentity::generate().map_err(|error| error.to_string())?;
    let text = identity.to_openssh().map_err(|error| error.to_string())?;
    write_private(&path, text.as_bytes()).map_err(|error| error.to_string())?;
    Ok(identity)
}

/// Written whole, closed to other accounts before a byte is in it.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let partial = path.with_extension("partial");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&partial)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&partial, path)
}

/// Which open terminal a device that just arrived is shown: the one in
/// front here, unless another device already has it, then the first no one
/// has. `None` when every one is taken: the app opens another.
pub fn choose<T: PartialEq + Copy>(open: &[T], in_front: Option<T>, taken: &[T]) -> Option<T> {
    let free = |id: &T| !taken.contains(id);
    in_front.filter(free).or_else(|| open.iter().copied().find(free))
}

/// A served shell joined to a terminal here until either goes: first the
/// screen as it is, then everything the shell prints, while what the other
/// device types reaches the shell and its size becomes the terminal's.
pub async fn attach(mut share: Share, mut served: Served) {
    let to_client = served.to_client.clone();
    if to_client.send(share.state().to_vec()).await.is_err() {
        return;
    }
    let _ = share.fit(screen(served.size), cell(served.size));
    loop {
        tokio::select! {
            output = share.next_output() => match output {
                Some(bytes) => {
                    if to_client.send(bytes).await.is_err() {
                        return;
                    }
                }
                None => {
                    to_client.end(0).await;
                    return;
                }
            },
            message = served.from_client.recv() => match message {
                Some(FromClient::Typed(bytes)) => {
                    if share.write(bytes).is_err() {
                        to_client.end(1).await;
                        return;
                    }
                }
                Some(FromClient::Resized(size)) => {
                    let _ = share.fit(screen(size), cell(size));
                }
                Some(FromClient::Ended | FromClient::Gone) | None => return,
            },
        }
    }
}

/// A window's size as the terminal counts it.
fn screen(size: WindowSize) -> ScreenSize {
    let clamp = |value: u32| u16::try_from(value).unwrap_or(u16::MAX);
    ScreenSize::new(clamp(size.columns), clamp(size.rows))
}

/// A cell's size in pixels, when the window said how big it is.
fn cell(size: WindowSize) -> Option<[u32; 2]> {
    let [width, height] = size.pixels;
    (width > 0 && height > 0 && size.columns > 0 && size.rows > 0)
        .then(|| [width / size.columns, height / size.rows])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer() -> Offer {
        Offer {
            name: "Studio".into(),
            machine: "studio.local".into(),
            port: PORT,
            user: "roy".into(),
            host_key: format!("SHA256:{}", "A".repeat(43)),
            title: "zsh".into(),
            place: None,
            key: LoginKey([9u8; 32]),
            tunnel: None,
        }
    }

    #[test]
    fn an_offer_names_the_tunnel_tried_after_the_machine() {
        let offer = Offer { tunnel: Some("handoff.example.com".into()), ..offer() };
        assert_eq!(Offer::from_user_info(&offer.user_info()), Ok(offer.clone()));
        let host = offer.host();
        assert_eq!(host.addresses(), ["studio.local"]);
        assert_eq!(host.tunnel.as_deref(), Some("handoff.example.com"));
        let mut info = offer.user_info();
        info["tunnel"] = json!("-oProxyCommand=x");
        assert!(Offer::from_user_info(&info).is_err());
        // A Mac from before 0034 sends none.
        let mut old = offer.user_info();
        old.as_object_mut().map(|fields| fields.remove("tunnel"));
        assert_eq!(Offer::from_user_info(&old).map(|offer| offer.tunnel), Ok(None));
    }

    #[test]
    fn the_mac_s_host_is_named_for_the_terminal_s() {
        let offer = Offer { place: Some("Arrhenius".into()), ..offer() };
        assert_eq!(Offer::from_user_info(&offer.user_info()), Ok(offer.clone()));
        assert_eq!(offer.host().label, "Arrhenius", "what its plugins reach is there");
        assert_eq!(offer.question().title, "Continue zsh from Studio?");
        assert_eq!(offer.host().hostname, "studio.local");
        // A Mac from before names none: the Mac's own name.
        let mut old = offer.user_info();
        old.as_object_mut().map(|fields| fields.remove("place"));
        let old = Offer::from_user_info(&old).unwrap();
        assert_eq!((old.host().label, old.place), ("Studio".to_owned(), None));
    }

    #[test]
    fn a_terminal_no_tab_shows_is_opened_and_only_then_refused() {
        let soon = Duration::from_secs(1);
        assert_eq!(step(true, true, false, soon), Step::Show);
        assert_eq!(step(false, true, false, soon), Step::Open);
        assert_eq!(step(false, true, true, soon), Step::Wait);
        assert_eq!(step(true, true, true, OPENING_WAIT), Step::Show);
        assert_eq!(step(false, true, true, OPENING_WAIT), Step::Refuse);
        // Another machine's terminal is not found with a shell on this one.
        assert_eq!(step(false, false, false, soon), Step::Refuse);
    }

    #[test]
    fn a_notice_s_terminal_is_a_host_of_its_own() {
        use cordis_plugin::TerminalTarget;
        let offer = offer();
        let here = offer.host_for(&TerminalTarget::new("studio.local", "/dev/ttys004"));
        assert_eq!((here.label.as_str(), here.hostname.as_str()), ("Studio", "studio.local"));
        assert_eq!(here.key_secret.as_ref(), Some(&here.id), "its key goes with it");
        let far = offer.host_for(&TerminalTarget::new("arrhenius", "/dev/pts/3"));
        assert_eq!((far.label.as_str(), far.hostname.as_str()), ("arrhenius", "studio.local"));
        let ids = [offer.host().id, here.id.clone(), far.id];
        assert!(ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2], "{ids:?}");
        let again = offer.host_for(&TerminalTarget::new("studio.local", "ttys004"));
        assert_eq!(again.id, here.id, "a second tap finds the first");
    }

    #[test]
    fn an_offer_reads_back_as_it_was_written() {
        let offer = offer();
        assert_eq!(Offer::from_user_info(&offer.user_info()), Ok(offer.clone()));
        assert_eq!(offer.question().title, "Continue zsh from Studio?");
        let host = offer.host();
        assert!(host.id.starts_with(HOST_PREFIX) && !host.is_local());
        assert_eq!((host.hostname.as_str(), host.port), ("studio.local", PORT));
        assert_eq!(host.key_secret.as_deref(), Some(host.id.as_str()));
        assert_eq!(host.route_problem(), None);
    }

    #[test]
    fn an_offer_that_names_no_terminal_is_refused() {
        let good = offer().user_info();
        let broken = |field: &str, value: Value| {
            let mut info = good.clone();
            info[field] = value;
            Offer::from_user_info(&info).is_err()
        };
        assert!(broken("machine", json!("studio.local -oProxyCommand=x")));
        assert!(broken("machine", json!("-oops")));
        assert!(broken("port", json!("0")));
        assert!(broken("port", json!(2223)), "every field is a string");
        assert!(broken("hostKey", json!("MD5:aa")));
        assert!(broken("user", json!("roy\nx")));
        assert!(broken("key", json!(null)));
        assert!(broken("key", json!("AAAA")), "not 32 bytes");
        assert!(broken("name", json!("")));
        // A title is cut and cleaned, never the reason to refuse.
        let mut info = good.clone();
        info["title"] = json!(format!("a\u{7}b{}", "c".repeat(300)));
        let title = Offer::from_user_info(&info).unwrap().title;
        assert!(title.starts_with("abc") && title.chars().count() == 128);
    }

    #[test]
    fn the_offers_key_is_the_one_the_mac_lets_in() {
        let key = LoginKey::generate().unwrap();
        assert_ne!(key, LoginKey::generate().unwrap(), "each start makes its own");
        let pem = key.openssh().unwrap();
        let held = HostIdentity::parse(&pem).unwrap().public_key();
        assert_eq!(held.trim(), key.authorized_key().trim());
        assert_eq!(format!("{key:?}"), "LoginKey(..)", "never printed");
    }

    /// Handoff matches an activity only to an app that declares its type.
    #[test]
    fn both_apps_declare_the_activity() {
        let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts");
        for script in ["build-app.sh", "build-ios-app.sh"] {
            let text = std::fs::read_to_string(scripts.join(script)).unwrap();
            assert!(text.contains(&format!("<string>{ACTIVITY}</string>")), "{script}");
        }
    }

    #[test]
    fn a_newcomer_gets_the_terminal_in_front_unless_it_is_taken() {
        let open = [1, 2, 3];
        assert_eq!(choose(&open, Some(2), &[]), Some(2));
        assert_eq!(choose(&open, Some(2), &[2]), Some(1));
        assert_eq!(choose(&open, None, &[1]), Some(2));
        assert_eq!(choose(&open, Some(3), &[1, 2, 3]), None, "all taken: another opens");
        assert_eq!(choose::<u8>(&[], None, &[]), None);
    }

    #[test]
    fn the_host_key_is_made_once_and_kept_private() {
        let folder = std::env::temp_dir().join(format!("cordis-handoff-{}", uuid::Uuid::new_v4()));
        let first = host_identity(&folder).unwrap();
        let again = host_identity(&folder).unwrap();
        assert_eq!(first.fingerprint(), again.fingerprint());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(folder.join(HOST_KEY)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_window_in_pixels_gives_its_cell() {
        let size = WindowSize { columns: 80, rows: 24, pixels: [640, 480] };
        assert_eq!(cell(size), Some([8, 20]));
        assert_eq!(cell(WindowSize::new(80, 24)), None);
        assert_eq!(screen(WindowSize::new(100_000, 0)), ScreenSize::new(u16::MAX, 1));
    }
}
