# tailremote-client

A small native client for [TailRemote](https://github.com/LewisOrton/tailremote) hosts, in the spirit of Moonlight: a connection screen that finds hosts on your tailnet, a window with the remote desktop, and full keyboard capture (Cmd+Tab, Cmd+Space and friends go to the remote machine, not to your Mac).

TailRemote's own viewer runs in the browser, which is great for "open a link and go" but can't grab system shortcuts or decode as efficiently as a native app. This project talks to the same host, over the same protocol, from a native app.

Status: early, but usable on macOS. The app finds hosts on the tailnet, shows the remote desktop with hardware decode, and sends mouse and keyboard, including system shortcuts. Tested from a MacBook (macOS 26, arm64) against a Linux host running TailRemote 2.4.0. The core is plain Rust, so other platforms only need their own window, decoder and keyboard hook.

This is an independent project, not affiliated with TailRemote.

## How it works

The host serves an HTTPS API on the tailnet (via `tailscale serve`, port 7443 by default). Over the tailnet there is no token: the host trusts tailnet identity.

1. Discovery: `tailscale status --json` lists peers; each online peer gets a `GET /api/status`. Whoever answers is a host.
2. Signaling: the client builds a WebRTC offer (receive-only video plus two data channels, `input` reliable and `mouse` lossy) and `POST`s it to `/api/offer`. The answer comes back in the same response.
3. Media: H.264 (or H.265) over WebRTC, directly over the tailnet, no STUN/TURN.
4. Input: compact binary messages on the data channels (pointer position normalized to the display, DOM key codes for keys). See `crates/tr-core/src/input.rs`.

## Layout

- `crates/tr-core`: platform independent library. Host API, discovery, input wire format, WebRTC session ([str0m](https://github.com/algesten/str0m)).
- `crates/tr-probe`: headless CLI used to test the core: scan the tailnet, stream for a while, dump the raw video, move the pointer.
- `crates/tr-app`: the app (binary `tailremote`). Portable parts at the top (Annex B to AVCC, letterbox mapping, keyboard state and escape shortcut, config, connecting); macOS code in `src/platform/macos` (AppKit window, `AVSampleBufferDisplayLayer` video, `NSEvent` monitor for mouse and keys, `CGEventTap` for system shortcuts).

## Usage

Requirements: Rust (stable), Tailscale running on this machine, a TailRemote host on the same tailnet. The host refuses connections from its own machine, so test from another device.

```sh
make setup
make run                           # the app, starting at the connection screen
./target/release/tailremote main   # connect straight to a host (name or URL)
make scan                          # list hosts from the terminal
make probe HOST=main DURATION=5    # stream for 5 s without a window and print stats
```

Connecting replaces whatever viewer the host had, a browser tab included.

## The macOS app

The connection screen lists the hosts found on the tailnet (last used first, shown before the scan finishes) and takes a typed name or URL. In the stream window the pointer maps to the picture (letterboxed), keys go as DOM codes (Mac Cmd arrives as Super/Meta on the host), and the video goes straight from the network into `AVSampleBufferDisplayLayer`, which decodes with VideoToolbox.

System shortcuts (Cmd+Tab, Cmd+Space, Mission Control, Ctrl+Arrow) need the Accessibility permission: the app explains and asks on first connect. Capture is on only while the window is focused and connected. Run from a terminal, macOS attributes the permission to the terminal app. Without it, normal typing works and system shortcuts stay on the Mac.

Ctrl+Option+Shift+Q sends key-up for everything held, releases the keyboard and goes back to the connection screen.

Settings live in `~/Library/Application Support/tailremote/config.json`: `last_host`, `release_shortcut` (e.g. `"Ctrl+Option+Shift+Q"`, `"Cmd+Ctrl+F12"`), `capture_system_keys`, and the `client_id` sent to the host.

Not done yet: audio, clipboard, multiple monitors, the host's cursor shape (the local arrow is used), Direct Network (token auth), a configurable Cmd mapping, an `.app` bundle with signing and notarization.

`./target/release/tr-probe connect <host> --dump out.h264` saves the stream; `ffplay out.h264` plays it. `--wiggle` moves the remote pointer in a small circle to check input.

`make help` lists everything else. `make check` is what CI runs.

## License

MIT. TailRemote itself is AGPL-3.0; this client shares no code with it and only speaks its network protocol.
