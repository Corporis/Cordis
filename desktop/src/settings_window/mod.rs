//! The Settings window: the Mac `AppSettings`, opened by ⌘, and the gear.
//!
//! One window, opened once. Settings ▸ Identities is where hosts are
//! managed: the host list, a host's page, and its editor are pages pushed
//! over the list (`SettingsRoute`). This builds each page from the library
//! and answers what the page reports; `cordis-ui` draws it.

mod access;
mod draft;
mod identity;
mod network;
mod pages;
mod passwords;
mod preferences;
mod shortcuts;
mod storage;
mod tunnel;

use cordis_desktop_core::library::KeyChoice;
use cordis_desktop_core::settings::{Page as Route_, Route, Section};
use cordis_ui::{Icon, Page, SectionRow, SettingsEvent};
use cordis_ui_gpui::{Ink, SettingsInk, SettingsView, settings_metrics};
use gpui::{
    App, AppContext, Bounds, Context, Entity, Subscription, TitlebarOptions, Window,
    WindowAppearance, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions, point,
    px, size,
};

pub(crate) use self::draft::Draft;
use self::identity::HostForm;
pub(crate) use self::pages::page;
#[cfg(feature = "snapshot")]
pub(crate) fn network_sample() -> Page {
    pages::network_sample()
}
use self::pages::{
    DELETE_PASSWORD, FORGET_PIN, KeysForm, authorize_page, general_page, history_page, host_page,
};
use self::storage::{EDITS_OPEN, FILES_CLEAR, FILES_OPEN, STRANDED_OPEN, Storage, files_page};
use crate::platform;
use crate::workspace::Desktop;

pub(crate) struct Settings {
    pub(crate) window: WindowHandle<SettingsView>,
    view: Entity<SettingsView>,
    route: Route,
    draft: Option<Draft>,
    /// What Settings ▸ Files last measured; nothing until it has.
    storage: Option<Storage>,
    /// What a host's page has been typed and has not saved.
    host_form: HostForm,
    /// Key Bindings' search, layout, listening slot and last problem.
    keys: KeysForm,
    /// The keystroke listener while a slot records.
    recorder: Option<Subscription>,
    /// Extensions' Install Latest Release.
    pub(crate) release: crate::settings_extensions::ReleaseForm,
    /// What each host's tunnel is doing while it is set up or removed.
    tunnels: std::collections::HashMap<String, String>,
    /// Settings ▸ Network's Cloudflare token: being typed, being checked.
    cloudflare: pages::Cloudflare,
    /// A machine found in the account, while its new host is being made:
    /// the tunnel record the host gets once saved.
    adopting: Option<serde_json::Value>,
    _events: Subscription,
    #[cfg(windows)]
    _closed: Option<Subscription>,
}

impl Settings {
    fn new(
        window: WindowHandle<SettingsView>,
        view: Entity<SettingsView>,
        route: Route,
        draft: Option<Draft>,
        events: Subscription,
    ) -> Self {
        Self {
            window,
            view,
            route,
            draft,
            storage: None,
            host_form: HostForm::default(),
            keys: KeysForm::default(),
            recorder: None,
            release: Default::default(),
            tunnels: Default::default(),
            cloudflare: Default::default(),
            adopting: None,
            _events: events,
            #[cfg(windows)]
            _closed: None,
        }
    }
}

pub(crate) fn ink(appearance: WindowAppearance) -> SettingsInk {
    if let Some(chrome) = platform::contrast_ink() {
        return contrast_settings_ink(chrome);
    }
    let chrome = Ink::for_appearance(appearance);
    let dark = matches!(appearance, WindowAppearance::Dark | WindowAppearance::VibrantDark);
    // A phone's Settings is a grouped table in the system's colours.
    if let Some((chrome, colors)) = platform::phone_ink(dark, platform::SETTINGS_SHEET) {
        return SettingsInk {
            chrome,
            window: chrome.surface,
            group: colors.cell,
            selection: colors.pressed,
            selection_alpha: 1.0,
            control: colors.fill.0,
            control_alpha: colors.fill.1,
            sidebar_alpha: 1.0,
        };
    }
    SettingsInk {
        chrome: Ink {
            separator: if dark { 0x3A3A3A } else { 0xDCDCDE },
            separator_alpha: 1.0,
            ..chrome
        },
        window: chrome.surface,
        group: if dark { 0x282828 } else { 0xFFFFFF },
        selection: chrome.text,
        selection_alpha: 0.10,
        control: if dark { 0x353535 } else { 0xE7E7E9 },
        control_alpha: 1.0,
        sidebar_alpha: if platform::opaque_required() {
            1.0
        } else if dark {
            SIDEBAR_TINT_DARK
        } else {
            SIDEBAR_TINT_LIGHT
        },
    }
}

fn contrast_settings_ink(chrome: Ink) -> SettingsInk {
    SettingsInk {
        chrome,
        window: chrome.surface,
        group: chrome.surface,
        selection: chrome.contrast.map_or(chrome.accent, |colors| colors.selection),
        selection_alpha: 1.0,
        control: chrome.surface,
        control_alpha: 1.0,
        sidebar_alpha: 1.0,
    }
}

/// The sidebar material's tint, as `NSVisualEffectView.Material.sidebar`
/// draws it: dark enough that a bright desktop shows only as a hint.
const SIDEBAR_TINT_DARK: f32 = 0.78;
const SIDEBAR_TINT_LIGHT: f32 = 0.7;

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
        Section::Network => Icon::Network,
        Section::Extensions => Icon::Extensions,
        Section::Files => Icon::Files,
    }
}

/// The window's content before a page is shown: the sections, and this build.
pub(crate) fn view(appearance: WindowAppearance, #[cfg(windows)] cx: &App) -> SettingsView {
    let sections = Section::ALL
        .iter()
        .map(|section| SectionRow {
            title: section.title().into(),
            icon: badge(*section),
            tint: tint(*section),
            hidden: !platform::shows_section(*section),
        })
        .collect();
    let mut view = SettingsView::new(sections, ink(appearance), platform::symbols());
    view.version = env!("CARGO_PKG_VERSION").into();
    #[cfg(not(windows))]
    {
        view.app_icon = platform::app_icon(settings_metrics::APP_ICON);
    }
    #[cfg(windows)]
    view.set_prepared_app_icon(platform::settings_icon(cx.svg_renderer()));
    view.caption_buttons = cfg!(windows);
    view
}

fn refresh_ink(view: &mut SettingsView, window: &mut Window, cx: &mut Context<SettingsView>) {
    let appearance = crate::pane::effective_window_appearance(window.appearance(), cx);
    view.set_ink(ink(appearance), cx);
}

fn observed_view(window: &mut Window, cx: &mut Context<SettingsView>) -> SettingsView {
    cx.observe_window_appearance(window, refresh_ink).detach();
    #[cfg(windows)]
    {
        crate::pane::track_native_frame(window, cx);
        cx.observe_global_in::<crate::pane::WindowScheme>(window, refresh_ink).detach();
        cx.observe_window_activation(window, |view, window, cx| {
            if !window.is_window_active() {
                view.cancel_percentage_preview(cx);
            }
        })
        .detach();
    }
    view(
        crate::pane::effective_window_appearance(window.appearance(), cx),
        #[cfg(windows)]
        cx,
    )
}

fn options(cx: &App) -> WindowOptions {
    let wanted = size(px(settings_metrics::WIDTH), px(settings_metrics::HEIGHT));
    let display = cx.primary_display();
    let extent = |size| {
        if cfg!(windows) {
            if let Some(display) = &display {
                let work = display.visible_bounds().size;
                let gpui::Size { width, height } = size;
                return gpui::size(work.width.min(width), work.height.min(height));
            }
        }
        size
    };
    let bounds = display
        .as_ref()
        .map(|display| Bounds::centered_at(display.visible_bounds().center(), extent(wanted)))
        .unwrap_or_else(|| Bounds::new(point(px(120.0), px(120.0)), wanted));
    let minimum = if cfg!(windows) {
        size(px(settings_metrics::WINDOWS_MIN_WIDTH), px(settings_metrics::WINDOWS_MIN_HEIGHT))
    } else {
        size(px(settings_metrics::MIN_WIDTH), px(settings_metrics::MIN_HEIGHT))
    };
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("Settings".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        // The sidebar shows the desktop through it; the form paints its own.
        window_background: if cfg!(windows) && platform::opaque_required() {
            WindowBackgroundAppearance::Opaque
        } else {
            WindowBackgroundAppearance::Blurred
        },
        window_min_size: Some(extent(minimum)),
        focus: true,
        show: true,
        ..Default::default()
    }
}

impl Desktop {
    #[cfg(windows)]
    pub(crate) fn refresh_settings_appearance(
        &mut self,
        opaque_changed: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(settings) = &self.settings else { return };
        let _ = settings.window.update(cx, |view, window, cx| {
            if opaque_changed {
                let background = if platform::opaque_required() {
                    WindowBackgroundAppearance::Opaque
                } else {
                    WindowBackgroundAppearance::Blurred
                };
                window.set_background_appearance(background);
            }
            refresh_ink(view, window, cx);
        });
        if opaque_changed {
            self.show_settings(cx);
        }
    }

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
                self.measure_storage_if_shown(cx);
                self.show_settings(cx);
            }
            return;
        }
        // A phone opens Settings on its list, or pushed to the page asked for.
        let phone = matches!(crate::platform::form(), cordis_ui::Form::Phone(_)).then(|| {
            let motion = !crate::platform::reduce_motion();
            let opened = if route.is_some() {
                cordis_ui_gpui::PhoneSettings::at_page(motion)
            } else {
                cordis_ui_gpui::PhoneSettings { motion, ..Default::default() }
            };
            cordis_ui_gpui::PhoneSettings { sheet: crate::platform::SETTINGS_SHEET, ..opened }
        });
        // Closed, it opens next time on the list, not the page left open.
        let route = route
            .unwrap_or_else(|| self.settings.take().map(|s| s.route.closed()).unwrap_or_default());
        let options = options(cx);
        let opened = cx.open_window(options, |window, cx| {
            #[cfg(windows)]
            platform::set_window_icon(window);
            cx.new(|cx| {
                let mut settings = observed_view(window, cx);
                settings.phone = phone;
                settings
            })
        });
        let window = match opened {
            Ok(window) => window,
            Err(error) => {
                eprintln!("cordis-desktop: settings: {error}");
                return;
            }
        };
        let _ = window.update(cx, |_, window, _| crate::platform::present_sheet(window));
        let Ok(view) = window.update(cx, |_, _, cx| cx.entity()) else { return };
        let events = cx.subscribe(&view, |this, _, event: &SettingsEvent, cx| {
            this.settings_event(event.clone(), cx)
        });
        let draft = self.draft_for(&route);
        let settings = Settings::new(window, view, route, draft, events);
        #[cfg(windows)]
        let settings = {
            let id = gpui::AnyWindowHandle::from(window).window_id();
            let desktop = cx.entity().downgrade();
            let closed = cx.on_window_closed(move |cx, closed| {
                if closed == id {
                    let _ = desktop.update(cx, |this, cx| {
                        if this.settings.as_ref().is_some_and(|settings| settings.window == window)
                        {
                            this.preview_terminal_opacity(None, cx);
                        }
                    });
                }
            });
            Settings { _closed: Some(closed), ..settings }
        };
        self.settings = Some(settings);
        self.measure_storage_if_shown(cx);
        self.show_settings(cx);
    }

    /// Settings put away from inside it: a phone's Done. It opens on the
    /// list next time, as a closed window does.
    fn close_settings(&mut self, cx: &mut Context<Self>) {
        let Some(window) = self.settings.as_ref().map(|settings| settings.window) else { return };
        let away = window.update(cx, |_, window, _| crate::platform::dismiss_sheet(window));
        let away = away.unwrap_or_default();
        if away.is_zero() {
            let _ = window.update(cx, |_, window, _| window.remove_window());
            return;
        }
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(away).await;
            let _ = window.update(cx, |_, window, _| window.remove_window());
        })
        .detach();
    }

    /// Hands the view the page the route is on.
    pub(crate) fn show_settings(&mut self, cx: &mut Context<Self>) {
        self.load_cloudflare_if_shown(cx);
        self.follow_library();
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
        if route.section == Section::General {
            return general_page(
                &self.bindings.label(crate::commands::Command::QuickTerminal),
                &self.unregistered_shortcuts(),
            );
        }
        if let (Section::Extensions, Some(settings)) = (route.section, &self.settings) {
            let mut page = crate::settings_extensions::extensions_page(&self.extensions());
            let named = |ids: Vec<String>| -> Vec<(String, String)> {
                let buttons = self.plugins.status_buttons();
                ids.into_iter()
                    .filter_map(|id| {
                        let name = buttons.iter().find(|(button, ..)| *button == id)?.1.clone();
                        Some((id, name))
                    })
                    .collect()
            };
            let (leading, trailing) = self.plugins.status_arrangement();
            let bar =
                crate::settings_extensions::status_bar_groups(&named(leading), &named(trailing));
            page.groups.splice(0..0, bar);
            page.groups.push(crate::settings_extensions::release_group(&settings.release));
            page.key = format!("{}-{}", page.key, settings.release.serial);
            return page;
        }
        if route.section == Section::History {
            return history_page(self.history.lines, self.history.problem());
        }
        if route.section == Section::KeyBindings {
            return self.keys_page();
        }
        if route.section == Section::Security && route.top().is_none() {
            return self.security_settings_page();
        }
        if route.section == Section::Files {
            return files_page(
                self.settings.as_ref().and_then(|settings| settings.storage.clone()),
            );
        }
        if let (Some(Route_::Host(id)), Some(settings)) = (route.top(), &self.settings) {
            return host_page(
                self.library.as_ref(),
                settings.draft.as_ref(),
                id,
                &settings.host_form,
                settings.tunnels.get(id).map(String::as_str),
            );
        }
        if let (Some(Route_::Authorize(id)), Some(settings)) = (route.top(), &self.settings) {
            return authorize_page(self.library.as_ref(), id, &settings.host_form);
        }
        if let (Section::Network, Some(settings)) = (route.section, &self.settings) {
            let network = cordis_desktop_core::network::Network::load();
            let cloudflare =
                pages::Cloudflare { saved: self.cloudflare_saved(), ..settings.cloudflare.clone() };
            let here = self.devices_here();
            let known = pages::Known { hosts: &self.hosts, here: &here };
            if route.top() == Some(&Route_::Cloudflare) {
                return pages::cloudflare_page(&cloudflare, &known);
            }
            let mut page =
                pages::network_page(&network, &pages::in_use(&network), &cloudflare, &known);
            let program = cordis_core::SshClient::system_program();
            let openssh =
                cordis_desktop_core::openssh::available(&program).then_some(program.as_str());
            page.groups.insert(0, pages::ssh_group(&network, openssh));
            return page;
        }
        let draft = self.settings.as_ref().and_then(|s| s.draft.as_ref());
        let mut page = page(self.library.as_ref(), draft, route);
        if route.section == Section::Identities && route.top().is_none() {
            // The hosts first; then what the Apple services keep with them.
            let at = page.groups.len().min(1);
            page.groups.splice(at..at, self.apple_groups());
            page.key = format!("{}-{}", page.key, self.apple.serial);
        }
        page
    }

    fn settings_event(&mut self, event: SettingsEvent, cx: &mut Context<Self>) {
        if self.apple_event(&event, cx) {
            return;
        }
        if self.extension_event(&event, cx) {
            self.show_settings(cx);
            return;
        }
        let Some(settings) = &self.settings else { return };
        let route = settings.route.clone();
        if route.section == Section::KeyBindings && self.key_bindings_event(&event, cx) {
            return;
        }
        let redraw = match event {
            SettingsEvent::Section(index) => {
                self.choose_section(&route, index, cx);
                true
            }
            SettingsEvent::Back | SettingsEvent::Cancel => {
                self.settings_pop(cx);
                true
            }
            SettingsEvent::Close => {
                self.close_settings(cx);
                false
            }
            SettingsEvent::Link(id) => self.settings_link(&route, id, cx),
            SettingsEvent::Action(id) => self.settings_action(&id, cx),
            SettingsEvent::Changed(field, text) => self.settings_changed(&field, text, cx),
            SettingsEvent::Chose(id, index) => {
                use cordis_desktop_core::hosts::ConnectionMethod;
                if let Some(draft) = self.draft_mut() {
                    match id.as_str() {
                        "connection-method" => {
                            draft.edit.method = ConnectionMethod::ALL.get(index).copied();
                        }
                        _ => draft.choose_key(index == 1),
                    }
                }
                self.draft_changed(cx);
                true
            }
            SettingsEvent::Picker(id) => {
                self.settings_picker(&route, &id, cx);
                false
            }
            SettingsEvent::Toggled(id, on) => self.settings_toggle(&id, on, cx),
            SettingsEvent::Step(id, up) => {
                if route.section == Section::Appearance {
                    self.step_terminal_appearance(&id, up, cx);
                }
                false
            }
            SettingsEvent::SetPercentage(id, value) => {
                if route.section == Section::Appearance {
                    self.set_terminal_percentage(&id, value, cx);
                }
                false
            }
            SettingsEvent::PreviewPercentage(id, value) => {
                #[cfg(windows)]
                if id == cordis_desktop_core::appearance_menu::OPACITY
                    && (value.is_none() || route.section == Section::Appearance)
                {
                    self.preview_terminal_opacity(value, cx);
                }
                #[cfg(not(windows))]
                let _ = (id, value);
                false
            }
            SettingsEvent::Button(id) => self.settings_button(&route, &id, cx),
            SettingsEvent::Submit => {
                match self.draft_mut().map(|draft| (draft.new, draft.can_save())) {
                    Some((true, true)) => self.save_draft(cx),
                    Some((false, _)) => self.flush_draft(cx),
                    _ => {}
                }
                true
            }
        };
        if redraw {
            self.show_settings(cx);
        }
    }

    /// A field's text: a host page's, or the editor's.
    fn settings_changed(&mut self, field: &str, text: String, cx: &mut Context<Self>) -> bool {
        if field == "cf-token" {
            if let Some(settings) = &mut self.settings {
                settings.cloudflare.draft = text;
            }
            return true;
        }
        if field == "cf-emails" {
            self.edit_emails(text);
            return true;
        }
        if field == pages::HANDOFF_TUNNEL {
            let tunnel = text.trim().to_owned();
            self.update_window_prefs(|prefs| prefs.handoff_tunnel = tunnel, cx);
            self.advertise_terminal();
            return true;
        }
        if field == "proxy-address" {
            self.save_network(|network| {
                network.proxy = cordis_desktop_core::network::Proxy::Manual(text)
            });
            return true;
        }
        // Only a paste is split: typing `host:2` on the way to `host:22` is not.
        let before = self.draft_mut().map_or(0, |draft| draft.edit.hostname.chars().count());
        if field == "address"
            && text.chars().count() > before + 1
            && let Some(destination) = cordis_desktop_core::destination::split(&text)
        {
            self.paste_destination(destination, cx);
            self.draft_changed(cx);
            return true;
        }
        if !self.edit_host_form(field, text.clone()) {
            self.edit_draft(field, text);
            self.draft_changed(cx);
        }
        true
    }

    /// An `ssh://` link: the library's host it names — the address, and the
    /// user and port when it gives them — or New Host with those filled in.
    pub(crate) fn open_destination(
        &mut self,
        destination: cordis_desktop_core::destination::Destination,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        crate::platform::reveal();
        window.activate_window();
        let named = self.hosts.iter().find(|host| destination.names(host));
        if let Some(id) = named.map(|host| host.id.clone()) {
            self.choose_host(&id, window, cx);
            return;
        }
        let new_host = cordis_desktop_core::settings::Page::NewHost;
        self.open_settings(Some(Route::showing(Some(new_host))), cx);
        self.paste_destination(destination, cx);
        self.show_settings(cx);
    }

    /// A Shortcut's Run Command: a new terminal on the host the link
    /// names, running the command — once the person has seen it and said
    /// Run. A host the library does not have is said so.
    pub(crate) fn run_on_host(
        &mut self,
        destination: cordis_desktop_core::destination::Destination,
        command: String,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        crate::platform::reveal();
        window.activate_window();
        let Some(host) = self.hosts.iter().find(|host| destination.names(host)).cloned() else {
            self.notice("No Such Host", &destination.host, window);
            return;
        };
        let question =
            cordis_desktop_core::destination::run_question(&host.display_name(), &command);
        let asker = self.asker(None);
        cx.spawn_in(window, async move |this, cx| {
            if asker.ask(question).await.is_none() {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.move_to_host(host.id.clone());
                this.open_running(None, Some(command), window, cx);
                this.sync(cx);
            });
        })
        .detach();
    }

    /// `ssh ada@host -p 2222` pasted as an address: each part to its field.
    fn paste_destination(
        &mut self,
        destination: cordis_desktop_core::destination::Destination,
        cx: &mut Context<Self>,
    ) {
        let parts = [
            Some(("address", destination.host)),
            destination.user.map(|user| ("username", user)),
            destination.port.map(|port| ("port", port.to_string())),
        ];
        let view = self.settings.as_ref().map(|settings| settings.view.clone());
        for (field, text) in parts.into_iter().flatten() {
            self.edit_draft(field, text.clone());
            if let Some(view) = &view {
                view.update(cx, |view, cx| view.set_field_text(field, &text, cx));
            }
        }
    }

    /// Another section in the sidebar: its list, with no draft.
    fn choose_section(&mut self, route: &Route, index: usize, cx: &mut Context<Self>) {
        self.flush_draft(cx);
        let Some(settings) = &mut self.settings else { return };
        settings.route = route.choosing(Section::ALL[index.min(Section::ALL.len() - 1)]);
        settings.draft = None;
        settings.host_form = HostForm::default();
        self.stop_recording();
        self.measure_storage_if_shown(cx);
    }

    /// A link on the page. `true` when the page is to be drawn again.
    fn settings_link(&mut self, route: &Route, id: String, cx: &mut Context<Self>) -> bool {
        match (route.section, route.top(), id.as_str()) {
            (Section::Network, None, "cloudflare") => self.settings_push(Route_::Cloudflare, None),
            (Section::Identities, None, "add") => {
                self.settings_push(Route_::NewHost, Some(Draft::blank()));
            }
            (Section::Identities, None, _) => {
                let page = Route_::Host(id);
                let draft = self.draft_for(&route.pushed(page.clone()));
                self.settings_push(page, draft);
            }
            (_, Some(Route_::Host(host)), "authorize") => {
                self.flush_draft(cx);
                self.settings_push(Route_::Authorize(host.clone()), None);
            }
            (_, Some(Route_::Host(_) | Route_::NewHost | Route_::NewTunnelHost), "key") => {
                self.pick_key(cx)
            }
            _ => return false,
        }
        true
    }

    /// One of a row's action buttons. `true` when the page is to be drawn again.
    fn settings_action(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        match id {
            FILES_OPEN => self.open_cache(cx),
            FILES_CLEAR => self.measure_storage(true, cx),
            EDITS_OPEN | STRANDED_OPEN => self.open_edit_copies(id, cx),
            _ => {
                if let Some(item) = id.strip_prefix(DELETE_PASSWORD) {
                    let item = item.to_owned();
                    let name = self.password_name(&item);
                    self.confirm_in_settings(
                        format!("Delete the Saved Password for {name}?"),
                        "Delete",
                        cx,
                        move |this, cx| this.delete_password(&item, cx),
                    );
                    return false;
                }
                if let Some(endpoint) = id.strip_prefix(FORGET_PIN) {
                    self.confirm_forget_pin(endpoint, cx);
                    return false;
                }
                if let Some(target) = id.strip_prefix(pages::ADOPT) {
                    self.adopt_machine(target);
                    return true;
                }
                if let Some(target) = id.strip_prefix(pages::DROP) {
                    self.drop_machine(target, cx);
                    return true;
                }
                if let Some(target) = id.strip_prefix(pages::REVOKE) {
                    self.revoke_device(target, cx);
                    return true;
                }
                if let Some(redraw) = self.identity_button(id, cx) {
                    return redraw;
                }
            }
        }
        false
    }

    /// A picker's menu. The page is drawn again once something is chosen.
    fn settings_picker(&mut self, route: &Route, id: &str, cx: &mut Context<Self>) {
        match id {
            "confirmation" => self.pick_confirmation(cx),
            "jump" => self.pick_jump(cx),
            "proxy" => self.pick_proxy(cx),
            "ssh-client" => self.pick_ssh_client(cx),
            #[cfg(windows)]
            cordis_desktop_core::windows_shell::PICKER => self.pick_local_shell(cx),
            "close-window" => self.pick_close_window(cx),
            "last-tab" => self.pick_last_tab(cx),
            "mfa-device" => self.pick_approval_device(cx),
            "history-lines" => self.pick_history_lines(cx),
            _ if route.section == Section::Appearance => self.pick_terminal_appearance(id, cx),
            _ => {}
        }
    }

    /// A switch on General. `true` when the page is to be drawn again.
    fn settings_toggle(&mut self, id: &str, on: bool, cx: &mut Context<Self>) -> bool {
        match id {
            "open-local" => self.update_window_prefs(|prefs| prefs.open_local = on, cx),
            "reopen-tabs" => self.update_window_prefs(|prefs| prefs.reopen_tabs = on, cx),
            "handoff" => {
                self.update_window_prefs(|prefs| prefs.handoff = on, cx);
                self.follow_handoff(cx);
                self.show_settings(cx);
            }
            "quick-enabled" => self.update_window_prefs(|prefs| prefs.enabled = on, cx),
            "quick-autohide" => self.update_window_prefs(|prefs| prefs.auto_hide = on, cx),
            "quick-menubar" => self.update_window_prefs(|prefs| prefs.menu_bar = on, cx),
            "always-on-top" => self.update_window_prefs(|prefs| prefs.always_on_top = on, cx),
            _ => return false,
        }
        true
    }

    /// A button on the page. `true` when the page is to be drawn again.
    fn settings_button(&mut self, route: &Route, id: &str, cx: &mut Context<Self>) -> bool {
        match id {
            "cancel" => self.settings_pop(cx),
            "save" => self.save_draft(cx),
            "import" => self.import_config_from_settings(cx),
            #[cfg(windows)]
            "ssh-links" => {
                if let Err(error) = platform::open_ssh_link_settings() {
                    self.settings_notice("Could Not Configure SSH Links", &error, cx);
                }
                return false;
            }
            "quick-reset" => platform::reset_quick_size(),
            "quick-toggle" => platform::toggle_quick_terminal(),
            "quick-change" => {
                let index = Section::ALL.iter().position(|s| *s == Section::KeyBindings);
                self.choose_section(route, index.unwrap_or(0), cx);
            }
            cordis_desktop_core::appearance_menu::IMPORT_FONT => {
                self.import_terminal_font(cx);
                return false;
            }
            "clear-key" => {
                if let Some(draft) = self.draft_mut() {
                    draft.picked = None;
                    draft.edit.key = KeyChoice::None;
                }
                self.draft_changed(cx);
            }
            "delete" => {
                self.confirm_delete(cx);
                return false;
            }
            "cf-save" => self.save_cloudflare_token(cx),
            "cf-emails-save" => self.save_emails(cx),
            "cf-refresh" => self.load_cloudflare(cx),
            "cf-forget" => {
                self.confirm_in_settings(
                    "Remove the Cloudflare API Token?".into(),
                    "Remove",
                    cx,
                    |this, _| this.forget_cloudflare_token(),
                );
                return false;
            }
            "tunnel-setup" | "tunnel-remove" | "tunnel-protect" => {
                self.flush_draft(cx);
                if let Some(host) = self.shown_host() {
                    match id {
                        "tunnel-setup" => self.set_up_tunnel(&host, cx),
                        "tunnel-remove" => self.remove_tunnel(&host, cx),
                        _ => self.protect_tunnel(&host, cx),
                    }
                }
            }
            _ => return self.identity_button(id, cx).unwrap_or(false),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(windows, feature = "snapshot"))]
    #[gpui::test]
    fn windows_settings_follow_the_frosted_workspaces_appearance(cx: &mut gpui::TestAppContext) {
        use cordis_desktop_core::appearance::{Scheme, Theme};
        use cordis_desktop_core::quick::TerminalAppearance;

        let dark = TerminalAppearance {
            scheme: Scheme::Dark,
            theme: Theme::Frosted,
            opacity: 65,
            ..Default::default()
        };
        cx.update(|cx| crate::pane::apply_window_look(dark, None, cx));
        let settings = cx.add_window(observed_view);
        let light = TerminalAppearance { scheme: Scheme::Light, ..dark };
        let system = TerminalAppearance { scheme: Scheme::System, ..dark };

        cx.update(|cx| {
            settings
                .update(cx, |view, _, _| assert_eq!(view.ink, ink(WindowAppearance::Dark)))
                .unwrap();
            crate::pane::apply_window_look(light, Some(dark), cx);
        });
        cx.run_until_parked();
        cx.update(|cx| {
            settings
                .update(cx, |view, _, _| assert_eq!(view.ink, ink(WindowAppearance::Light)))
                .unwrap();
            crate::pane::apply_window_look(system, Some(light), cx);
        });
        cx.run_until_parked();
        cx.update(|cx| {
            settings
                .update(cx, |view, window, _| {
                    assert_eq!(
                        view.ink,
                        ink(crate::pane::system_window_appearance(window.appearance()))
                    );
                })
                .unwrap();
        });
    }

    #[test]
    fn settings_contrast_uses_opaque_surfaces_and_system_selection() {
        let system = cordis_ui_gpui::Contrast {
            selection: 0xD6F550,
            selected_text: 0x201000,
            disabled: 0xBBBBBB,
        };
        let chrome = Ink { contrast: Some(system), surface: 0x0A1420, ..Ink::for_dark(true) };
        let settings = contrast_settings_ink(chrome);
        assert_eq!(
            (settings.window, settings.group, settings.control),
            (chrome.surface, chrome.surface, chrome.surface)
        );
        assert_eq!(
            (settings.sidebar_alpha, settings.selection_alpha, settings.control_alpha),
            (1.0, 1.0, 1.0)
        );
        assert_eq!(settings.selection, system.selection);
        assert_eq!(settings.chrome.contrast, Some(system));
    }

    #[test]
    fn every_section_has_a_page_of_its_own() {
        for section in Section::ALL {
            let shown = page(None, None, &Route::default().choosing(section));
            assert_eq!(shown.title, section.title());
            assert_eq!(badge(section).system_name(), section.symbol());
        }
    }
}
