//! The plugins this host runs, and what it keeps for them.
//!
//! Every plugin is registered here, the built-in ones included, and every
//! one reaches the window through `cordis-plugin` alone. This module knows
//! no plugin by name. It keeps the registry, which ones are turned off and
//! the strings each one kept (`plugins.json`, [`Store`]), and which terminal
//! carries which plugin's attachment.

use std::any::Any;
use std::collections::HashMap;
use std::sync::Arc;

use cordis_plugin::{
    Attachment, BoxFuture, Lease, LinkAction, Mark, Offer, Panel, Plugin, Pointed, Wheel,
    WheelClaim,
};

use crate::split::PaneId;
use crate::web_plugins::{AttachedPage, Package, WebPage};

mod store;

pub use store::{HOST_KEYS, POPUP_SIZE_KEY, Store, store_path};

/// The plugins, in the order they were registered: the built-in ones, then
/// the installed packages. Every list of plugins and of a terminal's
/// attachments follows this order.
#[derive(Default)]
pub struct Registry {
    plugins: Vec<Arc<dyn Plugin>>,
    /// The packages installed after shipment, by id: what only the web host
    /// asks of them. Any other plugin is built in.
    packages: HashMap<String, Arc<dyn Package>>,
}

impl Registry {
    /// Refused when another plugin already has its id.
    pub fn register(&mut self, plugin: Arc<dyn Plugin>) -> Result<(), String> {
        let id = plugin.metadata().id;
        if id.is_empty() || self.find(&id).is_some() {
            return Err(format!("a plugin is already registered as {id:?}"));
        }
        self.plugins.push(plugin);
        Ok(())
    }

    /// An installed package, after everything registered so far.
    pub fn register_package(&mut self, package: Arc<dyn Package>) -> Result<(), String> {
        self.register(package.clone())?;
        self.packages.insert(package.metadata().id, package);
        Ok(())
    }

    /// `id` is registered and was installed after shipment.
    pub fn is_package(&self, id: &str) -> bool {
        self.packages.contains_key(id)
    }

    pub fn package(&self, id: &str) -> Option<&Arc<dyn Package>> {
        self.packages.get(id)
    }

    /// Every installed package, by id.
    pub fn packages(&self) -> impl Iterator<Item = &Arc<dyn Package>> {
        self.packages.values()
    }

    pub fn plugins(&self) -> &[Arc<dyn Plugin>] {
        &self.plugins
    }

    pub fn find(&self, id: &str) -> Option<&Arc<dyn Plugin>> {
        self.plugins.iter().find(|plugin| plugin.metadata().id == id)
    }

    /// Where `id` stands in registration order; past the end when it is not registered.
    pub fn rank(&self, id: &str) -> usize {
        self.plugins.iter().position(|plugin| plugin.metadata().id == id).unwrap_or(usize::MAX)
    }

    /// Replaces an installed package without moving its accessories or commands.
    pub fn replace(&mut self, package: Arc<dyn Package>) -> Result<(), String> {
        let id = package.metadata().id;
        if !self.is_package(&id) {
            return Err(format!("no package is registered as {id:?}"));
        }
        let existing = self.plugins.iter_mut().find(|item| item.metadata().id == id);
        *existing.ok_or_else(|| format!("no plugin is registered as {id:?}"))? = package.clone();
        self.packages.insert(id, package);
        Ok(())
    }

    /// Removes `id`. `false` when it was not registered.
    pub fn unregister(&mut self, id: &str) -> bool {
        let before = self.plugins.len();
        self.plugins.retain(|plugin| plugin.metadata().id != id);
        self.packages.remove(id);
        self.plugins.len() != before
    }

    /// Turns `id` off on every terminal, then plugin-wide: its attachments
    /// close before [`Plugin::deactivate`] releases what they shared.
    pub fn retire(&self, id: &str, attachments: &mut Attachments) {
        attachments.close_plugin(id);
        if let Some(plugin) = self.find(id) {
            plugin.deactivate();
        }
    }
}

/// What the inspector column shows for one attachment.
/// A canvas, when the plugin painted one; otherwise the panel the host draws.
pub enum Column {
    Panel(Panel),
    Drawn(Arc<dyn Any + Send + Sync>),
}

/// One plugin's attachment on a terminal, and the page the host shows for it.
struct Attached {
    plugin: String,
    attachment: Box<dyn Attachment>,
    page: Option<AttachedPage>,
}

/// Each terminal's attachments, one per enabled plugin, in registration
/// order: the first to answer for a mark, a wheel or a link is the plugin
/// registered first, whenever each attached.
#[derive(Default)]
pub struct Attachments {
    by_pane: HashMap<PaneId, Vec<Attached>>,
}

impl Attachments {
    pub fn has(&self, pane: PaneId, plugin: &str) -> bool {
        self.by_pane.get(&pane).is_some_and(|list| list.iter().any(|item| item.plugin == plugin))
    }

    /// Adds `plugin`'s attachment where `rank` (the registry's) puts it.
    pub fn insert(
        &mut self,
        pane: PaneId,
        plugin: &str,
        (attachment, page): (Box<dyn Attachment>, Option<AttachedPage>),
        rank: impl Fn(&str) -> usize,
    ) {
        let list = self.by_pane.entry(pane).or_default();
        let at = list.iter().position(|item| rank(&item.plugin) > rank(plugin));
        let item = Attached { plugin: plugin.to_owned(), attachment, page };
        list.insert(at.unwrap_or(list.len()), item);
    }

    fn list(&self, pane: PaneId) -> impl Iterator<Item = &Attached> {
        self.by_pane.get(&pane).into_iter().flatten()
    }

    fn list_mut(&mut self, pane: PaneId) -> impl Iterator<Item = &mut Attached> {
        self.by_pane.get_mut(&pane).into_iter().flatten()
    }

    pub fn get(&self, pane: PaneId, plugin: &str) -> Option<&dyn Attachment> {
        let item = self.list(pane).find(|item| item.plugin == plugin)?;
        Some(item.attachment.as_ref())
    }

    pub fn get_mut(&mut self, pane: PaneId, plugin: &str) -> Option<&mut Box<dyn Attachment>> {
        let item = self.list_mut(pane).find(|item| item.plugin == plugin)?;
        Some(&mut item.attachment)
    }

    /// The page `plugin` shows on `pane`, once it has been shown.
    pub fn page(&self, pane: PaneId, plugin: &str) -> Option<WebPage> {
        self.list(pane).find(|item| item.plugin == plugin)?.page.as_ref()?.page()
    }

    /// The inspector moved from `told` to `wanted`: the attachment leaving
    /// hears it is hidden, the one arriving that it is shown. Returns the
    /// one now told — none while `wanted`'s has not attached yet (a new
    /// tab still dialling), so it is told when it does, not never.
    pub fn show(
        &mut self,
        told: Option<(PaneId, String)>,
        wanted: Option<&(PaneId, String)>,
    ) -> Option<(PaneId, String)> {
        if told.as_ref() == wanted {
            return told;
        }
        if let Some((pane, plugin)) = &told
            && let Some(attachment) = self.get_mut(*pane, plugin)
        {
            attachment.shown(false);
        }
        let (pane, plugin) = wanted?;
        self.get_mut(*pane, plugin)?.shown(true);
        Some((*pane, plugin.clone()))
    }

    /// The inspector for `plugin` on `pane`. A painter's canvas wins; otherwise its panel.
    pub fn column(&mut self, pane: PaneId, plugin: &str) -> Column {
        let Some(attachment) = self.get_mut(pane, plugin) else {
            return Column::Panel(Panel::default());
        };
        match attachment.canvas() {
            Some(canvas) => Column::Drawn(canvas),
            None => Column::Panel(attachment.inspector()),
        }
    }

    /// What the attachments on `pane` offer for a printed path, in registration order.
    pub fn link_actions(&self, pane: PaneId, pointed: &Pointed) -> Vec<(String, LinkAction)> {
        self.list(pane)
            .flat_map(|item| {
                let actions = item.attachment.link_actions(pointed);
                actions.into_iter().map(|action| (item.plugin.clone(), action))
            })
            .collect()
    }

    /// Runs the link action with the target captured by the click or menu.
    /// The directory a relative path is in is an attachment's answer — the
    /// pane tmux shows — and, failing that, `otherwise`'s.
    pub fn open_link(
        &mut self,
        pane: PaneId,
        plugin: &str,
        id: &str,
        pointed: Pointed,
        at: Option<&cordis_plugin::LinkLocation>,
        otherwise: Option<BoxFuture<Option<String>>>,
    ) {
        let attached =
            at.and_then(|at| self.list(pane).find_map(|item| item.attachment.link_directory(at)));
        let directory: Option<BoxFuture<Option<String>>> = match (attached, otherwise) {
            (Some(attached), Some(otherwise)) => Some(Box::pin(async move {
                match attached.await {
                    Some(directory) => Some(directory),
                    None => otherwise.await,
                }
            })),
            (attached, otherwise) => attached.or(otherwise),
        };
        if let Some(attachment) = self.get_mut(pane, plugin) {
            attachment.open_link(id, pointed, directory);
        }
    }

    /// Where `pane`'s terminal is working, as an attachment knows it — the
    /// pane tmux shows — when one does.
    pub fn working_directory(&self, pane: PaneId) -> Option<BoxFuture<Option<String>>> {
        self.list(pane).find_map(|item| item.attachment.working_directory())
    }

    /// The first attachment that has the shell. Later ones do not cover it.
    pub fn mark(&self, pane: PaneId) -> Option<Mark> {
        self.list(pane).find_map(|item| item.attachment.mark())
    }

    pub fn shown_terminals(&self, pane: PaneId) -> impl Iterator<Item = String> + '_ {
        self.list(pane).flat_map(|item| item.attachment.shown_terminals())
    }

    pub fn claim_terminal(&self, pane: PaneId, terminal: &str) -> bool {
        self.list(pane).any(|item| item.attachment.claim_terminal(terminal))
    }

    /// Commands the attachments on `pane` will run now, in registration order.
    pub fn commands(&self, pane: PaneId) -> Vec<(String, Offer)> {
        self.list(pane)
            .flat_map(|item| {
                let offers = item.attachment.commands();
                offers.into_iter().map(|offer| (item.plugin.clone(), offer))
            })
            .collect()
    }

    pub fn input_waits(&self, pane: PaneId) -> bool {
        self.list(pane).any(|item| item.attachment.input_waits())
    }

    /// Puts every waiting attachment back at its prompt, in order.
    pub fn restore(&mut self, pane: PaneId) -> BoxFuture<()> {
        let waiting: Vec<_> = self
            .list_mut(pane)
            .filter(|item| item.attachment.input_waits())
            .map(|item| item.attachment.restore_input())
            .collect();
        Box::pin(async move {
            for future in waiting {
                future.await;
            }
        })
    }

    /// The first attachment that keeps the wheel. `Pass` leaves it with the terminal.
    pub fn claim_wheel(&mut self, pane: PaneId, wheel: Wheel) -> WheelClaim {
        for item in self.list_mut(pane) {
            match item.attachment.wheel(wheel) {
                WheelClaim::Pass => {}
                claim => return claim,
            }
        }
        WheelClaim::Pass
    }

    /// The terminal's session changed: every attachment on it hears.
    pub fn connection_changed(&mut self, pane: PaneId, lease: Option<Arc<dyn Lease>>) {
        for item in self.list_mut(pane) {
            item.attachment.connection_changed(lease.clone());
        }
    }

    /// The terminal closed.
    pub fn close_pane(&mut self, pane: PaneId) {
        for mut item in self.by_pane.remove(&pane).unwrap_or_default() {
            item.attachment.close();
        }
    }

    /// The plugin was turned off: off every terminal.
    pub fn close_plugin(&mut self, plugin: &str) {
        for list in self.by_pane.values_mut() {
            list.retain_mut(|item| {
                if item.plugin == plugin {
                    item.attachment.close();
                }
                item.plugin != plugin
            });
        }
    }

    pub fn panes(&self) -> Vec<PaneId> {
        self.by_pane.keys().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use cordis_plugin::{Mark, Metadata, Tab};

    use super::*;

    type Log = Arc<Mutex<Vec<String>>>;

    struct Probe {
        id: &'static str,
        log: Log,
    }

    /// An attachment that says when it closes.
    struct Closes(String, Log);

    impl Attachment for Closes {
        fn close(&mut self) {
            self.1.lock().unwrap().push(format!("close {}", self.0));
        }
    }

    impl Plugin for Probe {
        fn metadata(&self) -> Metadata {
            Metadata {
                id: self.id.into(),
                name: self.id.into(),
                symbol: String::new(),
                summary: String::new(),
            }
        }

        fn attach(&self, _tab: Tab) -> Box<dyn Attachment> {
            Box::new(Closes(self.id.into(), self.log.clone()))
        }

        fn deactivate(&self) {
            self.log.lock().unwrap().push(format!("deactivate {}", self.id));
        }
    }

    impl Package for Probe {}

    fn probe(id: &'static str, log: &Log) -> Arc<Probe> {
        Arc::new(Probe { id, log: log.clone() })
    }

    /// Ids rank as their first letter does: `a` before `b`.
    fn alphabetical(id: &str) -> usize {
        id.bytes().next().map_or(usize::MAX, usize::from)
    }

    fn insert(attachments: &mut Attachments, pane: PaneId, id: &str, item: Box<dyn Attachment>) {
        attachments.insert(pane, id, (item, None), alphabetical);
    }

    #[test]
    fn an_id_is_registered_once() {
        let log = Log::default();
        let mut registry = Registry::default();
        assert!(registry.register(probe("a", &log)).is_ok());
        assert!(registry.register(probe("a", &log)).is_err());
        assert!(registry.register(probe("", &log)).is_err());
        assert!(registry.unregister("a"));
        assert!(!registry.unregister("a"));
        assert!(registry.plugins().is_empty());
    }

    #[test]
    fn a_plugin_registered_as_a_package_is_one_and_a_built_in_is_not() {
        let log = Log::default();
        let mut registry = Registry::default();
        registry.register(probe("built.in", &log)).unwrap();
        registry.register_package(probe("dev.package", &log)).unwrap();
        assert!(!registry.is_package("built.in"));
        assert!(registry.is_package("dev.package"));
        assert!(registry.package("dev.package").is_some());
        assert!(!registry.is_package("dev.missing"));
        assert!(registry.register_package(probe("built.in", &log)).is_err());
        assert!(!registry.is_package("built.in"), "a refused package is not one");
        registry.unregister("dev.package");
        assert!(!registry.is_package("dev.package"));
    }

    #[test]
    fn replacing_a_package_preserves_its_registration_order() {
        let log = Log::default();
        let mut registry = Registry::default();
        registry.register(probe("built.in", &log)).unwrap();
        registry.register_package(probe("a", &log)).unwrap();
        registry.register_package(probe("b", &log)).unwrap();
        let updated = probe("a", &log);
        registry.replace(updated.clone()).unwrap();
        assert_eq!(registry.rank("a"), 1);
        assert!(std::ptr::addr_eq(Arc::as_ptr(&registry.plugins()[1]), Arc::as_ptr(&updated)));
        assert_eq!(registry.plugins()[2].metadata().id, "b");
        assert!(registry.replace(probe("missing", &log)).is_err());
        assert!(registry.replace(probe("built.in", &log)).is_err(), "only a package is replaced");
        assert_eq!(registry.plugins().len(), 3);
        assert_eq!(registry.rank("missing"), usize::MAX);
    }

    #[test]
    fn turning_a_plugin_off_closes_it_on_every_terminal_and_only_it() {
        let log = Log::default();
        let mut attachments = Attachments::default();
        let (one, two) = (PaneId(1), PaneId(2));
        for pane in [one, two] {
            insert(&mut attachments, pane, "a", Box::new(Closes("a".into(), log.clone())));
            insert(&mut attachments, pane, "b", Box::new(Closes("b".into(), log.clone())));
        }
        attachments.close_plugin("a");
        assert_eq!(*log.lock().unwrap(), ["close a", "close a"]);
        assert!(!attachments.has(one, "a") && attachments.has(one, "b"));
        attachments.close_pane(one);
        assert_eq!(*log.lock().unwrap(), ["close a", "close a", "close b"]);
        assert_eq!(attachments.panes(), [two]);
    }

    #[test]
    fn a_retired_plugin_closes_its_attachments_before_it_deactivates() {
        let log = Log::default();
        let mut registry = Registry::default();
        registry.register(probe("a", &log)).unwrap();
        let mut attachments = Attachments::default();
        insert(&mut attachments, PaneId(1), "a", Box::new(Closes("a".into(), log.clone())));
        registry.retire("a", &mut attachments);
        assert_eq!(*log.lock().unwrap(), ["close a", "deactivate a"]);
        assert!(!attachments.has(PaneId(1), "a"));
    }

    struct Marked(Option<Mark>);

    impl Attachment for Marked {
        fn mark(&self) -> Option<Mark> {
            self.0.clone()
        }
    }

    fn marked(title: &str) -> Box<dyn Attachment> {
        Box::new(Marked(Some(Mark { symbol: "rectangle.3.offgrid".into(), title: title.into() })))
    }

    #[test]
    fn the_first_mark_is_the_one_the_chip_wears() {
        let mut attachments = Attachments::default();
        let pane = PaneId(1);
        insert(&mut attachments, pane, "a", Box::new(Marked(None)));
        insert(&mut attachments, pane, "b", marked("dev"));
        insert(&mut attachments, pane, "c", marked("no"));
        let mark = attachments.mark(pane).unwrap();
        assert_eq!(mark.title, "dev");
        assert_eq!(mark.symbol, "rectangle.3.offgrid");
    }

    #[test]
    fn a_plugin_attached_again_keeps_its_registration_place() {
        // `a` registered first was turned off and on, so it attaches after `b`.
        let mut attachments = Attachments::default();
        let pane = PaneId(1);
        insert(&mut attachments, pane, "b", marked("b"));
        insert(&mut attachments, pane, "c", marked("c"));
        insert(&mut attachments, pane, "a", marked("a"));
        assert_eq!(attachments.mark(pane).unwrap().title, "a");
        let ids: Vec<_> = attachments.list(pane).map(|item| item.plugin.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
    }

    /// An attachment that says when the inspector shows or hides it.
    struct Shown(&'static str, Log);

    impl Attachment for Shown {
        fn shown(&mut self, on: bool) {
            self.1.lock().unwrap().push(format!("{} {on}", self.0));
        }
    }

    /// tmux opening a chosen session in a new tab: the inspector moves to
    /// that tab while it still dials, and its attachment, arriving later,
    /// is told it is shown — not left drawing an empty panel.
    #[test]
    fn an_attachment_that_arrives_under_the_open_inspector_is_told_it_is_shown() {
        let log = Log::default();
        let mut attachments = Attachments::default();
        let (old, new) = ((PaneId(1), "a".to_owned()), (PaneId(2), "a".to_owned()));
        insert(&mut attachments, old.0, "a", Box::new(Shown("old", log.clone())));
        let told = attachments.show(None, Some(&old));
        let told = attachments.show(told, Some(&new));
        assert_eq!(told, None, "nothing on the new tab has heard it yet");
        insert(&mut attachments, new.0, "a", Box::new(Shown("new", log.clone())));
        let told = attachments.show(told, Some(&new));
        assert_eq!(told.as_ref(), Some(&new));
        assert_eq!(attachments.show(told, Some(&new)).as_ref(), Some(&new));
        assert_eq!(*log.lock().unwrap(), ["old true", "old false", "new true"]);
    }

    struct Data;

    impl Attachment for Data {
        fn inspector(&self) -> cordis_plugin::Panel {
            cordis_plugin::Panel {
                toolbar: vec![cordis_ui::panel::Item::button(
                    "refresh",
                    "arrow.clockwise",
                    "Refresh",
                )],
                ..cordis_plugin::Panel::default()
            }
        }
    }

    struct Painted(u8);

    impl Attachment for Painted {
        fn canvas(&self) -> Option<Arc<dyn Any + Send + Sync>> {
            Some(Arc::new(self.0))
        }
    }

    #[test]
    fn a_canvas_is_the_column_and_a_panel_stays_data() {
        let mut attachments = Attachments::default();
        let pane = PaneId(1);
        insert(&mut attachments, pane, "data", Box::new(Data));
        insert(&mut attachments, pane, "drawn", Box::new(Painted(7)));
        match attachments.column(pane, "data") {
            Column::Panel(panel) => assert_eq!(panel.toolbar.len(), 1),
            Column::Drawn(_) => panic!("a data attachment has no canvas"),
        }
        match attachments.column(pane, "drawn") {
            Column::Drawn(any) => assert_eq!(*any.downcast::<u8>().expect("u8"), 7),
            Column::Panel(_) => panic!("a painted attachment is not a panel"),
        }
        assert!(matches!(attachments.column(pane, "missing"), Column::Panel(_)));
        assert!(attachments.page(pane, "data").is_none());
    }

    struct Links {
        id: &'static str,
    }

    impl Attachment for Links {
        fn link_actions(&self, pointed: &cordis_plugin::Pointed) -> Vec<cordis_plugin::LinkAction> {
            vec![cordis_plugin::LinkAction {
                id: format!("{}-{}", self.id, pointed.path),
                title: self.id.into(),
            }]
        }
    }

    #[test]
    fn link_actions_follow_registration_order() {
        let mut attachments = Attachments::default();
        let pane = PaneId(1);
        insert(&mut attachments, pane, "b", Box::new(Links { id: "b" }));
        insert(&mut attachments, pane, "a", Box::new(Links { id: "a" }));
        let pointed =
            cordis_plugin::Pointed { path: "src".into(), directory: None, nearby: Vec::new() };
        let actions = attachments.link_actions(pane, &pointed);
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0].0, "a");
        assert_eq!(actions[0].1.id, "a-src");
        assert_eq!(actions[1].0, "b");
        assert_eq!(actions[1].1.title, "b");
    }
}
