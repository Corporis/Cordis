//! A double click on the titlebar the app draws does what the person chose
//! in Desktop & Dock (`TitlebarDoubleClick`). The strip is drawn by the
//! app, so AppKit's own handling never sees the click; reading the choice
//! is how it still holds.

use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSString, NSUserDefaults};

use super::mac::{content_view, later};

/// What the double click does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Zoom,
    Minimize,
    Nothing,
}

/// The choice of three, and the older switch from before there was one.
const ACTION_KEY: &str = "AppleActionOnDoubleClick";
const LEGACY_MINIMIZE_KEY: &str = "AppleMiniaturizeOnDoubleClick";

/// "Fill" has no public call; zoom is the nearest a window can do by itself.
/// Unset is the system's default, which is zoom.
fn action(setting: Option<&str>, legacy_minimize: Option<bool>) -> Action {
    match setting {
        Some("Minimize") => Action::Minimize,
        Some("None") => Action::Nothing,
        Some("Maximize" | "Fill") => Action::Zoom,
        _ if legacy_minimize == Some(true) => Action::Minimize,
        _ => Action::Zoom,
    }
}

fn chosen() -> Action {
    let defaults = NSUserDefaults::standardUserDefaults();
    let setting = defaults.stringForKey(&NSString::from_str(ACTION_KEY)).map(|s| s.to_string());
    let legacy_key = NSString::from_str(LEGACY_MINIMIZE_KEY);
    let legacy = defaults.objectForKey(&legacy_key).map(|_| defaults.boolForKey(&legacy_key));
    action(setting.as_deref(), legacy)
}

/// Zooms, minimizes or leaves `window`, as chosen. On the next turn: a
/// frame change inside a GPUI update has nowhere to go.
pub fn titlebar_double_click(window: &gpui::Window) {
    let Some(number) = content_view(window)
        .ok()
        .and_then(|view| view.window())
        .map(|window| window.windowNumber())
    else {
        return;
    };
    let chosen = chosen();
    later(move || {
        let Some(marker) = MainThreadMarker::new() else { return };
        let Some(window) = NSApplication::sharedApplication(marker).windowWithWindowNumber(number)
        else {
            return;
        };
        match chosen {
            Action::Zoom => window.zoom(None),
            Action::Minimize => window.miniaturize(None),
            Action::Nothing => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_wins_and_the_old_switch_answers_when_there_is_none() {
        assert_eq!(action(Some("Minimize"), None), Action::Minimize);
        assert_eq!(action(Some("None"), Some(true)), Action::Nothing);
        assert_eq!(action(Some("Fill"), None), Action::Zoom);
        assert_eq!(action(Some("Maximize"), Some(true)), Action::Zoom);
        assert_eq!(action(None, Some(true)), Action::Minimize);
        assert_eq!(action(None, Some(false)), Action::Zoom);
        assert_eq!(action(None, None), Action::Zoom);
    }
}
