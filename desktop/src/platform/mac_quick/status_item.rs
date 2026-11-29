//! The menu-bar icon: its button, its right-click menu and their target.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSEventMask, NSEventModifierFlags, NSEventType, NSImage, NSMenu, NSMenuItem,
    NSSquareStatusItemLength, NSStatusBar,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};
use tether_desktop_core::quick;

use super::{ArmedMenu, Quick, reveal, try_with_mut, with_mut};
use crate::platform::mac::later;
use crate::platform::{Command, push_command};

define_class!(
    // SAFETY: same as `Notes`. The status item's target does not retain it.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "TetherStatusTarget"]
    pub(super) struct StatusTarget;

    unsafe impl NSObjectProtocol for StatusTarget {}

    impl StatusTarget {
        #[unsafe(method(pressed:))]
        fn pressed(&self, _sender: &AnyObject) {
            on_status_pressed();
        }

        #[unsafe(method(menuShow:))]
        fn menu_show(&self, _sender: &AnyObject) {
            reveal();
        }

        #[unsafe(method(menuQuit:))]
        fn menu_quit(&self, _sender: &AnyObject) {
            push_command(Command::Quit);
        }
    }
);

impl StatusTarget {
    pub(super) fn new(marker: MainThreadMarker) -> Retained<Self> {
        // SAFETY: `init` on a fresh NSObject subclass with no ivars.
        unsafe { msg_send![Self::alloc(marker), init] }
    }
}

impl Quick {
    pub(super) fn refresh_status(&mut self) {
        let wants = quick::wants_menu_bar(
            self.prefs.enabled,
            self.prefs.menu_bar,
            self.holds_menu_bar,
            true,
        );
        if !wants {
            if self.status.is_some() {
                later(remove_status_item);
            }
            return;
        }
        let Some(marker) = MainThreadMarker::new() else { return };
        if self.status.is_none() {
            let item =
                NSStatusBar::systemStatusBar().statusItemWithLength(NSSquareStatusItemLength);
            if let Some(button) = item.button(marker) {
                let image = crate::platform::mac_services::menu_bar_icon(marker).or_else(|| {
                    NSImage::imageWithSystemSymbolName_accessibilityDescription(
                        &NSString::from_str("terminal"),
                        Some(&NSString::from_str("Tether")),
                    )
                });
                if let Some(image) = image {
                    image.setTemplate(true);
                    button.setImage(Some(&image));
                }
                let target: &AnyObject = &self.status_target;
                // SAFETY: the target outlives the item, which this value keeps.
                unsafe {
                    button.setTarget(Some(target));
                    button.setAction(Some(sel!(pressed:)));
                    let _ =
                        button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseDown);
                }
            }
            self.status = Some(item);
        }
        let keys = self
            .bindings
            .iter()
            .flatten()
            .map(|binding| binding.label())
            .collect::<Vec<_>>()
            .join(" / ");
        let tip = if keys.is_empty() {
            "Show Main Window".into()
        } else {
            format!("Show Main Window ({keys})")
        };
        if let Some(button) = self.status.as_ref().and_then(|item| item.button(marker)) {
            button.setToolTip(Some(&NSString::from_str(&tip)));
        }
    }

    fn arm_menu(&mut self, marker: MainThreadMarker) -> Option<ArmedMenu> {
        let item = self.status.clone()?;
        let button = item.button(marker)?;
        let menu = self.status_menu(marker);
        item.setMenu(Some(&menu));
        self.showing_menu = true;
        Some(ArmedMenu { button, _menu: menu })
    }

    fn status_menu(&self, marker: MainThreadMarker) -> Retained<NSMenu> {
        let menu = NSMenu::new(marker);
        menu.setAutoenablesItems(false);
        let title = if self.shown() { "Return to Main Window" } else { "Show Main Window" };
        let show = menu_item(title, sel!(menuShow:), marker);
        let quit = menu_item("Quit Tether", sel!(menuQuit:), marker);
        let target: &AnyObject = &self.status_target;
        // SAFETY: the target outlives the menu, which closes before this returns to the run loop's caller.
        unsafe {
            show.setTarget(Some(target));
            quit.setTarget(Some(target));
        }
        menu.addItem(&show);
        menu.addItem(&NSMenuItem::separatorItem(marker));
        menu.addItem(&quit);
        menu
    }
}

fn menu_item(title: &str, action: Sel, marker: MainThreadMarker) -> Retained<NSMenuItem> {
    // SAFETY: the action is one of the status target's methods and takes the item.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(marker),
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(""),
        )
    }
}

fn right_click(marker: MainThreadMarker) -> bool {
    let Some(event) = NSApplication::sharedApplication(marker).currentEvent() else { return false };
    event.r#type() == NSEventType::RightMouseDown
        || event.modifierFlags().contains(NSEventModifierFlags::Control)
}

fn on_status_pressed() {
    let Some(marker) = MainThreadMarker::new() else { return };
    if !right_click(marker) {
        reveal();
        return;
    }
    let mut armed = None;
    with_mut(|quick| armed = quick.arm_menu(marker));
    let Some(armed) = armed else { return };
    // The menu's actions re-enter here. The window state is not borrowed across the click.
    unsafe { armed.button.performClick(None) };
    with_mut(|quick| {
        quick.showing_menu = false;
        if let Some(item) = &quick.status {
            item.setMenu(None);
        }
    });
}

fn remove_status_item() {
    try_with_mut(|quick| {
        let wants = quick::wants_menu_bar(
            quick.prefs.enabled,
            quick.prefs.menu_bar,
            quick.holds_menu_bar,
            true,
        );
        if wants {
            return;
        }
        if let Some(item) = quick.status.take() {
            NSStatusBar::systemStatusBar().removeStatusItem(&item);
        }
    });
}
