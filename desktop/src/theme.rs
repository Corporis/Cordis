//! The app's style: Settings ▸ Appearance, the person's `style.json` and
//! what this system says, resolved once (`cordis_desktop_core::tokens`)
//! and kept in one global, [`cordis_ui_gpui::AppTokens`]. The workspace
//! sets it whenever any of them changes; every window — Settings, a
//! dialog, a menu, a plugin's panel, the palette — reads it as it draws and
//! observes it, so a theme chosen in Settings or a saved `style.json`
//! repaints everything at once.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use cordis_desktop_core::dialog::Dialog;
use cordis_desktop_core::quick::{Preferences, TerminalAppearance};
use cordis_desktop_core::tokens::{self, System};
use cordis_desktop_core::user_style::{self, UserStyle};
use cordis_ui_gpui::{Ink, SettingsInk, Tokens};
use gpui::{App, Global};

use crate::platform;

/// What this system says, its windows drawn dark or not.
fn system(window_dark: bool) -> System {
    System {
        platform: cordis_ui::PlatformStyle::NATIVE,
        dark: window_dark,
        contrast: platform::contrast_ink(),
        opaque: platform::opaque_required(),
        glass: platform::GLASS,
    }
}

/// The tokens `terminal` draws with on this system, under the person's
/// style file as last read.
pub(crate) fn resolve(terminal: &TerminalAppearance, window_dark: bool, cx: &App) -> Tokens {
    let user = cx.try_global::<UserStyleFile>().and_then(|file| file.style.as_ref());
    resolve_with(terminal, window_dark, user)
}

/// The tokens `terminal` draws with on this system, under `user`'s file.
pub(crate) fn resolve_with(
    terminal: &TerminalAppearance,
    window_dark: bool,
    user: Option<&UserStyle>,
) -> Tokens {
    tokens::resolve(terminal, &system(window_dark), user)
}

/// The app's tokens now: what the workspace last set; before it has,
/// Settings' appearance as saved, on the system's light or dark.
pub(crate) fn current(cx: &App) -> Tokens {
    cordis_ui_gpui::app_tokens(cx).unwrap_or_else(|| {
        let appearance = crate::pane::system_window_appearance(cx.window_appearance());
        resolve(&Preferences::load().terminal, cordis_ui_gpui::is_dark(appearance), cx)
    })
}

/// `tokens` as a phone draws them: its chrome and Settings are the
/// system's, as every iPhone app's are; the terminal keeps its theme. A
/// contrast theme still wins. Off a phone, `tokens` as they are.
pub(crate) fn on_phone(tokens: Tokens) -> Tokens {
    let Some((chrome, _)) = platform::phone_ink(tokens.dark, false) else { return tokens };
    if tokens.chrome.contrast.is_some() {
        return tokens;
    }
    let settings = platform::phone_ink(tokens.dark, platform::SETTINGS_SHEET).map_or(
        tokens.settings,
        |(chrome, colors)| SettingsInk {
            chrome,
            window: chrome.surface,
            window_alpha: 1.0,
            group: colors.cell,
            group_alpha: 1.0,
            selection: colors.pressed,
            selection_alpha: 1.0,
            control: colors.fill.0,
            control_alpha: colors.fill.1,
            sidebar_alpha: 1.0,
        },
    );
    Tokens { chrome: Ink { radius: tokens.chrome.radius, ..chrome }, settings, ..tokens }
}

/// The person's `style.json`, as last read. A save that cannot be read
/// keeps the style before it.
#[derive(Default)]
pub(crate) struct UserStyleFile {
    style: Option<UserStyle>,
    /// The file as it stood when read: none when it was not there.
    seen: Option<Stamp>,
}

impl Global for UserStyleFile {}

/// When a file was last written, and how long it is.
type Stamp = (SystemTime, u64);

fn stamp(path: &Path) -> Option<Stamp> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

/// Reads `style.json` again when it changed since it was last read, and
/// sets what applies — which tells every workspace to resolve again. What
/// could not be applied comes back to be said once, as a notice.
pub(crate) fn reload_user_style(cx: &mut App) -> Option<Dialog> {
    let path = user_style::path()?;
    let now = stamp(&path);
    let previous = cx.try_global::<UserStyleFile>();
    if previous.is_some_and(|file| file.seen == now) {
        return None;
    }
    let kept = previous.and_then(|file| file.style.clone());
    let (style, problem) = match now {
        None => (None, None),
        Some(_) => {
            let (read, problem) = read_user_style(&path);
            (read.or(kept), problem)
        }
    };
    cx.set_global(UserStyleFile { style, seen: now });
    problem
}

/// What `path` says, and what of it could not be applied. A file that is
/// not JSON applies nothing.
fn read_user_style(path: &Path) -> (Option<UserStyle>, Option<Dialog>) {
    let name = user_style::FILE_NAME;
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("cordis-desktop: {}: {error}", path.display());
            return (
                None,
                Some(Dialog::notice(format!("Could Not Read {name}"), error.to_string())),
            );
        }
    };
    match user_style::parse(&text) {
        Err(error) => {
            eprintln!("cordis-desktop: {}: {error}", path.display());
            (None, Some(Dialog::notice(format!("Could Not Apply {name}"), error.to_string())))
        }
        Ok((style, issues)) if issues.is_empty() => (Some(style), None),
        Ok((style, issues)) => {
            let lines: Vec<String> = issues.iter().map(ToString::to_string).collect();
            for line in &lines {
                eprintln!("cordis-desktop: {}: {line}", path.display());
            }
            let notice = Dialog::notice(format!("Some of {name} Not Applied"), "")
                .with_detail(lines.join("\n"));
            (Some(style), Some(notice))
        }
    }
}

/// `style.json`, made from the theme Settings chose when it is not there
/// yet: every key, as the theme draws light and dark.
pub(crate) fn user_style_file() -> std::io::Result<PathBuf> {
    let path = user_style::path().ok_or_else(|| std::io::Error::other("no support folder"))?;
    if !path.exists() {
        let terminal = Preferences::load().terminal;
        let face = |dark| {
            let scheme = if dark {
                cordis_desktop_core::appearance::Scheme::Dark
            } else {
                cordis_desktop_core::appearance::Scheme::Light
            };
            let look = TerminalAppearance { scheme, ..terminal };
            tokens::style(&look, &system(dark), None)
        };
        let text = user_style::template(&face(false), &face(true));
        cordis_desktop_core::storage::write_atomically(&path, text.as_bytes())?;
    }
    Ok(path)
}

/// Sets the app's style to `ink` over `glass`, as the workspace does when
/// the theme changes: what a test of a window's repaint flips.
#[cfg(all(test, feature = "snapshot"))]
pub(crate) fn set_style(ink: Ink, glass: Option<f32>, cx: &mut App) {
    cordis_ui_gpui::AppTokens::set(Tokens { chrome: ink, glass, ..Tokens::plain(true) }, cx);
}
