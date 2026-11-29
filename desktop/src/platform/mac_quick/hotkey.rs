//! The shortcut: Carbon's global hotkey, registered for each bound chord.

use std::ffi::c_void;
use std::ptr::NonNull;

use tether_desktop_core::quick;

use super::Quick;
use super::observers::on_main_toggle;
use crate::platform::mac::later;

const SIGNATURE: u32 = 0x5445_5448;
const EVENT_CLASS_KEYBOARD: u32 = 0x6B65_7962;
const EVENT_HOTKEY_PRESSED: u32 = 5;
const PARAM_DIRECT_OBJECT: u32 = 0x2D2D_2D2D;
const TYPE_HOTKEY_ID: u32 = 0x686B_6964;
const EVENT_NOT_HANDLED: i32 = -9874;
const HOTKEY_EXCLUSIVE: u32 = 1;

#[repr(C)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EventHotKeyId {
    signature: u32,
    id: u32,
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32,
        num_types: u32,
        types: *const EventTypeSpec,
        user_data: *mut c_void,
        handler_ref: *mut *mut c_void,
    ) -> i32;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        id: EventHotKeyId,
        target: *mut c_void,
        options: u32,
        hotkey: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(hotkey: *mut c_void) -> i32;
    fn GetEventParameter(
        event: *mut c_void,
        name: u32,
        desired: u32,
        actual_type: *mut u32,
        size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> i32;
}

impl Quick {
    pub(super) fn refresh_hotkey(&mut self) {
        for hotkey in self.hotkeys.drain(..) {
            // SAFETY: the reference came from `RegisterEventHotKey`.
            unsafe { UnregisterEventHotKey(hotkey.as_ptr()) };
        }
        self.refused = [false, false];
        if !self.prefs.enabled {
            return;
        }
        if self.handler.is_none() {
            let spec = EventTypeSpec {
                event_class: EVENT_CLASS_KEYBOARD,
                event_kind: EVENT_HOTKEY_PRESSED,
            };
            let mut handler = std::ptr::null_mut();
            // SAFETY: the handler only reads the event and schedules a turn.
            let status = unsafe {
                InstallEventHandler(
                    GetApplicationEventTarget(),
                    hotkey_event,
                    1,
                    &spec,
                    std::ptr::null_mut(),
                    &mut handler,
                )
            };
            if status != 0 {
                self.refused = [self.bindings[0].is_some(), self.bindings[1].is_some()];
                self.warn(status);
                return;
            }
            self.handler = NonNull::new(handler);
        }
        for (index, binding) in self.bindings.clone().into_iter().enumerate() {
            let Some(binding) = binding else { continue };
            let Some(code) = key_code(&binding) else {
                self.refused[index] = true;
                self.warn(-50);
                continue;
            };
            let modifiers = u32::from(binding.modifiers);
            let carbon = ((modifiers & 1) << 12)
                | ((modifiers & 2) << 10)
                | ((modifiers & 4) << 7)
                | ((modifiers & 8) << 5);
            let mut hotkey = std::ptr::null_mut();
            // SAFETY: Carbon owns the registration until we unregister its reference.
            let status = unsafe {
                RegisterEventHotKey(
                    code,
                    carbon,
                    EventHotKeyId { signature: SIGNATURE, id: index as u32 + 1 },
                    GetApplicationEventTarget(),
                    HOTKEY_EXCLUSIVE,
                    &mut hotkey,
                )
            };
            if status == 0
                && let Some(hotkey) = NonNull::new(hotkey)
            {
                self.hotkeys.push(hotkey);
            } else {
                self.refused[index] = true;
                self.warn(status);
            }
        }
    }

    fn warn(&mut self, status: i32) {
        if self.warned {
            return;
        }
        self.warned = true;
        eprintln!("tether-desktop: quick terminal shortcut unavailable ({status})");
    }
}

pub(in crate::platform) fn key_code(
    binding: &tether_desktop_core::keys::KeyBinding,
) -> Option<u32> {
    let key = match binding.key.as_str() {
        "enter" => "return",
        "plus" => "+",
        key => key,
    };
    let request = serde_json::json!({"action":"carbonKey","key":key,"modifiers":binding.modifiers});
    if let Some(result) = crate::platform::apple_service(&request) {
        return result.ok()?.as_u64().and_then(|code| code.try_into().ok());
    }
    // The bare developer build can still register the standard ANSI grave key.
    (key == "`").then_some(quick::GRAVE_KEY)
}

unsafe extern "C" fn hotkey_event(
    _next: *mut c_void,
    event: *mut c_void,
    _user: *mut c_void,
) -> i32 {
    let mut id = EventHotKeyId { signature: 0, id: 0 };
    // SAFETY: `id` is the buffer `GetEventParameter` writes the hotkey id into.
    let status = unsafe {
        GetEventParameter(
            event,
            PARAM_DIRECT_OBJECT,
            TYPE_HOTKEY_ID,
            std::ptr::null_mut(),
            std::mem::size_of::<EventHotKeyId>(),
            std::ptr::null_mut(),
            (&raw mut id).cast(),
        )
    };
    if status != 0 || id.signature != SIGNATURE {
        return EVENT_NOT_HANDLED;
    }
    later(on_main_toggle);
    0
}
