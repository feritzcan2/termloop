//! Every integration test of this module, as one program: each further file
//! directly in `tests/` would be linked, and checked by macOS, on its own.

mod branch_commit_facts;
mod change_facts;
mod detached_worktree;
mod health_facts;
mod mutation_primitives;
mod path_history_facts;
mod pre_image_facts;
mod remote_facts;
mod repository_facts;
mod source_control_facts;
mod support;
mod worktree_branch_evidence;
mod worktree_facts;
