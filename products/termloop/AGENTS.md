# TermLoop

TermLoop is a terminal-first app for individual developers. Preserve local
sessions, PTYs, resume behavior and compatibility with the headless daemon.

- Start with `clients/desktop`, `clients/mobile`, `clients/terminal-surface`
  or `clients/ghostty-host` for client work. Check `apps/mobile-push-relay`
  for notification delivery.
- The Rust daemon in `apps/server`, `modules/core`, the generated contract,
  CLI and Companion also serve Teams. Keep Teams-only methods and background
  jobs behind the existing product checks. Desktop must leave stored Teams
  data intact.
- Follow the affected package's local checks. For daemon capability changes
  cover both modes in `apps/server/src/app/product`.
- Desktop and headless server releases use `vX.Y.Z` and
  `.github/workflows/release.yml`. Keep the desktop update feed and GitHub
  latest release on this channel. Mobile has its own release process.
