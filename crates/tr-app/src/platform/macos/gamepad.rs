//! Controllers through GameController.framework, read into [`PadState`]s.
//! Any controller with the extended profile works (Xbox, DualShock,
//! DualSense, Switch Pro, MFi); buttons are taken by position, Xbox names.

use objc2_game_controller::{
    GCController, GCControllerButtonInput, GCControllerDirectionPad, GCSystemGestureState,
};
use tr_core::pad::{MAX_PADS, PadState, axis, buttons as b, trigger};

use crate::pads::States;

fn pressed(btn: Option<&GCControllerButtonInput>) -> bool {
    btn.is_some_and(|x| unsafe { x.isPressed() })
}

fn stick(d: &GCControllerDirectionPad) -> (i16, i16) {
    let (x, y) = unsafe { (d.xAxis().value(), d.yAxis().value()) };
    // GameController's y grows upwards; the wire's grows downwards.
    (axis(x), axis(-y))
}

/// Current state of up to four controllers, in the system's order.
pub fn read() -> States {
    let mut out: States = [None; MAX_PADS as usize];
    let controllers = unsafe { GCController::controllers() };
    let pads = controllers
        .iter()
        .filter_map(|c| unsafe { c.extendedGamepad() });
    for (slot, g) in out.iter_mut().zip(pads) {
        unsafe {
            let dpad = g.dpad();
            let mut bits = 0;
            for (on, bit) in [
                (pressed(Some(&g.buttonA())), b::A),
                (pressed(Some(&g.buttonB())), b::B),
                (pressed(Some(&g.buttonX())), b::X),
                (pressed(Some(&g.buttonY())), b::Y),
                (pressed(Some(&g.leftShoulder())), b::LB),
                (pressed(Some(&g.rightShoulder())), b::RB),
                (pressed(g.buttonOptions().as_deref()), b::BACK),
                (pressed(Some(&g.buttonMenu())), b::START),
                (pressed(g.buttonHome().as_deref()), b::GUIDE),
                (pressed(g.leftThumbstickButton().as_deref()), b::LS),
                (pressed(g.rightThumbstickButton().as_deref()), b::RS),
                (pressed(Some(&dpad.up())), b::UP),
                (pressed(Some(&dpad.down())), b::DOWN),
                (pressed(Some(&dpad.left())), b::LEFT),
                (pressed(Some(&dpad.right())), b::RIGHT),
            ] {
                if on {
                    bits |= bit;
                }
            }
            let (lx, ly) = stick(&g.leftThumbstick());
            let (rx, ry) = stick(&g.rightThumbstick());
            *slot = Some(PadState {
                buttons: bits,
                lx,
                ly,
                rx,
                ry,
                lt: trigger(g.leftTrigger().value()),
                rt: trigger(g.rightTrigger().value()),
            });
        }
    }
    out
}

/// Stop macOS from acting on the Home, Menu and Options buttons (Launchpad,
/// Game Overlay) so they reach the host, or give them back.
pub fn set_system_gestures(enabled: bool) {
    let state = if enabled {
        GCSystemGestureState::Enabled
    } else {
        GCSystemGestureState::Disabled
    };
    let controllers = unsafe { GCController::controllers() };
    for g in controllers
        .iter()
        .filter_map(|c| unsafe { c.extendedGamepad() })
    {
        unsafe {
            if let Some(h) = g.buttonHome() {
                h.setPreferredSystemGestureState(state);
            }
            if let Some(o) = g.buttonOptions() {
                o.setPreferredSystemGestureState(state);
            }
            g.buttonMenu().setPreferredSystemGestureState(state);
        }
    }
}
