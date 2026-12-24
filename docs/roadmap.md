# Roadmap

What is still open, roughly in the order it would matter day to day. Items leave this file when they ship.

## Stream

- Host cursor shape: the host sends cursor images (`0x11`) but the app shows the local arrow.
- H.265: the host supports it and the app could ask for it; needs the HEVC format description path tested end to end.
- Clipboard both ways (host messages `0x12`, `0x13`, `0x15`).
- Direct Network: connecting by LAN address with the host's token (`POST /api/auth`), for when Tailscale is not available.

## Input

- Game mouse without the Mac's pointer acceleration (macOS has unaccelerated deltas in its events).
- Gamepad rumble: the way back, from `tr-pad` to the app, does not exist yet.
- Gamepad motion and touchpad (DualSense, DualShock).
- `tr-pad`, so gamepads and the game mouse, on Windows and macOS hosts (today it is Linux only, uinput).
- Configurable Cmd mapping (today Mac Cmd always arrives as Super/Meta).
- Mouse wheel: 40 px per line for mice without precise deltas is a guess; tune it against real apps.

## App and distribution

- Signed and notarized build. The ad-hoc signature makes macOS ask for Accessibility again after every new build.
- Front ends for Windows and Linux clients (the core is already portable; each needs a window, a decoder and a keyboard hook).
