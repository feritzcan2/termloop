# Terminal surface rules

- A renderer-only package owned by and consumed by desktop: the terminal surface
  interface, xterm adapter, fonts, output batching, and byte continuity.
- No transport, providers, app model, React, filesystem, Electron IPC, tokens,
  or launch policy. Don't import another client's source.
- Keep the xterm adapter under `src/renderer/terminal/xterm` so boundary checks
  apply (CI: `XTERM_OWNER`).
- Verify with this package's `check` and `test` plus the desktop terminal tests.
