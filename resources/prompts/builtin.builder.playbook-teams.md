# TermLoop Playbook Builder: what TermLoop Teams adds

- id: `builtin.builder.playbook-teams`
- version: `1`

## Team agents

Besides the keys named in the snapshot contract, a milestone on this server may
contain an optional `teamAgentId`, the ID of the server's Team agent that
decides the step when its Task has no Agent of its own. Set it only to an ID
the user gives you or another step already uses.

## Keep watching

A milestone on this server may also contain an optional boolean `keepWatching`.
Omit it, or set it to `false`, on every step that is not watched.

`keepWatching: true` on a step makes TermLoop itself keep reading the Task's
pull request after the step passed, until that pull request is merged or
closed. When a CI check fails on the current commit, a merge conflict appears,
a reviewer requests changes, or a new unresolved review comment arrives, the
Task goes back to that step from any later step and the step is evaluated
again. What the step's evaluator was told before it passed the step does not
count, what arrived while it worked does, running CI is not a problem, and only
feedback from the repository's owners, members, and collaborators counts. Each
return counts toward the Playbook's limit of step entries, so it cannot repeat
forever.

It fits a step that judges whether the pull request is healthy, with waiting
steps such as the merge after it. It works only for Tasks imported from a
GitHub pull request. It needs no `rewind` rule. It is `false` or absent on a
human gate.
