//! The Settings window: the Mac `AppSettings`, opened by ⌘, and the gear.
//!
//! One window, opened once. Settings ▸ Identities is where hosts are
//! managed: the host list, a host's page, and its editor are pages pushed
//! over the list (`SettingsRoute`). This builds each page from the library
//! and answers what the page reports; `tether-ui` draws it.

use gpui::{
    App, AppContext, Bounds, Context, Entity, Subscription, TitlebarOptions,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions, point, px, size,
};
use tether_desktop::dialog::{Dialog, Role};
use tether_desktop::hosts::Host;
use tether_desktop::library::{HostEdit, KeyChoice, Library};
use tether_desktop::settings::{Page as Route_, Route, Section};
use tether_desktop::ssh_config::abbreviate;
use tether_desktop::tab_menu::Entry;
use tether_ui::{
    Footer, Group, Icon, Ink, Page, Row, RowAction, SectionRow, SettingsEvent, SettingsInk,
    SettingsView, Tone, settings_metrics,
};

use crate::platform::{self, DeviceKeychain, secrets};
use crate::workspace::Desktop;

/// `ConfirmationPolicy`, as the editor's picker names each.
const CONFIRMATIONS: [(&str, &str); 3] = [
    ("automatic", "Automatic"),
    ("confirmAuthentication", "Before Authentication"),
    ("confirmConnection", "Every Connection"),
];

pub(crate) struct Settings {
    window: WindowHandle<SettingsView>,
    view: Entity<SettingsView>,
    route: Route,
    draft: Option<Draft>,
    _events: Subscription,
}

/// A host being edited: what `HostEditor` holds until Save.
struct Draft {
    edit: HostEdit,
    port: String,
    password: String,
    key: bool,
    /// A key chosen here, written to the keychain only on Save.
    picked: Option<String>,
    problem: Option<String>,
    new: bool,
}

impl Draft {
    fn blank() -> Self {
        Self {
            edit: HostEdit {
                id: None,
                original: None,
                label: String::new(),
                hostname: String::new(),
                username: String::new(),
                port: 22,
                key: KeyChoice::None,
                password: None,
                identity: None,
                confirmation: None,
                otp_prompt: None,
            },
            port: "22".into(),
            password: String::new(),
            key: false,
            picked: None,
            problem: None,
            new: true,
        }
    }

    /// `HostEditor.init`: key authentication when a key is configured.
    fn of(edit: HostEdit, password: String) -> Self {
        let key = matches!(&edit.key, KeyChoice::Keychain(_))
            || matches!(&edit.key, KeyChoice::File(path) if !path.trim().is_empty());
        Self {
            port: edit.port.to_string(),
            edit,
            password,
            key,
            picked: None,
            problem: None,
            new: false,
        }
    }

    fn can_save(&self) -> bool {
        let blank = |text: &str| text.trim_matches([' ', '\t']).is_empty();
        let keyed = matches!(&self.edit.key, KeyChoice::Keychain(_))
            || matches!(&self.edit.key, KeyChoice::File(path) if !path.trim().is_empty());
        !blank(&self.edit.hostname)
            && !blank(&self.edit.username)
            && (!self.key || keyed || self.picked.is_some())
    }
}

fn ink() -> SettingsInk {
    SettingsInk {
        chrome: Ink {
            text: 0xFFFFFF,
            subtle: 0xFFFFFF,
            separator: 0x2F2F2F,
            accent: 0x007AFF,
            surface: 0x1E1E1E,
            presence: 0x30D158,
            warning: 0xFF9F0A,
            text_alpha: 0.85,
            subtle_alpha: 0.55,
            separator_alpha: 1.0,
        },
        window: 0x1E1E1E,
        group: 0x252525,
        selection: 0xFFFFFF,
        selection_alpha: 0.10,
        control: 0x353535,
        control_alpha: 1.0,
        success: 0x30D158,
        danger: 0xFF453A,
    }
}

/// The badge colours, as `NSColor`'s system colours draw in dark.
fn tint(section: Section) -> u32 {
    match section.tint() {
        "gray" => 0x8E8E93,
        "indigo" => 0x5E5CE6,
        "blue" => 0x0A84FF,
        "orange" => 0xFF9F0A,
        "teal" => 0x40C8E0,
        _ => 0xBF5AF2,
    }
}

fn badge(section: Section) -> Icon {
    match section {
        Section::General => Icon::General,
        Section::Appearance => Icon::Appearance,
        Section::History => Icon::History,
        Section::KeyBindings => Icon::KeyBindings,
        Section::Security => Icon::Security,
        Section::Identities => Icon::Identities,
        Section::Extensions => Icon::Extensions,
    }
}

/// The window's content before a page is shown: the sections, and this build.
fn view() -> SettingsView {
    let sections = Section::ALL
        .iter()
        .map(|section| SectionRow {
            title: section.title().into(),
            icon: badge(*section),
            tint: tint(*section),
        })
        .collect();
    let mut view = SettingsView::new(sections, ink(), platform::symbols());
    view.version = env!("CARGO_PKG_VERSION").into();
    view.app_icon = platform::app_icon(settings_metrics::APP_ICON);
    view
}

fn options(cx: &App) -> WindowOptions {
    let wanted = size(px(settings_metrics::WIDTH), px(settings_metrics::HEIGHT));
    let bounds = cx
        .primary_display()
        .map(|display| Bounds::centered_at(display.visible_bounds().center(), wanted))
        .unwrap_or_else(|| Bounds::new(point(px(120.0), px(120.0)), wanted));
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("Settings".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        // The sidebar shows the desktop through it; the form paints its own.
        window_background: WindowBackgroundAppearance::Blurred,
        window_min_size: Some(size(
            px(settings_metrics::MIN_WIDTH),
            px(settings_metrics::MIN_HEIGHT),
        )),
        focus: true,
        show: true,
        ..Default::default()
    }
}

impl Desktop {
    /// Opens Settings, or brings it forward, at `route`'s page when one is given.
    pub(crate) fn open_settings(&mut self, route: Option<Route>, cx: &mut Context<Self>) {
        let alive = self.settings.as_ref().is_some_and(|settings| {
            settings.window.update(cx, |_, window, _| window.activate_window()).is_ok()
        });
        if alive {
            if let Some(route) = route {
                let draft = self.draft_for(&route);
                if let Some(settings) = &mut self.settings {
                    settings.route = route;
                    settings.draft = draft;
                }
                self.show_settings(cx);
            }
            return;
        }
        // Closed, it opens next time on the list, not the page left open.
        let route = route
            .unwrap_or_else(|| self.settings.take().map(|s| s.route.closed()).unwrap_or_default());
        let options = options(cx);
        let opened = cx.open_window(options, |_, cx| cx.new(|_| view()));
        let window = match opened {
            Ok(window) => window,
            Err(error) => {
                eprintln!("tether-desktop: settings: {error}");
                return;
            }
        };
        let Ok(view) = window.update(cx, |_, _, cx| cx.entity()) else { return };
        let events = cx.subscribe(&view, |this, _, event: &SettingsEvent, cx| {
            this.settings_event(event.clone(), cx)
        });
        let draft = self.draft_for(&route);
        self.settings = Some(Settings { window, view, route, draft, _events: events });
        self.show_settings(cx);
    }

    /// Hands the view the page the route is on.
    pub(crate) fn show_settings(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = &self.settings else { return };
        let route = settings.route.clone();
        let index = Section::ALL.iter().position(|s| *s == route.section).unwrap_or(0);
        let page = self.settings_page(&route);
        let view = settings.view.clone();
        view.update(cx, |view, cx| {
            view.selected = index;
            view.show(page, cx);
        });
    }

    fn settings_page(&self, route: &Route) -> Page {
        let draft = self.settings.as_ref().and_then(|s| s.draft.as_ref());
        page(self.library.as_ref(), draft, route)
    }

    fn settings_event(&mut self, event: SettingsEvent, cx: &mut Context<Self>) {
        let Some(settings) = &mut self.settings else { return };
        let route = settings.route.clone();
        let mut redraw = true;
        match event {
            SettingsEvent::Section(index) => {
                settings.route = route.choosing(Section::ALL[index.min(Section::ALL.len() - 1)]);
                settings.draft = None;
            }
            SettingsEvent::Back | SettingsEvent::Cancel => self.settings_pop(),
            SettingsEvent::Link(id) => match (route.top(), id.as_str()) {
                (None, "add") => self.settings_push(Route_::NewHost, Some(Draft::blank())),
                (None, _) => self.settings_push(Route_::Host(id), None),
                (Some(Route_::Host(host)), "edit") => {
                    let page = Route_::Edit(host.clone());
                    let draft = self.draft_for(&route.pushed(page.clone()));
                    self.settings_push(page, draft);
                }
                (Some(Route_::Edit(_) | Route_::NewHost), "key") => self.pick_key(cx),
                _ => redraw = false,
            },
            SettingsEvent::Action(id) if id == "import" => {
                self.import_config();
                self.refresh_hosts(cx);
            }
            SettingsEvent::Changed(field, text) => {
                self.edit_draft(&field, text);
                // A field's own text is already on screen; only Save's state follows it.
                redraw = true;
            }
            SettingsEvent::Chose(_, index) => {
                if let Some(draft) = self.draft_mut() {
                    draft.key = index == 1;
                    // `HostEditor.onChange(of: authentication)`.
                    if draft.key {
                        draft.password.clear();
                    } else {
                        draft.picked = None;
                        draft.edit.key = KeyChoice::None;
                    }
                }
            }
            SettingsEvent::Picker(id) if id == "confirmation" => {
                self.pick_confirmation(cx);
                redraw = false;
            }
            SettingsEvent::Button(id) => match id.as_str() {
                "cancel" => self.settings_pop(),
                "save" => self.save_draft(cx),
                "clear-key" => {
                    if let Some(draft) = self.draft_mut() {
                        draft.picked = None;
                        draft.edit.key = KeyChoice::None;
                    }
                }
                "delete" => {
                    self.confirm_delete(cx);
                    redraw = false;
                }
                _ => redraw = false,
            },
            SettingsEvent::Submit => {
                if self.draft_mut().is_some_and(|d| d.can_save()) {
                    self.save_draft(cx);
                }
            }
            _ => redraw = false,
        }
        if redraw {
            self.show_settings(cx);
        }
    }

    /// What the editor on top of `route` starts from: the host as saved,
    /// with its saved password, or a blank one.
    fn draft_for(&self, route: &Route) -> Option<Draft> {
        match route.top()? {
            Route_::NewHost => Some(Draft::blank()),
            Route_::Edit(id) => {
                let library = self.library.as_ref()?;
                let saved = library
                    .hosts()
                    .into_iter()
                    .find(|h| &h.id == id)
                    .and_then(|h| crate::connect::saved_password(&h))
                    .unwrap_or_default();
                Some(Draft::of(library.edit_of(id)?, saved))
            }
            Route_::Host(_) => None,
        }
    }

    fn draft_mut(&mut self) -> Option<&mut Draft> {
        self.settings.as_mut().and_then(|s| s.draft.as_mut())
    }

    fn settings_push(&mut self, page: Route_, draft: Option<Draft>) {
        if let Some(settings) = &mut self.settings {
            settings.route = settings.route.pushed(page);
            settings.draft = draft;
        }
    }

    fn settings_pop(&mut self) {
        if let Some(settings) = &mut self.settings {
            settings.route = settings.route.popped();
            settings.draft = None;
        }
    }

    fn edit_draft(&mut self, field: &str, text: String) {
        let Some(draft) = self.draft_mut() else { return };
        let edit = &mut draft.edit;
        match field {
            "address" => edit.hostname = text,
            "label" => edit.label = text,
            // An empty port is 22, not an error while it is being typed.
            "port" => {
                edit.port = text
                    .chars()
                    .filter(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .unwrap_or(22);
                draft.port = text;
            }
            "identity" => edit.identity = Some(text),
            "otp" => edit.otp_prompt = Some(text),
            "username" => edit.username = text,
            "password" => draft.password = text,
            _ => {}
        }
    }

    /// `HostEditor.adoptKey`: the key itself is kept, not the path.
    fn pick_key(&mut self, cx: &mut Context<Self>) {
        let start = dirs::home_dir().map(|home| home.join(".ssh")).unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let Some(path) = platform::choose_file(&start) else { return };
            let read = std::fs::read_to_string(&path).map_err(|error| error.to_string());
            let _ = this.update(cx, |this, cx| {
                if let Some(draft) = this.draft_mut() {
                    match read {
                        Ok(pem) => {
                            draft.picked = Some(pem);
                            draft.problem = None;
                        }
                        Err(error) => draft.problem = Some(error),
                    }
                }
                this.show_settings(cx);
            });
        })
        .detach();
    }

    fn pick_confirmation(&mut self, cx: &mut Context<Self>) {
        let current = self.draft_mut().and_then(|d| d.edit.confirmation.clone());
        let entries: Vec<Entry> = CONFIRMATIONS
            .iter()
            .enumerate()
            .map(|(choice, (raw, name))| Entry::Item {
                title: (*name).into(),
                enabled: true,
                checked: current.as_deref() == Some(*raw),
                choice,
            })
            .collect();
        cx.spawn(async move |this, cx| {
            let Some(chosen) = platform::menu(&entries) else { return };
            let _ = this.update(cx, |this, cx| {
                if let Some(draft) = this.draft_mut() {
                    draft.edit.confirmation = Some(CONFIRMATIONS[chosen].0.into());
                }
                this.show_settings(cx);
            });
        })
        .detach();
    }

    /// `HostEditor.commit`.
    fn save_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.draft_mut() else { return };
        if !draft.can_save() {
            return;
        }
        let mut edit = draft.edit.clone();
        let default_keys = edit
            .original
            .as_ref()
            .and_then(|(_, b)| b.as_ref())
            .is_some_and(|b| b["defaultKeys"].as_bool() == Some(true));
        if !draft.key {
            // A host that logs in as `ssh` does keeps doing so.
            edit.key = if default_keys { KeyChoice::Default } else { KeyChoice::None };
        }
        if edit.label.trim_matches([' ', '\t']).is_empty() {
            edit.label = edit.hostname.clone();
        }
        edit.password = Some(if draft.key { String::new() } else { draft.password.clone() });
        let mut written = None;
        if let (true, Some(pem)) = (draft.key, draft.picked.clone()) {
            let id = tether_desktop::library::new_id();
            let label = format!("Tether — credential@{}", edit.label);
            if let Err(error) = secrets::write(secrets::CREDENTIALS, &id, &label, &pem) {
                draft.problem = Some(error);
                self.show_settings(cx);
                return;
            }
            edit.key = KeyChoice::Keychain(id.clone());
            written = Some(id);
        }
        let saved = match self.library.as_mut() {
            Some(library) => library.save(&edit, &DeviceKeychain),
            None => Err("Identity database unavailable.".into()),
        };
        match saved {
            Ok(_) => {
                self.reconcile_config();
                self.refresh_hosts(cx);
                self.settings_pop();
            }
            Err(error) => {
                // Not saved, so nothing points at it.
                if let Some(id) = written {
                    let _ = secrets::forget(secrets::CREDENTIALS, &id);
                }
                if let Some(draft) = self.draft_mut() {
                    draft.problem = Some(error);
                }
            }
        }
        self.show_settings(cx);
    }

    /// "Delete <name>?" with Delete, on the Settings window.
    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = &self.settings else { return };
        let Some(Route_::Host(id)) = settings.route.top().cloned() else { return };
        let name = self
            .library
            .as_ref()
            .and_then(|l| l.hosts().into_iter().find(|h| h.id == id))
            .map_or_else(|| "Host".to_owned(), |h| h.label);
        let dialog = Dialog::confirm(
            format!("Delete {name}?"),
            None,
            "Delete",
            Role::Destructive,
            Vec::new(),
        );
        let Ok(reply) = settings.window.update(cx, |_, window, _| platform::ask(window, &dialog))
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let Some(reply) = reply.await.ok().flatten() else { return };
            if !dialog.affirms(&reply) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if let Some(library) = this.library.as_mut()
                    && let Err(error) = library.delete(&id, &DeviceKeychain)
                {
                    library.problem = Some(error);
                }
                this.refresh_hosts(cx);
                this.settings_pop();
                this.show_settings(cx);
            });
        })
        .detach();
    }
}

/// The page `route` is on.
fn page(library: Option<&Library>, draft: Option<&Draft>, route: &Route) -> Page {
    let section = route.section;
    match route.top() {
        None if section == Section::Identities => identities_page(library),
        None => Page {
            key: format!("{section:?}"),
            title: section.title().into(),
            subtitle: section.subtitle().into(),
            ..Page::default()
        },
        Some(Route_::Host(id)) => host_page(library, id),
        Some(Route_::Edit(_) | Route_::NewHost) => editor_page(draft),
    }
}

/// `IdentitySettings` and the SSH configuration (`SyncSettings`).
fn identities_page(library: Option<&Library>) -> Page {
    let hosts = library.map(|l| l.hosts()).unwrap_or_default();
    let mut list: Vec<Row> = hosts
        .iter()
        .map(|host| {
            let problem = host.route_problem();
            Row::Link {
                id: host.id.clone(),
                title: host.label.clone(),
                icon: None,
                mark: Some(match problem {
                    None => (Icon::Check, Tone::Secondary),
                    Some(_) => (Icon::Warning, Tone::Warning),
                }),
                help: Some(problem.unwrap_or_else(|| "Ready".into())),
            }
        })
        .collect();
    list.push(Row::Link {
        id: "add".into(),
        title: "Add Host".into(),
        icon: Some(Icon::Plus),
        mark: None,
        help: None,
    });
    if let Some(problem) = library.and_then(|l| l.problem.clone()) {
        list.push(Row::Note { text: problem, tone: Tone::Danger });
    }
    let location = tether_desktop::config_import::location();
    let mut config = vec![Row::Actions {
        label: "Configuration".into(),
        value: location.as_ref().map(|p| abbreviate(&p.to_string_lossy())).unwrap_or_default(),
        actions: vec![RowAction {
            id: "import".into(),
            icon: Icon::Import,
            help: "Import SSH Configuration".into(),
            enabled: library.is_some(),
        }],
    }];
    config.extend(hosts.iter().filter_map(|host| {
        Some(Row::Value { label: host.label.clone(), value: host.route_problem()? })
    }));
    Page {
        key: "identities".into(),
        title: Section::Identities.title().into(),
        subtitle: Section::Identities.subtitle().into(),
        back: false,
        groups: vec![
            Group { header: None, rows: list },
            Group { header: Some("SSH Configuration".into()), rows: config },
        ],
        buttons: Vec::new(),
    }
}

/// `HostIdentitySettings`.
fn host_page(library: Option<&Library>, id: &str) -> Page {
    let host = library.and_then(|l| l.hosts().into_iter().find(|h| h.id == id));
    let record = library.and_then(|l| l.record(id).cloned());
    let (Some(host), Some(record)) = (host, record) else {
        return Page {
            key: format!("host-{id}"),
            title: "Host".into(),
            back: true,
            ..Page::default()
        };
    };
    let profile = &record["profile"];
    let authentication = &profile["authentication"];
    let mut connection = vec![
        Row::Value { label: "Host".into(), value: host.hostname.clone() },
        Row::Value { label: "User".into(), value: host.username.clone() },
        Row::Value { label: "Port".into(), value: host.port.to_string() },
    ];
    if let Some(issue) = host.problem.clone() {
        connection.push(Row::Note { text: issue, tone: Tone::Warning });
    }
    connection.push(Row::Link {
        id: "edit".into(),
        title: "Edit Host".into(),
        icon: None,
        mark: None,
        help: None,
    });
    let keyed = host.key_secret.is_some() || host.key_path.is_some() || host.default_keys;
    let mut method = vec![
        Row::Value { label: "Identity".into(), value: text(&authentication["identity"]["name"]) },
        Row::Value { label: "Method".into(), value: if keyed { "Key" } else { "Password" }.into() },
        Row::Value { label: "Confirmation".into(), value: text(&authentication["confirmation"]) },
    ];
    if authentication["otp"].is_object() {
        method.push(Row::Value { label: "MFA".into(), value: "TOTP".into() });
        method.push(Row::Value {
            label: "Challenge".into(),
            value: text(&authentication["otpPrompt"]),
        });
    }
    let device = if let Some(path) = &host.key_path {
        Some(path.clone())
    } else if host.default_keys {
        Some("Default SSH keys".to_owned())
    } else {
        host.key_secret.as_ref().map(|_| "Synced".to_owned())
    };
    let mut groups = vec![
        Group { header: Some("Connection".into()), rows: connection },
        Group { header: Some("Authentication".into()), rows: method },
    ];
    if let Some(value) = device {
        groups.push(Group {
            header: Some("This Device".into()),
            rows: vec![Row::Value { label: "SSH Key".into(), value }],
        });
    }
    let mut last =
        vec![Row::Button {
            id: "delete".into(), title: "Delete Host…".into(), destructive: true
        }];
    if let Some(problem) = library.and_then(|l| l.problem.clone()) {
        last.insert(0, Row::Note { text: problem, tone: Tone::Danger });
    }
    groups.push(Group { header: None, rows: last });
    Page {
        key: format!("host-{id}"),
        title: host.label.clone(),
        subtitle: "Identity and authentication".into(),
        back: true,
        groups,
        buttons: Vec::new(),
    }
}

/// `HostEditor`: address first, then who you are, then the secret.
fn editor_page(draft: Option<&Draft>) -> Page {
    let Some(draft) = draft else {
        return Page::default();
    };
    let edit = &draft.edit;
    let field = |id: &str, label: &str, value: &str, placeholder: &str| Row::Field {
        id: id.into(),
        label: label.into(),
        value: value.into(),
        placeholder: placeholder.into(),
        secure: false,
    };
    let mut groups = vec![Group {
        header: None,
        rows: vec![
            field("address", "Address", &edit.hostname, "hostname or IP"),
            field("label", "Label", &edit.label, ""),
            field("port", "Port", &draft.port, ""),
        ],
    }];
    if !draft.new {
        let mut identity = vec![
            field("identity", "Account Identity", edit.identity.as_deref().unwrap_or(""), ""),
            Row::Picker {
                id: "confirmation".into(),
                label: "Confirmation".into(),
                value: CONFIRMATIONS
                    .iter()
                    .find(|(raw, _)| Some(*raw) == edit.confirmation.as_deref())
                    .map_or("Before Authentication", |(_, name)| name)
                    .into(),
            },
        ];
        let otp =
            edit.original.as_ref().is_some_and(|(p, _)| p["authentication"]["otp"].is_object());
        if otp {
            identity.push(field(
                "otp",
                "OTP Challenge",
                edit.otp_prompt.as_deref().unwrap_or(""),
                "",
            ));
        }
        groups.push(Group { header: Some("Identity".into()), rows: identity });
    }
    let mut secret = vec![
        field("username", "Username", &edit.username, ""),
        Row::Choice {
            id: "auth".into(),
            options: vec![(Icon::Lock, "Password".into()), (Icon::KeyOutline, "Key".into())],
            selected: usize::from(draft.key),
        },
    ];
    if let Some(problem) = &draft.problem {
        secret.push(Row::Note { text: problem.clone(), tone: Tone::Danger });
    }
    if draft.key {
        let shown = match (&draft.picked, &edit.key) {
            (Some(_), _) | (_, KeyChoice::Keychain(_)) => "Stored on this device".to_owned(),
            (_, KeyChoice::File(path)) => abbreviate(path),
            _ => "Choose…".to_owned(),
        };
        secret.push(Row::Press { id: "key".into(), label: "Key".into(), value: shown });
        let has = draft.picked.is_some()
            || matches!(edit.key, KeyChoice::Keychain(_) | KeyChoice::File(_));
        if has {
            secret.push(Row::Button {
                id: "clear-key".into(),
                title: "Clear Key".into(),
                destructive: true,
            });
        }
    } else {
        secret.push(Row::Field {
            id: "password".into(),
            label: "Password".into(),
            value: draft.password.clone(),
            placeholder: String::new(),
            secure: true,
        });
    }
    groups.push(Group { header: None, rows: secret });
    let (title, subtitle, key) = if draft.new {
        ("New Host".to_owned(), "Address, account, and secret".to_owned(), "new".to_owned())
    } else {
        let address = Host {
            hostname: edit.hostname.clone(),
            username: edit.username.clone(),
            port: edit.port,
            ..Host::local()
        }
        .address();
        ("Edit Host".to_owned(), address, format!("edit-{}", edit.id.clone().unwrap_or_default()))
    };
    Page {
        key,
        title,
        subtitle,
        back: true,
        groups,
        buttons: vec![
            Footer { id: "cancel".into(), title: "Cancel".into(), default: false, enabled: true },
            Footer {
                id: "save".into(),
                title: if draft.new { "Add" } else { "Save" }.into(),
                default: true,
                enabled: draft.can_save(),
            },
        ],
    }
}

fn text(value: &serde_json::Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// Each page drawn off screen to a PNG, to set beside the Mac app's:
/// `TETHER_SNAPSHOT_DIR=<dir> [TETHER_SNAPSHOT_LIBRARY=<copy of identity.sqlite>]
/// [TETHER_SNAPSHOT_HEIGHT=<points>]
/// cargo run -p tether-desktop --features snapshot`. On the main thread, as
/// the Mac platform must be, so not a test.
#[cfg(feature = "snapshot")]
pub(crate) mod snapshot {
    use std::path::PathBuf;
    use std::sync::Arc;

    use gpui::{AppContext, HeadlessAppContext, px, size};

    use super::*;

    pub(crate) fn pages(out: PathBuf) {
        let library = std::env::var("TETHER_SNAPSHOT_LIBRARY")
            .ok()
            .map(|path| Library::open(std::path::Path::new(&path)).expect("library"));
        let first = library.as_ref().and_then(|l| l.hosts().into_iter().next()).map(|h| h.id);
        let at = |section: Section| Route::default().choosing(section);
        let identities = at(Section::Identities);
        let mut pages = vec![
            ("general", at(Section::General), None),
            ("identities", identities.clone(), None),
            ("new-host", identities.pushed(Route_::NewHost), Some(Draft::blank())),
        ];
        if let (Some(id), Some(library)) = (first, library.as_ref()) {
            let edit = library.edit_of(&id).expect("edit");
            let mut keyed = Draft::of(edit.clone(), String::new());
            keyed.key = true;
            let mut typed = Draft::of(edit, "secret".into());
            typed.key = false;
            let host = identities.pushed(Route_::Host(id.clone()));
            pages.push(("host", host.clone(), None));
            pages.push(("edit-password", host.pushed(Route_::Edit(id.clone())), Some(typed)));
            pages.push(("edit-key", host.pushed(Route_::Edit(id)), Some(keyed)));
        }
        let text = gpui_platform::current_platform(true).text_system();
        let mut cx = HeadlessAppContext::with_platform(
            text,
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        std::fs::create_dir_all(&out).expect("out");
        for (name, route, draft) in pages {
            let page = page(library.as_ref(), draft.as_ref(), &route);
            let index = Section::ALL.iter().position(|s| *s == route.section).unwrap_or(0);
            let high = std::env::var("TETHER_SNAPSHOT_HEIGHT").ok().and_then(|h| h.parse().ok());
            let bounds =
                size(px(settings_metrics::WIDTH), px(high.unwrap_or(settings_metrics::HEIGHT)));
            let window = cx
                .open_window(bounds, |_, cx| {
                    cx.new(|cx| {
                        let mut view = view();
                        view.selected = index;
                        view.show(page, cx);
                        view
                    })
                })
                .expect("window");
            for _ in 0..3 {
                cx.run_until_parked();
                cx.update_window(window.into(), |_, window, _| window.refresh()).expect("draw");
            }
            let image = cx.capture_screenshot(window.into()).expect("capture");
            image.save(out.join(format!("{name}.png"))).expect("png");
        }
        picker(&mut cx, &out);
    }

    /// The workspace with the host picker open over it.
    fn picker(cx: &mut HeadlessAppContext, out: &std::path::Path) {
        use tether_ui::{Chrome, ChromeView, HostRow, Presence, Tab, Workspace};
        let row = |name: &str, live: bool, current: bool, shortcut: u8, divider: bool| HostRow {
            name: name.into(),
            caption: name.into(),
            live,
            current,
            shortcut: Some(shortcut),
            divider_above: divider,
        };
        let bounds = size(px(Chrome::WINDOW_WIDTH), px(Chrome::WINDOW_HEIGHT));
        let window = cx
            .open_window(bounds, |_, cx| {
                cx.new(|_| ChromeView {
                    workspace: Workspace::mac(Chrome::WINDOW_WIDTH, Chrome::WINDOW_HEIGHT),
                    tabs: vec![Tab::new("localhost").selected()],
                    host: "localhost".into(),
                    hosts: vec![
                        row("localhost", true, true, 1, false),
                        row("Arrhenius", false, false, 2, true),
                        row("dardel", false, false, 3, false),
                    ],
                    presence: Presence::Live,
                    host_open: true,
                    settings_open: false,
                    ink: crate::workspace::dark_ink(),
                    symbols: platform::symbols(),
                    mark: None,
                    renaming: None,
                })
            })
            .expect("window");
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, _| window.refresh()).expect("draw");
        }
        let image = cx.capture_screenshot(window.into()).expect("capture");
        image.save(out.join("picker.png")).expect("png");
    }
}
