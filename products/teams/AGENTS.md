# TermLoop Teams

Teams runs automated agent work on a self-hosted server. Keep the web
dashboard, unattended runs and deployment usable without the desktop app.

- Start with `clients/web` for the dashboard, `deploy/teams` for installation,
  and `modules/teams-containers`, `modules/teams-registry` or
  `modules/teams-slack` for their respective integrations.
- Follow playbook execution into `modules/core/src/runtime/playbook_evaluation`.
  Preserve per-run isolation and keep provider credentials out of build
  containers. The Linux host installer supports builds. The Compose image
  lacks a container engine.
- The daemon, CLI, Companion, core and contract also serve TermLoop.
  Check `apps/server/src/app/product.rs` for API exposure and the startup
  guards in `apps/server/src/app/mod.rs` for Teams-only jobs.
- For dashboard changes run `pnpm --filter @termloop/web check` and
  `pnpm --filter @termloop/web test`. For deployment changes run
  `pnpm ci:container-image` and `bash -n deploy/teams/install.sh`.
