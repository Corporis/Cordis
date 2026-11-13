//! Settings ▸ Identities ▸ a host ▸ Set Up Tunnel and Remove Tunnel
//! (Decisions/0025): Cloudflare is asked for a tunnel to the host's SSH
//! port, and the connector is put on the host through the terminal already
//! logged in to it — the same lease Install Key uses.
//!
//! Each step is said on the host's page while it runs. The tunnel is kept in
//! the library as soon as Cloudflare has made it, so a setup the host cuts
//! short is finished by setting up again rather than by making another.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::Context;
use serde_json::{Value, json};
use tether_desktop::cloudflare::API_TOKEN_ITEM;
use tether_desktop::cloudflare::access::{self, DeviceToken};
use tether_desktop::cloudflare::api::{ApiError, Client, Curl, Health};
use tether_desktop::cloudflare::remote::{self, Paths, Progress};
use tether_desktop::dialog::{Action, Dialog, Field, FieldKind, Role};
use tether_desktop::network::{Network, system_rules};
use tether_desktop::settings::Section;
use tether_ffi::{CancellationToken, RemoteConnection};
use tokio::sync::mpsc;

use crate::platform::{self, DeviceKeychain, secrets};
use crate::workspace::Desktop;

const NOT_CONNECTED: &str = "Connect to this host to set up its tunnel.";
const NOT_CONNECTED_REMOVE: &str =
    "The tunnel was removed from Cloudflare. Connect to this host to stop its connector.";
/// How often the far machine's progress is read, and for how long.
const STATUS_EVERY: Duration = Duration::from_secs(2);
const INSTALL_FOR: Duration = Duration::from_secs(240);
/// How long Cloudflare is given to see the connector arrive.
const HEALTH_FOR: Duration = Duration::from_secs(90);

/// What a running setup tells the page.
enum Step {
    Progress(&'static str),
    /// Cloudflare made it: keep it now, whatever happens next.
    Made(Value),
    /// A service token made for this device: kept in the keychain now.
    Device(DeviceToken),
    Done(Result<Option<String>, String>),
}

/// Said when Access could not be put in front of a tunnel that works.
const UNPROTECTED: &str = "Anyone can reach this host's SSH port through its tunnel: Cloudflare Access could not be set up.";

/// What a setup starts from.
struct Plan {
    api_token: String,
    label: String,
    hostname: String,
    /// The tunnel this host already has, when a setup is run again.
    existing: Option<(String, String)>,
    /// The Access application its record names, when it has one.
    access_app: Option<String>,
    /// This device's service tokens, by account.
    devices: Vec<DeviceToken>,
    proxy: Option<String>,
}

impl Desktop {
    /// The host page's Set Up Tunnel…: a hostname, then the rest.
    pub(super) fn set_up_tunnel(&mut self, host: &str, cx: &mut Context<Self>) {
        let api_token = match secrets::read(secrets::CREDENTIALS, API_TOKEN_ITEM) {
            Ok(Some(token)) => token,
            // Nothing to make one with: where the token goes is where they land.
            Ok(None) => return self.open_network(cx),
            Err(error) => return self.change_library(cx, |_| Err(error)),
        };
        let Some(session) = self.connected(host) else {
            return self.change_library(cx, |_| Err(NOT_CONNECTED.into()));
        };
        let Some(found) = self.hosts.iter().find(|h| h.id == host).cloned() else { return };
        let record =
            self.library.as_ref().and_then(|l| l.record(host).cloned()).unwrap_or_default();
        let tunnel = &record["profile"]["tunnel"];
        let text = |key: &str| tunnel[key].as_str().map(str::to_owned);
        let existing = text("accountID").zip(text("tunnelID"));
        let access_app = text("accessAppID");
        let devices = kept_devices();
        let mut field = Field::new("ssh.example.org", FieldKind::Text);
        field.initial = found.tunnel.clone().unwrap_or_default();
        let dialog = Dialog::new(
            format!("Set Up a Tunnel to {}", found.display_name()),
            Some("The hostname it will be reached at.".into()),
            vec![field],
            vec![Action::cancel("Cancel"), Action::confirm("Set Up")],
        );
        let Some(reply) = self.ask_in_settings(&dialog, cx) else { return };
        let host = host.to_owned();
        cx.spawn(async move |this, cx| {
            let Some(reply) = reply.await.ok().flatten().filter(|r| dialog.affirms(r)) else {
                return;
            };
            let hostname =
                reply.values.first().map(|h| h.trim().to_ascii_lowercase()).unwrap_or_default();
            if !valid_hostname(&hostname) {
                let _ = this.update(cx, |this, cx| {
                    this.change_library(cx, |_| Err(format!("{hostname} is not a hostname.")));
                    this.show_settings(cx);
                });
                return;
            }
            let plan = Plan {
                api_token,
                label: found.display_name(),
                hostname,
                existing,
                access_app,
                devices,
                proxy: api_proxy(),
            };
            let _ = this.update(cx, |this, cx| this.run_tunnel_setup(host, session, plan, cx));
        })
        .detach();
    }

    fn run_tunnel_setup(
        &mut self,
        host: String,
        session: Arc<tether_ffi::Session>,
        plan: Plan,
        cx: &mut Context<Self>,
    ) {
        let (steps, mut heard) = mpsc::unbounded_channel();
        self.runtime.spawn(async move {
            let result = set_up(&session, &plan, &steps).await;
            let _ = steps.send(Step::Done(result));
        });
        self.tunnel_progress(&host, Some("Creating the tunnel…"), cx);
        cx.spawn(async move |this, cx| {
            while let Some(step) = heard.recv().await {
                let finished = matches!(step, Step::Done(_));
                let _ = this.update(cx, |this, cx| match step {
                    Step::Progress(text) => this.tunnel_progress(&host, Some(text), cx),
                    Step::Made(tunnel) => this.change_library(cx, |library| {
                        library.set_tunnel(&host, Some(tunnel), &DeviceKeychain)
                    }),
                    Step::Device(token) => this.change_library(cx, |_| keep_device(token)),
                    Step::Done(result) => {
                        this.tunnel_progress(&host, None, cx);
                        this.change_library(cx, |_| match result {
                            Ok(None) => Ok(()),
                            Ok(Some(warning)) | Err(warning) => Err(warning),
                        });
                    }
                });
                let _ = this.update(cx, |this, cx| this.show_settings(cx));
                if finished {
                    break;
                }
            }
        })
        .detach();
    }

    /// The host page's Remove Tunnel…: the connector off the host when it
    /// is connected, the tunnel and its record out of Cloudflare, and the
    /// route out of the library.
    pub(super) fn remove_tunnel(&mut self, host: &str, cx: &mut Context<Self>) {
        let Some(found) = self.hosts.iter().find(|h| h.id == host).cloned() else { return };
        let record =
            self.library.as_ref().and_then(|l| l.record(host).cloned()).unwrap_or_default();
        let tunnel = record["profile"]["tunnel"].clone();
        let dialog = Dialog::confirm(
            format!("Remove the Tunnel to {}?", found.display_name()),
            None,
            "Remove",
            Role::Destructive,
            Vec::new(),
        );
        let Some(reply) = self.ask_in_settings(&dialog, cx) else { return };
        let session = self.connected(host);
        let api_token = secrets::read(secrets::CREDENTIALS, API_TOKEN_ITEM).ok().flatten();
        let host = host.to_owned();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            if !reply.await.ok().flatten().is_some_and(|r| dialog.affirms(&r)) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.tunnel_progress(&host, Some("Removing the tunnel…"), cx);
                this.show_settings(cx);
            });
            let connected = session.is_some();
            let removed = runtime
                .spawn(async move { remove(session, api_token, tunnel).await })
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.tunnel_progress(&host, None, cx);
                this.change_library(cx, |library| match removed {
                    Ok(()) => {
                        library.set_tunnel(&host, None, &DeviceKeychain)?;
                        if connected { Ok(()) } else { Err(NOT_CONNECTED_REMOVE.into()) }
                    }
                    Err(error) => Err(error),
                });
                this.show_settings(cx);
            });
        })
        .detach();
    }

    /// The host page's Protect with Access, for a tunnel made without it:
    /// the Access step of a setup, alone.
    pub(super) fn protect_tunnel(&mut self, host: &str, cx: &mut Context<Self>) {
        let api_token = match secrets::read(secrets::CREDENTIALS, API_TOKEN_ITEM) {
            Ok(Some(token)) => token,
            Ok(None) => return self.open_network(cx),
            Err(error) => return self.change_library(cx, |_| Err(error)),
        };
        let Some(found) = self.hosts.iter().find(|h| h.id == host).cloned() else { return };
        let record =
            self.library.as_ref().and_then(|l| l.record(host).cloned()).unwrap_or_default();
        let mut tunnel = record["profile"]["tunnel"].clone();
        let text = |key: &str| tunnel[key].as_str().map(str::to_owned);
        let (Some(account), Some(hostname)) = (text("accountID"), text("hostname")) else {
            return;
        };
        let (label, devices, proxy) = (found.display_name(), kept_devices(), api_proxy());
        let existing = text("accessAppID");
        self.tunnel_progress(host, Some("Putting Cloudflare Access in front of it…"), cx);
        let work = self.runtime.spawn_blocking(move || {
            let curl = Curl { proxy };
            protect(&Client::new(api_token, &curl), &account, &hostname, &label, existing, &devices)
                .map_err(|e| e.to_string())
        });
        let host = host.to_owned();
        cx.spawn(async move |this, cx| {
            let done = work.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.tunnel_progress(&host, None, cx);
                this.change_library(cx, |library| {
                    let (app, device) = done?;
                    if let Some(device) = device {
                        keep_device(device)?;
                    }
                    tunnel["accessAppID"] = app.into();
                    library.set_tunnel(&host, Some(tunnel), &DeviceKeychain)
                });
                this.show_settings(cx);
            });
        })
        .detach();
    }

    /// What the host page says while a tunnel is being set up or removed.
    fn tunnel_progress(&mut self, host: &str, text: Option<&str>, _cx: &mut Context<Self>) {
        if let Some(settings) = &mut self.settings {
            match text {
                Some(text) => settings.tunnels.insert(host.to_owned(), text.to_owned()),
                None => {
                    // What the account holds changed: read it again when shown.
                    settings.cloudflare.inventory = None;
                    settings.tunnels.remove(host)
                }
            };
        }
    }

    /// Settings ▸ Network, where the API token is added.
    fn open_network(&mut self, cx: &mut Context<Self>) {
        if let Some(settings) = &mut self.settings {
            settings.route = settings.route.choosing(Section::Network);
            settings.draft = None;
        }
        self.show_settings(cx);
    }

    /// Puts `dialog` on the Settings window.
    pub(super) fn ask_in_settings(
        &mut self,
        dialog: &Dialog,
        cx: &mut Context<Self>,
    ) -> Option<tokio::sync::oneshot::Receiver<Option<tether_desktop::dialog::Reply>>> {
        let settings = self.settings.as_ref()?;
        settings.window.update(cx, |_, window, _| platform::ask(window, dialog)).ok()
    }
}

/// A hostname a tunnel can be reached at: labels of letters, digits and
/// hyphens, at least two of them.
fn valid_hostname(name: &str) -> bool {
    let labels: Vec<&str> = name.split('.').collect();
    labels.len() >= 2
        && name.len() <= 253
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// The proxy Settings ▸ Network gives `api.cloudflare.com`.
pub(super) fn api_proxy() -> Option<String> {
    let environment = tether_tunnel::ProxyRules::from_environment();
    Network::load()
        .proxy_for("api.cloudflare.com", &environment, &system_rules)
        .ok()
        .flatten()
        .map(|(server, _)| server.url())
}

/// Blocking calls, off the runtime's threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(|error| error.to_string())?
}

/// This device's service token for `account` — the one kept, while
/// Cloudflare still has it, else one made now — let in to every Tether
/// application there, and the application on `hostname` linked to it. The
/// application's id, and the token when it is new and has to be kept.
fn protect(
    client: &Client<'_>,
    account: &str,
    hostname: &str,
    label: &str,
    existing: Option<String>,
    devices: &[DeviceToken],
) -> Result<(String, Option<DeviceToken>), ApiError> {
    let kept = devices.iter().find(|d| d.account == account);
    let (device, new) = match kept {
        Some(device) if client.device_token_exists(account, &device.id)? => (device.clone(), false),
        _ => (client.create_device_token(account, &device_name())?, true),
    };
    client.admit(account, &device.id)?;
    let app = client.protect(account, hostname, label, existing.as_deref())?;
    Ok((app.id, new.then_some(device)))
}

/// What this device is called where a person sees its service token.
pub(super) fn device_name() -> String {
    #[cfg(target_os = "macos")]
    if let Ok(output) =
        std::process::Command::new("scutil").args(["--get", "ComputerName"]).output()
        && output.status.success()
    {
        let name = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !name.is_empty() {
            return name;
        }
    }
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "desktop".into())
}

/// The service tokens this device keeps; none when the keychain says none.
pub(super) fn kept_devices() -> Vec<DeviceToken> {
    secrets::read(secrets::CREDENTIALS, access::DEVICE_ITEM)
        .ok()
        .flatten()
        .map(|text| access::parse_devices(&text))
        .unwrap_or_default()
}

/// Keeps `token` as this device's for its account, in place of another.
pub(super) fn keep_device(token: DeviceToken) -> Result<(), String> {
    let mut devices: Vec<DeviceToken> =
        kept_devices().into_iter().filter(|d| d.account != token.account).collect();
    devices.push(token);
    store_devices(&devices)
}

pub(super) fn store_devices(devices: &[DeviceToken]) -> Result<(), String> {
    secrets::write(
        secrets::CREDENTIALS,
        access::DEVICE_ITEM,
        "Tether — Cloudflare Access service tokens",
        &access::devices_text(devices),
    )
}

async fn set_up(
    session: &tether_ffi::Session,
    plan: &Plan,
    steps: &mpsc::UnboundedSender<Step>,
) -> Result<Option<String>, String> {
    let say = |text| {
        let _ = steps.send(Step::Progress(text));
    };
    // Cloudflare: the tunnel, what it sends where, and the name for it.
    let (token, proxy, hostname, label, existing) = (
        plan.api_token.clone(),
        plan.proxy.clone(),
        plan.hostname.clone(),
        plan.label.clone(),
        plan.existing.clone(),
    );
    let devices = plan.devices.clone();
    let access_app = plan.access_app.clone();
    let made = steps.clone();
    let (account, tunnel, run_token, unprotected) = blocking(move || {
        let curl = Curl { proxy };
        let client = Client::new(token, &curl);
        let zone = client.zone_for(&hostname).map_err(|e| e.to_string())?;
        let (account, tunnel, run_token) = match existing {
            Some((account, tunnel)) => {
                let run = client.token_of(&account, &tunnel).map_err(|e| e.to_string())?;
                (account, tunnel, run)
            }
            None => {
                let made =
                    client.create_tunnel(&zone.account, &label).map_err(|e| e.to_string())?;
                (zone.account.clone(), made.id, made.token)
            }
        };
        client.configure(&account, &tunnel, &hostname).map_err(|e| e.to_string())?;
        let mut record = json!({"hostname": hostname, "tunnelID": tunnel, "accountID": account});
        if let Some(app) = &access_app {
            record["accessAppID"] = app.clone().into();
        }
        let _ = made.send(Step::Made(record.clone()));
        // Access before the name resolves: the hostname is never reachable
        // without it when it can be had.
        let _ = made.send(Step::Progress("Putting Cloudflare Access in front of it…"));
        let unprotected = match protect(&client, &account, &hostname, &label, access_app, &devices)
        {
            Ok((app, new_device)) => {
                if let Some(device) = new_device {
                    let _ = made.send(Step::Device(device));
                }
                record["accessAppID"] = app.into();
                let _ = made.send(Step::Made(record));
                None
            }
            Err(error) => Some(format!("{UNPROTECTED} {error}")),
        };
        client.route(&zone.id, &hostname, &tunnel).map_err(|e| e.to_string())?;
        Ok((account, tunnel, run_token, unprotected))
    })
    .await?;

    // The host: the connector, kept running.
    say("Installing the connector on the host…");
    let connection = session.connection().ok_or_else(|| NOT_CONNECTED.to_owned())?;
    let warning = install(&connection, &run_token, &say).await?;

    // Cloudflare again: until it sees the connector.
    say("Waiting for Cloudflare to see the connector…");
    let started = Instant::now();
    loop {
        let (token, proxy, account, tunnel) =
            (plan.api_token.clone(), plan.proxy.clone(), account.clone(), tunnel.clone());
        let health = blocking(move || {
            Client::new(token, &Curl { proxy }).health(&account, &tunnel).map_err(|e| e.to_string())
        })
        .await?;
        if matches!(health, Health::Healthy | Health::Degraded) {
            return Ok(unprotected.or(warning));
        }
        if started.elapsed() > HEALTH_FOR {
            return Err("The connector is running on the host but has not reached Cloudflare. A host that can only go out through a proxy cannot reach it yet.".into());
        }
        tokio::time::sleep(STATUS_EVERY).await;
    }
}

/// The script and the token copied over, the script run detached, and its
/// progress read until it settles. A warning when it runs but will not
/// outlive the last login.
async fn install(
    connection: &RemoteConnection,
    run_token: &str,
    say: &impl Fn(&'static str),
) -> Result<Option<String>, String> {
    let token_file = remote::token_file(run_token)
        .ok_or_else(|| "Cloudflare gave a token that cannot be written safely.".to_owned())?;
    let home = run(connection, remote::PREPARE).await?;
    let paths = Paths::under(&home)
        .ok_or_else(|| "The host's home directory is not one Tether can use.".to_owned())?;
    upload(connection, &[(remote::SCRIPT, &paths.script), (&token_file, &paths.token)]).await?;
    run(connection, &remote::start(&paths)).await?;
    let started = Instant::now();
    loop {
        tokio::time::sleep(STATUS_EVERY).await;
        let progress = Progress::parse(&run(connection, &remote::status(&paths)).await?);
        if !progress.settled() {
            say(progress.label());
        }
        match progress {
            Progress::Running { lingers: true, .. } => return Ok(None),
            Progress::Running { lingers: false, .. } => {
                return Ok(Some("The tunnel stops when the last login to this host ends: the host does not let services outlive a login.".into()));
            }
            Progress::Failed(code) => return Err(remote::reason(&code)),
            _ if started.elapsed() > INSTALL_FOR => {
                return Err("The host did not finish setting up the connector in time.".into());
            }
            _ => {}
        }
    }
}

/// A command's output, or why it failed. The output is remote data: only
/// read, never shown.
async fn run(connection: &RemoteConnection, command: &str) -> Result<String, String> {
    let output = connection
        .execute(command.to_owned(), CancellationToken::new())
        .await
        .map_err(|error| error.to_string())?;
    if output.status != Some(0) {
        return Err("A command on the host failed.".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Copies each text to its path on the host, through a folder only this
/// account can read here too, removed as soon as it is copied.
async fn upload(connection: &RemoteConnection, files: &[(&str, &String)]) -> Result<(), String> {
    let staging = staging_dir()?;
    let result = async {
        let remote = connection.files(CancellationToken::new()).await.map_err(|e| e.to_string())?;
        for (index, (text, path)) in files.iter().enumerate() {
            let local = staging.join(index.to_string());
            write_private(&local, text)?;
            remote
                .upload(
                    local.to_string_lossy().into_owned(),
                    (*path).clone(),
                    true,
                    None,
                    CancellationToken::new(),
                )
                .await
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    .await;
    let _ = std::fs::remove_dir_all(&staging);
    result
}

fn staging_dir() -> Result<std::path::PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("tether-tunnel-{}", uuid::Uuid::new_v4().simple()));
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(&dir).map_err(|error| error.to_string())?;
    Ok(dir)
}

fn write_private(path: &std::path::Path, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|error| error.to_string())?;
    file.write_all(text.as_bytes()).map_err(|error| error.to_string())
}

async fn remove(
    session: Option<Arc<tether_ffi::Session>>,
    api_token: Option<String>,
    tunnel: Value,
) -> Result<(), String> {
    if let Some(connection) = session.and_then(|s| s.connection()) {
        let home = run(&connection, remote::PREPARE).await?;
        if let Some(paths) = Paths::under(&home) {
            let left = run(&connection, &remote::uninstall(&paths)).await?;
            if let Progress::Failed(code) = Progress::parse(&left) {
                return Err(remote::reason(&code));
            }
        }
    }
    let text = |key: &str| tunnel[key].as_str().map(str::to_owned);
    if let (Some(token), Some(account), Some(id), Some(hostname)) =
        (api_token, text("accountID"), text("tunnelID"), text("hostname"))
    {
        let proxy = api_proxy();
        let app = text("accessAppID");
        blocking(move || {
            let curl = Curl { proxy };
            let client = Client::new(token, &curl);
            if let Some(app) = app {
                client.unprotect(&account, &app).map_err(|e| e.to_string())?;
            }
            client.remove(&account, &id, &hostname).map_err(|e| e.to_string())
        })
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tunnel_hostname_is_a_dns_name_and_nothing_else() {
        for good in ["box.example.org", "a-b.c.example.org", "x1.y2"] {
            assert!(valid_hostname(good), "{good}");
        }
        for bad in [
            "box",
            "-box.example.org",
            "box-.example.org",
            "bo x.example.org",
            "https://box.example.org",
            "box..org",
            "",
        ] {
            assert!(!valid_hostname(bad), "{bad}");
        }
    }

    #[test]
    fn what_is_copied_to_the_host_is_staged_closed_to_other_accounts() {
        let dir = staging_dir().unwrap();
        let file = dir.join("0");
        write_private(&file, "TUNNEL_TOKEN=x\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert!(write_private(&file, "again").is_err(), "never written over");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
