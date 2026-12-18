//! The quick terminal's decisions, apart from the window that carries them.
//!
//! The shortcut shows the one workspace window on the display under the
//! pointer. Closing that summon puts the window back. Hide, from When the
//! Window Closes, leaves the sessions running. Anything other than `quit`
//! hides: a value this build does not know must not quit over a live shell.

use serde_json::{Value, json};

use crate::appearance::{self, Scheme, TerminalFonts, Theme};
use crate::keys::{KeyBindings, binding_slots};

/// What the close button does. `menuBar` is Hide: the menu bar is the way back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseWindow {
    Hide,
    Quit,
}

impl CloseWindow {
    pub fn parse(value: &str) -> Self {
        if value == "quit" { Self::Quit } else { Self::Hide }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Hide => "Hide",
            Self::Quit => "Quit",
        }
    }

    fn stored(self) -> &'static str {
        match self {
            Self::Hide => "menuBar",
            Self::Quit => "quit",
        }
    }
}

/// What closing the window does, once the preference is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseAction {
    Quit,
    Hide,
    /// Full screen is its own Space. Leave it before the window goes.
    LeaveFullScreenThenHide,
    /// The summoned overlay closes, and only it: the window goes back as it
    /// was before the shortcut, whatever When the Window Closes says.
    Dismiss,
}

pub fn close_action(summoned: bool, full_screen: bool, close: CloseWindow) -> CloseAction {
    if summoned {
        return CloseAction::Dismiss;
    }
    match close {
        CloseWindow::Quit => CloseAction::Quit,
        CloseWindow::Hide if full_screen => CloseAction::LeaveFullScreenThenHide,
        CloseWindow::Hide => CloseAction::Hide,
    }
}

/// The windows in front of `ours`, nearest first, from a front-to-back
/// list of every window on screen. Empty when `ours` is not on it.
pub fn in_front_of(front_to_back: &[isize], ours: isize) -> Vec<isize> {
    let Some(at) = front_to_back.iter().position(|number| *number == ours) else {
        return Vec::new();
    };
    front_to_back[..at].iter().rev().copied().collect()
}

/// The window to go back under once the summon closes: the nearest of
/// those that were in front of it that is still on screen. `None` leaves it
/// in front, where it was when nothing was in front of it.
pub fn restack_below(in_front: &[isize], on_screen: &[isize]) -> Option<isize> {
    in_front.iter().copied().find(|number| on_screen.contains(number))
}

/// Hide removes the Dock icon only once nothing else is on screen.
pub fn hides_dock(close: CloseWindow, main_visible: bool, other_visible: bool) -> bool {
    close != CloseWindow::Quit && !main_visible && !other_visible
}

/// The menu-bar mark. Hide keeps it while the Dock icon is gone.
pub fn wants_menu_bar(
    enabled: bool,
    preference: bool,
    holding_for_hide: bool,
    has_window: bool,
) -> bool {
    has_window && (holding_for_hide || (enabled && preference))
}

/// What a row of the menu-bar icon's menu does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusAction {
    ShowMain,
    Settings,
    Quit,
}

/// The menu-bar icon's right-click menu, top to bottom: the window,
/// Settings, and Quit under a separator (`None`). Summoned, the first row
/// is the way back to the window's own place.
pub fn status_menu(summoned: bool) -> [Option<(StatusAction, &'static str)>; 4] {
    let show = if summoned { "Return to Main Window" } else { "Show Main Window" };
    [
        Some((StatusAction::ShowMain, show)),
        Some((StatusAction::Settings, "Settings…")),
        None,
        Some((StatusAction::Quit, "Quit Cordis")),
    ]
}

/// Dock and the application menu terminate the process directly. Ask first
/// when the workspace window is up and this quit was not already confirmed.
/// No window yet — launch failed — and there is nothing to ask about.
pub fn terminate_now(confirmed: bool, have_window: bool) -> bool {
    confirmed || !have_window
}

/// What `applicationShouldTerminate:` answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminate {
    /// Confirmed, or nothing to ask about.
    Now,
    /// Hold the quit — a logout or restart with it — and ask.
    Ask,
    /// Already held and being asked. The one answer serves both.
    Wait,
}

/// A held quit is answered once, yes or no, so a logout is not cancelled
/// just to ask whether to quit.
pub fn terminate(confirmed: bool, have_window: bool, asking: bool) -> Terminate {
    if terminate_now(confirmed, have_window) {
        Terminate::Now
    } else if asking {
        Terminate::Wait
    } else {
        Terminate::Ask
    }
}

/// A full-screen exit that never reported back. Leaving takes about a
/// second; one AppKit ignored leaves the window in full screen for good.
pub fn exit_stalled(full_screen: bool, waited: std::time::Duration) -> bool {
    waited >= std::time::Duration::from_secs(if full_screen { 3 } else { 1 })
}

/// AppKit collapsed the frame while changing Spaces. A drag that keeps most
/// of the size stays where the person put it.
pub fn frame_collapsed(have: Frame, intended: Frame) -> bool {
    intended.width > 0.0
        && intended.height > 0.0
        && (have.width < intended.width * 0.5 || have.height < intended.height * 0.5)
}

/// Nothing live, nothing asked. One shell, and how many, otherwise.
pub fn quit_message(live: usize) -> Option<String> {
    match live {
        0 => None,
        1 => Some("1 terminal will stop.".to_owned()),
        n => Some(format!("{n} terminals will stop.")),
    }
}

/// Shorter than a document window, so a third of a laptop is allowed.
pub const MIN_HEIGHT: f64 = 200.0;

pub const GRAVE_KEY: u32 = 0x32;

/// A window frame in points, origin at the bottom left, as AppKit keeps one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Whether `frame` can still be found and dragged on one of `screens`, each
/// a display's visible frame: its title bar on that display, with enough
/// width to take hold of. A display that was unplugged leaves frames behind.
pub fn on_screen(frame: Frame, screens: &[Frame]) -> bool {
    const REACH: f64 = 80.0;
    const TITLE_BAR: f64 = 28.0;
    if frame.width <= 0.0 || frame.height <= 0.0 {
        return false;
    }
    let top = frame.y + frame.height;
    screens.iter().any(|screen| {
        let across = (frame.x + frame.width).min(screen.x + screen.width) - frame.x.max(screen.x);
        across >= REACH.min(frame.width)
            && top <= screen.y + screen.height + 1.0
            && top >= screen.y + TITLE_BAR.min(frame.height)
    })
}

/// Hung from the top of `visible`, centred. Full width and the top third
/// until a size was dragged, then that size, clamped to the display and
/// never below `minimum`. Whole points: a fractional frame comes back a
/// point off.
pub fn overlay_frame(visible: Frame, size: Option<(f64, f64)>, minimum: (f64, f64)) -> Frame {
    let (min_width, min_height) = minimum;
    let (want_width, want_height) = size.unwrap_or((visible.width, visible.height / 3.0));
    let width = visible.width.min(min_width.max(want_width));
    let height = visible.height.min(min_height.max(want_height));
    integral(Frame {
        x: visible.x + visible.width / 2.0 - width / 2.0,
        y: visible.y + visible.height - height,
        width,
        height,
    })
}

/// The smallest frame of whole points that contains `frame`.
fn integral(frame: Frame) -> Frame {
    if frame.width <= 0.0 || frame.height <= 0.0 {
        return Frame { x: 0.0, y: 0.0, width: 0.0, height: 0.0 };
    }
    let x = frame.x.floor();
    let y = frame.y.floor();
    Frame {
        x,
        y,
        width: (frame.x + frame.width).ceil() - x,
        height: (frame.y + frame.height).ceil() - y,
    }
}

/// What Settings ▸ General keeps for the window, the summoned size, and the
/// ordinary frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Preferences {
    pub enabled: bool,
    pub auto_hide: bool,
    pub menu_bar: bool,
    pub always_on_top: bool,
    pub close: CloseWindow,
    pub width: Option<f64>,
    pub height: Option<f64>,
    /// Where the ordinary window was left, apart from the summoned size.
    pub frame: Option<Frame>,
    pub open_local: bool,
    #[cfg(windows)]
    pub local_shell: crate::windows_shell::LocalShell,
    pub history_lines: Option<u64>,
    /// Settings ▸ History: the tabs open when the app last quit are opened
    /// again at launch, each logging in. Off unless asked for: a dozen
    /// tabs on a host with one-time codes would ask a dozen times.
    pub reopen_tabs: bool,
    /// The phone's key bar, in the order a person put it, by key name
    /// (`cordis_ui::phone::bar_order`); empty is the bar as it comes.
    pub key_bar: Vec<String>,
    pub key_bindings: Option<KeyBindings>,
    /// Settings ▸ General ▸ When the Last Tab Closes: Quit, rather than
    /// staying with no open terminals (`LastTabPreference`).
    pub quit_after_last_tab: bool,
    /// Settings ▸ General ▸ Other Devices: this Mac's terminals are served
    /// to the person's other devices (`handoff`).
    pub handoff: bool,
    /// A tunnel hostname the person's own `cloudflared` serves Handoff's
    /// port at, offered after the Mac's addresses; empty is none
    /// (Decisions/0034).
    pub handoff_tunnel: String,
    pub terminal: TerminalAppearance,
    /// Kept apart from `terminal`, which is copied into every pane.
    pub fonts: TerminalFonts,
    /// Settings ▸ General ▸ Option as Meta.
    pub option_key: crate::option_key::OptionKey,
    /// Settings ▸ General ▸ Confirm Multi-line Paste: text with a line
    /// break is asked about before it is typed. On until a person ticks
    /// Don't Ask Again.
    pub confirm_paste: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalAppearance {
    pub font_points: u8,
    pub padding: u8,
    pub vertical_tabs: bool,
    pub scheme: Scheme,
    pub theme: Theme,
    /// Frosted Glass's backdrop, as a percentage (`window.backgroundOpacity`).
    pub opacity: u8,
}

impl Default for TerminalAppearance {
    fn default() -> Self {
        Self {
            font_points: 13,
            padding: 12,
            vertical_tabs: false,
            scheme: Scheme::System,
            theme: Theme::default(),
            opacity: appearance::DEFAULT_OPACITY,
        }
    }
}

impl TerminalAppearance {
    /// The stored `terminal` object over `self`: what it names, it changes.
    fn read(&mut self, terminal: &Value) {
        let number = |name: &str| terminal.get(name).and_then(Value::as_u64);
        let text = |name: &str| terminal.get(name).and_then(Value::as_str);
        if let Some(size) = number("fontPoints") {
            self.font_points = size.clamp(10, 24) as u8;
        }
        if let Some(padding) = number("padding") {
            self.padding = padding.min(40) as u8;
        }
        if let Some(vertical) = terminal.get("verticalTabs").and_then(Value::as_bool) {
            self.vertical_tabs = vertical;
        }
        if let Some(scheme) = text("scheme") {
            self.scheme = Scheme::parse(scheme);
        }
        if let Some(theme) = text("theme") {
            self.theme = Theme::parse(theme);
        }
        if let Some(opacity) = number("opacity") {
            self.opacity = appearance::clamp_opacity(opacity);
        }
    }
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_hide: true,
            menu_bar: true,
            always_on_top: false,
            close: CloseWindow::Hide,
            width: None,
            height: None,
            frame: None,
            open_local: true,
            #[cfg(windows)]
            local_shell: crate::windows_shell::LocalShell::default(),
            history_lines: Some(crate::history::DEFAULT_LINES),
            reopen_tabs: false,
            key_bar: Vec::new(),
            key_bindings: None,
            quit_after_last_tab: false,
            confirm_paste: true,
            handoff: false,
            handoff_tunnel: String::new(),
            terminal: TerminalAppearance::default(),
            fonts: TerminalFonts::default(),
            option_key: crate::option_key::OptionKey::default(),
        }
    }
}

impl Preferences {
    pub fn load() -> Self {
        path().map_or_else(Self::default, |path| Self::load_from(&path))
    }

    /// The defaults when there is no file. A file that cannot be read or is
    /// not preferences also gives the defaults; `save_to` keeps it aside.
    fn load_from(path: &std::path::Path) -> Self {
        match read(path) {
            Stored::Read(prefs) => *prefs,
            Stored::Missing => Self::default(),
            Stored::Unusable(reason) => {
                static WARNED: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    eprintln!(
                        "cordis-desktop: {} is not usable ({reason}); using defaults",
                        path.display()
                    );
                }
                Self::default()
            }
        }
    }

    pub fn try_save(&self) -> std::io::Result<()> {
        let path =
            path().ok_or_else(|| std::io::Error::other("Preferences directory unavailable."))?;
        self.save_to(&path)
    }

    /// Every writer loads, changes one thing and saves. A file that load
    /// could not use was read as the defaults, so it is moved aside first:
    /// what it held is not written over.
    fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if let Stored::Unusable(reason) = read(path) {
            let aside = crate::storage::set_aside(path)?;
            eprintln!(
                "cordis-desktop: {} was not usable ({reason}); kept as {}",
                path.display(),
                aside.display()
            );
        }
        crate::storage::write_atomically(path, self.to_json().as_bytes())
    }

    pub fn parse(text: &str) -> Self {
        Self::parsed(text).unwrap_or_default()
    }

    /// `None` when `text` is not a JSON object, which is not preferences.
    pub(crate) fn parsed(text: &str) -> Option<Self> {
        let value = serde_json::from_str::<Value>(text).ok().filter(Value::is_object)?;
        let mut prefs = Self::default();
        if let Some(overrides) = value["keyBindings"].as_object() {
            prefs.key_bindings = Some(
                overrides
                    .iter()
                    .filter_map(|(id, value)| Some((id.clone(), binding_slots(value)?)))
                    .collect(),
            );
        }
        match value.get("historyLines") {
            Some(Value::Null) => prefs.history_lines = None,
            Some(value) => {
                if let Some(lines) = value.as_u64() {
                    prefs.history_lines = Some(lines.max(1));
                }
            }
            None => {}
        }
        if let Some(quick) = value.get("quick") {
            prefs.read_quick(quick);
        }
        if let Some(frame) = value.get("frame") {
            let edge = |name| frame.get(name).and_then(Value::as_f64).filter(|n| n.is_finite());
            let size = (positive(frame.get("width")), positive(frame.get("height")));
            if let (Some(x), Some(y), (Some(width), Some(height))) = (edge("x"), edge("y"), size) {
                prefs.frame = Some(Frame { x, y, width, height });
            }
        }
        if let Some(always) = value.get("alwaysOnTop").and_then(Value::as_bool) {
            prefs.always_on_top = always;
        }
        if let Some(close) = value.get("close").and_then(Value::as_str) {
            prefs.close = CloseWindow::parse(close);
        }
        prefs.quit_after_last_tab =
            value.get("closeLastTab").and_then(Value::as_str) == Some("quit");
        prefs.handoff = value.get("handoff").and_then(Value::as_bool) == Some(true);
        prefs.handoff_tunnel = value
            .get("handoffTunnel")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        prefs.reopen_tabs = value.get("reopenTabs").and_then(Value::as_bool) == Some(true);
        prefs.confirm_paste =
            value.get("confirmMultilinePaste").and_then(Value::as_bool) != Some(false);
        if let Some(option) = value.get("optionAsMeta").and_then(Value::as_str) {
            prefs.option_key = crate::option_key::OptionKey::parse(option);
        }
        prefs.key_bar = value
            .get("keyBar")
            .and_then(Value::as_array)
            .map(|names| names.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        if let Some(open_local) = value.get("openLocal").and_then(Value::as_bool) {
            prefs.open_local = open_local;
        }
        #[cfg(windows)]
        if let Some(shell) = value.get("windowsLocalShell").and_then(Value::as_str) {
            prefs.local_shell = crate::windows_shell::LocalShell::parse(shell);
        }
        if let Some(terminal) = value.get("terminal") {
            prefs.terminal.read(terminal);
            let face = |name: &str| terminal.get(name).and_then(Value::as_str);
            let defaults = TerminalFonts::default();
            prefs.fonts = TerminalFonts::new(
                face("font").unwrap_or(&defaults.primary),
                face("wideFont").unwrap_or(&defaults.wide),
            );
        }
        Some(prefs)
    }

    /// The stored `quick` object: the quick terminal's switches and size.
    fn read_quick(&mut self, quick: &Value) {
        let flag = |name: &str| quick.get(name).and_then(Value::as_bool);
        if let Some(enabled) = flag("enabled") {
            self.enabled = enabled;
        }
        if let Some(auto_hide) = flag("autoHide") {
            self.auto_hide = auto_hide;
        }
        if let Some(menu_bar) = flag("menuBar") {
            self.menu_bar = menu_bar;
        }
        let width = positive(quick.get("width"));
        let height = positive(quick.get("height"));
        if let (Some(width), Some(height)) = (width, height) {
            self.width = Some(width);
            self.height = Some(height);
        }
    }

    pub fn to_json(&self) -> String {
        self.to_value().to_string()
    }

    /// The preferences as `window.json` holds them.
    pub fn to_value(&self) -> Value {
        let value = json!({
            "quick": {
                "enabled": self.enabled,
                "autoHide": self.auto_hide,
                "menuBar": self.menu_bar,
                "width": self.width,
                "height": self.height,
            },
            "frame": self.frame.map(|frame| json!({
                "x": frame.x,
                "y": frame.y,
                "width": frame.width,
                "height": frame.height,
            })),
            "alwaysOnTop": self.always_on_top,
            "close": self.close.stored(),
            "openLocal": self.open_local,
            "closeLastTab": if self.quit_after_last_tab { "quit" } else { "stay" },
            "handoff": self.handoff,
            "handoffTunnel": self.handoff_tunnel,
            "historyLines": self.history_lines,
            "reopenTabs": self.reopen_tabs,
            "confirmMultilinePaste": self.confirm_paste,
            "optionAsMeta": self.option_key.stored(),
            "keyBar": self.key_bar,
            "keyBindings": self.key_bindings,
            "terminal": {
                "fontPoints": self.terminal.font_points,
                "padding": self.terminal.padding,
                "verticalTabs": self.terminal.vertical_tabs,
                "scheme": self.terminal.scheme.stored(),
                "theme": self.terminal.theme.stored(),
                "opacity": self.terminal.opacity,
                "font": self.fonts.primary,
                "wideFont": self.fonts.wide,
            },
        });
        #[cfg(windows)]
        let value = {
            let mut value = value;
            value["windowsLocalShell"] = json!(self.local_shell.stored());
            value
        };
        value
    }

    /// The summoned size, once a drag has remembered one.
    pub fn summoned_size(&self) -> Option<(f64, f64)> {
        Some((self.width?, self.height?))
    }
}

fn positive(value: Option<&Value>) -> Option<f64> {
    let number = value?.as_f64()?;
    (number > 0.0).then_some(number)
}

/// When `window.json` was last written; none while there is no file.
pub fn saved_at() -> Option<std::time::SystemTime> {
    std::fs::metadata(path()?).and_then(|metadata| metadata.modified()).ok()
}

fn path() -> Option<std::path::PathBuf> {
    crate::storage::support_dir().map(|dir| dir.join("window.json"))
}

enum Stored {
    Missing,
    Read(Box<Preferences>),
    /// There, and not preferences: why.
    Unusable(String),
}

fn read(path: &std::path::Path) -> Stored {
    match std::fs::read_to_string(path) {
        Ok(text) => Preferences::parsed(&text).map_or_else(
            || Stored::Unusable("not a JSON object".into()),
            |p| Stored::Read(p.into()),
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Stored::Missing,
        Err(error) => Stored::Unusable(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_shell_preference_roundtrips_and_defaults_to_automatic() {
        use crate::windows_shell::LocalShell;

        assert_eq!(Preferences::parse("{}").local_shell, LocalShell::Automatic);
        assert_eq!(
            Preferences::parse(r#"{"windowsLocalShell":"unknown"}"#).local_shell,
            LocalShell::Automatic
        );
        for shell in LocalShell::ALL {
            let prefs = Preferences { local_shell: shell, ..Preferences::default() };
            assert_eq!(Preferences::parse(&prefs.to_json()).local_shell, shell);
        }
    }

    #[test]
    fn existing_preferences_keep_the_terminal_defaults_and_new_values_roundtrip() {
        let defaults = Preferences::parse(r#"{"quick":{"enabled":false}}"#);
        assert_eq!(defaults.terminal, TerminalAppearance::default());
        assert!(defaults.open_local);
        assert_eq!(defaults.fonts, TerminalFonts::default());
        let changed = Preferences::parse(
            r#"{"openLocal":false,"terminal":{"fontPoints":18,"padding":6,"verticalTabs":true,
                "scheme":"light","theme":"frosted","opacity":75,"font":"abc:0","wideFont":"Heiti SC"}}"#,
        );
        assert_eq!(
            changed.terminal,
            TerminalAppearance {
                font_points: 18,
                padding: 6,
                vertical_tabs: true,
                scheme: Scheme::Light,
                theme: Theme::Frosted,
                opacity: 75,
            }
        );
        assert_eq!(changed.fonts, TerminalFonts::new("abc:0", "Heiti SC"));
        assert!(!changed.open_local);
        assert_eq!(Preferences::parse(&changed.to_json()), changed);
    }

    #[test]
    fn a_stored_appearance_out_of_range_is_brought_back_into_it() {
        let text =
            r#"{"terminal":{"fontPoints":90,"padding":300,"opacity":5,"scheme":"x","font":""}}"#;
        let prefs = Preferences::parse(text);
        assert_eq!(prefs.terminal.font_points, 24);
        assert_eq!(prefs.terminal.padding, 40);
        assert_eq!(prefs.terminal.opacity, appearance::MIN_OPACITY);
        assert_eq!(prefs.terminal.scheme, Scheme::System);
        assert_eq!(prefs.fonts, TerminalFonts::default());
    }

    #[test]
    fn a_file_that_is_not_preferences_is_kept_aside_before_a_save_replaces_it() {
        let dir = std::env::temp_dir().join(format!("cordis-prefs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("window.json");
        let bak = dir.join("window.json.bak");

        // No file: the defaults, and a save has nothing to keep.
        assert_eq!(Preferences::load_from(&path), Preferences::default());
        let mut prefs = Preferences { close: CloseWindow::Quit, ..Preferences::default() };
        prefs.save_to(&path).unwrap();
        assert!(!bak.exists());
        assert_eq!(Preferences::load_from(&path), prefs);

        // A usable file is replaced in place.
        prefs.always_on_top = true;
        prefs.save_to(&path).unwrap();
        assert!(!bak.exists());

        // A slip of the hand: the load-change-save every writer does.
        let broken = r#"{"close":"quit","historyLines":5000,}"#;
        std::fs::write(&path, broken).unwrap();
        let mut loaded = Preferences::load_from(&path);
        assert_eq!(loaded, Preferences::default());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        loaded.width = Some(900.0);
        loaded.height = Some(400.0);
        loaded.save_to(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), broken);
        assert_eq!(Preferences::load_from(&path), loaded);

        // A second bad file does not replace the first one kept.
        std::fs::write(&path, "[]").unwrap();
        loaded.save_to(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), broken);
        assert_eq!(std::fs::read_to_string(dir.join("window.json.1.bak")).unwrap(), "[]");
        assert_eq!(Preferences::load_from(&path), loaded);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_ordinary_frame_is_kept_apart_and_comes_back_only_on_a_display() {
        let frame = Frame { x: -1500.0, y: 1000.0, width: 1100.0, height: 700.0 };
        let prefs = Preferences {
            frame: Some(frame),
            width: Some(900.0),
            height: Some(300.0),
            ..Preferences::default()
        };
        let again = Preferences::parse(&prefs.to_json());
        assert_eq!(again.frame, Some(frame));
        assert_eq!(again.summoned_size(), Some((900.0, 300.0)));
        let sliver = r#"{"frame":{"x":0,"y":0,"width":900,"height":0}}"#;
        assert_eq!(Preferences::parse(sliver).frame, None);
        assert_eq!(Preferences::parse(r#"{"frame":{"x":0,"width":900,"height":9}}"#).frame, None);

        let main = Frame { x: 0.0, y: 0.0, width: 1728.0, height: 1079.0 };
        let left = Frame { x: -1600.0, y: 924.0, width: 1600.0, height: 876.0 };
        assert!(on_screen(frame, &[main, left]));
        // The left display was unplugged.
        assert!(!on_screen(frame, &[main]));
        assert!(!on_screen(frame, &[]));
        // A corner still showing is enough; a title bar off the top or the
        // bottom is not, and neither is a sliver of width.
        assert!(on_screen(Frame { x: 1600.0, y: -600.0, width: 1100.0, height: 700.0 }, &[main]));
        assert!(!on_screen(Frame { x: 1700.0, y: 100.0, width: 1100.0, height: 700.0 }, &[main]));
        assert!(!on_screen(Frame { x: 100.0, y: 600.0, width: 1100.0, height: 700.0 }, &[main]));
        assert!(!on_screen(Frame { x: 100.0, y: -690.0, width: 1100.0, height: 700.0 }, &[main]));
        assert!(!on_screen(Frame { width: 0.0, ..frame }, &[main, left]));
    }

    #[test]
    fn a_held_quit_is_asked_once_and_a_stalled_full_screen_exit_is_given_up() {
        use std::time::Duration;
        assert_eq!(terminate(true, true, false), Terminate::Now);
        assert_eq!(terminate(true, true, true), Terminate::Now);
        assert_eq!(terminate(false, false, false), Terminate::Now);
        assert_eq!(terminate(false, true, false), Terminate::Ask);
        assert_eq!(terminate(false, true, true), Terminate::Wait);

        assert!(!exit_stalled(true, Duration::from_millis(900)));
        assert!(!exit_stalled(true, Duration::from_millis(2900)));
        assert!(exit_stalled(true, Duration::from_secs(3)));
        assert!(!exit_stalled(false, Duration::from_millis(900)));
        assert!(exit_stalled(false, Duration::from_secs(1)));
    }

    #[test]
    fn the_top_third_hangs_from_the_display_and_a_dragged_size_comes_back() {
        let screen = Frame { x: -1600.0, y: 924.0, width: 1600.0, height: 876.0 };
        let minimum = (760.0, 300.0);
        assert_eq!(
            overlay_frame(screen, None, minimum),
            Frame { x: -1600.0, y: 1500.0, width: 1600.0, height: 300.0 }
        );
        let small = Frame { x: 0.0, y: 0.0, width: 800.0, height: 400.0 };
        assert_eq!(overlay_frame(small, None, (760.0, 520.0)), small);
        assert_eq!(
            overlay_frame(screen, Some((1000.0, 600.0)), minimum),
            Frame { x: -1300.0, y: 1200.0, width: 1000.0, height: 600.0 }
        );
        assert_eq!(
            overlay_frame(small, Some((2000.0, 100.0)), minimum),
            Frame { x: 0.0, y: 100.0, width: 800.0, height: 300.0 }
        );
    }

    #[test]
    fn the_menu_bar_icons_menu_offers_the_window_settings_and_quit() {
        let rows = status_menu(false);
        let actions: Vec<_> = rows.iter().map(|row| row.map(|(action, _)| action)).collect();
        assert_eq!(
            actions,
            [
                Some(StatusAction::ShowMain),
                Some(StatusAction::Settings),
                None,
                Some(StatusAction::Quit)
            ],
            "Settings sits with the window, and Quit apart under the separator"
        );
        assert_eq!(rows[0].map(|(_, title)| title), Some("Show Main Window"));
        assert_eq!(rows[1].map(|(_, title)| title), Some("Settings…"));
        // Summoned, the first row is the way back; the rest does not change.
        let summoned = status_menu(true);
        assert_eq!(summoned[0].map(|(_, title)| title), Some("Return to Main Window"));
        assert_eq!(summoned[1..], rows[1..]);
    }

    #[test]
    fn closing_the_summon_only_dismisses_it() {
        // Summoned, the close button puts the overlay away and nothing else:
        // the window goes back as it was, the app neither hides nor quits.
        for close in [CloseWindow::Hide, CloseWindow::Quit] {
            for full_screen in [false, true] {
                assert_eq!(close_action(true, full_screen, close), CloseAction::Dismiss);
            }
        }
        assert_eq!(close_action(false, false, CloseWindow::Hide), CloseAction::Hide);
    }

    #[test]
    fn the_window_goes_back_under_the_nearest_window_still_in_front_of_it() {
        // Front to back: 7 and 3 were in front of ours (5), 9 behind.
        let before = [7, 3, 5, 9];
        let in_front = in_front_of(&before, 5);
        assert_eq!(in_front, vec![3, 7]);
        assert_eq!(restack_below(&in_front, &[1, 7, 3, 9]), Some(3));
        // 3 closed meanwhile: under the next one out.
        assert_eq!(restack_below(&in_front, &[7, 9]), Some(7));
        // Nothing that was in front is left, or nothing was: it stays in front.
        assert_eq!(restack_below(&in_front, &[9]), None);
        assert_eq!(restack_below(&in_front_of(&[5, 9], 5), &[9]), None);
        // Not on screen at all: nothing to go back under.
        assert!(in_front_of(&[7, 9], 5).is_empty());
    }

    #[test]
    fn only_quit_quits_and_a_dragged_size_needs_both_edges() {
        assert_eq!(CloseWindow::parse("quit"), CloseWindow::Quit);
        assert_eq!(CloseWindow::parse("menuBar"), CloseWindow::Hide);
        assert_eq!(CloseWindow::parse("elsewhere"), CloseWindow::Hide);
        assert_eq!(
            close_action(false, true, CloseWindow::Hide),
            CloseAction::LeaveFullScreenThenHide
        );
        assert_eq!(close_action(false, false, CloseWindow::Quit), CloseAction::Quit);
        assert!(hides_dock(CloseWindow::Hide, false, false));
        assert!(!hides_dock(CloseWindow::Hide, false, true));
        assert!(!hides_dock(CloseWindow::Quit, false, false));
        assert!(wants_menu_bar(false, false, true, true));
        assert!(!wants_menu_bar(true, false, false, true));
        assert_eq!(quit_message(0), None);
        assert_eq!(quit_message(2).as_deref(), Some("2 terminals will stop."));
        assert!(terminate_now(true, true));
        assert!(terminate_now(false, false));
        assert!(!terminate_now(false, true));
        let workspace = Frame { x: 100.0, y: 80.0, width: 1100.0, height: 700.0 };
        assert!(!frame_collapsed(workspace, workspace));
        assert!(frame_collapsed(Frame { height: 100.0, ..workspace }, workspace));
        let dragged = Frame { x: 40.0, y: 40.0, width: 900.0, height: 500.0 };
        assert!(!frame_collapsed(dragged, workspace));

        let text = r#"{"close":"nope","alwaysOnTop":true,"quick":{"enabled":false,"autoHide":false,"width":900,"height":0}}"#;
        let prefs = Preferences::parse(text);
        assert!(!prefs.enabled);
        assert!(!prefs.auto_hide);
        assert!(prefs.always_on_top);
        assert_eq!(prefs.close, CloseWindow::Hide);
        assert_eq!(prefs.summoned_size(), None);
        let again = Preferences::parse(&Preferences::default().to_json());
        assert_eq!(again, Preferences::default());
    }

    #[test]
    fn a_multi_line_paste_is_asked_about_until_turned_off() {
        assert!(Preferences::parse("{}").confirm_paste);
        let off = Preferences { confirm_paste: false, ..Preferences::default() };
        assert!(!Preferences::parse(&off.to_json()).confirm_paste);
        assert!(Preferences::parse(&Preferences::default().to_json()).confirm_paste);
    }

    #[test]
    fn option_as_meta_is_kept_and_starts_automatic() {
        use crate::option_key::OptionKey;
        assert_eq!(Preferences::parse("{}").option_key, OptionKey::Automatic);
        let left = Preferences { option_key: OptionKey::Left, ..Preferences::default() };
        assert!(left.to_json().contains(r#""optionAsMeta":"left""#));
        assert_eq!(Preferences::parse(&left.to_json()).option_key, OptionKey::Left);
    }
}
