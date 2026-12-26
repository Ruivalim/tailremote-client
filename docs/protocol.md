# TailRemote host protocol (as used by this client)

Read from the upstream host source (TailRemote 2.4.0, `linux/src/host/` and `web/`). Upstream does not document it as a stable API, so check again when the host gets a major update.

## HTTP

Base URL: `https://<magicdns-name>:7443` (served by `tailscale serve`). Requests from the tailnet need no auth. The "Direct Network" mode (plain LAN, no Tailscale) uses a token: `POST /api/auth {"token": "..."}` sets a `tr_auth` cookie. Not implemented here yet.

| Method | Path | Notes |
| --- | --- | --- |
| GET | `/api/status` | `name`, `platform`, `codecs` (`["H265","H264"]`), `displays[]` (`id`, `pixelWidth`, `pixelHeight`, `primary`...), `sameDevice`, `sessions[]` |
| POST | `/api/offer` | Body below. Answer: `{"sessionID", "sdp"}` |
| POST | `/api/sessions/<id>/stream` | Changes a running session: `fps` (30, 60, 90 or 120), and with `updateBitrate: true` also `maxBitrateMbps` (1 to 50, `null` for no cap). `showCursor` alone turns the cursor in the picture on or off |
| POST | `/api/sessions/<id>/display` | Shows another display (`displayId`, optional `fps`) on the same session; a keyframe in the new size follows |
| DELETE | `/api/sessions/<id>` | Ends the session right away |

Offer body: `sdp`, `displayID` (required), `fps` (default 60), `audio`, `showCursor`, `clientId`, `codec` or `preferredCodec` (`H264`/`H265`), optional `maxWidth`/`maxHeight`, `maxBitrateMbps`.

Errors are JSON `{"error": "...", "code"?: "..."}`. Worth handling: 403 when the offer comes from the host machine itself or, on macOS hosts, when a request other than GET has no `Origin` equal to the host's own URL, 404 display unavailable, 409 `reverse-control` (the other machine is controlling this one), 429 session limit.

The host keeps one viewer at a time: an offer with a different `clientId` replaces the current session, which gets the text message `session-replaced`.

## WebRTC

- No ICE servers. The host only uses candidates on Tailscale addresses, so the client binds its UDP socket to its own tailnet IP.
- The host sizes the capture from the negotiated H.264 level (`profile-level-id`). Level 3.1 caps it at 1280x720; this client offers High 5.2 (`640034`).
- Video is sent on damage: a still screen produces few frames.
- Audio, when the offer has `audio: true` and a recvonly audio m-line: Opus, 48 kHz stereo, 20 ms packets, about 128 kbps while something plays and a few bytes per packet in silence. The host captures the default PipeWire output (Linux).

## Data channels

`input`: ordered, reliable. `mouse`: unordered, `maxRetransmits: 0`, used only for hover moves (moves with a button held go on `input`).

Client to host, little endian, coordinates are `0..=65535` across the display:

| Op | Len | Layout |
| --- | --- | --- |
| `0x01` move | 10 | op, mods, x u16, y u16, seq u32 |
| `0x02`/`0x03` button down/up | 11 | op, mods, button (DOM numbering), x u16, y u16, seq u32 |
| `0x04` wheel | 15 | op, mods, flags (bit0 pixels, bit1 has coords), x u16, y u16, dx f32, dy f32 |
| `0x05`/`0x06` key down/up | 4+n | op, mods, repeat, n, DOM `code` (UTF-8, n <= 255) |
| `0x07` text | 3+n | op, n u16, UTF-8 |
| `0x08` magnify | 11 | op, phase (0 begin, 1 change, 2 end), flags (bit0 has pos), x u16, y u16, amount f32 |

`seq` lets the host drop stale moves: anything not newer than the last seen seq is ignored; 0 means "no ordering".

Mods: shift 1, ctrl 2, alt 4, meta 8.

Text control messages from client: `request-keyframe`, `video-ready`.

Host to client: binary messages start with an op byte (`0x10` cursor embedded, `0x11` cursor shape, `0x12` clipboard text, `0x13` clipboard files, `0x14` SAS result, `0x15` rich clipboard, `0x16` host update state). Text messages: `session-replaced`, `display-configuration-changed`, `direction-switched`.

## Gamepad side channel (this project, not TailRemote)

The host has no gamepad support, so controllers go to `tr-pad` (`crates/tr-pad`), a separate daemon on the host, over UDP on the tailnet, port 7444 by default. Each datagram is 32 bytes and carries the full state of one pad; the layout is documented and pinned by tests in `crates/tr-core/src/pad.rs`.

- The client sends on every change and at least every 100 ms. The daemon releases everything after 500 ms of silence, and removes a pad on a packet with the connected flag clear (sent three times) or after 10 minutes idle.
- `session` (random per client run) plus `seq` drop reordered and duplicate datagrams; a new session starts over.
- The daemon creates a uinput device with the ids of a wired Xbox 360 pad (045e:028e) and the button and axis codes of the kernel's xpad driver, which is what Steam and SDL map.

## Game mouse side channel (this project, not TailRemote)

Every pointer message of the host protocol is absolute, so relative movement also goes to `tr-pad`, on the same port. Datagrams have 32 bytes, like the gamepad ones, and another magic; the layout is documented and pinned by tests in `crates/tr-core/src/mouse.rs`.

- Movement and wheel are running totals: the daemon plays the difference to the last packet it saw, so a lost packet costs nothing. The first packet of a session, or after a pause, only sets the origin.
- The client sends on every change and at least every 100 ms. After 500 ms of silence the daemon releases the buttons, and movement made meanwhile is dropped.
- Packets every 100 ms ask for an ack (16 bytes, sent to the sender), which gives the ping and says whether the virtual mouse exists. With game mode off, the same packets measure the ping without creating a device.
