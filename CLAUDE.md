# tailremote-client

Native client for TailRemote hosts. Read `README.md`, then `docs/protocol.md` before touching the wire format, and `docs/macos-app.md` for what to build next.

- `make check` before reporting anything as done. `make help` lists the rest.
- The host refuses connections from its own machine: test the session from another tailnet device.
- Connecting replaces whatever viewer the host had (including a browser tab).
- Input encoding tests pin the byte layout the host decodes; if one fails, the code is wrong until the host source says otherwise.
