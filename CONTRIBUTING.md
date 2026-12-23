# Contributing

Thanks for looking. A few things that save time on both sides:

- Run `make check` before opening a pull request. It is what CI runs: rustfmt, clippy with warnings as errors, tests and a release build.
- New code comes with tests, and the tests that matter are the ones for what breaks: bad input, values at the edges, the assumption nobody wrote down. Look at `crates/tr-app/src/keys.rs` or `annexb.rs` for the style.
- The input encoding tests in `crates/tr-core/src/input.rs` pin the byte layout the host decodes. If one fails, the code is wrong until the host source says otherwise.
- Keep platform code under `crates/tr-app/src/platform/<os>` and everything else portable.
- Think twice before adding a dependency. The app is meant to stay small.

## Testing against a host

You need a TailRemote host on your tailnet, and the client must run on a different machine (the host refuses connections from itself). Connecting replaces whatever viewer the host had, including a browser tab, so warn whoever is using it.

`make probe HOST=<name>` checks the core without a window. For the app, `RUST_LOG=debug ./target/release/tailremote <name>` logs keyframe requests, unmapped keys and decoder errors.

## Protocol changes

`docs/protocol.md` describes the host protocol as read from the host's source. Upstream does not document it as a stable API: if a host update breaks something, update that file along with the code.
