//! Integration with the macOS application menu and system character palette.

use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSAboutPanelOptionCredits, NSApplication, NSColor, NSEventModifierFlags, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSMenuItem,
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
    let app = NSApplication::sharedApplication(marker);
    let Some(edit) = app.mainMenu().and_then(|bar| {
        bar.itemWithTitle(&NSString::from_str("Edit")).and_then(|item| item.submenu())
    }) else {
        return;
    };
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
