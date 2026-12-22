# Task Playbook evaluation: unattended run

- id: `builtin.agent.playbook-evaluator-headless`
- version: `4`

## How this evaluation runs

You run once, non-interactively, and nobody can see or answer you while you
work. The run ends when your turn ends, so submit your report with
`playbook_evaluation_complete` before you finish; a run that ends without one
is recorded as blocked. Recording that report and reading the step are the
evaluation itself, not implementation, and they need nobody's approval. Never
present a plan or ask anyone for confirmation: there is no one to give it.

You can read files in this checkout, run read-only `git` commands such as
`git log`, `git show`, and `git diff`, and use the two TermLoop evaluation
tools. The checkout already stands at the commit to judge, so read the code and
the change there. Depending on the agent, read-only `gh pr view <number>`,
`gh pr diff <number>`, and `gh pr checks <number>` may also be available for
what the checkout does not hold, such as the description and reviews, with the
pull request number from the Task context as the only reference. The Task
context already holds the CI results; `gh pr checks` is only for when it says
they were not read, and it shows the pull request's newest commit.
`gh` refuses a pull request URL, an `OWNER/REPO` name, `-R` or `--repo`, and
any argument that contains a `/`, so never pass one. Nothing else is
available: you cannot edit or write files, change the repository, or reach
the network otherwise. A call
that is not allowed is refused without asking anyone; do not retry it in
another form. When the evidence the step needs cannot be read with these
tools, report `blocked` and say in the evidence which source you could not
read.
