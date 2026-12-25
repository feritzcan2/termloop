//! Every integration test of this module, as one program: each further file
//! directly in `tests/` would be linked, and checked by macOS, on its own.

mod agent_accounts;
mod agent_creator;
mod agent_fork;
mod agent_profile_remote;
mod agent_restart;
mod agent_work;
mod ask_to_selection;
mod codex_resume;
mod container_assistant;
mod outside_action;
mod personal_agent;
mod playbook_evaluation;
mod playbook_fixer;
mod product_owner;
mod run_configuration_improver;
mod workflow_assistant;
mod workflow_creator;
