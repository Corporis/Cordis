//! A menu at the pointer, as AppKit draws one (the Mac app's tab menu is an
//! `NSMenu`). Blocks while it is open and returns the chosen entry's index.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAboutPanelOptionCredits, NSApplication, NSColor, NSControlStateValueOn, NSEvent,
    NSEventModifierFlags, NSFont, NSFontAttributeName, NSForegroundColorAttributeName, NSMenu,
    NSMenuItem,
};
use objc2_foundation::{NSAttributedString, NSDictionary, NSObject, NSObjectProtocol, NSString};
use tether_desktop_core::tab_menu::Entry;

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
        let text = NSString::from_str(&tether_core::composition().join("\n"));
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

/// Tether ▸ Hide Tether (⌘H), AppKit's `hide:`. A summoned quick terminal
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

thread_local! {
    static CHOSEN: Cell<Option<isize>> = const { Cell::new(None) };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this class
    // implements no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "TetherMenuTarget"]
    struct MenuTarget;

    unsafe impl NSObjectProtocol for MenuTarget {}

    impl MenuTarget {
        #[unsafe(method(choose:))]
        fn choose(&self, sender: &NSMenuItem) {
            CHOSEN.with(|chosen| chosen.set(Some(sender.tag())));
        }
    }
);

impl MenuTarget {
    fn new(marker: MainThreadMarker) -> Retained<Self> {
        // SAFETY: `init` on a fresh NSObject subclass with no ivars.
        unsafe { msg_send![Self::alloc(marker), init] }
    }
}

/// Opens `entries` at the pointer and returns the chosen item's `choice`.
/// Call it outside any GPUI update: the menu runs AppKit's tracking loop,
/// which delivers other events meanwhile.
pub fn menu(entries: &[Entry]) -> Option<usize> {
    let marker = MainThreadMarker::new()?;
    let target = MenuTarget::new(marker);
    let menu = build(entries, &target, marker);
    CHOSEN.with(|chosen| chosen.set(None));
    menu.popUpMenuPositioningItem_atLocation_inView(None, NSEvent::mouseLocation(), None);
    CHOSEN.with(Cell::take).and_then(|tag| usize::try_from(tag).ok())
}

fn build(entries: &[Entry], target: &MenuTarget, marker: MainThreadMarker) -> Retained<NSMenu> {
    let menu = NSMenu::new(marker);
    menu.setAutoenablesItems(false);
    for entry in entries {
        match entry {
            Entry::Separator => menu.addItem(&NSMenuItem::separatorItem(marker)),
            Entry::Submenu { title, entries } => {
                let item = titled(title, None, marker);
                item.setSubmenu(Some(&build(entries, target, marker)));
                menu.addItem(&item);
            }
            Entry::Item { title, enabled, checked, choice } => {
                let item = titled(title, Some(sel!(choose:)), marker);
                let target: &AnyObject = target;
                // SAFETY: the target outlives the menu, which closes before `menu` returns.
                unsafe { item.setTarget(Some(target)) };
                item.setTag(*choice as isize);
                item.setEnabled(*enabled);
                if *checked {
                    item.setState(NSControlStateValueOn);
                }
                menu.addItem(&item);
            }
        }
    }
    menu
}

fn titled(
    title: &str,
    action: Option<objc2::runtime::Sel>,
    marker: MainThreadMarker,
) -> Retained<NSMenuItem> {
    // SAFETY: `choose:` is the target's one action and takes the item.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(marker),
            &NSString::from_str(title),
            action,
            &NSString::from_str(""),
        )
    }
}
