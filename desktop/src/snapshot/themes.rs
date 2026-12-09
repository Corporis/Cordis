//! Every surface under each theme, from the one token set: Settings ▸
//! General, a dialog and a context menu drawn after the app's tokens are
//! set as Settings ▸ Appearance would set them, to `theme-<theme>-<scheme>-
//! <settings|alert|menu>.png`. Each reads the tokens the way the app does
//! (`crate::theme::current`), so a surface that kept a palette of its own
//! would stand out here.
use gpui::{AppContext, HeadlessAppContext, px, size};

use cordis_desktop_core::appearance::{Scheme, Theme};
use cordis_desktop_core::quick::TerminalAppearance;
use cordis_desktop_core::settings::{Route, Section};
use cordis_ui::Chrome;
use cordis_ui_gpui::{AppTokens, settings_metrics};

use super::popups::{MARGIN, MENU_MARGIN, Menus, Over, alerts, menus};
use super::{capture, tokens_for};
use crate::choice_menu::sample;
use crate::settings_window::{page, view};

/// What shows through a see-through window: a desktop's mid grey.
const DESKTOP: u32 = 0x6E7682;

/// The themes and schemes drawn.
const LOOKS: [(Theme, Scheme); 5] = [
    (Theme::Classic, Scheme::Dark),
    (Theme::Classic, Scheme::Light),
    (Theme::Soft, Scheme::Dark),
    (Theme::Soft, Scheme::Light),
    (Theme::Frosted, Scheme::Dark),
];

pub(super) fn draw(cx: &mut HeadlessAppContext, out: &std::path::Path) {
    for (theme, scheme) in LOOKS {
        let terminal = TerminalAppearance { theme, scheme, ..TerminalAppearance::default() };
        let tokens = tokens_for(&terminal, false);
        cx.update(|cx| AppTokens::set(tokens, cx));
        let name = format!("theme-{}-{}", theme.stored(), scheme.stored());
        settings(cx, out, &name);
        alert(cx, out, &name);
        menu(cx, out, &name);
    }
}

/// Settings ▸ General over a desktop, as the window opens it.
fn settings(cx: &mut HeadlessAppContext, out: &std::path::Path, name: &str) {
    let general = page(None, None, &Route::default().choosing(Section::General));
    let index = Section::ALL.iter().position(|s| *s == Section::General).unwrap_or(0);
    let bounds = size(px(settings_metrics::WIDTH), px(settings_metrics::HEIGHT));
    let window = cx
        .open_window(bounds, |_, cx| {
            let settings = cx.new(|cx| {
                let mut view = view(cx);
                view.selected = index;
                view.show(general, cx);
                view
            });
            cx.new(|_| Over { view: settings.into(), ground: DESKTOP })
        })
        .expect("window");
    capture(cx, window.into(), &out.join(format!("{name}-settings.png")), |_, _| {});
}

/// A destructive question, over the theme's surface.
fn alert(cx: &mut HeadlessAppContext, out: &std::path::Path, name: &str) {
    let all = alerts();
    let (_, dialog, height) = all.iter().find(|(name, ..)| *name == "close").expect("close");
    let bounds = size(px(Chrome::DIALOG_WIDTH + MARGIN * 2.0), px(*height));
    let window = cx
        .open_window(bounds, |_, cx| {
            let ink = crate::theme::current(cx).chrome;
            let sheet = crate::dialog::sample(dialog, cx);
            cx.new(|_| Over { view: sheet, ground: ink.surface })
        })
        .expect("window");
    capture(cx, window.into(), &out.join(format!("{name}-alert.png")), |_, _| {});
}

/// The cascading context menu, over the theme's surface.
fn menu(cx: &mut HeadlessAppContext, out: &std::path::Path, name: &str) {
    let (_, entries, path) =
        menus().into_iter().find(|(name, ..)| *name == "cascade").expect("cascade");
    let (menu, placed) = cx.update(|cx| sample(entries, &path, cx));
    let right = placed.iter().map(|b| f32::from(b.right())).fold(0.0, f32::max);
    let bottom = placed.iter().map(|b| f32::from(b.bottom())).fold(0.0, f32::max);
    let bounds = size(px(right + MENU_MARGIN * 2.0), px(bottom + MENU_MARGIN * 2.0));
    let window = cx
        .open_window(bounds, |_, cx| {
            let ground = crate::theme::current(cx).chrome.surface;
            cx.new(|_| Menus { menu, placed, ground })
        })
        .expect("window");
    capture(cx, window.into(), &out.join(format!("{name}-menu.png")), |_, _| {});
}
