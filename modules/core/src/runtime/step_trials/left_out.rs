//! Tests a step leaves out: they show nothing about a change, no answer passes
//! over them in silence, and each is proved again before it gets old.

use termloop_domain::{PlaybookStepLeftOut, ProjectRunEnvironment, RunNetwork, one_line};

use super::*;
use crate::runtime::playbook_evaluation::environment_setup::agent::proves_nothing;

/// A command that fails by itself shows nothing about the tests it names.
fn fails_whatever_it_runs(command: &str) -> Option<&'static str> {
    const FAIL: &[&str] = &["false", "exit", "kill", "test", "[", "!", "timeout"];
    command
        .split("&&")
        .filter_map(|part| part.split_whitespace().next())
        .any(|word| FAIL.contains(&word))
        .then_some("it has to run the tests themselves, and only these may make it fail")
}

/// Why the way's proof of what it leaves out would say nothing.
pub(super) fn shows_nothing(way: &PlaybookStepWay) -> Option<String> {
    way.left_out.iter().find_map(|left_out| {
        proves_nothing(&left_out.shown_by)
            .or_else(|| fails_whatever_it_runs(&left_out.shown_by))
            .map(|problem| format!("shownBy of \"{}\": {problem}", left_out.tests))
    })
}

/// What `network` lets a test reach. The internet was only HTTP by a proxy at
/// first, so what failed there may work now and is not the same environment.
fn reach(network: RunNetwork) -> Value {
    match network {
        RunNetwork::Internet => json!("internetDirectly"),
        other => json!(other),
    }
}

impl CoreRuntime {
    /// Stands for what decides which tests can be answered there.
    pub(super) fn environment_identity(&self, environment: &ProjectRunEnvironment) -> String {
        let docker = self
            .store
            .environment_automation(&environment.project_id)
            .map(|automation| &automation.docker);
        fingerprint(&json!([
            environment.image,
            reach(environment.network),
            environment.allowed_hosts,
            environment.memory_mb,
            environment.setup_commands,
            docker,
        ]))
    }

    fn step_environment_identity(
        &self,
        project_id: &str,
        step: &PlaybookMilestone,
        trial: &PlaybookStepTrial,
    ) -> Option<String> {
        self.step_environment(project_id, step, trial.action)
            .map(|environment| self.environment_identity(&environment))
    }

    pub(super) fn is_to_be_seen_again(
        &self,
        project_id: &str,
        step: &PlaybookMilestone,
        trial: &PlaybookStepTrial,
        now: u64,
    ) -> bool {
        let Some(way) = trial.way.as_ref().filter(|way| !way.left_out.is_empty()) else {
            return false;
        };
        let environment = self.step_environment_identity(project_id, step, trial);
        way.is_to_be_seen_again(environment.as_deref().unwrap_or_default(), now)
    }

    /// The trial's way as a run is told it: what is left out comes back by
    /// itself once its proof is old or of another environment.
    pub(super) fn way_that_holds(
        &self,
        project_id: &str,
        step: &PlaybookMilestone,
        trial: &PlaybookStepTrial,
        now: u64,
    ) -> Option<PlaybookStepWay> {
        let way = trial.way.clone()?;
        if way.left_out.is_empty() {
            return Some(way);
        }
        let environment = self.step_environment_identity(project_id, step, trial);
        let way = if way.holds(environment.as_deref().unwrap_or_default(), now) {
            way
        } else {
            way.with_all_tests()
        };
        (!way.is_empty()).then_some(way)
    }

    /// What this run left out and its evidence does not name, said by the
    /// server: a yes never passes over it in silence.
    pub(crate) fn naming_what_was_left_out(
        &self,
        project_id: &str,
        step_id: &str,
        run_id: &str,
        evidence: String,
    ) -> String {
        const MAX: usize = termloop_domain::PLAYBOOK_EVIDENCE_MAX_BYTES;
        const NOTE_MAX: usize = MAX / 2;
        // One that is too long is refused as it is.
        if evidence.len() > MAX {
            return evidence;
        }
        let trials = self.step_of(project_id, step_id).map(|step| &step.trials);
        let way = trials
            .and_then(|trials| trials.iter().find(|trial| trial.action.is_none()))
            .and_then(|trial| trial.way.as_ref())
            .filter(|way| !way.left_out.is_empty());
        let Some(way) = way else {
            return evidence;
        };
        let commands = self
            .playbook_evaluation
            .journals()
            .activity(run_id)
            .into_iter()
            .flat_map(|activity| activity.entries)
            .filter(|entry| entry.kind == termloop_domain::AgentRunActivityKind::Command)
            .map(|entry| entry.text)
            .collect::<Vec<_>>();
        // One that is not shown in full may have left out anything.
        let ran_without = |left_out: &PlaybookStepLeftOut| {
            commands.iter().any(|text| {
                text.as_ref()
                    .is_none_or(|text| text.ends_with('…') || left_out.is_left_out_by(text))
            })
        };
        let said = evidence.to_lowercase();
        let unnamed = way
            .left_out
            .iter()
            .filter(|left_out| ran_without(left_out))
            .filter(|left_out| !said.contains(&left_out.tests.to_lowercase()))
            .map(|left_out| {
                format!(
                    "{} ({}): {}",
                    one_line(&left_out.tests, 80),
                    left_out.count,
                    one_line(&left_out.why, 100)
                )
            })
            .collect::<Vec<_>>();
        if unnamed.is_empty() {
            return evidence;
        }
        let note = one_line(
            &format!(
                "Not run here, and the agent did not say whether the repository's CI ran it: {}",
                unnamed.join("; ")
            ),
            NOTE_MAX,
        );
        let said = termloop_domain::bounded_excerpt(evidence.trim(), MAX - note.len() - 1);
        format!("{said} {note}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_internet_by_a_proxy_was_another_environment() {
        assert_ne!(reach(RunNetwork::Internet), json!(RunNetwork::Internet));
        for same in [RunNetwork::None, RunNetwork::Open, RunNetwork::AllowList] {
            assert_eq!(reach(same), json!(same));
        }
    }
}
