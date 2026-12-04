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

/// The choice Desktop & Dock writes.
const ACTION_KEY: &str = "AppleActionOnDoubleClick";

/// "Fill" has no public call; zoom is the nearest a window can do by itself.
/// Unset is the system's default, which is zoom.
fn action(setting: Option<&str>) -> Action {
    match setting {
        Some("Minimize") => Action::Minimize,
        Some("None") => Action::Nothing,
        _ => Action::Zoom,
    }
}

fn chosen() -> Action {
    let defaults = NSUserDefaults::standardUserDefaults();
    let setting = defaults.stringForKey(&NSString::from_str(ACTION_KEY)).map(|s| s.to_string());
    action(setting.as_deref())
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
    fn the_choice_is_followed_and_unset_zooms() {
        assert_eq!(action(Some("Minimize")), Action::Minimize);
        assert_eq!(action(Some("None")), Action::Nothing);
        assert_eq!(action(Some("Fill")), Action::Zoom);
        assert_eq!(action(Some("Maximize")), Action::Zoom);
        assert_eq!(action(None), Action::Zoom);
    }
}
