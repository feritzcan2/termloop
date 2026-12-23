# Task Playbook: GitHub command line

- id: `builtin.agent.playbook-github-cli`
- version: `1`

## Reading more from GitHub

Depending on the agent, read-only `gh pr view <number>`, `gh pr diff <number>`,
and `gh pr checks <number>` may also be available for what neither the checkout
nor this prompt holds, such as reviews and comments, with the pull request
number as the only reference. `gh pr checks` is only for when the CI results
were not read, and it shows the pull request's newest commit. `gh` finds this
repository from the checkout. It refuses a pull request URL, an `OWNER/REPO`
name, `-R` or `--repo`, and any argument that contains a `/`, so never pass one.
