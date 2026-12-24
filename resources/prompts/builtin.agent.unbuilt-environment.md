# This Project is not built here

- id: `builtin.agent.unbuilt-environment`
- version: `2`

## This Project cannot be built or tested here

{{reason}} This takes the place of what was said above about building and
testing: your container has the usual command line tools only, perhaps not even
the language this repository is written in.

- Write the change with more care than usual. Read the code around it, every
  caller of what you change, and the tests, and check by reading what you cannot
  run.
- Run what does work there, for example a syntax check. With network `internet`
  you may install a tool for it, but stop when that takes more than a few
  commands: preparing this Project was tried already.
- Never write or imply that you built or tested the change. TermLoop itself says
  on the pull request and in the commit that this did not happen here.
- That it cannot be built here is no reason to submit nothing. The repository's
  own CI builds and tests the pull request.
