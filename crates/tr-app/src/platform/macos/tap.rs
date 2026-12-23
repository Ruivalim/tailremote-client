//! System wide keyboard capture with a `CGEventTap`.
//!
//! Shortcuts like Cmd+Tab, Cmd+Space or Ctrl+Arrow are taken by the system
//! before any app sees them. A tap at the session level runs before that, so
//! while our window is focused it can swallow the event and forward it to
//! the host instead. Needs the Accessibility permission.

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2_application_services::{
    AXIsProcessTrusted, AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt,
};
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, CFString,
    kCFBooleanTrue, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType,
};

/// What a key event from the tap is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Down,
    Up,
    /// A modifier changed; look at the flags to know which way.
    Flags,
}

/// Called for every key event while the tap is installed. Returns true to
/// swallow the event (it went to the host), false to let it through.
pub type Handler = fn(vk: u16, kind: KeyKind, flags: u64, repeat: bool) -> bool;

thread_local! {
    /// The live tap's port, so the callback can re-enable it after the
    /// system disables it for being slow.
    static PORT: RefCell<Option<CFRetained<CFMachPort>>> = const { RefCell::new(None) };
}

/// True when the app may install an active keyboard tap.
pub fn trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Ask macOS to show its Accessibility prompt (it adds the app to the list
/// in System Settings, unchecked). Returns the current trust state.
pub fn request_trust() -> bool {
    let Some(yes) = (unsafe { kCFBooleanTrue }) else {
        return false;
    };
    let key: &CFString = unsafe { kAXTrustedCheckOptionPrompt };
    let opts = CFDictionary::<CFString, CFBoolean>::from_slices(&[key], &[yes]);
    unsafe { AXIsProcessTrustedWithOptions(Some(opts.as_opaque())) }
}

pub struct Tap {
    port: CFRetained<CFMachPort>,
    source: CFRetained<CFRunLoopSource>,
}

unsafe extern "C-unwind" fn callback(
    _proxy: CGEventTapProxy,
    ty: CGEventType,
    event: NonNull<CGEvent>,
    user: *mut c_void,
) -> *mut CGEvent {
    if ty == CGEventType::TapDisabledByTimeout || ty == CGEventType::TapDisabledByUserInput {
        log::warn!("keyboard tap was disabled by the system, enabling it again");
        PORT.with(|p| {
            if let Some(p) = p.borrow().as_ref() {
                CGEvent::tap_enable(p, true);
            }
        });
        return event.as_ptr();
    }
    let kind = match ty {
        CGEventType::KeyDown => KeyKind::Down,
        CGEventType::KeyUp => KeyKind::Up,
        CGEventType::FlagsChanged => KeyKind::Flags,
        _ => return event.as_ptr(),
    };
    let ev = unsafe { event.as_ref() };
    let vk = CGEvent::integer_value_field(Some(ev), CGEventField::KeyboardEventKeycode) as u16;
    let repeat = CGEvent::integer_value_field(Some(ev), CGEventField::KeyboardEventAutorepeat) != 0;
    let flags = CGEvent::flags(Some(ev)).0;
    // SAFETY: `user` is the `Handler` fn pointer passed to `install`.
    let handler: Handler = unsafe { std::mem::transmute::<*mut c_void, Handler>(user) };
    if handler(vk, kind, flags, repeat) {
        ptr::null_mut()
    } else {
        event.as_ptr()
    }
}

impl Tap {
    /// Install on the main run loop. `None` without permission.
    pub fn install(handler: Handler) -> Option<Self> {
        let mask = (1u64 << CGEventType::KeyDown.0)
            | (1u64 << CGEventType::KeyUp.0)
            | (1u64 << CGEventType::FlagsChanged.0);
        let port = unsafe {
            CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                mask,
                Some(callback),
                handler as *mut c_void,
            )
        }?;
        let source = CFMachPort::new_run_loop_source(None, Some(&port), 0)?;
        let rl = CFRunLoop::main()?;
        rl.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
        CGEvent::tap_enable(&port, true);
        PORT.with(|p| *p.borrow_mut() = Some(port.clone()));
        log::info!("keyboard capture on");
        Some(Self { port, source })
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        CGEvent::tap_enable(&self.port, false);
        if let Some(rl) = CFRunLoop::main() {
            rl.remove_source(Some(&self.source), unsafe { kCFRunLoopCommonModes });
        }
        self.port.invalidate();
        PORT.with(|p| *p.borrow_mut() = None);
        log::info!("keyboard capture off");
    }
}
