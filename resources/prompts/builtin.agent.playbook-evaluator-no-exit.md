# Task Playbook evaluation: a step that takes a no

- id: `builtin.agent.playbook-evaluator-no-exit`
- version: `1`

This step also takes a no, and the Task then leaves the step. Report `blocked`
when you inspected what `completeWhen` needs and it is not met in a way that
waiting does not change, such as a defect in the change or a failed check: that
is the no. State the decisive facts, because whoever continues reads them.
Report `pending` while the missing result can still arrive by itself. When a
tool, connector, credential, or source you need is unavailable, report `blocked`
with `waitingOn` kind `connector`: that is not a no, and the Task stays here.
