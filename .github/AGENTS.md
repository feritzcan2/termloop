# CI, main integration, and release rules

## Merging into `main`

- Find the designated local `main` checkout with `git worktree list`; don't
  assume the current worktree owns `main`.
- If that checkout has uncommitted work on any branch, commit all of it to its
  current branch with a descriptive message, without asking. Never stash,
  discard, or commit it onto `main`. Then switch to `main`.
- Fetch, merge the feature branch and `origin/main` into local `main`, resolve
  conflicts there, verify proportionately, and push that exact commit. Never
  push a refspec like `HEAD:main`.
- Finish an in-progress Git operation when its intent is clear; stop only if
  resolving it would risk local work.
- Afterwards confirm local `main` equals `origin/main` and the checkout is
  clean.

## CI

- Self-hosted runners: macOS `termloop-macos`, Linux `netcup`, Windows
  `termloop-windows`. A Mac without the `termloop-macos` label is not a CI host.
- GitHub Actions is native verification, not a lint/type-check loop. Exhaust
  local checks (including Rust cross-target clippy) before dispatching.
- Desktop/server releases and cross-platform native changes need one successful
  full `ci.yml` run on the exact candidate SHA (preflight plus all three
  platforms). Start the full matrix directly; native jobs may run alongside
  preflight. A partial or `native-diagnostic.yml` success is not release
  evidence.
- `native-diagnostic.yml` is optional for iterating on native-only failures;
  default to `tests` scope.
- A code fix needs a new commit and a new run; never rewrite `main` to reuse
  old evidence. `gh run rerun --failed` is only for transient failures on
  unchanged code.
- If the Actions budget blocks a hosted job, don't retry until it resets.
- Mobile releases (TestFlight, App Store, OTA) use the mobile checks only; the
  desktop/server matrix never blocks them.

## Release

- Build desktop/server releases from one immutable commit or tag after its full
  CI run passes. `release.yml` builds the universal macOS app and verifies
  signing; durable binaries belong on the GitHub Release, not Actions artifacts.
