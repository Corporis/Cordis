//! Ports: every terminal carries the loopback listeners of the machine its
//! shell runs on, in the inspector, and forwards them to this device.
//!
//! A plugin like any other: it knows the host only through `cordis-plugin`.

mod scan;
mod table;

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cordis_plugin::ui::{Empty, Item, TextStyle, Tone};
use cordis_plugin::{
    Accessory, Attachment, Host, Lease, Metadata, Notice, Panel, PanelEvent, Placement, Plugin,
    Row, SettingsEvent, Tab,
};

pub use table::{AUTOMATIC, Cadence, IGNORE, PortRow, Table};

pub const ID: &str = "dev.cordis.ports";
const SYMBOL: &str = "network";

/// Terminals on one host share a table, so two of them do not bind one port.
type Tables = Arc<Mutex<HashMap<String, (Arc<Table>, usize)>>>;

#[derive(Default)]
pub struct Ports {
    tables: Tables,
    /// Numbers each terminal, for its host's table to tell their sessions apart.
    terminals: AtomicUsize,
}

impl Ports {
    /// The table for `tab`'s host, made on its first terminal, with this
    /// terminal's session offered to it; and the terminal's number.
    fn retain(&self, tab: &Tab, polling: bool) -> (Arc<Table>, usize) {
        let terminal = self.terminals.fetch_add(1, Ordering::Relaxed);
        let mut tables = self.tables.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let (table, count) = tables
            .entry(tab.host_id.clone())
            .or_insert_with(|| (Arc::new(Table::new(Arc::clone(&tab.host))), 0));
        *count += 1;
        table.offer(terminal, tab.lease.clone());
        if polling {
            table.start_polling();
        }
        (Arc::clone(table), terminal)
    }
}

/// The last terminal on a host closes the host's listeners.
fn release(tables: &Tables, host: &str) {
    let mut tables = tables.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some((table, count)) = tables.get_mut(host) else { return };
    *count -= 1;
    if *count == 0 {
        table.shutdown();
        tables.remove(host);
    }
}

impl Plugin for Ports {
    fn metadata(&self) -> Metadata {
        Metadata {
            id: ID.into(),
            name: "Ports".into(),
            symbol: SYMBOL.into(),
            summary: "Forwards this machine's own loopback ports to this device.".into(),
        }
    }

    fn accessory(&self) -> Option<Accessory> {
        Some(Accessory {
            symbol: SYMBOL.into(),
            name: "Ports".into(),
            placement: Placement::Inspector,
        })
    }

    fn attach(&self, tab: Tab) -> Box<dyn Attachment> {
        let (table, terminal) = self.retain(&tab, true);
        Box::new(PortsTab {
            terminal,
            host_id: tab.host_id,
            host: tab.host,
            table,
            tables: Arc::clone(&self.tables),
            showing: false,
            closed: false,
        })
    }

    /// `PortsSettings`.
    fn settings(&self, host: &dyn Host) -> Vec<Row> {
        vec![
            Row::Toggle {
                id: AUTOMATIC.into(),
                label: "Forward New Ports Automatically".into(),
                symbol: None,
                on: host.get(AUTOMATIC).is_none_or(|value| value != "false"),
                help: None,
            },
            Row::Field {
                id: IGNORE.into(),
                label: "Never Forward".into(),
                value: host.get(IGNORE).unwrap_or_default(),
                placeholder: "3000, 5432".into(),
                secure: false,
            },
        ]
    }

    fn setting(&self, host: &dyn Host, event: &SettingsEvent) {
        let kept = match event {
            SettingsEvent::Toggled(id, on) if id == AUTOMATIC => {
                host.set(AUTOMATIC, if *on { "true" } else { "false" })
            }
            SettingsEvent::Changed(id, text) if id == IGNORE => host.set(IGNORE, text),
            _ => Ok(()),
        };
        if let Err(reason) = kept {
            host.notice(Notice { title: "Not Saved".into(), body: reason, activation: None });
        }
    }
}

struct PortsTab {
    terminal: usize,
    host_id: String,
    host: Arc<dyn Host>,
    table: Arc<Table>,
    tables: Tables,
    showing: bool,
    closed: bool,
}

impl PortsTab {
    fn run(&self, work: impl FnOnce(Arc<Table>) -> cordis_plugin::BoxFuture<()>) {
        self.host.spawn(work(Arc::clone(&self.table)));
    }

    /// Opens the forwarded port in the browser; a refusal is shown on its row.
    fn open(host: &dyn Host, table: &Table, row: &PortRow) {
        if let Some(local) = row.local_port
            && let Err(error) = host.open_url(&format!("http://127.0.0.1:{local}"))
        {
            table.report(row.port, error);
        }
    }
}

impl Attachment for PortsTab {
    /// `PortsList`: Refresh stays up when the list is empty.
    fn inspector(&self) -> Panel {
        let shown = self.table.shown();
        let mut toolbar = Vec::new();
        if let Some(problem) = &shown.problem {
            toolbar.push(Item::Symbol {
                name: "exclamationmark.triangle".into(),
                tone: Tone::Warning,
                help: Some(problem.clone()),
            });
        }
        toolbar.push(if shown.scanning {
            Item::Busy
        } else {
            Item::button("refresh", "arrow.clockwise", "Refresh")
        });
        let rows = shown.rows.iter().map(|shown| row(shown, cfg!(target_os = "ios"))).collect();
        Panel { toolbar, rows, empty: Some(Empty { title: "Ports".into(), symbol: SYMBOL.into() }) }
    }

    fn event(&mut self, event: PanelEvent) {
        let PanelEvent::Press(id) = event else { return };
        let (verb, port) = match id.split_once(':') {
            Some((verb, port)) => (verb, port.parse::<u16>().ok()),
            None => (id.as_str(), None),
        };
        match (verb, port) {
            ("refresh", _) => self.run(|table| {
                Box::pin(async move {
                    table.scan_once().await;
                })
            }),
            ("forward", Some(port)) => {
                self.run(move |table| Box::pin(async move { table.forward(port).await }))
            }
            ("open", Some(port)) => {
                if let Some(row) = self.table.shown().rows.iter().find(|row| row.port == port) {
                    Self::open(&*self.host, &self.table, row);
                }
            }
            // The port itself: forward if need be, then open it.
            ("go", Some(port)) => {
                let host = Arc::clone(&self.host);
                self.run(move |table| {
                    Box::pin(async move {
                        table.forward(port).await;
                        let shown = table.shown();
                        if let Some(row) = shown.rows.iter().find(|row| row.port == port)
                            && row.forwarded
                        {
                            Self::open(&*host, &table, row);
                        }
                    })
                });
            }
            ("close", Some(port)) => self.table.close(port),
            _ => {}
        }
    }

    fn shown(&mut self, on: bool) {
        if on == self.showing {
            return;
        }
        self.showing = on;
        if on { self.table.viewer_came() } else { self.table.viewer_left() }
    }

    fn connection_changed(&mut self, lease: Option<Arc<dyn Lease>>) {
        let terminal = self.terminal;
        self.run(move |table| Box::pin(async move { table.adopt(terminal, lease).await }));
    }

    fn close(&mut self) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        self.shown(false);
        self.table.offer(self.terminal, None);
        release(&self.tables, &self.host_id);
    }
}

impl Drop for PortsTab {
    fn drop(&mut self) {
        self.close();
    }
}

/// `PortsRow`: the port, who listens, then what can be done with it. On a
/// phone it leads with its mark, as the host list's rows do.
fn row(row: &PortRow, phone: bool) -> Vec<Item> {
    let port = row.port;
    let mut items = Vec::new();
    if phone {
        items.push(Item::Symbol { name: SYMBOL.into(), tone: Tone::Secondary, help: None });
    }
    items.extend([
        Item::Text {
            text: row.label(),
            style: TextStyle::Mono,
            press: Some(format!("go:{port}")),
            help: Some("Open".into()),
        },
        Item::text(row.name.clone(), TextStyle::Subtle),
        Item::Spacer,
    ]);
    if let Some(error) = &row.error {
        items.push(Item::Symbol {
            name: "exclamationmark.triangle".into(),
            tone: Tone::Warning,
            help: Some(error.clone()),
        });
    }
    if row.forwarded {
        items.push(Item::button(format!("open:{port}"), "safari", "Open"));
    } else if row.error.is_none() {
        items.push(Item::button(format!("forward:{port}"), "arrow.right", "Forward"));
    }
    items.push(Item::button(format!("close:{port}"), "xmark", "Close"));
    items
}

#[cfg(test)]
mod tests {
    use cordis_plugin::testing::{Blank, FakeHost, FakeLease, block_on};

    use super::*;

    fn tab(host: &Arc<FakeHost>, lease: &Arc<FakeLease>) -> Tab {
        Tab {
            host_id: "A".into(),
            host_label: "web".into(),
            lease: Some(lease.clone() as Arc<dyn Lease>),
            host: host.clone() as Arc<dyn Host>,
            surface: Blank::shared(),
            files: None,
        }
    }

    fn automatic() -> Arc<FakeHost> {
        let host = Arc::new(FakeHost::default());
        host.set(AUTOMATIC, "true").unwrap();
        host
    }

    #[test]
    fn two_terminals_on_one_host_bind_a_port_once() {
        let (host, lease) = (automatic(), FakeLease::with(1, "8000\tmolab"));
        let ports = Ports::default();
        let first = ports.retain(&tab(&host, &lease), false).0;
        let second = ports.retain(&tab(&host, &lease), false).0;
        assert!(Arc::ptr_eq(&first, &second));
        block_on(first.scan_once());
        assert_eq!(lease.forwards(), [8000]);
        block_on(second.scan_once());
        assert_eq!(lease.forwards(), [8000]);
    }

    #[test]
    fn closing_the_last_terminal_closes_the_listener() {
        let (host, lease) = (automatic(), FakeLease::with(1, "8000\tmolab"));
        let ports = Ports::default();
        let mut first = ports.attach(tab(&host, &lease));
        let mut second = ports.attach(tab(&host, &lease));
        let table = ports.retain(&tab(&host, &lease), false).0;
        block_on(table.scan_once());
        release(&ports.tables, "A");
        first.close();
        assert_eq!(lease.stops(), Vec::<u16>::new());
        second.close();
        assert_eq!(lease.stops(), [8000]);
    }

    #[test]
    fn a_port_missing_twice_is_dropped_and_a_closed_one_stays_closed() {
        let (host, lease) = (automatic(), FakeLease::with(1, "8000\tmolab\n9000\tother"));
        let table = Ports::default().retain(&tab(&host, &lease), false).0;
        let ports = |table: &Table| table.shown().rows.iter().map(|r| r.port).collect::<Vec<_>>();
        block_on(table.scan_once());
        table.close(9000);
        assert_eq!(lease.stops(), [9000]);
        lease.say("8000\tmolab");
        block_on(table.scan_once());
        block_on(table.scan_once());
        assert_eq!(ports(&table), [8000]);
        lease.say("");
        block_on(table.scan_once());
        assert_eq!(ports(&table), [8000]);
        block_on(table.scan_once());
        assert!(ports(&table).is_empty());
        lease.say("9000\tother");
        block_on(table.scan_once());
        assert!(ports(&table).is_empty());
    }

    #[test]
    fn a_redial_drops_the_old_forwards() {
        let (host, lease) = (automatic(), FakeLease::with(1, "8000\tmolab"));
        let (table, terminal) = Ports::default().retain(&tab(&host, &lease), false);
        block_on(table.scan_once());
        let next = FakeLease::with(2, "8000\tmolab");
        block_on(table.adopt(terminal, Some(next.clone() as Arc<dyn Lease>)));
        assert_eq!(lease.stops(), [8000]);
        assert_eq!(next.forwards(), [8000]);
        // The same session again keeps its listeners.
        block_on(table.adopt(terminal, Some(next.clone() as Arc<dyn Lease>)));
        assert_eq!(next.stops(), Vec::<u16>::new());
    }

    /// Another terminal on the host logging in, or going away, leaves the
    /// listeners and the scan on the session they are on.
    #[test]
    fn another_terminal_on_the_host_does_not_take_the_ports() {
        let (host, lease) = (automatic(), FakeLease::with(1, "8000\tmolab"));
        let ports = Ports::default();
        let (table, _) = ports.retain(&tab(&host, &lease), false);
        let other = FakeLease::with(2, "8000\tmolab");
        let (_, second) = ports.retain(&tab(&host, &other), false);
        block_on(table.scan_once());
        block_on(table.adopt(second, None));
        block_on(table.scan_once());
        assert_eq!(table.shown().problem, None);
        assert_eq!((lease.forwards(), lease.stops()), (vec![8000], vec![]));
        assert_eq!(other.forwards(), Vec::<u16>::new());
    }

    #[test]
    fn ignored_and_manual_ports_wait_to_be_asked() {
        let host = Arc::new(FakeHost::default());
        host.set(AUTOMATIC, "false").unwrap();
        host.set(IGNORE, "9000").unwrap();
        let lease = FakeLease::with(1, "8000\tmolab\n9000\tother");
        let ports = Ports::default();
        let mut attached = ports.attach(tab(&host, &lease));
        let table = ports.retain(&tab(&host, &lease), false).0;
        block_on(table.scan_once());
        assert_eq!(lease.forwards(), Vec::<u16>::new());
        let panel = attached.inspector();
        assert_eq!(panel.rows.len(), 1);
        assert!(panel.rows[0].contains(&Item::button("forward:8000", "arrow.right", "Forward")));
        release(&ports.tables, "A");
        attached.close();
    }

    #[test]
    fn cadence_backs_off_while_nothing_changes() {
        let mut interval = Cadence::QUICKEST;
        for _ in 0..5 {
            interval = Cadence::next(interval, false, false);
        }
        assert_eq!(interval, Cadence::SLOWEST);
        assert_eq!(Cadence::next(interval, true, false), Cadence::QUICKEST);
        assert_eq!(Cadence::next(interval, false, true), Cadence::QUICKEST);
    }

    #[test]
    fn the_panel_offers_what_each_row_can_do() {
        let host = automatic();
        let lease = FakeLease::with(1, "8000\tmolab");
        let ports = Ports::default();
        let mut attached = ports.attach(tab(&host, &lease));
        let panel = attached.inspector();
        assert!(panel.rows.is_empty());
        assert_eq!(panel.toolbar, [Item::button("refresh", "arrow.clockwise", "Refresh")]);
        let table = ports.retain(&tab(&host, &lease), false).0;
        block_on(table.scan_once());
        let panel = attached.inspector();
        let ids: Vec<String> = panel.rows[0]
            .iter()
            .filter_map(|item| match item {
                Item::Button { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["open:8000", "close:8000"]);
        attached.event(PanelEvent::Press("open:8000".into()));
        assert_eq!(*host.opened.lock().unwrap(), ["http://127.0.0.1:8000"]);
        attached.event(PanelEvent::Press("close:8000".into()));
        assert!(attached.inspector().rows.is_empty());
        release(&ports.tables, "A");
        attached.close();
    }

    #[test]
    fn settings_keep_what_was_set() {
        let host = FakeHost::default();
        let ports = Ports::default();
        let rows = ports.settings(&host);
        assert!(matches!(&rows[0], Row::Toggle { on: true, .. }));
        ports.setting(&host, &SettingsEvent::Toggled(AUTOMATIC.into(), false));
        ports.setting(&host, &SettingsEvent::Changed(IGNORE.into(), "8080".into()));
        assert!(matches!(&ports.settings(&host)[0], Row::Toggle { on: false, .. }));
        assert_eq!(host.get(IGNORE).as_deref(), Some("8080"));
    }

    #[test]
    fn a_setting_the_host_refuses_is_told_not_dropped() {
        let host = FakeHost::default();
        *host.refuse.lock().unwrap() = Some("The disk is full.".into());
        Ports::default().setting(&host, &SettingsEvent::Changed(IGNORE.into(), "8080".into()));
        assert_eq!(host.get(IGNORE), None);
        let notices = host.notices.lock().unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].body, "The disk is full.");
    }
}
