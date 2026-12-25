# Monorepo agent rules

## Choose the product before editing

Start from the repository root. Read the product guide for the requested
behavior, even when the implementation lives in a shared module.

- TermLoop (desktop, mobile, terminal and headless use) — `products/termloop/AGENTS.md`
- TermLoop Teams (web dashboard, automated agent work and Teams deployment) — `products/teams/AGENTS.md`

Read both guides for changes affecting both products or when the scope is
unclear. For repository-wide tooling, follow the shared rules below.
Product guides supplement the nearest local instructions. Run commands from
the repository root unless a local guide says otherwise.

## Essentials

- Package manager: `pnpm@10.14.0`. Bootstrap with
  `pnpm install --frozen-lockfile`, then `pnpm codegen`.
- Read the nearest local `AGENTS.md` before editing; for a cross-boundary change,
  read each affected one. Package build and check commands live there.
- Allowed crate dependencies are defined in `tools/ci/dag-rules.mjs`; ownership
  rules (OS conditionals only in `platform`, Git subprocesses only in `gitio`,
  and more) in `tools/ci/boundary-rules.mjs`. Both run in `pnpm check`.
- Do not create `common/`, `shared/`, or `utils/`. Pure shared concepts go in
  `domain`, daemon OS primitives in `platform`; otherwise keep code with its
  owner.
- Work only in paths the request needs. Never reset or overwrite unrelated or
  another agent's changes.
- Edit repository documentation only when asked. When docs disagree with code,
  follow the code and mention the mismatch.
- Before growing a production file past roughly 1,000 non-test lines, consider a
  split as its own refactor; never mix a mechanical split with behavior changes.

## Verification

- Add or update focused tests for changed behavior.
- Small single-module change: run its local checks and affected tests only.
  Run `pnpm check` and `pnpm test` for multi-module, schema, generated-code,
  platform, or build changes, or when asked. Don't rerun an unchanged broad
  check on the same commit.
- Rust iteration: `cargo test -p <crate> --lib <filter>`; no separate
  `cargo check`. Run `cargo clippy` and full crate tests once before delivery.
- Keep output bounded but keep exit status and complete failure diagnostics.
- The final response lists changed paths, commands with results, what was
  skipped, and remaining risks.

## Git workflow

- Work on local `develop` unless the user asks for another branch or a Task
  worktree.
- A completed, verified delivery is one commit pushed to `origin/develop`
  without waiting for a separate request. No checkpoint commits for partial,
  failing, or experimental work unless asked. Never include unrelated work.
- Before pushing, fetch; if `origin/develop` advanced, merge it (no history
  rewrite, never force push) and re-verify proportionately. After pushing,
  confirm `develop` equals `origin/develop` and nothing from the delivery is
  left uncommitted.

## Other workflows

- Running the dev app: read `tools/dev/AGENTS.md` first.
- Merging into `main`, dispatching GitHub Actions, or releasing: read
  `.github/AGENTS.md` first.
