//! What floats over the window: the dialogs every `Dialog` is drawn as, and
//! a context menu with a submenu open beside it, in the workspace chrome's
//! ink in either appearance — and one dialog over another theme, to show it
//! takes the theme's colours rather than a palette of its own.
use gpui::{
    AnyView, AppContext, Bounds, Entity, HeadlessAppContext, IntoElement, ParentElement, Pixels,
    Render, Styled, Window, div, px, rgb, size,
};

use cordis_desktop_core::appearance::Theme;
use cordis_desktop_core::dialog::{Action, Dialog, Field, FieldKind, Role};
use cordis_desktop_core::quick::TerminalAppearance;
use cordis_desktop_core::tab_menu::Entry;
use cordis_ui::Chrome;

use crate::choice_menu::{Menu, level, sample};

use super::capture;

/// Room around a dialog for its shadow, and the window's own colour under it.
pub(super) const MARGIN: f32 = 40.0;

/// Draws each sample dialog to `alert-<name>-<dark|light>.png`, one over
/// the Soft theme to `alert-delete-soft-<dark|light>.png`, and the sample
/// menus to `menu-<name>-<dark|light>.png`.
pub(super) fn draw(cx: &mut HeadlessAppContext, out: &std::path::Path) {
    alerts_drawn(cx, out);
    for (name, entries, path) in menus() {
        for dark in [true, false] {
            let tokens = super::tokens_for(&super::terminal_appearance(), dark);
            cx.update(|cx| cordis_ui_gpui::AppTokens::set(tokens, cx));
            let (menu, placed) = cx.update(|cx| sample(entries.clone(), &path, cx));
            let right = placed.iter().map(|b| f32::from(b.right())).fold(0.0, f32::max);
            let bottom = placed.iter().map(|b| f32::from(b.bottom())).fold(0.0, f32::max);
            let bounds = size(px(right + MENU_MARGIN * 2.0), px(bottom + MENU_MARGIN * 2.0));
            let ground = tokens.chrome.surface;
            let window = cx
                .open_window(bounds, |_, cx| cx.new(|_| Menus { menu, placed, ground }))
                .expect("window");
            let file = format!("menu-{name}-{}.png", if dark { "dark" } else { "light" });
            capture(cx, window.into(), &out.join(file), |_, _| {});
        }
    }
}

fn alerts_drawn(cx: &mut HeadlessAppContext, out: &std::path::Path) {
    let soft = TerminalAppearance { theme: Theme::Soft, ..TerminalAppearance::default() };
    let themed = |dark| super::tokens_for(&soft, dark);
    let alerts = alerts();
    let over_soft =
        alerts.iter().filter(|(name, ..)| *name == "delete").map(|alert| (alert, "soft-"));
    let drawn = alerts.iter().map(|alert| (alert, "")).chain(over_soft);
    for ((name, dialog, height), theme) in drawn {
        for dark in [true, false] {
            let tokens = if theme.is_empty() {
                super::tokens_for(&super::terminal_appearance(), dark)
            } else {
                themed(dark)
            };
            cx.update(|cx| cordis_ui_gpui::AppTokens::set(tokens, cx));
            let ink = tokens.chrome;
            let bounds = size(px(Chrome::DIALOG_WIDTH + MARGIN * 2.0), px(*height));
            let window = cx
                .open_window(bounds, |_, cx| {
                    let sheet = crate::dialog::sample(dialog, cx);
                    cx.new(|_| Over { view: sheet, ground: ink.surface })
                })
                .expect("window");
            let file = format!("alert-{name}-{theme}{}.png", if dark { "dark" } else { "light" });
            capture(cx, window.into(), &out.join(file), |_, _| {});
        }
    }
}

/// The alerts the app asks, one of each shape: a question, a form, a
/// destructive verb, and three answers.
pub(super) fn alerts() -> Vec<(&'static str, Dialog, f32)> {
    let paste = Dialog::confirm("Paste multiple lines?", None, "Paste", Role::Confirm, Vec::new())
        .with_suppression("Don't Ask Again");
    let code = Dialog::new(
        "Arrhenius",
        Some("Verification code".into()),
        vec![Field::new("Verification code", FieldKind::Code)],
        vec![Action::cancel("Cancel"), Action::confirm("Continue")],
    );
    let close = Dialog::confirm(
        "Close vim?",
        Some("vim may stop.".into()),
        "Close",
        Role::Destructive,
        vec![],
    );
    // A plugin's question, as the Files browser asks it: a title and a verb.
    let delete = Dialog::confirm(
        "Delete “MolCrafts-AB-brochure-booklet-A4.pdf”?",
        None,
        "Delete",
        Role::Destructive,
        vec![],
    );
    let three = Dialog::new(
        "Save changes to notes.md?",
        Some("The far side changed it since it was opened.".into()),
        Vec::new(),
        vec![
            Action::cancel("Cancel"),
            Action {
                title: "Discard My Changes".into(),
                role: Role::Destructive,
                shortcuts: vec![],
            },
            Action::confirm("Replace"),
        ],
    );
    vec![
        ("paste", paste, 96.0 + MARGIN * 2.0),
        ("code", code, 130.0 + MARGIN * 2.0),
        ("close", close, 110.0 + MARGIN * 2.0),
        ("delete", delete, 110.0 + MARGIN * 2.0),
        ("three", three, 190.0 + MARGIN * 2.0),
    ]
}

/// `view` over the window's own colour.
pub(super) struct Over {
    pub(super) view: AnyView,
    pub(super) ground: u32,
}

impl Render for Over {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().size_full().bg(rgb(self.ground)).child(self.view.clone())
    }
}

/// Room around a menu for its shadow.
pub(super) const MENU_MARGIN: f32 = 24.0;

/// The menus: the terminal's own, `Paste` under the pointer, as macOS
/// draws the same items; and one with a shortcut, a checked row and a
/// submenu open beside it.
pub(super) fn menus() -> Vec<(&'static str, Vec<Entry>, Vec<usize>)> {
    let item = |title: &str, choice| Entry::Item {
        title: title.into(),
        enabled: true,
        checked: false,
        choice,
    };
    let terminal = vec![
        item("Copy\t⌘C", 0),
        item("Paste", 1),
        Entry::Separator,
        item("Split Right", 2),
        item("Split Down", 3),
        Entry::Separator,
        item("Close", 4),
    ];
    let tab = vec![
        item("Copy\t⌘C", 0),
        item("Paste\t⌘V", 1),
        Entry::Separator,
        Entry::Item { title: "Wrap Lines".into(), enabled: true, checked: true, choice: 2 },
        Entry::Item { title: "Read Only".into(), enabled: false, checked: false, choice: 3 },
        Entry::Submenu {
            title: "Move Tab To".into(),
            entries: vec![item("New Window", 5), item("build", 6), item("staging", 7)],
        },
        Entry::Separator,
        item("Close\t⌘W", 4),
    ];
    vec![("terminal", terminal, vec![1]), ("cascade", tab, vec![5, 0])]
}

/// Each open level of `menu` where it is placed, over the window's colour.
pub(super) struct Menus {
    pub(super) menu: Entity<Menu>,
    pub(super) placed: Vec<Bounds<Pixels>>,
    /// The window's own colour under the menu.
    pub(super) ground: u32,
}

impl Render for Menus {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let levels = self.placed.iter().enumerate().map(|(depth, bounds)| {
            div()
                .absolute()
                .left(bounds.origin.x + px(MENU_MARGIN))
                .top(bounds.origin.y + px(MENU_MARGIN))
                .w(bounds.size.width)
                .h(bounds.size.height)
                .children(level(&self.menu, depth, cx))
        });
        let levels: Vec<_> = levels.collect();
        div().size_full().relative().bg(rgb(self.ground)).children(levels)
    }
}
