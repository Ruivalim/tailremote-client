# tailremote-client

A small native client for [TailRemote](https://github.com/LewisOrton/tailremote) hosts, in the spirit of Moonlight: a connection screen that finds hosts on your tailnet, a window with the remote desktop, and full keyboard capture (Cmd+Tab, Cmd+Space and friends go to the remote machine, not to your Mac).

TailRemote's own viewer runs in the browser, which is great for "open a link and go" but can't grab system shortcuts or decode as efficiently as a native app. This project talks to the same host, over the same protocol, from a native app.

Status: early. The core (signaling, WebRTC, input encoding, tailnet discovery) works and is tested against a real Linux host. The macOS app (window, hardware decode, keyboard capture) is next. macOS first; the core is plain Rust so other platforms only need their own window, decoder and keyboard hook.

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

## Usage

Requirements: Rust (stable), Tailscale running on this machine, a TailRemote host on the same tailnet. The host refuses connections from its own machine, so test from another device.

```sh
make setup
make scan                          # list hosts
make probe HOST=main DURATION=5    # stream for 5 s and print stats
```

`./target/release/tr-probe connect <host> --dump out.h264` saves the stream; `ffplay out.h264` plays it. `--wiggle` moves the remote pointer in a small circle to check input.

`make help` lists everything else. `make check` is what CI runs.

## License

MIT. TailRemote itself is AGPL-3.0; this client shares no code with it and only speaks its network protocol.
