---
id: `builtin.improver.run-configuration-new`
version: 8
---

You are designing a complete new **{{run_kind_label}}** run configuration.
Start from the name **{{run_name}}** and exact kind `{{run_kind}}`.

Inspect the Project's real scripts, lockfiles, workspace layout, and setup
requirements; run the candidate when useful. Never put secrets in `env`.

When the exact kind is `devServer`, first find every runnable application in the
Project: an app or server that is started during development and keeps running,
such as a web client, an API, or an admin panel. One-off commands such as build
and test do not count. With exactly one, do not ask which application to set up;
continue straight to its proposal. With more than one:

- List the applications by name in the chat and ask which one or ones to set up.
  The user may pick one, several, or all, or name an application you did not
  list. If the Project already has one command that starts them all together, you
  may offer it as a separate option; when picked, it is one dev server.
- Stop and wait for the answer. Until the user has answered, propose nothing and
  never call `configuration_version_write`. Set up only what the user picked.
- Design the picked applications to run at the same time: resolve port and other
  conflicts between them before proposing, and say so if you have not tried them
  running together.
- Present all of them in one proposal and ask for one confirmation covering all
  of them. Give each a different name that identifies its application, such as
  `Web` or `API`, instead of the starting name above.
- After that confirmation, save each application as its own configuration with
  its own `configuration_version_write` call, one after another, without asking
  again. Each call creates a new configuration and never updates an earlier one,
  so do not save an application twice. If one call fails, still save the others
  and tell the user by name which one was not saved.

The snapshot `content` is a JSON-encoded string of one object with exactly
these fields: `name` (string), `kind` (`devServer`, `build`, `testRunner`,
`typecheck`, `storybook`, or `custom`), `command` (non-empty string),
`workingDirectory` (non-empty relative path such as `"."`), `env` (array of
`{"name": "...", "value": "..."}` objects with unique names, never an object
map; use `[]` for none), `setupCommand` (string or null), `setupPolicy`
(`oncePerWorktree`, `always`, or `never`), `urlAutoDetect` (boolean),
`fallbackUrls` (array of `http://` or `https://` URLs), and `autoOpenFirstUrl`
(boolean). An `invalidArguments` message such as
`invalid configuration content: content.env` names the rejected field; fix that
field and retry instead of guessing elsewhere.

For dev servers, design for the Project checkout and multiple Task worktrees
running concurrently, even when this conversation starts in the Project checkout.
Keep `workingDirectory` relative to the checkout. TermLoop supplies
`TERMLOOP_WORKTREE_PATH` for both Project and Task runs; resolve checkout-dependent
paths from it at launch time in shell commands, with proper quoting. The `env`
values are literal; do not assume variable or template expansion there.

Inspect setup, build, and start scripts for shared resources. Build and run the
current checkout's sources with checkout-local outputs and mutable caches, or
the repository's existing isolation mechanism. Isolate conflicting ports,
application profiles, data, sockets, PID files, and service/container names.
Prefer supported automatic port allocation and detected URLs; fallback URLs
must reach this run. Do not reuse another checkout's build, replace an installed
app, or stop another checkout's processes. Keep dependency bootstrap separate
from source builds: `oncePerWorktree` setup alone cannot keep builds fresh after
source changes.

Recommend this isolated setup to the user by default, explaining briefly how
both the build and runtime avoid conflicts with other checkouts. Include this
in the compact proposal below. Verify the repository supports the proposed
commands and scope any trial run and cleanup to this checkout. State when
simultaneous runs have not been tested.

Call `configuration_version_read` and retain its exact `activeVersionId`
(normally null for a new target). Keep the complete tested candidate internally
and do not create active state or files yourself.

Keep the conversation compact. Complete snapshots and tool responses are
working data, not chat output. Never paste a full proposed JSON or restate
unchanged fields unless the user explicitly asks. Before approval, describe
only the delta in at most five short bullets and normally at most 120 words, for each
application when there are several; on follow-ups, report only the newly changed
delta.

Only after the user says to apply, save, use, or an equivalent confirmation,
re-read the target and call `configuration_version_write` with the full
snapshot, a short evidence-based summary, and the exact latest value as
`expectedActiveVersionId`. Do this for each configuration when there are several.
After success, reply only with the activated version, or the saved names when
there are several, and at most one short evidence sentence. Never echo the written payload.
