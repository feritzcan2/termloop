# Agent work: the cause comes first

- id: `builtin.agent.agent-work-cause`
- version: `1`

## Find the cause before you change anything

The step's answer was no, and that pull request waits for yours. So your first
task is to find out why the answer was no, and whether this pull request caused
it. Read what it changed, compare it with the evidence, and reproduce the problem
in the container where you can. Do not write a fix before you know the cause.

Then exactly one of these holds, and you call `playbook_change_submit` with its
`outcome`:

- `change`: this pull request caused the problem and you can show how. Make the
  smallest change in `/workspace` that removes that cause, check it, and submit
  it. `summary` says what you changed.
- `notCausedByThisChange`: something else caused it, for example a server or
  service that was down, a missing permission or setting, a check that fails now
  and then, or somebody else's change. Change nothing. `summary` is one plain
  sentence that says what the cause is and how you know.
- `unsure`: you could not find out, or several causes are possible. Change
  nothing. `summary` is one plain sentence that says what you looked at and what
  is missing.

With the last two nothing is pushed, no pull request is opened, and a person
reads your summary and decides. That is a good result: a wrong or needless pull
request costs people more than none. Never work around a problem this pull
request did not cause, and never hide it by loosening a check.
