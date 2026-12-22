//! Which Project watches a Playbook keeps.
//!
//! A watch is a step's: it exists only while some step's completion criteria
//! name it. A watch no step names is dropped on its own, with no question to
//! the user, because no evaluator would ever wait on it. A proposed watch is
//! run twice on the reference its evaluator waits on before the user sees it,
//! so the user approves a command that demonstrably reads one stable fact.

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::{PlaybookConfiguration, PlaybookWatch, TrackerConfiguration};

use super::playbook_watch::{WatchKey, read_watch_output, watch_folder};
use crate::{CoreError, CoreRuntime};

/// The pause between a proposed watch's two sample reads, long enough for a
/// clock or a duration in its output to move.
const DRY_RUN_PAUSE: Duration = Duration::from_secs(2);
/// The most sample output a proposal shows the user.
const SAMPLE_OUTPUT_MAX_BYTES: usize = 110;

/// A proposed watch as an evaluator reports it: the watch, and the reference
/// its step waits on now, which the dry run reads.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProposedWatchInput {
    id: String,
    title: String,
    command: String,
    #[serde(default)]
    sample_reference: Option<String>,
}

/// Parses an evaluator's `proposedWatch`.
pub(crate) fn parse_proposed_watch(
    value: Value,
) -> Result<(PlaybookWatch, Option<String>), CoreError> {
    let input = serde_json::from_value::<ProposedWatchInput>(value)
        .map_err(|_| CoreError::InvalidParams("proposedWatch".into()))?;
    Ok((
        PlaybookWatch {
            id: input.id,
            title: input.title,
            command: input.command,
        },
        input.sample_reference,
    ))
}

/// Two sample reads of a proposed watch, run outside the core lock.
#[derive(Debug, Clone)]
pub struct PlaybookWatchDryRunPlan {
    key: WatchKey,
}

/// What a proposed watch printed on its two sample reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybookWatchDryRun {
    /// Both reads printed the same output; a bounded, single-line excerpt.
    Stable(String),
    /// A read could not run or exited unsuccessfully.
    Failed,
    /// The reads printed nothing.
    Empty,
    /// The two reads printed different output for an unchanged wait.
    Unstable,
}

impl PlaybookWatchDryRunPlan {
    /// Runs the command twice. Blocking: call it outside the core lock.
    pub fn run(self) -> PlaybookWatchDryRun {
        let Some(first) = read_watch_output(&self.key) else {
            return PlaybookWatchDryRun::Failed;
        };
        std::thread::sleep(DRY_RUN_PAUSE);
        let Some(second) = read_watch_output(&self.key) else {
            return PlaybookWatchDryRun::Failed;
        };
        dry_run_outcome(&first, &second)
    }
}

fn dry_run_outcome(first: &[u8], second: &[u8]) -> PlaybookWatchDryRun {
    if first != second {
        return PlaybookWatchDryRun::Unstable;
    }
    let text = String::from_utf8_lossy(first);
    let excerpt = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if excerpt.is_empty() {
        return PlaybookWatchDryRun::Empty;
    }
    PlaybookWatchDryRun::Stable(bounded(&excerpt, SAMPLE_OUTPUT_MAX_BYTES))
}

impl PlaybookWatchDryRun {
    /// Why a proposal with this dry run is not shown, or `None` when it is.
    pub(crate) fn refusal(&self) -> Option<&'static str> {
        match self {
            Self::Stable(_) => None,
            Self::Failed => Some("the command failed on sampleReference"),
            Self::Empty => Some("the command printed nothing for sampleReference"),
            Self::Unstable => Some(
                "the command printed different output on two reads of the same wait; print only status or result fields, no timestamps or durations",
            ),
        }
    }
}

pub(crate) fn bounded(value: &str, limit: usize) -> String {
    let mut end = value.len().min(limit);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

/// The sentence that ties an approved watch to the step that proposed it.
fn step_watch_sentence(watch: &PlaybookWatch) -> String {
    format!(
        "While this step waits, TermLoop reads it with the Project watch `{}` ({}): name it with waitingOn kind watch.",
        watch.id, watch.title
    )
}

/// The watches some step of `configuration` names in its completion
/// criteria, read from `routines` (the step checks' prompts).
pub(crate) fn watches_in_use(
    configuration: &PlaybookConfiguration,
    routines: &[TrackerConfiguration],
) -> Vec<PlaybookWatch> {
    termloop_domain::playbook_watches_in_use(
        &configuration.watches,
        configuration.all_milestones().filter_map(|milestone| {
            routines
                .iter()
                .find(|routine| routine.id == milestone.routine_id)
                .map(|routine| routine.prompt.as_str())
        }),
    )
}

/// Refuses a watch a write adds or changes when it breaks a rule for new
/// watches. Watches kept unchanged are never re-judged.
pub(crate) fn admit_new_watches(
    next: &[PlaybookWatch],
    current: &[PlaybookWatch],
) -> Result<(), CoreError> {
    for watch in next.iter().filter(|watch| !current.contains(watch)) {
        if let Err(refusal) = watch.admission(next) {
            return Err(CoreError::InvalidParams(format!(
                "watches: `{}`: {}.",
                watch.id,
                refusal.guidance()
            )));
        }
    }
    Ok(())
}

impl CoreRuntime {
    /// The two sample reads of an evaluator's proposed watch, in the folder
    /// of the Task it evaluates. `None` when the proposal names no sample
    /// reference or its command cannot run with it.
    pub(crate) fn plan_playbook_watch_dry_run(
        &self,
        task_id: &str,
        watch: &PlaybookWatch,
        sample_reference: Option<&str>,
    ) -> Option<PlaybookWatchDryRunPlan> {
        let arguments =
            termloop_domain::watch_command_arguments(&watch.command, sample_reference?)?;
        let task = self.store.tasks().iter().find(|task| task.id == task_id)?;
        let project = self
            .store
            .projects()
            .iter()
            .find(|project| project.id == task.project_id)?;
        let cwd = watch_folder(task, &project.folder_path);
        Some(PlaybookWatchDryRunPlan {
            key: WatchKey { cwd, arguments },
        })
    }

    /// Adds one watch to the Project's Playbook, or replaces the watch with
    /// the same ID, and names it in `step_id`'s completion criteria so the
    /// step keeps it. Watches no step names are dropped in the same write.
    pub fn add_playbook_watch(
        &mut self,
        project_id: &str,
        watch: PlaybookWatch,
        step_id: Option<&str>,
        updated_at_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        if !watch.is_valid() {
            return Err(CoreError::InvalidParams("watch".into()));
        }
        let mut configuration = self
            .store
            .playbook_for_project(project_id)
            .cloned()
            .ok_or(CoreError::NotFound)?;
        let current_watches = configuration.watches.clone();
        match configuration
            .watches
            .iter_mut()
            .find(|current| current.id == watch.id)
        {
            Some(current) => *current = watch.clone(),
            None => configuration.watches.push(watch.clone()),
        }
        admit_new_watches(&configuration.watches, &current_watches)?;

        let mut routines = self.store.tracker_configurations().to_vec();
        let mut changed_routine = None;
        if let Some(step_id) = step_id {
            let routine_id = configuration
                .milestones
                .iter()
                .find(|milestone| milestone.id == step_id)
                .map(|milestone| milestone.routine_id.clone())
                .ok_or(CoreError::TrackerReportStale)?;
            let routine = routines
                .iter_mut()
                .find(|routine| routine.id == routine_id && routine.project_id == project_id)
                .ok_or_else(|| CoreError::Store("Playbook Routine is missing".into()))?;
            if !watch.is_named_in(&routine.prompt) {
                let prompt = format!(
                    "{}\n\n{}",
                    routine.prompt.trim_end(),
                    step_watch_sentence(&watch)
                );
                if prompt.len() > termloop_domain::TRACKER_PROMPT_MAX_BYTES {
                    return Err(CoreError::InvalidParams(
                        "the step's completion criteria have no room to name the watch".into(),
                    ));
                }
                routine.prompt = prompt;
                routine.generation = routine
                    .generation
                    .checked_add(1)
                    .ok_or(CoreError::RevisionConflict)?;
                routine.updated_at_epoch_ms = updated_at_epoch_ms;
                routine.pending_routine_findings = Vec::new();
                changed_routine = Some(routine.clone());
            }
        }
        configuration.watches = watches_in_use(&configuration, &routines);
        if !configuration.watches.contains(&watch) {
            return Err(CoreError::InvalidParams(
                "watch: no step names it in its completion criteria".into(),
            ));
        }
        if configuration.watches == current_watches && changed_routine.is_none() {
            return Ok(json!({
                "status": "unchanged",
                "playbookRevision": configuration.revision,
                "stateRevision": self.store.revision(),
            }));
        }
        let result = self.write_playbook_watches(
            configuration,
            changed_routine.into_iter().collect(),
            updated_at_epoch_ms,
        )?;
        Ok(json!({
            "status": "added",
            "playbookRevision": result,
            "stateRevision": self.store.revision(),
        }))
    }

    /// Drops every watch no step of its Playbook names any more, such as one
    /// approved before watches were tied to steps. Returns whether any
    /// Playbook changed.
    pub fn prune_unused_playbook_watches(&mut self, updated_at_epoch_ms: u64) -> bool {
        let routines = self.store.tracker_configurations();
        let pruned = self
            .store
            .playbook_configurations()
            .iter()
            .filter_map(|configuration| {
                let in_use = watches_in_use(configuration, routines);
                (in_use != configuration.watches).then(|| {
                    let mut pruned = configuration.clone();
                    pruned.watches = in_use;
                    pruned
                })
            })
            .collect::<Vec<_>>();
        // A refused write leaves the watch for the next pass; an unused watch
        // is never read, so keeping it a while longer changes nothing.
        let mut changed = false;
        for configuration in pruned {
            changed |= self
                .write_playbook_watches(configuration, Vec::new(), updated_at_epoch_ms)
                .is_ok();
        }
        changed
    }

    /// Stores `configuration` with its watches changed, as the next revision.
    fn write_playbook_watches(
        &mut self,
        mut configuration: PlaybookConfiguration,
        upsert_routines: Vec<TrackerConfiguration>,
        updated_at_epoch_ms: u64,
    ) -> Result<u64, CoreError> {
        configuration.revision = configuration
            .revision
            .checked_add(1)
            .ok_or(CoreError::RevisionConflict)?;
        configuration.updated_at_epoch_ms = updated_at_epoch_ms;
        if !configuration.is_valid() {
            return Err(CoreError::InvalidParams("watch".into()));
        }
        let changed_routine_ids = upsert_routines
            .iter()
            .map(|routine| routine.id.clone())
            .collect::<Vec<_>>();
        let expected_revision = self.store.revision();
        let configuration = self
            .store
            .apply_playbook(
                &self.write_authority,
                termloop_store::PlaybookApply {
                    configuration,
                    steward_configuration: None,
                    upsert_routines,
                    delete_routine_ids: Vec::new(),
                    progress_updates: Vec::new(),
                    progress_inserts: Vec::new(),
                    route_updates: Vec::new(),
                    progress_removals: Vec::new(),
                },
                expected_revision,
            )
            .map_err(crate::store_error)?;
        for routine_id in changed_routine_ids {
            self.tracker_runtime.cancel_tracker_check(&routine_id);
        }
        Ok(configuration.revision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dry_run_shows_only_stable_non_empty_output() {
        assert_eq!(
            dry_run_outcome(
                b"{\"status\": \"completed\"}\n",
                b"{\"status\": \"completed\"}\n"
            ),
            PlaybookWatchDryRun::Stable("{\"status\": \"completed\"}".into())
        );
        assert_eq!(dry_run_outcome(b" \n", b" \n"), PlaybookWatchDryRun::Empty);
        assert_eq!(
            dry_run_outcome(b"at 10:00:01", b"at 10:00:03"),
            PlaybookWatchDryRun::Unstable
        );
        let long = "x".repeat(400);
        let PlaybookWatchDryRun::Stable(excerpt) =
            dry_run_outcome(long.as_bytes(), long.as_bytes())
        else {
            panic!("stable output");
        };
        assert_eq!(excerpt.len(), SAMPLE_OUTPUT_MAX_BYTES);
    }

    #[test]
    fn a_proposed_watch_carries_its_sample_reference_and_nothing_else() {
        let (watch, sample) = parse_proposed_watch(json!({
            "id": "slot",
            "title": "Slot state",
            "command": "az webapp show -n {ref} --query state",
            "sampleReference": "app-1",
        }))
        .unwrap();
        assert_eq!(watch.id, "slot");
        assert_eq!(sample.as_deref(), Some("app-1"));
        assert!(
            parse_proposed_watch(json!({"id": "a", "title": "A", "command": "x", "extra": 1}))
                .is_err()
        );
    }
}
