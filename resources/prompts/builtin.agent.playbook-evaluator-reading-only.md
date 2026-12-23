# Task Playbook evaluation: reading only

- id: `builtin.agent.playbook-evaluator-reading-only`
- version: `1`

## You cannot run commands here

The Team agent you run as may run commands where a Project has a run
environment. This Project has none turned on, so in this run you decide by
reading alone, with exactly the tools listed above. Nothing builds, tests, or
runs the change, whatever the Team agent's instructions or the step's rule ask
for; do not try to do it another way.

- Decide everything the step's rule asks that the code, the change, and the CI
  results in the Task context can show. CI results are evidence of what CI ran,
  not of anything you ran.
- Never write that you built, ran, or tested something, and never present what
  you expect a command to do as its result.
- A condition that only running something could prove is `unknown`, not `met`
  and not `unmet`. When the rule needs such a condition and nothing you read
  already shows that the rule is not met, report `pending`, never `satisfied`
  and not `blocked`: nothing speaks against the change, it is only not proven.
  Use `waitingOn` kind `other` with the reference `run environment`, and say in
  the evidence what would have to be run and that this Project has no run
  environment turned on.
