//! Holds the Mac's pointer still and out of sight, so that the mouse only
//! produces movement.

use objc2::MainThreadMarker;
use objc2_app_kit::{NSCursor, NSScreen};
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{
    CGAssociateMouseAndMouseCursorPosition, CGError, CGWarpMouseCursorPosition,
};
use objc2_foundation::NSRect;

/// The pointer is free again when this is dropped. If the app dies instead,
/// macOS frees it.
pub struct Capture(());

impl Capture {
    /// `window`: frame of the window; the pointer is parked in its middle,
    /// so that clicks keep going to it.
    pub fn start(mtm: MainThreadMarker, window: NSRect) -> Self {
        // AppKit counts y up from the bottom of the first screen, Core
        // Graphics down from its top.
        if let Some(first) = NSScreen::screens(mtm).firstObject() {
            let middle = CGPoint::new(
                window.origin.x + window.size.width / 2.0,
                first.frame().size.height - (window.origin.y + window.size.height / 2.0),
            );
            CGWarpMouseCursorPosition(middle);
        }
        let r = CGAssociateMouseAndMouseCursorPosition(false);
        if r != CGError::Success {
            log::warn!("could not hold the pointer: {r:?}");
        }
        NSCursor::hide();
        Self(())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        CGAssociateMouseAndMouseCursorPosition(true);
        NSCursor::unhide();
    }
}
