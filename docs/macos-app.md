# Plan: macOS app

Remove this file once the app exists; what's left belongs in the README.

## Where things stand

`tr-core` works against a real host (Linux, TailRemote 2.4.0), tested from a MacBook (macOS 26, arm64) with `tr-probe`:

- `scan` finds the host among the tailnet peers (about 3 s, bounded by the probe timeout of peers that don't answer).
- `connect` gets the answer in about 200 ms, first keyframe in about 400 ms, 2560x1080 H.264 High at 60 fps while the screen changes, no gaps. The dumped stream decodes cleanly with ffmpeg.
- `--wiggle` moves the host pointer to the expected place, so the input path is right.

## What to build

A new crate `crates/tr-app` (binary `tailremote`), macOS only for now, with platform code under a `platform::macos` module so other platforms can slot in later.

1. Connection screen. List from `discovery::scan`, refreshed in the background, plus a field to type a URL. Remember the last host. Keep it plain: winit window, drawn with the same renderer as the video (egui on wgpu is the easy route; keep the dependency count in mind).
2. Video. Feed `VideoFrame`s (Annex B access units) to VideoToolbox (`VTDecompressionSession`). Build the `CMVideoFormatDescription` from SPS/PPS in the keyframe, convert Annex B to AVCC (length prefixed) per frame. Render the `CVPixelBuffer` through an IOSurface backed Metal texture (or `AVSampleBufferDisplayLayer`, which takes compressed samples directly and may be simpler and lighter: try it first). On `contiguous == false` or a decode error, call `Session::request_keyframe`.
3. Input. Pointer: map window coords to the video rect (letterboxed) and send normalized `MouseMove`/`MouseButton`/`Wheel`. Keyboard: winit gives physical key codes; map them to DOM `code` strings (`KeyA`, `MetaLeft`...). System shortcuts (Cmd+Tab, Cmd+Space, Mission Control) never reach the app through winit: they need a `CGEventTap` installed while the window is focused and capture is on, which requires the Accessibility / Input Monitoring permission. Ask for it on first use and explain why.
4. Escape hatch. A configurable shortcut (default Ctrl+Option+Shift+Q, like Moonlight's) that releases capture and closes the session. Send key-up for everything held before releasing, so nothing sticks on the host.
5. Cmd mapping. Mac Cmd should arrive as Super on Linux by default (it's what DOM `MetaLeft` means); make the mapping configurable later.

Out of scope for now: audio, clipboard, multiple monitors, Direct Network (token auth), signing and notarization.

## Notes

- The host only accepts one viewer: connecting replaces the browser session, if any.
- The host refuses offers from its own machine, so testing must happen from another device.
- `tr-core` uses blocking I/O on its own thread; the app should poll `Session::events()` from the event loop (`try_recv`) or forward them with an `EventLoopProxy`.
