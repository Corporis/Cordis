//! The desktop host's plugin contract (Decisions/0023).
//!
//! Every plugin — the built-in ones included — is a [`Plugin`] registered
//! with the host, and reaches the host only through what this crate names:
//!
//! - **What a plugin contributes.** An [`Accessory`] that opens its panel in
//!   the inspector, the panel itself ([`Attachment::inspector`]), and rows
//!   in Settings ▸ Extensions ([`Plugin::settings`]). Tmux also contributes
//!   commands, a claim on the wheel, and a mark on the tab. Files contributes
//!   link actions and, when it paints, its own inspector.
//! - **What it may ask.** [`Host`]: run work, wait, ask to be redrawn, open
//!   a web address, keep a few strings, ask a question or for a name, post a
//!   notice. [`Lease`]: the session a tab runs on — a command, a forwarded
//!   port. [`Surface`]: the terminal itself — its name, a line to run, the
//!   wheel given back, another shell beside it.
//!   [`FileShelf`]: the files where that shell is running, and the
//!   [`Transfer`] each copy reports through.
//!
//! Two inspector paths run together. The data path returns a [`Panel`] or
//! [`Row`]s and the host draws them; what was clicked comes back as an event.
//! The drawn path ([`Attachment::canvas`], a `cordis_plugin_draw::Canvas`) hands the host
//! a view the plugin painted, and the host mounts it. A web package's page
//! is the web host's own business (`desktop/core/src/web_plugins`), not this
//! contract's. The default build of this crate still links no UI toolkit,
//! no async runtime and no SDK, so a data plugin links none of them.
//! Extension points arrive with the plugin that needs them (spec §22).

use std::any::Any;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

pub mod saved_logins;
pub mod terminal_name;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod text;
mod transfer;

pub use transfer::{Transfer, TransferError};

/// What a panel and a settings row are made of.
pub mod ui {
    pub use cordis_ui::panel::{Empty, Item, Panel, PanelEvent, TextStyle};
    pub use cordis_ui::{Row, SettingsEvent, Tone};
}

pub use ui::{Panel, PanelEvent, Row, SettingsEvent};

/// Work the host runs to completion, on whatever thread it chooses.
pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// Who a plugin is. `symbol` is an SF Symbol name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    /// Reverse-DNS, unique among registered plugins.
    pub id: String,
    pub name: String,
    pub symbol: String,
    pub summary: String,
}

/// A toggle on the status bar for the plugin's panel in the inspector,
/// beside the terminal (`TabAccessory`, `.inspector`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accessory {
    pub symbol: String,
    pub name: String,
    pub placement: Placement,
}

/// Where a phone, which has no room for every plugin's button, puts an
/// accessory (`TabAccessory.placement`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Placement {
    /// Under the terminal's commands, by its name.
    #[default]
    Inspector,
    /// The terminal's shell picker: its own button on the bar, Shell.
    Shell,
}

/// A status meter published by an enabled plugin.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub label: String,
    pub segments: Vec<(u32, f32)>,
    /// The colored band's optional width and thickness, in logical points.
    pub ribbon_size: Option<(f32, f32)>,
    pub ribbon_sweep: bool,
    pub ribbon_transition: bool,
    pub ribbon_idle_color: Option<u32>,
    pub ribbon_pulses: Vec<(f32, f32)>,
    pub hidden: bool,
}

/// The mark a tab wears while an attachment is showing something of its own.
/// The host draws `symbol` where the terminal glyph was, and `title` on the chip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub symbol: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TerminalTarget {
    pub host: String,
    pub terminal: String,
}

impl TerminalTarget {
    pub fn new(host: &str, terminal: &str) -> Self {
        let terminal = terminal.trim().to_lowercase();
        let terminal = terminal.strip_prefix("/dev/").unwrap_or(&terminal);
        let terminal = match terminal.strip_prefix('s') {
            Some(digits)
                if !digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_digit()) =>
            {
                format!("tty{terminal}")
            }
            _ => terminal.to_owned(),
        };
        Self { host: host.to_lowercase(), terminal }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabIndicator {
    pub color: u32,
    pub label: String,
}

#[derive(Clone, Debug)]
pub struct FocusRequest {
    pub target: Option<TerminalTarget>,
    pub directory: Option<String>,
    pub url: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focused {
    Tab,
    Url,
    None,
}

/// A key the host already has, named the way the window names it (`enter`,
/// `\`, `1`). `command` is Command on a Mac.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chord {
    pub key: String,
    pub shift: bool,
    pub alt: bool,
    pub command: bool,
}

/// A command the plugin offers the menus and the key bindings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub id: String,
    pub title: String,
    pub chord: Option<Chord>,
}

/// A command an attachment is offering right now. The title can be a
/// session's own name, which the catalog does not know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub id: String,
    pub title: String,
}

/// One notch of the wheel, in cells of the live grid. Positive `lines`
/// goes back, the way the Mac reports a wheel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wheel {
    pub lines: i32,
    pub column: u16,
    pub row: u16,
}

/// Who keeps a wheel. `Pass` leaves it with the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelClaim {
    Pass,
    /// The attachment scrolled, or the wheel stops on what is under the pointer.
    Taken,
    /// The program under the pointer asked to hear the wheel.
    Report,
}

pub trait Plugin: Send + Sync + 'static {
    fn metadata(&self) -> Metadata;

    fn accessory(&self) -> Option<Accessory> {
        None
    }

    /// Whether the toggle is a meter beside the host picker.
    fn contributes_status_bar(&self) -> bool {
        false
    }

    fn status(&self) -> Option<Status> {
        None
    }

    fn tab_indicator(&self, _target: &TerminalTarget) -> Option<TabIndicator> {
        None
    }

    /// The panel the host draws in a popup over the status meter, as a
    /// list it owns. `None` until the plugin has one.
    fn status_panel(&self) -> Option<Panel> {
        None
    }

    /// A press in the [`status_panel`](Plugin::status_panel).
    fn status_panel_event(&self, _event: PanelEvent) {}

    /// A notice or a notification the plugin posted with an `activation`
    /// was clicked, while no page of its was on screen to hear it.
    fn notification_activated(&self, _token: &str) {}

    /// Releases plugin-wide state on disable, replacement, uninstall or app exit.
    /// Terminal attachments are closed separately by the host.
    fn deactivate(&self) {}

    /// One attachment per terminal, for as long as it is open and the
    /// plugin is enabled.
    fn attach(&self, tab: Tab) -> Box<dyn Attachment>;

    /// Rows under the plugin's switch in Settings ▸ Extensions, shown
    /// while it is enabled.
    fn settings(&self, _host: &dyn Host) -> Vec<Row> {
        Vec::new()
    }

    /// A row of [`Plugin::settings`] changed, by the id the row carried.
    fn setting(&self, _host: &dyn Host, _event: &SettingsEvent) {}

    /// Commands the menus and the key bindings can offer. An attachment
    /// says which of them are live.
    fn commands(&self) -> Vec<Command> {
        Vec::new()
    }

    /// Terminals this plugin is showing on `lease`'s machine — panes it
    /// draws into — which the host must not take for a tab's own shell
    /// when it looks for that shell's tty. `None` when the plugin did not
    /// answer; an empty list is an answer.
    fn reserved_terminals(&self, _lease: Arc<dyn Lease>) -> BoxFuture<Option<Vec<String>>> {
        Box::pin(async { None })
    }
}

/// A plugin on one terminal. Called on the host's UI thread.
pub trait Attachment: Send {
    /// Other terminals displayed inside this surface, for status indicators.
    fn shown_terminals(&self) -> Vec<String> {
        Vec::new()
    }

    /// Selects a terminal owned by the attachment, on this tab's machine.
    fn claim_terminal(&self, _terminal: &str) -> bool {
        false
    }

    /// What this plugin keeps with the terminal when its tab closes, given
    /// back by [`Self::restore_state`] when Restore Tab reopens it.
    fn saved_state(&self) -> Option<Vec<u8>> {
        None
    }

    fn restore_state(&mut self, _state: &[u8]) {}

    /// What the inspector shows for this terminal, on the data path.
    /// A plugin that paints leaves this empty: the host mounts [`Self::canvas`]
    /// and does not draw the panel.
    fn inspector(&self) -> Panel {
        Panel::default()
    }

    /// The inspector this attachment paints, when it paints one.
    /// The host downcasts it to `cordis_plugin_draw::Canvas`.
    /// Empty means the data path: the host draws [`Self::inspector`].
    fn canvas(&self) -> Option<Arc<dyn Any + Send + Sync>> {
        None
    }

    /// A click on the panel, by the id the item carried.
    fn event(&mut self, _event: PanelEvent) {}

    /// The panel came on screen, or left it.
    fn shown(&mut self, _on: bool) {}

    /// The terminal's session changed: a redial, or a lease gone.
    fn connection_changed(&mut self, _lease: Option<Arc<dyn Lease>>) {}

    /// The terminal closed, or the plugin was turned off.
    fn close(&mut self) {}

    /// What the tab chip shows while this attachment has the shell.
    fn mark(&self) -> Option<Mark> {
        None
    }

    /// Commands this attachment will run now.
    fn commands(&self) -> Vec<Offer> {
        Vec::new()
    }

    /// A command of [`Attachment::commands`], by the id it carried.
    fn command(&mut self, _id: &str) {}

    /// A wheel at one cell. Shift never arrives here: it is this terminal's history.
    fn wheel(&mut self, _wheel: Wheel) -> WheelClaim {
        WheelClaim::Pass
    }

    /// The shell is showing another program's history, so the next key waits
    /// until [`Attachment::restore_input`] has put the prompt back.
    fn input_waits(&self) -> bool {
        false
    }

    /// Puts the shell back at its live prompt. The host sends the key after.
    fn restore_input(&mut self) -> BoxFuture<()> {
        Box::pin(async {})
    }

    /// What this attachment offers for a path the pointer is on.
    /// A web address is not asked: the host opens that itself.
    fn link_actions(&self, _pointed: &Pointed) -> Vec<LinkAction> {
        Vec::new()
    }

    /// Where a program running inside this terminal printed a relative path.
    /// Called when the user opens a link, since the answer may need a connection.
    fn link_directory(&self, _at: &LinkLocation) -> Option<BoxFuture<Option<String>>> {
        None
    }

    /// Where the program in front of this terminal is working, when this
    /// attachment knows better than the shell — the pane tmux shows.
    /// Asked when a plugin asks [`Surface::working_directory`].
    fn working_directory(&self) -> Option<BoxFuture<Option<String>>> {
        None
    }

    /// A chosen [`LinkAction`], by the id it carried.
    fn open_link(
        &mut self,
        _id: &str,
        _pointed: Pointed,
        _directory: Option<BoxFuture<Option<String>>>,
    ) {
    }

    /// Files from this machine dropped on a terminal whose shell is elsewhere,
    /// where their paths mean nothing. `true` when this attachment took them;
    /// the host offers them to no other.
    fn receive_files(&mut self, _paths: &[String]) -> bool {
        false
    }
}

/// A path printed in the terminal. `directory` is where the shell was, when it has said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pointed {
    pub path: String,
    pub directory: Option<String>,
    /// The folders of the paths printed around it, nearest first, relative
    /// ones as printed: where a relative `path` the directory lacks may be,
    /// as `build.sh` after `build/build.sh`.
    pub nearby: Vec<String>,
}

/// The first visible span of a link in the terminal that drew it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkLocation {
    pub row: u16,
    pub column: u16,
    pub fragment: String,
    pub alternate_screen: bool,
}

/// One thing a plugin will do with a [`Pointed`] path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkAction {
    pub id: String,
    pub title: String,
}

/// The terminal an attachment is for.
pub struct Tab {
    /// The host library's id for the machine; equal for every terminal on it.
    pub host_id: String,
    pub host_label: String,
    /// The session, once there is one.
    pub lease: Option<Arc<dyn Lease>>,
    pub host: Arc<dyn Host>,
    /// The terminal on screen. Asked when it is needed: a name copied at
    /// attach would stay empty on a remote shell.
    pub surface: Arc<dyn Surface>,
    /// Files where the shell is running. Empty when this host has none.
    pub files: Option<Arc<dyn FileShelf>>,
}

/// The terminal an attachment may write to. The host owns it.
pub trait Surface: Send + Sync {
    /// The shell's controlling tty.
    fn tty(&self) -> Option<String>;

    /// The directory the shell last reported.
    fn directory(&self) -> Option<String>;

    /// Where the terminal is working: [`Surface::directory`], or — a shell
    /// that reports none — asked of the machine it runs on. May run a
    /// command there, so it is for a person's action, not for polling.
    fn working_directory(&self) -> BoxFuture<Option<String>> {
        let directory = self.directory();
        Box::pin(async move { directory })
    }

    /// The program in the terminal asked to hear the pointer.
    fn mouse(&self) -> bool;

    /// Reconnects this terminal through the host's normal authentication.
    fn reconnect(&self) -> BoxFuture<bool> {
        Box::pin(async { false })
    }

    /// Clears the prompt's draft, types `line` and presses Return.
    /// `line` has no newline of its own. A line for a terminal whose shell
    /// has a program in front of it is not typed: it would be that
    /// program's input. Ask [`Surface::shell_waits`] first.
    fn run_line(&self, line: &str);

    /// Whether the shell waits at its prompt with nothing in front of it:
    /// `Some(false)` while a program runs there, `None` when the host
    /// cannot tell — a shell on another machine. Only `Some(true)` makes a
    /// typed line the shell's.
    fn shell_waits(&self) -> Option<bool> {
        None
    }

    /// Types `text` at the prompt as a paste would: no Return, and the
    /// draft stays.
    fn paste(&self, _text: &str) {}

    /// Types paths from the shell's machine as arguments, with no Return.
    fn paste_paths(&self, paths: &[String]) {
        self.paste(&text::shell_words(paths));
    }

    /// Opens another terminal on this one's host, as the host's New Tab does.
    fn new_shell(&self) {}

    /// Names this terminal's tab. Empty gives the name back to the host.
    fn rename(&self, _name: &str) {}

    /// Reports a wheel to the program. Positive goes back.
    fn report_wheel(&self, lines: i32, column: u16, row: u16);

    /// Moves this terminal's own history. Positive goes back.
    fn scroll_history(&self, lines: i32);

    /// Brings this terminal to the front.
    fn focus(&self);

    /// Says `note` briefly by the pointer, over the terminal: what came of
    /// a link [`Attachment::open_link`] was given — a file not there. A few
    /// words, as a tooltip has.
    fn link_note(&self, _note: &str) {}

    /// Opens this plugin's inspector.
    fn show(&self);

    /// Closes this plugin's inspector.
    fn dismiss(&self);
}

/// What a plugin may ask of the host. One per plugin: its storage is its own.
pub trait Host: Send + Sync {
    /// Whether the person allowed this plugin `url`: a network address or a
    /// companion's settings address its package declared (Decisions/0030).
    fn network_allowed(&self, _url: &str) -> bool {
        false
    }

    /// Runs `task` to completion.
    fn spawn(&self, task: BoxFuture<()>);

    fn sleep(&self, duration: Duration) -> BoxFuture<()>;

    /// Something a panel shows changed: the host asks for it again.
    fn refresh(&self);

    /// Opens an `http` or `https` address in the browser. Anything else is refused.
    fn open_url(&self, url: &str) -> Result<(), String>;

    /// Opens the external settings window declared by a validated package.
    fn open_settings(&self, _url: &str) -> bool {
        false
    }

    /// Brings a terminal forward or opens a supported editor address.
    fn focus(&self, _request: FocusRequest) -> BoxFuture<Focused> {
        Box::pin(async { Focused::None })
    }

    /// A string the plugin kept, by key.
    fn get(&self, key: &str) -> Option<String>;

    /// Keeps `value` under `key`. Refused, and nothing kept, when the plugin
    /// already keeps all it may, when it could not be written, or when the
    /// plugin is no longer running; the reason is a sentence for a person.
    fn set(&self, key: &str, value: &str) -> Result<(), String>;

    /// A question with one verb. `false` is Cancel, or a window that is gone.
    fn confirm(&self, title: &str, verb: &str) -> BoxFuture<bool>;

    /// A question with several verbs, then `cancel`. The first verb is
    /// Return's. The chosen verb's index; `None` is `cancel`, or a window
    /// that is gone.
    fn choose(&self, _title: &str, _verbs: &[&str], _cancel: &str) -> BoxFuture<Option<usize>> {
        Box::pin(async { None })
    }

    /// A question with one text field, starting as `initial`, and one verb.
    /// What was typed when the verb was chosen; `None` is Cancel, or a
    /// window that is gone.
    fn ask_text(&self, _title: &str, _verb: &str, _initial: &str) -> BoxFuture<Option<String>> {
        Box::pin(async { None })
    }

    /// A menu at the pointer (words: a menu is not window chrome). The
    /// chosen item's index in `items`; `None` when nothing was chosen.
    fn menu(&self, _items: Vec<MenuItem>) -> BoxFuture<Option<usize>> {
        Box::pin(async { None })
    }

    /// A menu at a point in the host window's logical coordinates.
    fn menu_at(&self, _x: f32, _y: f32, items: Vec<MenuItem>) -> BoxFuture<Option<usize>> {
        self.menu(items)
    }

    /// Asks for a folder on this machine, then keeps its path under `key`,
    /// as [`Host::set`] would, and the host keeps the right to reach it at
    /// the next launch. A cancel keeps what was there.
    fn choose_folder(&self, _key: &str) {}

    /// The person's home folder on this machine, for naming a local path
    /// (`~/Downloads`). Not `$HOME`: a sandboxed app's is its container.
    fn home_folder(&self) -> Option<String> {
        None
    }

    /// Whether [`Host::quick_look`] can show files here.
    fn can_quick_look(&self) -> bool {
        false
    }

    /// Shows files on this machine in the platform's previewer, the one
    /// Finder's space bar opens. Empty closes it. `true` when it was shown,
    /// or, for empty, when it was open.
    fn quick_look(&self, _paths: Vec<String>) -> BoxFuture<bool> {
        Box::pin(async { false })
    }

    /// Updates a loading preview. A native previewer can use `expected` to
    /// discard a late update after the loading preview has closed or changed.
    fn replace_quick_look(&self, _expected: Vec<String>, paths: Vec<String>) -> BoxFuture<bool> {
        self.quick_look(paths)
    }

    /// An in-app notice: a note in this window's stack, over the terminal,
    /// gone after a few seconds. It reaches no system and needs no
    /// permission. A click opens the plugin and, with an `activation`, hands
    /// it to [`Plugin::notification_activated`]. The caller does not wait.
    fn notice(&self, _notice: Notice) {}

    /// A system notification: the platform's own (Notification Center on a
    /// Mac), shown while Cordis is in the background too, and only there —
    /// not also as a note. `true` when the system took it.
    fn deliver_notification(&self, _notice: Notification) -> BoxFuture<bool> {
        Box::pin(async { false })
    }

    /// A notification on the person's other devices — an iPhone signed in to
    /// the same Apple ID — carried by their own iCloud. `true` once it is
    /// handed to iCloud to send; nothing says whether a device showed it.
    /// A tap there opens `target`, the terminal the notice is about, when
    /// that device can reach its machine.
    fn notify_devices(
        &self,
        _notice: Notification,
        _target: Option<TerminalTarget>,
    ) -> BoxFuture<bool> {
        Box::pin(async { false })
    }

    /// Whether system notifications are allowed; with `request`, asks.
    fn notification_permission(&self, _request: bool) -> BoxFuture<bool> {
        Box::pin(async { false })
    }

    /// The settings the companion app that opens `url` publishes for this
    /// plugin, as a JSON object. The caller has checked that the package
    /// declared its companion and the person allowed it (Decisions/0030).
    fn companion_settings(&self, _url: &str) -> BoxFuture<Option<String>> {
        Box::pin(async { None })
    }

    /// Starts the service of the companion app that opens `url`, when that
    /// app names this plugin. Checked as [`Host::companion_settings`] is.
    fn ensure_companion(&self, _url: &str) -> BoxFuture<bool> {
        Box::pin(async { false })
    }

    /// Closes the popup the plugin's status list or page is in.
    fn dismiss_panel(&self) {}

    fn copy_text(&self, _text: String) {}

    /// Shows a file or folder on this machine selected in the platform's
    /// file manager. False when it is not there, or there is none.
    fn reveal_file(&self, _path: String) -> BoxFuture<bool> {
        Box::pin(async { false })
    }
}

/// One row of [`Host::menu`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Item { title: String, enabled: bool },
    Separator,
}

impl MenuItem {
    pub fn item(title: &str) -> Self {
        Self::Item { title: title.to_owned(), enabled: true }
    }
}

/// What [`Host::notice`] shows in the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    pub activation: Option<String>,
}

/// What [`Host::deliver_notification`] hands the system. Its activation is
/// scoped to the requesting plugin.
pub struct Notification {
    pub title: String,
    pub body: String,
    pub sound: bool,
    pub activation: Option<String>,
}

/// A command's bounded output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Where a forwarded port listens on this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Forwarded {
    pub local_port: u16,
    /// The shell is on this machine: the program's own port, nothing bound.
    pub already_local: bool,
}

/// What an entry is. A link is reported as a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    File,
    Directory,
    Link,
    Other,
}

/// A file, directory or link where the shell is running.
///
/// `name` is what the server sent: data, not a path, and not safe to use as
/// a local file name without cleaning (spec §18).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub kind: FileKind,
    pub size: u64,
    /// The filesystem marks this entry as hidden independently of its name.
    pub hidden: bool,
}

/// Files where a terminal's shell is running. The host speaks the protocol;
/// a plugin sees these methods and nothing under them.
pub trait FileShelf: Send + Sync {
    /// A session is open, so a listing can be asked for.
    fn connected(&self) -> bool;

    /// The account's home directory, as an absolute path.
    fn home(&self) -> BoxFuture<Result<String, String>>;

    /// Maps an absolute path in the shell's native spelling to the
    /// browser's slash-separated spelling when the two differ.
    fn browser_path(&self, _path: &str) -> Option<String> {
        None
    }

    /// What Copy Path puts on the clipboard, in the shell's native spelling.
    fn clipboard_path(&self, path: &str) -> String {
        path.to_owned()
    }

    /// What is in `directory`. `.` and `..` are not entries.
    fn list(&self, directory: String) -> BoxFuture<Result<Vec<FileEntry>, String>>;

    /// What `path` is, looking through a link.
    fn stat(&self, path: String) -> BoxFuture<Result<FileEntry, String>>;

    /// Makes one directory. Its parent must exist.
    fn make_directory(&self, path: String) -> BoxFuture<Result<(), String>>;

    /// Gives `from` the path `to`. Refuses when something is already at `to`.
    fn rename(&self, from: String, to: String) -> BoxFuture<Result<(), String>>;

    /// Removes `path`: a directory with everything in it, a link as a link,
    /// never what it points at. `transfer` hears how many things it will
    /// take ([`Transfer::expect`]) and how many are gone, and carries Stop;
    /// what was removed before a Stop stays removed.
    fn remove(&self, path: String, transfer: Arc<Transfer>)
    -> BoxFuture<Result<(), TransferError>>;

    /// Copies `path` into the local `directory`, under its own name or the
    /// first free `name 2`…, replacing nothing. The string is the local
    /// path it landed at. `transfer` hears the progress and carries Stop.
    fn save(
        &self,
        path: String,
        directory: String,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<String, TransferError>>;

    /// Where the previewer can open `path`: the local document or a cached copy.
    fn fetch(
        &self,
        path: String,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<String, TransferError>>;

    /// A stand-in a previewer can show for `path` while [`Self::fetch`]
    /// copies it: a short note under the file's own name, so the previewer
    /// already picks the kind it will show, kept where fetched copies are.
    /// `None` where there is none.
    fn loading_copy(&self, _path: String) -> Option<String> {
        None
    }

    /// Copies the local file `source` to `path` on the far side. Something
    /// already at `path` is [`TransferError::Exists`] unless `replace`.
    fn upload(
        &self,
        source: String,
        path: String,
        replace: bool,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<(), TransferError>>;

    /// Opens a safe document in the platform editor, tracking remote saves.
    /// A copy larger than `ask_above` bytes asks before it is downloaded.
    /// False means the browser should preview the entry instead.
    fn edit(&self, _path: String, _ask_above: u64) -> BoxFuture<Result<bool, String>> {
        Box::pin(async { Ok(false) })
    }

    fn supports_editing(&self) -> bool {
        false
    }

    fn editing_problem(&self) -> Option<String> {
        None
    }

    /// Whether these files are this machine's own and the platform has a
    /// file manager to show one in ([`Host::reveal_file`]). A far side's
    /// files are not.
    fn on_this_machine(&self) -> bool {
        false
    }

    /// The first `limit` bytes of a file, for a preview.
    /// `too large` when the file is longer than `limit`.
    fn read(&self, path: String, limit: u64) -> BoxFuture<Result<Vec<u8>, String>>;
}

/// The session a terminal runs on: another command where its shell is,
/// and that machine's loopback ports brought here.
pub trait Lease: Send + Sync {
    /// Equal for every terminal on one session; different after a redial.
    fn id(&self) -> u64;

    /// Runs `command` without a terminal. Output and time are bounded.
    fn execute(&self, command: String) -> BoxFuture<Result<Output, String>>;

    /// [`execute`](Self::execute) for a command that waits on the far side
    /// for something to happen, given up to `longest` rather than the time
    /// an answer takes. The command must end itself sooner: one given up
    /// on may go on running there.
    fn execute_waiting(
        &self,
        command: String,
        _longest: Duration,
    ) -> BoxFuture<Result<Output, String>> {
        self.execute(command)
    }

    /// Listens on `127.0.0.1` here for `port` there. Again for the same
    /// port is the same listener.
    fn forward(&self, port: u16) -> BoxFuture<Result<Forwarded, String>>;

    /// Closes the listener for `port`, and what it accepted.
    fn stop(&self, port: u16);
}
