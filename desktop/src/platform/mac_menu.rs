//! Integration with the macOS application menu, the system character
//! palette, and what the system adds to every app's Edit menu.

use cordis_desktop_core::tab_menu::SystemOffer;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSAboutPanelOptionCredits, NSApplication, NSColor, NSEventModifierFlags, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSMenu, NSMenuItem,
};
use objc2_foundation::{NSAttributedString, NSDictionary, NSString};

pub(crate) fn about() {
    let Some(marker) = MainThreadMarker::new() else { return };
    let font = NSFont::systemFontOfSize(NSFont::smallSystemFontSize());
    let color = NSColor::secondaryLabelColor();
    let values: [&AnyObject; 2] = [&font, &color];
    // SAFETY: The option and attribute keys are immutable AppKit statics,
    // and each value has the type required by its key.
    unsafe {
        let attributes = NSDictionary::from_slices(
            &[NSFontAttributeName, NSForegroundColorAttributeName],
            &values,
        );
        let text = NSString::from_str(&cordis_core::composition().join("\n"));
        let credits = NSAttributedString::new_with_attributes(&text, &attributes);
        let options =
            NSDictionary::from_slices(&[NSAboutPanelOptionCredits], &[&*credits as &AnyObject]);
        NSApplication::sharedApplication(marker).orderFrontStandardAboutPanelWithOptions(&options);
    }
}

/// Edit ▸ Emoji & Symbols, ⌃⌘Space, as AppKit's own item: the system's
/// selector, so the palette types into whatever has the keyboard — a field
/// or the terminal. Added once to each bar GPUI installs; AppKit adds no
/// second one beside an item that already has the selector.
pub(crate) fn add_character_palette() {
    let Some(marker) = MainThreadMarker::new() else { return };
    let Some(edit) = edit_menu(marker) else { return };
    let palette = sel!(orderFrontCharacterPalette:);
    if edit.itemArray().iter().any(|item| item.action() == Some(palette)) {
        return;
    }
    // SAFETY: AppKit's character palette action takes the sender and is
    // answered by the application at the end of the responder chain.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(marker),
            &NSString::from_str("Emoji & Symbols"),
            Some(palette),
            &NSString::from_str(" "),
        )
    };
    item.setKeyEquivalentModifierMask(
        NSEventModifierFlags::Control | NSEventModifierFlags::Command,
    );
    edit.addItem(&NSMenuItem::separatorItem(marker));
    edit.addItem(&item);
}

fn edit_menu(marker: MainThreadMarker) -> Option<Retained<NSMenu>> {
    NSApplication::sharedApplication(marker)
        .mainMenu()?
        .itemWithTitle(&NSString::from_str("Edit"))?
        .submenu()
}

/// What the system put in the Edit menu beside the bar's own items —
/// AutoFill ▸ Contact…, Passwords…, Credit Card…; Start Dictation…; Emoji &
/// Symbols — for the terminal's menu. AppKit's own items, so each does
/// exactly what it does there, to whatever has the keyboard.
///
/// AppKit asks GPUI whether each of the bar's items is available, and GPUI
/// borrows the app to answer: never call this, or `perform_system_offer`,
/// from an event handler or an update. That is a second borrow, and a panic
/// inside AppKit's callback ends the process.
pub(crate) fn system_offers() -> Vec<SystemOffer> {
    let Some(edit) = MainThreadMarker::new().and_then(edit_menu) else { return Vec::new() };
    offers_in(&edit, &[])
}

/// Picks the item `system_offers` found at `path`, as the Edit menu would.
pub(crate) fn perform_system_offer(path: &[usize]) {
    let Some(edit) = MainThreadMarker::new().and_then(edit_menu) else { return };
    let Some((&last, parents)) = path.split_last() else { return };
    let mut menu = edit;
    for &index in parents {
        let Some(submenu) = item_at(&menu, index).and_then(|item| item.submenu()) else { return };
        menu = submenu;
    }
    let Ok(index) = isize::try_from(last) else { return };
    let Some(item) = item_at(&menu, last) else { return };
    match item.action().filter(|action| fills(*action)) {
        Some(action) => super::mac_quick::fill(action),
        None if item.isEnabled() => menu.performActionForItemAtIndex(index),
        None => {}
    }
}

fn item_at(menu: &NSMenu, index: usize) -> Option<Retained<NSMenuItem>> {
    let index = isize::try_from(index).ok().filter(|index| *index < menu.numberOfItems())?;
    menu.itemAtIndex(index)
}

/// A menu whose delegate fills it as it opens (AutoFill's) is filled now,
/// as AppKit would just before showing it.
fn fill(menu: &NSMenu) {
    let Some(delegate) = menu.delegate() else { return };
    let filler = sel!(menuNeedsUpdate:);
    // SAFETY: `respondsToSelector:` takes a selector; `menuNeedsUpdate:` is
    // `NSMenuDelegate`'s, which takes the menu and returns nothing.
    unsafe {
        let responds: bool = objc2::msg_send![&*delegate, respondsToSelector: filler];
        if responds {
            let _: () = objc2::msg_send![&*delegate, menuNeedsUpdate: menu];
        }
    }
}

/// The selectors GPUI gives the bar's own items (`gpui_macos::platform`).
fn is_the_bars_own(action: Sel) -> bool {
    [sel!(handleGPUIMenuItem:), sel!(cut:), sel!(copy:), sel!(paste:), sel!(selectAll:)]
        .contains(&action)
}

/// Whether an item is one of AutoFill's. AppKit offers these only while a
/// menu of its own is open — it notes then where to fill — and Cordis draws
/// its menus itself, so to AppKit none ever is and all three stay grey.
/// Sent to the app, they fill whatever has the keyboard.
fn fills(action: Sel) -> bool {
    action.name().to_bytes().starts_with(b"_handleInsertFrom")
}

fn offers_in(menu: &NSMenu, at: &[usize]) -> Vec<SystemOffer> {
    fill(menu);
    // Validates each item against whatever has the keyboard now.
    menu.update();
    menu.itemArray()
        .iter()
        .enumerate()
        .filter(|(_, item)| !item.isSeparatorItem() && !item.isHidden())
        .filter_map(|(index, item)| {
            let path = [at, &[index]].concat();
            let title = item.title().to_string();
            if let Some(submenu) = item.submenu() {
                let items = offers_in(&submenu, &path);
                return (!items.is_empty()).then(|| SystemOffer {
                    title,
                    enabled: item.isEnabled(),
                    path,
                    items,
                });
            }
            let action = item.action().filter(|action| !is_the_bars_own(*action))?;
            let enabled = item.isEnabled() || fills(action);
            Some(SystemOffer { title, enabled, path, items: Vec::new() })
        })
        .collect()
}

/// Cordis ▸ Hide Cordis (⌘H), AppKit's `hide:`. A summoned quick terminal
/// is put away instead, as its shortcut would: the app hidden under a
/// summon would leave the summon with nothing to come back to.
pub(crate) fn hide_app() {
    if super::mac_quick::is_summoned() {
        super::mac_quick::toggle();
        return;
    }
    let Some(marker) = MainThreadMarker::new() else { return };
    NSApplication::sharedApplication(marker).hide(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_autofill_is_offered_without_a_menu_of_appkits() {
        assert!(fills(sel!(_handleInsertFromPasswordsCommand:)));
        assert!(fills(sel!(_handleInsertFromContactsCommand:)));
        assert!(!fills(sel!(orderFrontCharacterPalette:)));
        assert!(!fills(sel!(startDictation:)));
        assert!(!fills(sel!(paste:)));
    }
}
