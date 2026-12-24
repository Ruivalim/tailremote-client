<p align="center">
  <img src="assets/icon-256.png" width="128" height="128" alt="TailRemote client icon">
</p>

<h1 align="center">tailremote-client</h1>

<p align="center">
  A small native client for <a href="https://github.com/LewisOrton/tailremote">TailRemote</a> hosts, in the spirit of Moonlight.
</p>

<p align="center">
  <a href="https://github.com/Ruivalim/tailremote-client/actions/workflows/ci.yml"><img src="https://github.com/Ruivalim/tailremote-client/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/platform-macOS%2014%2B-lightgrey.svg" alt="macOS 14+">
</p>

TailRemote's own viewer runs in the browser, which is great for "open a link and go" but can't grab system shortcuts or decode as efficiently as a native app. This project talks to the same host, over the same protocol, from a native app: a connection screen that finds hosts on your tailnet, a window with the remote desktop, and full keyboard capture (Cmd+Tab, Cmd+Space and friends go to the remote machine, not to your Mac).

This is an independent project, not affiliated with TailRemote.

<p align="center">
  <img src="docs/images/session.png" alt="A Linux desktop running fastfetch, shown in the TailRemote client window on a Mac">
</p>

| Connection screen | Session toolbar |
| --- | --- |
| <img src="docs/images/connect.png" alt="Connection screen listing the two monitors of a host found on the tailnet"> | <img src="docs/images/lock-screen.png" alt="Remote lock screen with the toolbar on top: pin, displays, Maxxing and Sound"> |

## Features

- Finds TailRemote hosts on your tailnet by itself, remembers the last one.
- Hardware decode: the H.264 stream goes straight from the network into `AVSampleBufferDisplayLayer`, which decodes with VideoToolbox. No pixel copies in the app.
- The host's audio: Opus decoded with AudioToolbox and played on the Mac's default output, with a small jitter buffer (60 ms to start, never more than 200 ms behind).
- Mouse and keyboard as the host expects them: pointer mapped to the picture (letterboxed), keys as DOM codes, Cmd arriving as Super/Meta.
- Full keyboard capture while the window is focused: Cmd+Tab, Cmd+Space, Mission Control, Ctrl+Arrow go to the host.
- Gamepads: controllers paired with the Mac show up on a Linux host as Xbox 360 pads, through a small companion daemon (TailRemote itself has no gamepad support). See [Gamepads](#gamepads).
- Game mouse: relative movement for games that turn a camera with the mouse, on Linux hosts through the same daemon. See [Game mouse](#game-mouse).
- A toolbar over the picture, like the web viewer's: pin, switch the host's display without reconnecting, Maxxing or Data Saver, sound, game mouse, and a meter with frames per second and ping. It hides after a moment; click the small handle at the top to bring it back.
- An escape hatch, Ctrl+Option+Shift+Q by default: releases every held key on the host, gives the keyboard back and returns to the connection screen.
- Small: plain Rust plus Apple's frameworks through [objc2](https://github.com/madsmtm/objc2), WebRTC through [str0m](https://github.com/algesten/str0m). No Electron, no GUI toolkit.

Status: early, but in daily use on macOS. Tested from a MacBook (macOS 26, arm64) against a Linux host running TailRemote 2.4.0. The core is plain Rust, so other platforms only need their own window, decoder and keyboard hook.

## Install

Requirements: macOS 14 or later, Tailscale running on this Mac, and a TailRemote host on the same tailnet. The host refuses connections from its own machine, so the client has to run on another device.

### Download

Get the zip from the [latest release](https://github.com/Ruivalim/tailremote-client/releases/latest) (Apple Silicon), unzip it and move `TailRemote.app` to `/Applications`. The app is not notarized, so macOS blocks it until you clear the quarantine flag:

```sh
xattr -dr com.apple.quarantine /Applications/TailRemote.app
```

Or try to open it once, then use System Settings > Privacy & Security > Open Anyway.

### Build from source

Needs Rust (stable).

```sh
git clone https://github.com/Ruivalim/tailremote-client
cd tailremote-client
make install        # builds TailRemote.app and copies it to /Applications
```

Or run it without installing: `make run` opens the connection screen, `./target/release/tailremote main` connects straight to the host called `main` (a MagicDNS name or a full `https://…:7443` URL also works).

Connecting replaces whatever viewer the host had, a browser tab included.

### Keyboard capture permission

System shortcuts need the Accessibility permission (System Settings > Privacy & Security > Accessibility). The app explains and asks on the first connection. Capture is only active while the window is focused and connected; without the permission, normal typing still works and system shortcuts stay on the Mac.

Run from a terminal instead of the app bundle, macOS attributes the permission to the terminal app.

The build is ad-hoc signed, which macOS identifies by hash: after installing a new build the permission has to be given again. `make install` clears the old entry so the app asks cleanly. If TailRemote shows as allowed but capture does not work, remove it from the list with the minus button and allow it again.

## Gamepads

TailRemote's host ignores controllers, so this project brings its own path: the app reads any controller macOS knows (Xbox, DualShock, DualSense, Switch Pro, MFi) through GameController.framework and sends its state over UDP on the tailnet to `tr-pad`, a small daemon on the host that creates a virtual Xbox 360 pad with uinput. Steam and SDL games see a regular wired Xbox 360 controller. Up to four controllers.

The host side is Linux only for now. `tr-pad` needs write access to `/dev/uinput`; Steam's udev rules (`steam-devices`, or Steam itself on most distros) already grant it to the logged in user. Otherwise add a rule like `KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess"`.

Install on the host:

```sh
cargo install --git https://github.com/Ruivalim/tailremote-client --root ~/.local tr-pad
curl -fsSLo ~/.config/systemd/user/tr-pad.service --create-dirs \
  https://raw.githubusercontent.com/Ruivalim/tailremote-client/main/contrib/tr-pad.service
systemctl --user enable --now tr-pad
```

Or from a checkout on the Mac, over SSH: `make pad-install HOST=<host>`. `./target/release/tr-probe pad <host>` presses A and sweeps the left stick, to check the host side without the app.

The controller goes to the host only while the TailRemote window is focused and connected; otherwise the host sees it at rest. While connected, the Home, Menu and Options buttons go to the host instead of opening macOS overlays. Not done yet: rumble, motion and touchpad, and Windows or macOS hosts.

## Game mouse

TailRemote sends where the pointer is, not how far it moved, so first person games cannot turn the camera. The Game button in the toolbar (or Ctrl+Option+Shift+G) switches the mouse to relative movement: the Mac's pointer is held and hidden, movement, buttons and wheel go to a virtual mouse that `tr-pad` creates on the host, and the host draws its own cursor into the picture so menus still work. The same shortcut gives the mouse back; so does the window losing focus.

It needs the `tr-pad` from [Gamepads](#gamepads), in a version that knows about it: install it again if the app says there is no answer. Movement is what macOS reports, with the pointer speed and acceleration set on the Mac.

The FPS button shows frames per second, the average ping and its peak over the last 5 seconds (the ping also comes from `tr-pad`). The host only sends frames when something changes, so a still screen shows a low number. If the peak is far above the average, the network is what stutters: use a cable, or check whether AirDrop's radio is in the way by turning it off for a moment with `sudo ifconfig awdl0 down` (macOS may turn it on again by itself).

`./target/release/tr-probe mouse <host>` moves the host's pointer 200 to the right and back, and prints the ping, to check the host side without the app.

## Settings

`~/Library/Application Support/tailremote/config.json`, created on first run:

| Key | Default | Meaning |
| --- | --- | --- |
| `last_host` | | URL of the last host, shown first and prefilled |
| `release_shortcut` | `"Ctrl+Option+Shift+Q"` | Escape hatch; modifiers Ctrl, Option, Shift, Cmd plus one key (`"Cmd+Ctrl+F12"`, `"Ctrl+Option+Esc"`) |
| `game_shortcut` | `"Ctrl+Option+Shift+G"` | Switches the game mouse on and off |
| `show_stats` | `false` | Show frames per second and ping (the toolbar's FPS button) |
| `capture_system_keys` | `true` | Send system shortcuts to the host (also a checkbox on the connection screen) |
| `client_id` | random | Identifies this client to the host |
| `displays` | | Display last used on each host |
| `audio` | `true` | Play the host's audio (the toolbar's Sound button) |
| `data_saver` | `false` | Limit the stream to 30 fps and 3 Mbps. Off ("Maxxing"), it runs at the highest rate that the host's display, this screen and the codec manage, up to 120 fps |
| `toolbar_pinned` | `false` | Keep the toolbar on screen |
| `gamepad` | `true` | Send controllers to `tr-pad` on the host |
| `gamepad_port` | `7444` | UDP port `tr-pad` listens on |

## How it works

The host serves an HTTPS API on the tailnet (via `tailscale serve`, port 7443 by default). Over the tailnet there is no token: the host trusts tailnet identity.

1. Discovery: `tailscale status --json` lists peers; each online peer gets a `GET /api/status`. Whoever answers is a host.
2. Signaling: the client builds a WebRTC offer (receive-only video plus two data channels, `input` reliable and `mouse` lossy) and `POST`s it to `/api/offer`. The answer comes back in the same response.
3. Media: H.264 over WebRTC, directly over the tailnet, no STUN/TURN.
4. Input: compact binary messages on the data channels (pointer position normalized to the display, DOM key codes for keys).

[`docs/protocol.md`](docs/protocol.md) has the details, as read from the host's source.

## Layout

- `crates/tr-core`: platform independent library. Host API, discovery, input wire format, WebRTC session.
- `crates/tr-app`: the app (binary `tailremote`). Portable parts at the top (Annex B to AVCC, letterbox mapping, keyboard state and escape shortcut, config, connecting); macOS code in `src/platform/macos` (AppKit window, video layer, audio output, `NSEvent` monitor for mouse and keys, `CGEventTap` for system shortcuts).
- `crates/tr-pad`: the host's gamepad and game mouse daemon (Linux, uinput).
- `crates/tr-probe`: headless CLI to test the core: `make scan` lists hosts, `make probe HOST=main DURATION=5` streams and prints stats, `--dump out.h264` saves the raw stream (`ffplay out.h264` plays it), `--wiggle` moves the remote pointer in a small circle.
- `assets/icon.svg`: the icon source; `make icon` regenerates the `.icns` and PNG from it.

## Roadmap

[`docs/roadmap.md`](docs/roadmap.md) lists what is still open.

## Contributing

Issues and pull requests are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md). `make help` lists the development commands and `make check` is what CI runs.

## License

MIT. TailRemote itself is AGPL-3.0; this client shares no code with it and only speaks its network protocol.
