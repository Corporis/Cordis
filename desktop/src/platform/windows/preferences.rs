//! Workspace widths and the system's colors and transparency preferences.

use std::cell::Cell;

use cordis_ui::Side;
use cordis_ui_gpui::{Contrast, Ink};
use windows::Foundation::TypedEventHandler;
use windows::UI::ViewManagement::{UIColorType, UISettings};
use windows::Win32::System::WinRT::RoActivateInstance;
use windows::core::{HSTRING, Interface, RuntimeName};
use windows_registry::CURRENT_USER;
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_WINDOW,
    COLOR_WINDOWTEXT, GetSysColor,
};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};

pub(super) const WORKSPACE: &str = r"Software\Cordis\Workspace";

thread_local! {
    // Keep the frame, terminal and sidebar on the same settings while they paint.
    static APPEARANCE: Cell<Option<Appearance>> = const { Cell::new(None) };
}

pub(super) struct AppearanceWatch {
    settings: UISettings,
    transparency: Option<i64>,
    colors: Option<i64>,
}

impl AppearanceWatch {
    pub(super) fn start(on_changed: impl Fn() + Send + 'static) -> Option<Self> {
        let settings = ui_settings().ok()?;
        let handler = TypedEventHandler::new(move |_, _| {
            on_changed();
            Ok(())
        });
        let transparency = settings.AdvancedEffectsEnabledChanged(&handler).ok();
        let colors = settings.ColorValuesChanged(&handler).ok();
        (transparency.is_some() || colors.is_some()).then_some(Self {
            settings,
            transparency,
            colors,
        })
    }
}

fn ui_settings() -> windows::core::Result<UISettings> {
    // SAFETY: the HSTRING is live for activation. Use the caller's apartment so
    // a factory from an earlier COM lifetime cannot be reused.
    unsafe { RoActivateInstance(&HSTRING::from(UISettings::NAME))?.cast() }
}

impl Drop for AppearanceWatch {
    fn drop(&mut self) {
        if let Some(token) = self.transparency {
            let _ = self.settings.RemoveAdvancedEffectsEnabledChanged(token);
        }
        if let Some(token) = self.colors {
            let _ = self.settings.RemoveColorValuesChanged(token);
        }
    }
}

fn key(side: Side) -> &'static str {
    match side {
        Side::Leading => "TabSidebarWidth",
        Side::Trailing => "InspectorWidth",
    }
}

pub fn column_width(side: Side) -> Option<f32> {
    let bits = CURRENT_USER.open(WORKSPACE).ok()?.get_u32(key(side)).ok()?;
    let width = f32::from_bits(bits);
    width.is_finite().then_some(width)
}

pub fn keep_column_width(side: Side, width: f32) {
    if width.is_finite()
        && let Err(error) = CURRENT_USER
            .create(WORKSPACE)
            .and_then(|store| store.set_u32(key(side), width.to_bits()))
    {
        eprintln!("Could not remember the Windows column width: {error}");
    }
}

pub fn opaque_required() -> bool {
    appearance().opaque
}

fn high_contrast() -> bool {
    let mut contrast =
        HIGHCONTRASTW { cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    // SAFETY: SPI_GETHIGHCONTRAST takes a valid HIGHCONTRASTW output buffer.
    let enabled = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            (&mut contrast as *mut HIGHCONTRASTW).cast(),
            0,
        ) != 0
    };
    enabled && contrast.dwFlags & HCF_HIGHCONTRASTON != 0
}

pub(super) fn dark_controls(preferred: Option<bool>) -> bool {
    !high_contrast()
        && preferred.unwrap_or_else(|| ui_settings().ok().and_then(read_dark).unwrap_or_default())
}

fn read_dark(settings: UISettings) -> Option<bool> {
    let color = settings.GetColorValue(UIColorType::Foreground).ok()?;
    // In the system palette, a light foreground indicates dark mode.
    Some((5 * u32::from(color.G) + 2 * u32::from(color.R) + u32::from(color.B)) > 8 * 128)
}

fn transparency_enabled_in_registry() -> bool {
    CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_u32("EnableTransparency"))
        .map_or(true, |enabled| enabled != 0)
}

pub(crate) fn contrast_ink() -> Option<Ink> {
    appearance().ink
}

pub(crate) fn system_dark() -> Option<bool> {
    appearance().dark
}

fn system_contrast_ink() -> Option<Ink> {
    high_contrast().then(|| {
        // SAFETY: each index is a documented system colour; the query only reads it.
        let color = |index| colorref(unsafe { GetSysColor(index) });
        window_ink(
            color(COLOR_WINDOW),
            color(COLOR_WINDOWTEXT),
            color(COLOR_HOTLIGHT),
            Contrast {
                selection: color(COLOR_HIGHLIGHT),
                selected_text: color(COLOR_HIGHLIGHTTEXT),
                disabled: color(COLOR_GRAYTEXT),
            },
        )
    })
}

#[derive(Clone, Copy, PartialEq)]
struct Appearance {
    opaque: bool,
    ink: Option<Ink>,
    dark: Option<bool>,
}

fn read_appearance() -> Appearance {
    let ink = system_contrast_ink();
    let settings = ui_settings().ok();
    let transparency = settings
        .as_ref()
        .and_then(|settings| settings.AdvancedEffectsEnabled().ok())
        .unwrap_or_else(transparency_enabled_in_registry);
    Appearance { opaque: ink.is_some() || !transparency, ink, dark: settings.and_then(read_dark) }
}

fn appearance() -> Appearance {
    if let Some(appearance) = APPEARANCE.with(Cell::get) {
        return appearance;
    }
    let appearance = read_appearance();
    APPEARANCE.set(Some(appearance));
    appearance
}

pub(crate) fn refresh_appearance() -> bool {
    let appearance = read_appearance();
    let changed = APPEARANCE.replace(Some(appearance)) != Some(appearance);
    if changed {
        super::preview::refresh_quick_look_appearance();
    }
    changed
}

fn colorref(rgb: u32) -> u32 {
    ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF)
}

fn window_ink(surface: u32, text: u32, accent: u32, contrast: Contrast) -> Ink {
    Ink {
        text,
        subtle: text,
        separator: text,
        accent,
        surface,
        presence: accent,
        warning: text,
        danger: text,
        text_alpha: 1.0,
        subtle_alpha: 1.0,
        separator_alpha: 1.0,
        radius: cordis_ui::Radii::DEFAULT,
        contrast: Some(contrast),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_exposes_appearance_preferences_and_change_notifications() {
        use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};

        // SAFETY: this test initializes OLE on its own thread and releases the subscription first.
        unsafe { OleInitialize(None).unwrap() };
        let watch = AppearanceWatch::start(|| {}).expect("subscribe to Windows appearance changes");
        let subscribed = (watch.transparency.is_some(), watch.colors.is_some());
        let enabled = watch.settings.AdvancedEffectsEnabled();
        refresh_appearance();
        let opaque = opaque_required();
        let dark = system_dark();
        drop(watch);
        unsafe { OleUninitialize() };
        assert_eq!(subscribed, (true, true));
        assert_eq!(opaque, high_contrast() || !enabled.expect("read Windows transparency"));
        assert!(dark.is_some(), "read the Windows app color mode");
    }

    #[test]
    fn glass_and_the_settings_sidebar_share_the_windows_appearance() {
        use cordis_desktop_core::{appearance::Theme, quick::TerminalAppearance};
        use gpui::{WindowAppearance, WindowBackgroundAppearance};

        let terminal =
            TerminalAppearance { theme: Theme::Frosted, opacity: 65, ..Default::default() };
        let ink = Ink { surface: 0x142536, text: 0xfffce1, ..Ink::for_dark(true) };
        let glass = Appearance { opaque: false, ink: None, dark: Some(true) };
        let light_glass = Appearance { dark: Some(false), ..glass };
        let solid = Appearance { opaque: true, ..light_glass };
        let contrast = Appearance { ink: Some(ink), ..solid };
        for appearance in [glass, light_glass, solid, contrast, glass] {
            let old = APPEARANCE.replace(Some(appearance));
            let opacity = crate::pane::glass(terminal);
            let background = crate::pane::window_background(terminal);
            let fallback = if appearance.dark == Some(true) {
                WindowAppearance::Light
            } else {
                WindowAppearance::Dark
            };
            let mode = crate::pane::system_window_appearance(fallback);
            let dark = cordis_ui_gpui::is_dark(mode);
            let tokens = crate::theme::resolve_with(&terminal, dark, None);
            let settings = tokens.settings;
            let terminal_fill = crate::pane::backdrop(&tokens);
            APPEARANCE.set(old);

            assert_eq!(Some(dark), appearance.dark);
            if appearance.opaque {
                assert_eq!(background, WindowBackgroundAppearance::Opaque);
                assert_eq!(opacity, None);
                assert_eq!(settings.sidebar_alpha, 1.0);
                assert_eq!(terminal_fill.1, 1.0);
            } else {
                assert_eq!(background, WindowBackgroundAppearance::Blurred);
                assert_eq!(opacity, Some(0.65));
                assert!(settings.sidebar_alpha < 1.0);
                assert_eq!(terminal_fill.1, 0.65);
            }
            if appearance.ink.is_some() {
                assert_eq!((settings.window, terminal_fill.0), (ink.surface, ink.surface));
            } else {
                let expected = cordis_desktop_core::appearance::colors(Theme::Frosted, dark);
                assert_eq!(terminal_fill.0, expected.background);
            }
        }
    }

    #[test]
    fn windows_contrast_colours_preserve_the_channel_order_and_native_pairs() {
        assert_eq!(colorref(0x563412), 0x123456);
        let contrast =
            Contrast { selection: 0x006810, selected_text: 0xFFFFFF, disabled: 0x898989 };
        let ink = window_ink(0xFFFFE0, 0x231204, 0x0000A0, contrast);
        assert_eq!((ink.surface, ink.text, ink.accent), (0xFFFFE0, 0x231204, 0x0000A0));
        assert_eq!(ink.contrast, Some(contrast));
        assert_eq!((ink.text_alpha, ink.subtle_alpha, ink.separator_alpha), (1.0, 1.0, 1.0));
    }
}
