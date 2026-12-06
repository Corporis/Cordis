//! Cloudflare Access around a tunnel (Decisions/0026), made with the
//! person's API token: one Access application per tunnel hostname, two
//! account-wide policies every such application links to, and a service
//! token per device.
//!
//! - **Cordis devices** (`non_identity`): the service tokens of the devices
//!   that hold an API token. Admitting a device adds its token; revoking
//!   one deletes the token, and with it every way that device had in.
//! - **Cordis people** (`allow`): the emails that may sign in through a
//!   browser — what a device without a service token does.
//!
//! The machines (tunnels) and devices (service tokens) Cordis made are told
//! from a person's others by their `cordis-` names.

use serde_json::{Value, json};

use super::access::DeviceToken;
use super::api::{ApiError, Client, Health, TUNNEL_PREFIX};

pub const DEVICES_POLICY: &str = "Cordis devices";
pub const PEOPLE_POLICY: &str = "Cordis people";
/// How long a device's service token lasts before it is made again.
const TOKEN_DURATION: &str = "8760h";
/// How long a browser sign-in lasts.
const SESSION: &str = "24h";

/// A tunnel Cordis made, as Cloudflare lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub account: String,
    pub id: String,
    pub name: String,
    pub health: Health,
    /// The hostname its configuration sends to SSH; none when unreadable.
    pub hostname: Option<String>,
}

/// A device's service token, as Cloudflare lists it — never its secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub account: String,
    pub id: String,
    pub name: String,
    /// `2027-11-13T…`, as Cloudflare writes it.
    pub expires: Option<String>,
}

/// One account, as Settings ▸ Network shows it: the machines Cordis made
/// there, and — when the token may see Access — the devices let in and the
/// emails that may sign in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub machines: Vec<Machine>,
    pub access: Result<(Vec<Device>, Vec<String>), String>,
}

/// An Access application: its id, and the audience its tokens carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub id: String,
    pub aud: String,
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

/// A name Cordis gave, as a person reads it: `cordis-gpu-box-1a2b3c` is
/// `gpu-box`. A name of another shape is shown as it is.
pub fn shown_name(name: &str) -> &str {
    let Some(rest) = name.strip_prefix(TUNNEL_PREFIX) else { return name };
    match rest.rsplit_once('-') {
        Some((base, suffix))
            if !base.is_empty()
                && suffix.len() == 6
                && suffix.chars().all(|c| c.is_ascii_hexdigit()) =>
        {
            base
        }
        _ => rest,
    }
}

/// `cordis-<device>-<suffix>`, in what a name may hold.
pub fn device_token_name(device: &str) -> String {
    super::api::tunnel_name(device)
}

impl Client<'_> {
    /// The accounts the token can see, by id and name.
    pub fn accounts(&self) -> Result<Vec<(String, String)>, ApiError> {
        let found = self.call("GET", "/accounts?per_page=50", None)?;
        Ok(found
            .as_array()
            .into_iter()
            .flatten()
            .map(|account| (text(account, "id"), text(account, "name")))
            .filter(|(id, _)| !id.is_empty())
            .collect())
    }

    fn policy_named(&self, account: &str, name: &str) -> Result<Option<Value>, ApiError> {
        let found = self.call("GET", &format!("/accounts/{account}/access/policies"), None)?;
        Ok(found.as_array().into_iter().flatten().find(|policy| policy["name"] == name).cloned())
    }

    /// A service token for this device, in `account`.
    pub fn create_device_token(
        &self,
        account: &str,
        device: &str,
    ) -> Result<DeviceToken, ApiError> {
        let body = json!({"name": device_token_name(device), "duration": TOKEN_DURATION});
        let made =
            self.call("POST", &format!("/accounts/{account}/access/service_tokens"), Some(body))?;
        let token = DeviceToken {
            account: account.to_owned(),
            id: text(&made, "id"),
            client_id: text(&made, "client_id"),
            client_secret: text(&made, "client_secret"),
        };
        if token.id.is_empty() || token.client_id.is_empty() || token.client_secret.is_empty() {
            return Err(ApiError::Unexpected("a service token with no secret".into()));
        }
        Ok(token)
    }

    /// Whether a service token kept here is still one Cloudflare has.
    pub fn device_token_exists(&self, account: &str, id: &str) -> Result<bool, ApiError> {
        match self.call("GET", &format!("/accounts/{account}/access/service_tokens/{id}"), None) {
            Ok(_) => Ok(true),
            Err(ApiError::Refused { status: 404, .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Lets `token` in to every Cordis application in `account`: the
    /// devices policy, made when there is none, with the token among its
    /// rules. Rules for tokens that are gone are dropped. The policy's id.
    pub fn admit(&self, account: &str, token: &str) -> Result<String, ApiError> {
        let alive: Vec<String> = self.devices(account)?.into_iter().map(|d| d.id).collect();
        let existing = self.policy_named(account, DEVICES_POLICY)?;
        let mut include: Vec<Value> = existing
            .as_ref()
            .and_then(|policy| policy["include"].as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter(|rule| {
                rule["service_token"]["token_id"]
                    .as_str()
                    .is_some_and(|id| alive.iter().any(|a| a == id))
            })
            .collect();
        if !include.iter().any(|rule| rule["service_token"]["token_id"] == token) {
            include.push(json!({"service_token": {"token_id": token}}));
        }
        let body = json!({"name": DEVICES_POLICY, "decision": "non_identity", "include": include});
        let saved = match existing {
            Some(policy) => {
                let id = text(&policy, "id");
                self.call("PUT", &format!("/accounts/{account}/access/policies/{id}"), Some(body))?
            }
            None => {
                self.call("POST", &format!("/accounts/{account}/access/policies"), Some(body))?
            }
        };
        Ok(text(&saved, "id"))
    }

    /// The emails that may sign in through a browser.
    pub fn people(&self, account: &str) -> Result<Vec<String>, ApiError> {
        let policy = self.policy_named(account, PEOPLE_POLICY)?;
        Ok(policy
            .and_then(|policy| policy["include"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|rule| rule["email"]["email"].as_str().map(str::to_owned))
            .collect())
    }

    /// Who may sign in through a browser: the people policy, made when
    /// there is none and linked to every Cordis application. At least one
    /// email — a policy that lets nobody in is no policy.
    pub fn set_people(&self, account: &str, emails: &[String]) -> Result<(), ApiError> {
        if emails.is_empty() {
            return Err(ApiError::Refused { status: 400, message: "no email given".into() });
        }
        let include: Vec<Value> =
            emails.iter().map(|email| json!({"email": {"email": email}})).collect();
        let body = json!({"name": PEOPLE_POLICY, "decision": "allow", "include": include});
        match self.policy_named(account, PEOPLE_POLICY)? {
            Some(policy) => {
                let id = text(&policy, "id");
                self.call("PUT", &format!("/accounts/{account}/access/policies/{id}"), Some(body))?;
            }
            None => {
                self.call("POST", &format!("/accounts/{account}/access/policies"), Some(body))?;
                // Applications made before it was are linked to it now.
                for app in self.cordis_apps(account)? {
                    let domain = text(&app, "domain");
                    let name = text(&app, "name");
                    self.save_app(account, Some(&text(&app, "id")), &domain, &name)?;
                }
            }
        }
        Ok(())
    }

    fn cordis_apps(&self, account: &str) -> Result<Vec<Value>, ApiError> {
        let found = self.call("GET", &format!("/accounts/{account}/access/apps"), None)?;
        Ok(found
            .as_array()
            .into_iter()
            .flatten()
            .filter(|app| text(app, "name").starts_with(APP_PREFIX))
            .cloned()
            .collect())
    }

    /// The application at `hostname` — Cordis's when it is named so.
    fn app_at(&self, account: &str, hostname: &str) -> Result<Option<Value>, ApiError> {
        let found = self.call(
            "GET",
            &format!("/accounts/{account}/access/apps?domain={hostname}&exact=true"),
            None,
        )?;
        Ok(found.as_array().into_iter().flatten().find(|app| app["domain"] == hostname).cloned())
    }

    /// The application guarding `hostname`, linked to the devices policy
    /// and to the people policy when there is one. `existing` is the one
    /// this host's record names, updated in place; an application someone
    /// else put on the hostname is theirs, and is not touched.
    pub fn protect(
        &self,
        account: &str,
        hostname: &str,
        label: &str,
        existing: Option<&str>,
    ) -> Result<App, ApiError> {
        let mut existing = existing.map(str::to_owned);
        if existing.is_none()
            && let Some(app) = self.app_at(account, hostname)?
        {
            if !text(&app, "name").starts_with(APP_PREFIX) {
                return Err(ApiError::Refused {
                    status: 409,
                    message: format!(
                        "{hostname} is already behind an Access application that is not Cordis's"
                    ),
                });
            }
            existing = Some(text(&app, "id"));
        }
        self.save_app(account, existing.as_deref(), hostname, &app_name(label))
    }

    fn save_app(
        &self,
        account: &str,
        existing: Option<&str>,
        hostname: &str,
        name: &str,
    ) -> Result<App, ApiError> {
        let mut policies = Vec::new();
        if let Some(devices) = self.policy_named(account, DEVICES_POLICY)? {
            policies.push(json!({"id": text(&devices, "id"), "precedence": 1}));
        }
        if let Some(people) = self.policy_named(account, PEOPLE_POLICY)? {
            policies.push(json!({"id": text(&people, "id"), "precedence": 2}));
        }
        let body = json!({
            "type": "self_hosted",
            "name": name,
            "domain": hostname,
            "session_duration": SESSION,
            "app_launcher_visible": false,
            "service_auth_401_redirect": true,
            "policies": policies,
        });
        let saved = match existing {
            Some(id) => {
                match self.call(
                    "PUT",
                    &format!("/accounts/{account}/access/apps/{id}"),
                    Some(body.clone()),
                ) {
                    Err(ApiError::Refused { status: 404, .. }) => {
                        self.call("POST", &format!("/accounts/{account}/access/apps"), Some(body))?
                    }
                    other => other?,
                }
            }
            None => self.call("POST", &format!("/accounts/{account}/access/apps"), Some(body))?,
        };
        let app = App { id: text(&saved, "id"), aud: text(&saved, "aud") };
        if app.id.is_empty() {
            return Err(ApiError::Unexpected("an Access application with no id".into()));
        }
        Ok(app)
    }

    /// Takes an application away; one already gone is fine.
    pub fn unprotect(&self, account: &str, app: &str) -> Result<(), ApiError> {
        match self.call("DELETE", &format!("/accounts/{account}/access/apps/{app}"), None) {
            Ok(_) | Err(ApiError::Refused { status: 404, .. }) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// The application Cordis put on `hostname`, if any — for a machine
    /// found in the account rather than in the library.
    pub fn cordis_app_at(&self, account: &str, hostname: &str) -> Result<Option<String>, ApiError> {
        Ok(self
            .app_at(account, hostname)?
            .filter(|app| text(app, "name").starts_with(APP_PREFIX))
            .map(|app| text(&app, "id")))
    }

    /// Every account the token sees — or, when it may not list them, those
    /// `known` from the library — with what Cordis has in each.
    pub fn inventory(&self, known: &[String]) -> Result<Vec<Account>, ApiError> {
        let mut accounts = self.accounts().unwrap_or_default();
        for id in known {
            if !accounts.iter().any(|(seen, _)| seen == id) {
                accounts.push((id.clone(), String::new()));
            }
        }
        accounts
            .into_iter()
            .map(|(id, name)| {
                let machines = self.machines(&id)?;
                let access = self
                    .devices(&id)
                    .and_then(|devices| Ok((devices, self.people(&id)?)))
                    .map_err(|error| error.to_string());
                Ok(Account { id, name, machines, access })
            })
            .collect()
    }

    /// The tunnels Cordis made in `account`, with what each reaches.
    pub fn machines(&self, account: &str) -> Result<Vec<Machine>, ApiError> {
        let found = self.call(
            "GET",
            &format!(
                "/accounts/{account}/cfd_tunnel?is_deleted=false&include_prefix={TUNNEL_PREFIX}"
            ),
            None,
        )?;
        let mut machines = Vec::new();
        for tunnel in found.as_array().into_iter().flatten() {
            let name = text(tunnel, "name");
            if !name.starts_with(TUNNEL_PREFIX) {
                continue;
            }
            let id = text(tunnel, "id");
            let hostname = self
                .call("GET", &format!("/accounts/{account}/cfd_tunnel/{id}/configurations"), None)
                .ok()
                .and_then(|config| {
                    config["config"]["ingress"][0]["hostname"].as_str().map(str::to_owned)
                });
            machines.push(Machine {
                account: account.to_owned(),
                health: super::api::health_of(tunnel),
                id,
                name,
                hostname,
            });
        }
        Ok(machines)
    }

    /// The service tokens Cordis made in `account`.
    pub fn devices(&self, account: &str) -> Result<Vec<Device>, ApiError> {
        let found =
            self.call("GET", &format!("/accounts/{account}/access/service_tokens"), None)?;
        Ok(found
            .as_array()
            .into_iter()
            .flatten()
            .filter(|token| text(token, "name").starts_with(TUNNEL_PREFIX))
            .map(|token| Device {
                account: account.to_owned(),
                id: text(token, "id"),
                name: text(token, "name"),
                expires: token["expires_at"].as_str().map(str::to_owned),
            })
            .collect())
    }

    /// Takes a device's way in away: its token out of the devices policy,
    /// then the token itself. When it is the last, the policy keeps a rule
    /// that can no longer match rather than become one that lets anyone in.
    pub fn revoke(&self, account: &str, token: &str) -> Result<(), ApiError> {
        if let Some(policy) = self.policy_named(account, DEVICES_POLICY)? {
            let include: Vec<Value> = policy["include"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|rule| rule["service_token"]["token_id"] != token)
                .collect();
            if !include.is_empty() {
                let id = text(&policy, "id");
                let body =
                    json!({"name": DEVICES_POLICY, "decision": "non_identity", "include": include});
                self.call("PUT", &format!("/accounts/{account}/access/policies/{id}"), Some(body))?;
            }
        }
        match self.call(
            "DELETE",
            &format!("/accounts/{account}/access/service_tokens/{token}"),
            None,
        ) {
            Ok(_) | Err(ApiError::Refused { status: 404, .. }) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

/// What every Access application Cordis makes is called by.
const APP_PREFIX: &str = "Cordis — ";

fn app_name(label: &str) -> String {
    format!("{APP_PREFIX}{label}")
}

#[cfg(test)]
mod tests {
    use super::super::testing::Table;
    use super::*;

    fn client(table: &Table) -> Client<'_> {
        Client::new("secret-token", table)
    }

    #[test]
    fn a_device_is_admitted_into_one_policy_every_application_shares() {
        let table = Table::default()
            .answer(
                "GET",
                "/accounts/A/access/service_tokens",
                json!([{"id": "OLD", "name": "cordis-mac-1"}, {"id": "NEW", "name": "cordis-mac-2"}, {"id": "X", "name": "ci"}]),
            )
            .answer(
                "GET",
                "/accounts/A/access/policies",
                json!([{"id": "P", "name": "Cordis devices", "include": [
                    {"service_token": {"token_id": "OLD"}},
                    {"service_token": {"token_id": "GONE"}},
                ]}]),
            )
            .answer("PUT", "/accounts/A/access/policies/P", json!({"id": "P"}));
        assert_eq!(client(&table).admit("A", "NEW").unwrap(), "P");
        let include =
            table.body("PUT", "/accounts/A/access/policies/P").unwrap()["include"].clone();
        assert_eq!(
            include,
            json!([{"service_token": {"token_id": "OLD"}}, {"service_token": {"token_id": "NEW"}}]),
            "a token that is gone is dropped; the new one is added once"
        );
        assert_eq!(
            table.body("PUT", "/accounts/A/access/policies/P").unwrap()["decision"],
            "non_identity"
        );
    }

    #[test]
    fn the_first_device_makes_the_policy() {
        let table =
            Table::default().answer("POST", "/accounts/A/access/policies", json!({"id": "P"}));
        assert_eq!(client(&table).admit("A", "T").unwrap(), "P");
        let body = table.body("POST", "/accounts/A/access/policies").unwrap();
        assert_eq!(body["name"], DEVICES_POLICY);
        assert_eq!(body["include"], json!([{"service_token": {"token_id": "T"}}]));
    }

    #[test]
    fn an_application_links_both_policies_and_is_cordiss_alone() {
        let table = Table::default()
            .answer(
                "GET",
                "/accounts/A/access/policies",
                json!([{"id": "D", "name": "Cordis devices"}, {"id": "P", "name": "Cordis people"}]),
            )
            .answer("POST", "/accounts/A/access/apps", json!({"id": "APP", "aud": "AUD"}));
        let app = client(&table).protect("A", "box.example.org", "GPU Box", None).unwrap();
        assert_eq!(app, App { id: "APP".into(), aud: "AUD".into() });
        let body = table.body("POST", "/accounts/A/access/apps").unwrap();
        assert_eq!(body["type"], "self_hosted");
        assert_eq!(body["domain"], "box.example.org");
        assert_eq!(body["name"], "Cordis — GPU Box");
        assert_eq!(
            body["policies"],
            json!([{"id": "D", "precedence": 1}, {"id": "P", "precedence": 2}])
        );

        let theirs = Table::default().answer(
            "GET",
            "/accounts/A/access/apps?domain=box.example.org&exact=true",
            json!([{"id": "X", "name": "Grafana", "domain": "box.example.org"}]),
        );
        let error = client(&theirs).protect("A", "box.example.org", "GPU Box", None).unwrap_err();
        assert!(matches!(error, ApiError::Refused { status: 409, .. }), "{error:?}");
        assert!(theirs.asked().iter().all(|(method, _)| method == "GET"), "nothing written");
    }

    #[test]
    fn a_service_token_is_kept_only_with_its_secret() {
        let table = Table::default().answer(
            "POST",
            "/accounts/A/access/service_tokens",
            json!({"id": "T", "client_id": "cid", "client_secret": "csecret"}),
        );
        let token = client(&table).create_device_token("A", "Roy's Mac").unwrap();
        assert_eq!((token.id.as_str(), token.client_secret.as_str()), ("T", "csecret"));
        let body = table.body("POST", "/accounts/A/access/service_tokens").unwrap();
        assert!(body["name"].as_str().unwrap().starts_with("cordis-roy-s-mac-"));
        let empty = Table::default().answer(
            "POST",
            "/accounts/A/access/service_tokens",
            json!({"id": "T"}),
        );
        assert!(client(&empty).create_device_token("A", "mac").is_err());
    }

    #[test]
    fn revoking_the_last_device_never_empties_the_policy() {
        let only = Table::default().answer(
            "GET",
            "/accounts/A/access/policies",
            json!([{"id": "P", "name": "Cordis devices", "include": [{"service_token": {"token_id": "T"}}]}]),
        );
        client(&only).revoke("A", "T").unwrap();
        let writes: Vec<(String, String)> =
            only.asked().into_iter().filter(|(method, _)| method != "GET").collect();
        assert_eq!(
            writes,
            [("DELETE".to_owned(), "/accounts/A/access/service_tokens/T".to_owned())]
        );

        let two = Table::default().answer(
            "GET",
            "/accounts/A/access/policies",
            json!([{"id": "P", "name": "Cordis devices", "include": [
                {"service_token": {"token_id": "T"}}, {"service_token": {"token_id": "U"}}]}]),
        );
        client(&two).revoke("A", "T").unwrap();
        assert_eq!(
            two.body("PUT", "/accounts/A/access/policies/P").unwrap()["include"],
            json!([{"service_token": {"token_id": "U"}}])
        );
    }

    #[test]
    fn only_cordiss_own_machines_and_devices_are_listed() {
        let table = Table::default()
            .answer(
                "GET",
                "/accounts/A/cfd_tunnel?is_deleted=false&include_prefix=cordis-",
                json!([{"id": "T", "name": "cordis-gpu-1", "status": "healthy"}, {"id": "O", "name": "office", "status": "down"}]),
            )
            .answer(
                "GET",
                "/accounts/A/cfd_tunnel/T/configurations",
                json!({"config": {"ingress": [{"hostname": "gpu.example.org"}, {"service": "http_status:404"}]}}),
            )
            .answer(
                "GET",
                "/accounts/A/access/service_tokens",
                json!([{"id": "S", "name": "cordis-mac-1", "expires_at": "2027-01-01T00:00:00Z"}, {"id": "C", "name": "ci"}]),
            );
        let machines = client(&table).machines("A").unwrap();
        assert_eq!(machines.len(), 1);
        assert_eq!(machines[0].hostname.as_deref(), Some("gpu.example.org"));
        assert_eq!(machines[0].health, Health::Healthy);
        let devices = client(&table).devices("A").unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].expires.as_deref(), Some("2027-01-01T00:00:00Z"));
    }

    #[test]
    fn a_name_cordis_gave_reads_as_what_it_was_given_for() {
        assert_eq!(shown_name("cordis-gpu-box-1a2b3c"), "gpu-box");
        assert_eq!(shown_name("cordis-gpu-box"), "gpu-box");
        assert_eq!(shown_name("cordis-1a2b3c"), "1a2b3c");
        assert_eq!(shown_name("office"), "office");
    }

    #[test]
    fn people_need_at_least_one_email() {
        let table = Table::default();
        assert!(client(&table).set_people("A", &[]).is_err());
        assert!(table.asked().is_empty());
    }
}
