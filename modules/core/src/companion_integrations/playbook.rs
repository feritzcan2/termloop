//! Durable current Project delivery Playbook commands and Steward brief writes.
//!
//! The Playbook is one user-owned document per Project: the ordered stages a
//! Task completes on its way to done. The Steward reads it as data and never
//! edits it. A Task's position is derived from current completion verdicts,
//! never stored itself.

use crate::runtime::step_trials::{StepWayDraft, replace_ways};
use crate::{CoreError, CoreRuntime, required_string, store_error};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use termloop_domain::{
    PlaybookActiveHours, PlaybookAgentAction, PlaybookConfiguration, PlaybookDeterministicCheck,
    PlaybookGateKind, PlaybookIndependentLines, PlaybookMilestone, PlaybookPipeline,
    PlaybookPosition, PlaybookPullRequestAction, PlaybookStepAction, PlaybookStepFixerJob,
    PlaybookStepProgress, PlaybookStepVerdict, PlaybookTaskRoute, RoutineActionHandling,
    RoutineTriggerMode, StewardConfiguration, TASK_STEWARD_BRIEF_MAX_BYTES, TaskStatus,
    TrackerConfiguration,
};
use termloop_store::PlaybookApply;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PlaybookUpdateDraft {
    project_id: String,
    active_pipeline_name: String,
    milestones: Vec<PlaybookMilestoneDraft>,
    saved_pipelines: Vec<PlaybookPipelineDraft>,
    /// Absent keeps the current window, so a client that predates it never
    /// clears one; `null` clears it.
    #[serde(default, deserialize_with = "present_value")]
    active_hours: Option<Option<PlaybookActiveHours>>,
    /// Absent keeps the current watches, so a client that predates them
    /// never clears them.
    #[serde(default)]
    watches: Option<Vec<termloop_domain::PlaybookWatch>>,
    /// Absent keeps the current limit; `null` returns to the default.
    #[serde(default, deserialize_with = "present_value")]
    max_step_entries: Option<Option<u32>>,
    /// Absent keeps the current path; `null` clears it.
    #[serde(default, deserialize_with = "present_value")]
    change_path: Option<Option<termloop_domain::PlaybookChangePath>>,
    /// Absent keeps the current setting.
    #[serde(default)]
    independent_lines: Option<bool>,
    expected_playbook_revision: u64,
    expected_revision: u64,
}

/// Refuses control, bidirectional, and invisible formatting characters in
/// the names a Playbook update writes: pipeline names, step titles and
/// approvers, and watch titles. A name the stored Playbook already has stays
/// accepted, so one saved before this rule can still be edited.
fn draft_display_text(
    draft: &PlaybookUpdateDraft,
    current: Option<&PlaybookConfiguration>,
) -> Result<(), CoreError> {
    let stored = current.map(stored_display_text).unwrap_or_default();
    let require = |field: &str, value: &str| {
        if stored.contains(value) {
            return Ok(());
        }
        crate::require_display_text(field, value)
    };
    require("activePipelineName", &draft.active_pipeline_name)?;
    let milestones = draft.milestones.iter().chain(
        draft
            .saved_pipelines
            .iter()
            .flat_map(|pipeline| pipeline.milestones.iter()),
    );
    for milestone in milestones {
        require("milestone title", &milestone.title)?;
        if let Some(approver) = &milestone.approver {
            require("milestone approver", approver)?;
        }
    }
    for pipeline in &draft.saved_pipelines {
        require("saved pipeline name", &pipeline.name)?;
    }
    for watch in draft.watches.iter().flatten() {
        require("watch title", &watch.title)?;
    }
    Ok(())
}

fn stored_display_text(playbook: &PlaybookConfiguration) -> HashSet<&str> {
    std::iter::once(playbook.active_pipeline_name.as_str())
        .chain(playbook.saved_pipelines.iter().map(|p| p.name.as_str()))
        .chain(playbook.watches.iter().map(|watch| watch.title.as_str()))
        .chain(
            playbook.all_milestones().flat_map(|step| {
                std::iter::once(step.title.as_str()).chain(step.approver.as_deref())
            }),
        )
        .collect()
}

/// Tells a present `null` apart from an absent field.
pub(crate) fn present_value<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PlaybookPipelineDraft {
    pub(crate) name: String,
    pub(crate) milestones: Vec<PlaybookMilestoneDraft>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PlaybookMilestoneDraft {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) gate: PlaybookGateKind,
    pub(crate) complete_when: String,
    pub(crate) while_waiting: PlaybookWhileWaitingDraft,
    pub(crate) retry_delay_seconds: u64,
    pub(crate) approver: Option<String>,
    /// Absent in snapshots written before deterministic checks existed.
    #[serde(default)]
    pub(crate) deterministic_check: Option<PlaybookDeterministicCheck>,
    /// Absent in snapshots and drafts written before Task Agent reports.
    #[serde(default)]
    pub(crate) agent_report: termloop_domain::PlaybookAgentReportPolicy,
    /// Absent in snapshots and drafts written before step send-backs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) rewind: Option<termloop_domain::PlaybookStepRewind>,
    /// Absent in snapshots and drafts written before the opt-in existed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) restart_on_new_pull_request: bool,
    /// Absent keeps what the stored step has, so a client that does not know
    /// it never ends the watch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) keep_watching: Option<bool>,
    /// Absent in snapshots and drafts written before per-step models, and
    /// for every step that follows the Project's evaluator settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) evaluator_models: Option<termloop_domain::PlaybookStepEvaluatorModels>,
    /// Absent for every step that names no Team agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) team_agent_id: Option<String>,
    /// Absent for every step without a fixer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) fixer_team_agent_id: Option<String>,
    /// Absent keeps the stored step's while it has a fixer; `null` removes it.
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) fixer_job: Option<Option<PlaybookStepFixerJob>>,
    /// Absent for every step that follows the Playbook's hours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) active_hours: Option<PlaybookActiveHours>,
    /// Absent for every step that hands only changed findings to the Steward.
    #[serde(default, skip_serializing_if = "steward_delivery_is_default")]
    pub(crate) steward_delivery: termloop_domain::PlaybookStewardDelivery,
    /// Absent for every step that sends its Task Agent nothing on arrival.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) on_enter: Option<termloop_domain::PlaybookStepOnEnter>,
    /// Both absent for every step that leaves in order and stays on a no.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) check_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "termloop_domain::PlaybookYesExit::is_default"
    )]
    pub(crate) on_yes: termloop_domain::PlaybookYesExit,
    #[serde(
        default,
        skip_serializing_if = "termloop_domain::PlaybookNoExit::is_default"
    )]
    pub(crate) on_no: termloop_domain::PlaybookNoExit,
    /// Absent keeps what the stored step does; an empty list removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) on_yes_actions: Option<Vec<PlaybookStepAction>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) on_no_actions: Option<Vec<PlaybookStepAction>>,
    /// Absent keeps what the stored step learnt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ways: Option<Vec<StepWayDraft>>,
}

fn steward_delivery_is_default(value: &termloop_domain::PlaybookStewardDelivery) -> bool {
    *value == termloop_domain::PlaybookStewardDelivery::default()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PlaybookWhileWaitingDraft {
    pub(crate) mode: RoutineActionHandling,
    pub(crate) instructions: String,
}

impl CoreRuntime {
    pub(crate) fn get_playbook(&self, params: Value) -> Result<Value, CoreError> {
        let project_id = required_string(&params, "projectId")?;
        if !self.project_exists(&project_id) {
            return Err(CoreError::NotFound);
        }
        Ok(json!({
            "playbook": self.playbook_value(&project_id)?,
            "stateRevision": self.store.revision(),
        }))
    }

    /// Returns the visible pipeline and stage that still own an internal
    /// on-demand Routine. Kept pipelines count exactly like the active one.
    pub(crate) fn playbook_step_holding_routine(
        &self,
        routine_id: &str,
    ) -> Option<(String, String)> {
        self.store
            .playbook_configurations()
            .iter()
            .find_map(|configuration| {
                configuration
                    .milestones
                    .iter()
                    .find(|milestone| milestone.routine_id == routine_id)
                    .map(|milestone| {
                        (
                            configuration.active_pipeline_name.clone(),
                            milestone.title.clone(),
                        )
                    })
                    .or_else(|| {
                        configuration.saved_pipelines.iter().find_map(|pipeline| {
                            pipeline
                                .milestones
                                .iter()
                                .find(|milestone| milestone.routine_id == routine_id)
                                .map(|milestone| (pipeline.name.clone(), milestone.title.clone()))
                        })
                    })
            })
    }

    /// Atomically replaces the Playbook and the internal on-demand checks each
    /// step owns. Random IDs are supplied by the server/platform boundary; Core
    /// decides which are actually consumed after reusing unchanged step checks.
    pub fn update_playbook(
        &mut self,
        params: Value,
        new_routine_ids: Vec<String>,
        updated_at_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        let draft: PlaybookUpdateDraft = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("playbook".into()))?;
        draft_display_text(&draft, self.store.playbook_for_project(&draft.project_id))?;
        if !self.project_exists(&draft.project_id) {
            return Err(CoreError::NotFound);
        }
        self.require_usable_team_agents(
            draft
                .milestones
                .iter()
                .chain(draft.saved_pipelines.iter().flat_map(|p| &p.milestones))
                .map(|step| {
                    (
                        step.title.as_str(),
                        step.team_agent_id.as_deref(),
                        step.fixer_team_agent_id.as_deref(),
                    )
                }),
        )?;
        let current = self.store.playbook_for_project(&draft.project_id).cloned();
        if current.as_ref().map_or(0, |value| value.revision) != draft.expected_playbook_revision {
            return Err(CoreError::RevisionConflict);
        }

        let has_steps = !draft.milestones.is_empty()
            || draft
                .saved_pipelines
                .iter()
                .any(|pipeline| !pipeline.milestones.is_empty());
        let steward_configuration = if has_steps {
            self.store
                .steward_configurations()
                .iter()
                .find(|configuration| {
                    configuration.project_id == draft.project_id && !configuration.enabled
                })
                .map(|current| {
                    let mut enabled = current.clone();
                    enabled.enabled = true;
                    enabled.executor_session_id = None;
                    enabled.generation = enabled
                        .generation
                        .checked_add(1)
                        .ok_or(CoreError::RevisionConflict)?;
                    enabled.updated_at_epoch_ms = updated_at_epoch_ms;
                    Ok::<StewardConfiguration, CoreError>(enabled)
                })
                .transpose()?
        } else {
            None
        };

        let current_steps = current
            .as_ref()
            .map(current_step_routines)
            .unwrap_or_default();
        let current_routines = self
            .store
            .tracker_configurations()
            .iter()
            .map(|routine| (routine.id.clone(), routine.clone()))
            .collect::<HashMap<_, _>>();
        let mut ids = new_routine_ids.into_iter();
        let mut reused = HashSet::new();
        let mut next_routine_ids = HashSet::new();
        let mut upsert_routines = Vec::new();
        let mut routines_changed = false;

        let (milestones, active_routines_changed) = materialize_pipeline(
            &draft.project_id,
            &draft.active_pipeline_name,
            &draft.milestones,
            &current_steps,
            &current_routines,
            &mut ids,
            &mut reused,
            &mut next_routine_ids,
            &mut upsert_routines,
            updated_at_epoch_ms,
        )?;
        routines_changed |= active_routines_changed;
        let mut saved_pipelines = Vec::with_capacity(draft.saved_pipelines.len());
        for pipeline in &draft.saved_pipelines {
            let (pipeline_milestones, changed) = materialize_pipeline(
                &draft.project_id,
                &pipeline.name,
                &pipeline.milestones,
                &current_steps,
                &current_routines,
                &mut ids,
                &mut reused,
                &mut next_routine_ids,
                &mut upsert_routines,
                updated_at_epoch_ms,
            )?;
            routines_changed |= changed;
            saved_pipelines.push(PlaybookPipeline {
                name: pipeline.name.clone(),
                milestones: pipeline_milestones,
            });
        }

        let current_owned_ids = current
            .as_ref()
            .into_iter()
            .flat_map(PlaybookConfiguration::all_milestones)
            .map(|milestone| milestone.routine_id.clone())
            .collect::<HashSet<_>>();
        let delete_routine_ids = current_owned_ids
            .difference(&next_routine_ids)
            .cloned()
            .collect::<Vec<_>>();
        routines_changed |= !delete_routine_ids.is_empty();

        let active_hours = match draft.active_hours {
            Some(hours) => hours,
            None => current
                .as_ref()
                .and_then(|value| value.active_hours.clone()),
        };
        let max_step_entries = match draft.max_step_entries {
            Some(max) => max,
            None => current.as_ref().and_then(|value| value.max_step_entries),
        };
        let change_path = match draft.change_path {
            Some(path) => path,
            None => current.as_ref().and_then(|value| value.change_path),
        };
        let independent_lines = draft
            .independent_lines
            .unwrap_or_else(|| {
                current
                    .as_ref()
                    .is_some_and(|value| value.independent_lines.is_some())
            })
            .then(|| match &current {
                Some(current) => current.independent_lines_with(&milestones, updated_at_epoch_ms),
                None => PlaybookIndependentLines::from(updated_at_epoch_ms),
            });
        if max_step_entries
            .is_some_and(|max| !(1..=termloop_domain::PLAYBOOK_STEP_ENTRIES_MAX).contains(&max))
        {
            return Err(CoreError::InvalidParams(format!(
                "maxStepEntries must be from 1 to {}",
                termloop_domain::PLAYBOOK_STEP_ENTRIES_MAX
            )));
        }
        let current_watches = current
            .as_ref()
            .map(|value| value.watches.clone())
            .unwrap_or_default();
        let watches = match draft.watches {
            Some(watches) => {
                super::playbook_watch_admission::admit_new_watches(&watches, &current_watches)?;
                watches
            }
            None => current_watches,
        };
        // A watch is a step's: one no step's completion criteria name is
        // dropped, since no evaluator would ever wait on it.
        let watches = termloop_domain::playbook_watches_in_use(
            &watches,
            upsert_routines
                .iter()
                .map(|routine| routine.prompt.as_str()),
        );
        let document_changed = current.as_ref().is_none_or(|value| {
            value.active_hours != active_hours
                || value.watches != watches
                || value.max_step_entries != max_step_entries
                || value.change_path != change_path
                || value.independent_lines != independent_lines
                || value.active_pipeline_name != draft.active_pipeline_name
                || value.milestones != milestones
                || value.saved_pipelines != saved_pipelines
        });
        if !document_changed && !routines_changed && steward_configuration.is_none() {
            if draft.expected_revision != self.store.revision() {
                return Err(CoreError::RevisionConflict);
            }
            let current = current.as_ref().ok_or(CoreError::NotFound)?;
            return Ok(json!({
                "playbook": playbook_projection(current, self.store.tracker_configurations())?,
                "stateRevision": self.store.revision(),
            }));
        }

        let revision = current.as_ref().map_or(Ok(1), |value| {
            value
                .revision
                .checked_add(1)
                .ok_or(CoreError::RevisionConflict)
        })?;
        let configuration = PlaybookConfiguration {
            project_id: draft.project_id,
            revision,
            active_pipeline_name: draft.active_pipeline_name,
            milestones,
            saved_pipelines,
            active_hours,
            updated_at_epoch_ms,
            watches,
            max_step_entries,
            change_path,
            independent_lines,
        };
        // Named before the document's own bounds, which could only say that
        // something about it is wrong. Kept pipelines are checked too: one
        // that cannot be walked would only break once it is switched to.
        if let Some(problem) = std::iter::once(&configuration.milestones)
            .chain(configuration.saved_pipelines.iter().map(|p| &p.milestones))
            .find_map(|milestones| {
                if configuration.independent_lines.is_some() {
                    termloop_domain::playbook_lines_problem(milestones)
                } else {
                    termloop_domain::playbook_exit_problem(milestones)
                }
            })
        {
            return Err(CoreError::PlaybookExitInvalid(problem));
        }
        if let Some(step) = configuration.all_milestones().find(|step| {
            termloop_domain::playbook_no_waits_and_leaves(&step.on_no, &step.on_no_actions)
        }) {
            return Err(CoreError::InvalidParams(format!(
                "step \"{}\": a change can only wait there for a pull request when a no keeps it at the step; use onNo stay, or waits false",
                step.title
            )));
        }
        if let Some(problem) = std::iter::once(&configuration.milestones)
            .chain(configuration.saved_pipelines.iter().map(|p| &p.milestones))
            .find_map(|milestones| termloop_domain::playbook_continues_step_problem(milestones))
        {
            return Err(CoreError::InvalidParams(problem));
        }
        if !configuration.is_valid() {
            return Err(CoreError::InvalidParams("playbook".into()));
        }
        self.admit_agent_actions(current.as_ref(), &configuration)?;
        // The document bounds a zone name; only the time zone database knows
        // whether one exists.
        if configuration
            .active_hours
            .iter()
            .chain(
                configuration
                    .all_milestones()
                    .filter_map(|milestone| milestone.active_hours.as_ref()),
            )
            .any(|hours| !termloop_platform::time_zone_is_known(&hours.time_zone))
        {
            return Err(CoreError::InvalidParams("activeHours".into()));
        }
        let progress_updates = current
            .as_ref()
            .map(|current| {
                self.rescheduled_step_answers(
                    current,
                    &configuration.milestones,
                    &current_routines,
                    &upsert_routines,
                    updated_at_epoch_ms,
                )
            })
            .unwrap_or_default();
        let (route_updates, progress_removals) = current
            .as_ref()
            .map(|current| self.routes_after_update(current, &configuration))
            .unwrap_or_default();
        let progress_inserts = current
            .as_ref()
            .map(|current| {
                self.passes_for_steps_added_behind_tasks(
                    current,
                    &configuration,
                    &route_updates,
                    updated_at_epoch_ms,
                )
            })
            .unwrap_or_default();
        let progress_updates = progress_updates
            .into_iter()
            .filter(|update| {
                !progress_removals.iter().any(|(task_id, milestone_id)| {
                    *task_id == update.task_id && *milestone_id == update.milestone_id
                })
            })
            .collect();
        let changed_routine_ids = upsert_routines
            .iter()
            .filter(|routine| current_routines.get(&routine.id) != Some(routine))
            .map(|routine| routine.id.clone())
            .collect::<Vec<_>>();
        let configuration = self
            .store
            .apply_playbook(
                &self.write_authority,
                PlaybookApply {
                    configuration,
                    steward_configuration,
                    upsert_routines,
                    delete_routine_ids: delete_routine_ids.clone(),
                    progress_updates,
                    progress_inserts,
                    route_updates,
                    progress_removals,
                },
                draft.expected_revision,
            )
            .map_err(store_error)?;
        // Trying a proposed change leaves the checks that run alone.
        if !self.workflow_assistant.is_trying() {
            for routine_id in delete_routine_ids {
                self.tracker_runtime.remove_tracker(&routine_id);
            }
            for routine_id in changed_routine_ids {
                self.tracker_runtime.cancel_tracker_check(&routine_id);
            }
        }
        Ok(json!({
            "playbook": playbook_projection(&configuration, self.store.tracker_configurations())?,
            "stateRevision": self.store.revision(),
        }))
    }

    /// Passes for steps this save adds behind where a Task already stands.
    ///
    /// A Task's position is the first step it has not passed, so a new step
    /// inserted before that position would send the Task back and ask about a
    /// stage it is already past. Such a step counts as passed for every Task
    /// that has started the pipeline, and every new step counts as passed for
    /// a Task that had finished it. A Task that has not passed any step yet is
    /// asked new steps normally, and the user can still move a Task back.
    ///
    /// Independent lines each say this for themselves, and a line that is new
    /// has nothing behind a Task yet. `routes` are the paths this save gives.
    fn passes_for_steps_added_behind_tasks(
        &self,
        current: &PlaybookConfiguration,
        next: &PlaybookConfiguration,
        routes: &[PlaybookTaskRoute],
        decided_at_epoch_ms: u64,
    ) -> Vec<PlaybookStepProgress> {
        let next_milestones = &next.milestones;
        let same_step = |left: &PlaybookMilestone, right: &PlaybookMilestone| {
            left.id == right.id && left.routine_id == right.routine_id
        };
        let added = next_milestones
            .iter()
            .enumerate()
            .filter(|(_, next)| !current.milestones.iter().any(|old| same_step(old, next)))
            .filter(|(index, _)| {
                next.independent_lines.is_none()
                    || next.lines().iter().any(|line| {
                        line.contains(*index)
                            && (!line.starts_on_branch
                                || current
                                    .milestones
                                    .iter()
                                    .any(|old| same_step(old, &next_milestones[line.start])))
                    })
            })
            .collect::<Vec<_>>();
        if added.is_empty() {
            return Vec::new();
        }
        // Independent lines are compared one by one; every other save looks at
        // the one chain.
        let by_line = current.independent_lines.is_some() && next.independent_lines.is_some();
        let has_path = |task_id: &str, line_start: Option<&str>| {
            // A Task with a path of its own never walks by order.
            self.store
                .playbook_line_route(task_id, line_start)
                .is_some()
                || routes.iter().any(|route| {
                    route.task_id == task_id
                        && (!by_line || route.line_start.as_deref() == line_start)
                })
        };
        let mut inserts = Vec::new();
        for standing in self.pipeline_standings(current) {
            let task = standing.task;
            let (old_steps, range) = if by_line {
                let key = standing.line.key(&current.milestones);
                let Some(line) = next
                    .lines()
                    .into_iter()
                    .find(|line| line.key(next_milestones) == key)
                else {
                    continue;
                };
                (standing.line.start..standing.line.end, line.start..line.end)
            } else if standing.line.start == 0 {
                (0..current.milestones.len(), 0..next_milestones.len())
            } else {
                continue;
            };
            let line_start = by_line
                .then(|| standing.line.key(&current.milestones))
                .flatten();
            if has_path(&task.id, line_start) {
                continue;
            }
            // Where the Task stands in the next pipeline: before the first kept
            // step it has not passed. A finished Task stands past every step.
            let position = if by_line {
                standing.position
            } else {
                termloop_domain::pipeline_position(&current.milestones, &standing.answers)
            };
            let standing_at = match position {
                PlaybookPosition::Done | PlaybookPosition::Stopped => range.end,
                PlaybookPosition::At(index) if index == old_steps.start => continue,
                PlaybookPosition::At(index) => {
                    let Some(at) =
                        current.milestones[index..old_steps.end]
                            .iter()
                            .find_map(|old| {
                                next_milestones[range.clone()]
                                    .iter()
                                    .position(|next| same_step(old, next))
                            })
                    else {
                        continue;
                    };
                    range.start + at
                }
            };
            for (index, milestone) in &added {
                if range.start <= *index && *index < standing_at {
                    inserts.push(PlaybookStepProgress {
                        reviewed_head_oid: None,
                        hand_decision: None,
                        reading_only: false,
                        task_id: task.id.clone(),
                        milestone_id: milestone.id.clone(),
                        routine_id: milestone.routine_id.clone(),
                        verdict: PlaybookStepVerdict::Passed,
                        evidence:
                            "Added to the pipeline after this Task had already moved past it."
                                .into(),
                        decided_at_epoch_ms,
                        next_attempt_at_epoch_ms: None,
                        evaluator: termloop_domain::PlaybookStepEvaluator::Routine,
                        deterministic_fallback: None,
                        rewind_count: 0,
                        pull_request_number: None,
                        due_at_epoch_ms: None,
                        steward_request: None,
                        steward_request_count: 0,
                        on_enter_sent_at_epoch_ms: None,
                        backoff_delay_ms: None,
                        waiting_on: None,
                        waiting_since_epoch_ms: None,
                        answered_for: None,
                        technical_error: None,
                    });
                }
            }
        }
        inserts
    }

    /// The waiting answers an edited step must reschedule. Passed answers are
    /// never touched: editing a step does not undo work a Task already did.
    /// A changed question (completion condition, gate, approver, or
    /// deterministic check) is asked
    /// again right away; a changed delay moves the next attempt to the new
    /// delay after the answer was given.
    fn rescheduled_step_answers(
        &self,
        current: &PlaybookConfiguration,
        next_milestones: &[PlaybookMilestone],
        current_routines: &HashMap<String, TrackerConfiguration>,
        next_routines: &[TrackerConfiguration],
        updated_at_epoch_ms: u64,
    ) -> Vec<PlaybookStepProgress> {
        let project_task_ids = self
            .store
            .tasks()
            .iter()
            .filter(|task| task.project_id == current.project_id)
            .map(|task| task.id.as_str())
            .collect::<HashSet<_>>();
        let mut updates = Vec::new();
        for next in next_milestones {
            let Some(previous) = current.milestones.iter().find(|milestone| {
                milestone.id == next.id && milestone.routine_id == next.routine_id
            }) else {
                continue;
            };
            let previous_prompt = current_routines
                .get(&next.routine_id)
                .map(|routine| routine.prompt.as_str());
            let next_prompt = next_routines
                .iter()
                .find(|routine| routine.id == next.routine_id)
                .map(|routine| routine.prompt.as_str());
            let ask_again = previous.gate != next.gate
                || previous.approver != next.approver
                || previous.deterministic_check != next.deterministic_check
                || previous.rewind != next.rewind
                || previous.on_no != next.on_no
                || previous_prompt != next_prompt;
            if !ask_again && previous.retry_delay_seconds == next.retry_delay_seconds {
                continue;
            }
            for answer in self.store.playbook_step_progress() {
                if answer.milestone_id != next.id
                    || answer.routine_id != next.routine_id
                    || answer.verdict == PlaybookStepVerdict::Passed
                    || !project_task_ids.contains(answer.task_id.as_str())
                {
                    continue;
                }
                let next_attempt = if ask_again {
                    answer
                        .next_attempt_at_epoch_ms
                        .map_or(updated_at_epoch_ms, |due| due.min(updated_at_epoch_ms))
                } else {
                    answer
                        .decided_at_epoch_ms
                        .saturating_add(next.retry_delay_seconds.saturating_mul(1_000))
                };
                if answer.next_attempt_at_epoch_ms != Some(next_attempt) {
                    updates.push(PlaybookStepProgress {
                        next_attempt_at_epoch_ms: Some(next_attempt),
                        ..answer.clone()
                    });
                }
            }
        }
        updates
    }

    /// Steward-facing read of the current Playbook. The caller's Project scope
    /// comes from its authenticated principal, never from arguments.
    ///
    /// The result is a bounded MCP text result, so it carries only what one
    /// Steward decision needs rather than the whole document and history:
    /// - a step's full `completeWhen` and `whileWaiting.instructions` only
    ///   where an open Task waits, or when the caller names it in
    ///   `detail_milestone_ids`;
    /// - per step, only the current answer of each Task waiting there, plus
    ///   the IDs of open Tasks that passed it. Answers of closed or archived
    ///   Tasks and passed-step evidence stay in state but would otherwise grow
    ///   this result with every finished Task.
    pub fn playbook_projection_for_executor(
        &self,
        project_id: &str,
        detail_milestone_ids: &[String],
    ) -> Result<Value, CoreError> {
        if !self.project_exists(project_id) {
            return Err(CoreError::NotFound);
        }
        let mut playbook =
            crate::without_outside_instructions("playbook.get", self.playbook_value(project_id)?);
        let mut runtime = self.playbook_runtime(json!({"projectId": project_id}))?;
        let open_task_ids = self
            .store
            .tasks()
            .iter()
            .filter(|task| {
                task.project_id == project_id
                    && task.status == TaskStatus::Open
                    && task.archived_at_epoch_ms.is_none()
            })
            .map(|task| task.id.as_str())
            .collect::<HashSet<_>>();
        let known = playbook["milestones"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|milestone| milestone["id"].as_str())
            .collect::<HashSet<_>>();
        if detail_milestone_ids
            .iter()
            .any(|id| !known.contains(id.as_str()))
        {
            return Err(CoreError::InvalidParams("milestoneIds".into()));
        }
        // Actions are done by TermLoop alone. Each Task's path and entry counts would grow this bounded result; why
        // one stopped is what a decision needs.
        if let Some(runtime) = runtime.as_object_mut() {
            runtime.remove("taskRoutes");
            runtime.remove("actionRuns");
            runtime.remove("stepTrials");
            runtime.remove("actionTrials");
        }
        // Whoever decides about a step needs every Task that stands there, in
        // whatever line; the lines themselves would grow the result again.
        let lines = runtime
            .as_object_mut()
            .and_then(|runtime| runtime.remove("taskLines"));
        for task in lines.iter().flat_map(|lines| lines.as_array()).flatten() {
            let here = task["lines"].as_array().into_iter().flatten();
            for step_id in here
                .filter(|line| line["state"] == "at")
                .map(|line| &line["milestoneId"])
            {
                let step = runtime["steps"]
                    .as_array_mut()
                    .into_iter()
                    .flatten()
                    .find(|step| step["milestoneId"] == *step_id);
                if let Some(waiting) = step.and_then(|step| step["waitingTaskIds"].as_array_mut())
                    && !waiting.contains(&task["taskId"])
                {
                    waiting.push(task["taskId"].clone());
                }
            }
        }
        let mut detailed = detail_milestone_ids.iter().cloned().collect::<HashSet<_>>();
        for step in runtime["steps"].as_array_mut().into_iter().flatten() {
            compact_executor_runtime_step(step, &open_task_ids);
            if step["waitingTaskIds"]
                .as_array()
                .is_some_and(|waiting| !waiting.is_empty())
                && let Some(id) = step["milestoneId"].as_str()
            {
                detailed.insert(id.to_owned());
            }
        }
        for milestone in playbook["milestones"].as_array_mut().into_iter().flatten() {
            compact_executor_milestone(milestone, &detailed);
        }
        // Saved pipelines are inactive; nobody stands on their steps.
        for pipeline in playbook["savedPipelines"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            for milestone in pipeline["milestones"].as_array_mut().into_iter().flatten() {
                compact_executor_milestone(milestone, &HashSet::new());
            }
        }
        Ok(json!({
            "playbook": playbook,
            "runtime": runtime,
            "stateRevision": self.store.revision(),
        }))
    }

    /// Replaces the one current Steward brief on a same-Project active Task.
    /// Replace-only with a document-revision CAS; never an appended diary.
    pub fn set_steward_task_brief(
        &mut self,
        steward_session_id: &str,
        project_id: &str,
        task_id: &str,
        brief_markdown: String,
        expected_brief_revision: u64,
        updated_at_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        self.authorize_steward_task_execution(steward_session_id, project_id, task_id)?;
        self.ensure_task_active(task_id)?;
        if brief_markdown.len() > TASK_STEWARD_BRIEF_MAX_BYTES
            || (!brief_markdown.is_empty() && brief_markdown.trim().is_empty())
        {
            return Err(CoreError::InvalidParams("briefMarkdown".into()));
        }
        let task = self
            .store
            .update_task_steward_brief(
                &self.write_authority,
                task_id,
                brief_markdown,
                expected_brief_revision,
                updated_at_epoch_ms,
            )
            .map_err(store_error)?;
        Ok(json!({
            "taskId": task.id,
            "status": "updated",
            "briefRevision": task.steward_brief_revision,
        }))
    }

    pub(crate) fn playbook_value(&self, project_id: &str) -> Result<Value, CoreError> {
        self.store
            .playbook_for_project(project_id)
            .map(|playbook| playbook_projection(playbook, self.store.tracker_configurations()))
            .transpose()
            .map(|playbook| playbook.unwrap_or(Value::Null))
    }
}

fn current_step_routines(
    playbook: &PlaybookConfiguration,
) -> HashMap<(String, String), PlaybookMilestone> {
    let mut values = HashMap::new();
    for milestone in &playbook.milestones {
        values.insert(
            (playbook.active_pipeline_name.clone(), milestone.id.clone()),
            milestone.clone(),
        );
    }
    for pipeline in &playbook.saved_pipelines {
        for milestone in &pipeline.milestones {
            values.insert(
                (pipeline.name.clone(), milestone.id.clone()),
                milestone.clone(),
            );
        }
    }
    values
}

#[allow(clippy::too_many_arguments)]
fn materialize_pipeline(
    project_id: &str,
    pipeline_name: &str,
    drafts: &[PlaybookMilestoneDraft],
    current_steps: &HashMap<(String, String), PlaybookMilestone>,
    current_routines: &HashMap<String, TrackerConfiguration>,
    generated_ids: &mut impl Iterator<Item = String>,
    reused_ids: &mut HashSet<String>,
    next_routine_ids: &mut HashSet<String>,
    upsert_routines: &mut Vec<TrackerConfiguration>,
    updated_at_epoch_ms: u64,
) -> Result<(Vec<PlaybookMilestone>, bool), CoreError> {
    let mut milestones = Vec::with_capacity(drafts.len());
    let mut changed = false;
    for draft in drafts {
        let prompt = step_check_prompt(&draft.complete_when)?;
        let steward_instructions =
            step_steward_instructions(&draft.while_waiting.instructions, draft.while_waiting.mode)?;
        let name = bounded_check_name(&draft.title);
        let current_milestone = current_steps.get(&(pipeline_name.to_owned(), draft.id.clone()));
        // A step keeps its check across every edit. The check's identity is
        // what its Tasks' answers point at, so replacing it would silently
        // send every Task that passed this step back to it. Editing what the
        // check asks bumps its generation instead, which retires any claim
        // still running against the old question.
        let reusable = current_milestone.and_then(|milestone| {
            let routine = current_routines.get(&milestone.routine_id)?;
            (routine.project_id == project_id
                && routine.trigger_mode == RoutineTriggerMode::OnDemand
                && !reused_ids.contains(&routine.id))
            .then_some((milestone, routine))
        });
        let (routine_id, configuration) = if let Some((milestone, current)) = reusable {
            reused_ids.insert(current.id.clone());
            let unchanged = current.enabled
                && milestone.gate == draft.gate
                && milestone.approver == draft.approver
                && milestone.deterministic_check == draft.deterministic_check
                && milestone.rewind == draft.rewind
                && milestone.on_no == draft.on_no
                && milestone.restart_on_new_pull_request == draft.restart_on_new_pull_request
                && current.name == name
                && current.prompt == prompt
                && current.steward_instructions == steward_instructions
                && current.action_handling == draft.while_waiting.mode;
            let configuration = if unchanged {
                current.clone()
            } else {
                changed = true;
                TrackerConfiguration {
                    name,
                    prompt,
                    steward_instructions,
                    action_handling: draft.while_waiting.mode,
                    enabled: true,
                    generation: current
                        .generation
                        .checked_add(1)
                        .ok_or(CoreError::RevisionConflict)?,
                    updated_at_epoch_ms,
                    pending_routine_findings: Vec::new(),
                    ..current.clone()
                }
            };
            (current.id.clone(), configuration)
        } else {
            changed = true;
            let routine_id = generated_ids
                .next()
                .ok_or_else(|| CoreError::InvalidParams("milestones".into()))?;
            reused_ids.insert(routine_id.clone());
            (
                routine_id.clone(),
                TrackerConfiguration {
                    id: routine_id,
                    project_id: project_id.to_owned(),
                    trigger_mode: RoutineTriggerMode::OnDemand,
                    name,
                    prompt,
                    steward_instructions,
                    enabled: true,
                    schedule_interval_seconds: 60,
                    generation: 1,
                    context_markdown: String::new(),
                    context_revision: 1,
                    recent_source_keys: Vec::new(),
                    related_task_ids: Vec::new(),
                    action_handling: draft.while_waiting.mode,
                    pending_routine_findings: Vec::new(),
                    last_check_started_at_epoch_ms: None,
                    last_attempt_at_epoch_ms: None,
                    last_successful_report_at_epoch_ms: None,
                    updated_at_epoch_ms,
                },
            )
        };
        next_routine_ids.insert(routine_id.clone());
        let asked = configuration.prompt.clone();
        upsert_routines.push(configuration);
        let mut milestone = PlaybookMilestone {
            id: draft.id.clone(),
            title: draft.title.clone(),
            gate: draft.gate,
            routine_id,
            retry_delay_seconds: draft.retry_delay_seconds,
            approver: draft.approver.clone(),
            deterministic_check: draft.deterministic_check.clone(),
            agent_report: draft.agent_report,
            rewind: draft.rewind.clone(),
            restart_on_new_pull_request: draft.restart_on_new_pull_request,
            keep_watching: draft
                .keep_watching
                .unwrap_or_else(|| current_milestone.is_some_and(|step| step.keep_watching)),
            evaluator_models: draft.evaluator_models.clone(),
            team_agent_id: draft.team_agent_id.clone(),
            fixer_team_agent_id: draft.fixer_team_agent_id.clone(),
            fixer_job: match &draft.fixer_job {
                Some(job) => job.clone(),
                None => current_milestone.and_then(|step| step.fixer_job.clone()),
            }
            .filter(|_| draft.fixer_team_agent_id.is_some()),
            active_hours: draft.active_hours.clone(),
            steward_delivery: draft.steward_delivery,
            on_enter: draft.on_enter.clone(),
            check_id: draft.check_id.clone(),
            on_yes: draft.on_yes.clone(),
            on_no: draft.on_no.clone(),
            on_yes_actions: step_actions(
                "onYesActions",
                draft,
                draft.on_yes_actions.as_deref(),
                current_milestone.map(|step| &step.on_yes_actions),
            )?,
            on_no_actions: step_actions(
                "onNoActions",
                draft,
                draft.on_no_actions.as_deref(),
                current_milestone.map(|step| &step.on_no_actions),
            )?,
            trials: current_milestone.map_or_else(Vec::new, |step| step.trials.clone()),
        };
        if let Some(ways) = &draft.ways {
            replace_ways(&mut milestone, &asked, ways, updated_at_epoch_ms)?;
        }
        milestones.push(milestone);
    }
    Ok((milestones, changed))
}

/// One answer's actions as they are stored: the drafted ones, else those the
/// step has.
fn step_actions(
    field: &str,
    step: &PlaybookMilestoneDraft,
    drafted: Option<&[PlaybookStepAction]>,
    current: Option<&Vec<PlaybookStepAction>>,
) -> Result<Vec<PlaybookStepAction>, CoreError> {
    let Some(drafted) = drafted else {
        return Ok(current.cloned().unwrap_or_default());
    };
    let actions = drafted
        .iter()
        .map(|action| match action {
            PlaybookStepAction::Comment { text } => PlaybookStepAction::Comment {
                text: text.replace("\r\n", "\n"),
            },
            PlaybookStepAction::Agent(action) => PlaybookStepAction::Agent(PlaybookAgentAction {
                name: action.name.trim().to_owned(),
                instructions: action.instructions.replace("\r\n", "\n").trim().to_owned(),
                ..action.clone()
            }),
            PlaybookStepAction::PullRequest(action) => {
                PlaybookStepAction::PullRequest(PlaybookPullRequestAction {
                    name: action.name.trim().to_owned(),
                    instructions: action.instructions.replace("\r\n", "\n").trim().to_owned(),
                    ..action.clone()
                })
            }
        })
        .collect::<Vec<_>>();
    match termloop_domain::playbook_actions_problem(&actions) {
        None => Ok(actions),
        Some(problem) => Err(CoreError::InvalidParams(format!(
            "{field} of step \"{}\": {problem}",
            step.title
        ))),
    }
}

fn step_check_prompt(instructions: &str) -> Result<String, CoreError> {
    if !instructions.is_empty() {
        return Ok(instructions.to_owned());
    }
    termloop_invocation::tracker_assignment_prompt(
        termloop_invocation::ExecutorRole::StepCheckTracker,
    )
    .map(|prompt| prompt.delivered_preview().to_owned())
    .map_err(|error| CoreError::Terminal(error.to_string()))
}

fn step_steward_instructions(
    instructions: &str,
    action_handling: RoutineActionHandling,
) -> Result<String, CoreError> {
    if instructions.len() > termloop_domain::TRACKER_PROMPT_MAX_BYTES
        || (!instructions.is_empty() && instructions.trim().is_empty())
        || (action_handling != RoutineActionHandling::Off && instructions.trim().is_empty())
    {
        return Err(CoreError::InvalidParams("playbook".into()));
    }
    Ok(instructions.to_owned())
}

fn bounded_check_name(title: &str) -> String {
    let mut value = String::new();
    for character in title.trim().chars() {
        if value.len() + character.len_utf8() > termloop_domain::TRACKER_NAME_MAX_BYTES {
            break;
        }
        value.push(character);
    }
    value
}

/// Keeps a step's long prose only when it is in `detailed`; otherwise the
/// Steward still sees the step's identity, gate, and `whileWaiting.mode`.
fn compact_executor_milestone(milestone: &mut Value, detailed: &HashSet<String>) {
    if milestone["id"]
        .as_str()
        .is_some_and(|id| detailed.contains(id))
    {
        return;
    }
    if let Some(fields) = milestone.as_object_mut() {
        fields.remove("completeWhen");
        fields.insert("definitionOmitted".into(), Value::Bool(true));
    }
    if let Some(while_waiting) = milestone["whileWaiting"].as_object_mut() {
        while_waiting.remove("instructions");
    }
}

/// Replaces a runtime step's answer history with the current answer of each
/// Task waiting there and the IDs of open Tasks that passed it.
fn compact_executor_runtime_step(step: &mut Value, open_task_ids: &HashSet<&str>) {
    let waiting = step["waitingTaskIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect::<HashSet<_>>();
    let Value::Array(progress) = step["progress"].take() else {
        return;
    };
    let mut current = Vec::new();
    let mut passed_task_ids = Vec::new();
    for entry in progress {
        let Some(task_id) = entry["taskId"].as_str().map(str::to_owned) else {
            continue;
        };
        if waiting.contains(&task_id) {
            current.push(entry);
        } else if open_task_ids.contains(task_id.as_str()) && entry["verdict"] == "passed" {
            passed_task_ids.push(Value::String(task_id));
        }
    }
    step["progress"] = Value::Array(current);
    step["passedTaskIds"] = Value::Array(passed_task_ids);
}

fn playbook_projection(
    configuration: &PlaybookConfiguration,
    routines: &[TrackerConfiguration],
) -> Result<Value, CoreError> {
    let milestone = |value: &PlaybookMilestone| -> Result<Value, CoreError> {
        let routine = routines
            .iter()
            .find(|routine| {
                routine.id == value.routine_id && routine.project_id == configuration.project_id
            })
            .ok_or_else(|| CoreError::Store("Playbook Routine is missing".into()))?;
        let mut projected = json!({
            "id": value.id,
            "title": value.title,
            "gate": value.gate,
            "routineId": value.routine_id,
            "retryDelaySeconds": value.retry_delay_seconds,
            "completeWhen": routine.prompt,
            "whileWaiting": {
                "mode": routine.action_handling,
                "instructions": routine.steward_instructions,
            },
            "approver": value.approver,
            "deterministicCheck": value.deterministic_check,
            "agentReport": value.agent_report,
            "rewind": value.rewind,
            "restartOnNewPullRequest": value.restart_on_new_pull_request,
            "evaluatorModels": value.evaluator_models,
            "activeHours": value.active_hours,
            "stewardDelivery": value.steward_delivery,
        });
        if value.keep_watching {
            projected["keepWatching"] = json!(true);
        }
        if let Some(team_agent_id) = &value.team_agent_id {
            projected["teamAgentId"] = json!(team_agent_id);
        }
        if let Some(fixer) = &value.fixer_team_agent_id {
            projected["fixerTeamAgentId"] = json!(fixer);
        }
        if let Some(job) = &value.fixer_job {
            projected["fixerJob"] = json!(job);
        }
        // The schema has no null for `onEnter`: a step without one omits it.
        if let Some(on_enter) = &value.on_enter {
            projected["onEnter"] = json!(on_enter);
        }
        if let Some(check_id) = &value.check_id {
            projected["checkId"] = json!(check_id);
        }
        if !value.on_yes.is_default() {
            projected["onYes"] = json!(value.on_yes);
        }
        if !value.on_no.is_default() {
            projected["onNo"] = json!(value.on_no);
        }
        if !value.on_yes_actions.is_empty() {
            projected["onYesActions"] = json!(value.on_yes_actions);
        }
        if !value.on_no_actions.is_empty() {
            projected["onNoActions"] = json!(value.on_no_actions);
        }
        if !value.trials.is_empty() {
            projected["trials"] = json!(CoreRuntime::step_learning(value));
        }
        Ok(projected)
    };
    let milestones = configuration
        .milestones
        .iter()
        .map(milestone)
        .collect::<Result<Vec<_>, _>>()?;
    let saved_pipelines = configuration
        .saved_pipelines
        .iter()
        .map(|pipeline| {
            Ok(json!({
                "name": pipeline.name,
                "milestones": pipeline
                    .milestones
                    .iter()
                    .map(milestone)
                    .collect::<Result<Vec<_>, CoreError>>()?,
            }))
        })
        .collect::<Result<Vec<_>, CoreError>>()?;
    let mut projected = json!({
        "projectId": configuration.project_id,
        "revision": configuration.revision,
        "activePipelineName": configuration.active_pipeline_name,
        "milestones": milestones,
        "savedPipelines": saved_pipelines,
        "activeHours": configuration.active_hours,
        "watches": configuration.watches,
        "updatedAtEpochMs": configuration.updated_at_epoch_ms,
    });
    if let Some(max) = configuration.max_step_entries {
        projected["maxStepEntries"] = json!(max);
    }
    if let Some(path) = configuration.change_path {
        projected["changePath"] = json!(path);
    }
    if configuration.independent_lines.is_some() {
        projected["independentLines"] = json!(true);
    }
    Ok(projected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use termloop_domain::{
        PlaybookGateKind, RoutineTriggerMode, StewardAgentId, TrackerConfiguration,
    };
    use termloop_store::{Store, issue_core_write_authority_for_composition};
    use termloop_terminal::TerminalService;

    fn runtime_with_empty_project() -> (std::path::PathBuf, std::path::PathBuf, CoreRuntime, String)
    {
        let path = std::env::temp_dir().join(format!(
            "termloop-core-playbook-{}-{}.json",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let folder = path.with_extension("project");
        std::fs::create_dir_all(&folder).unwrap();
        let mut runtime = CoreRuntime::new(
            Store::open(&path).unwrap(),
            issue_core_write_authority_for_composition(),
            TerminalService::default(),
            1,
        )
        .unwrap();
        let project_id = runtime
            .handle("project.create", json!({"name":"Demo","folderPath":folder}))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        (path, folder, runtime, project_id)
    }

    fn runtime_with_project() -> (std::path::PathBuf, std::path::PathBuf, CoreRuntime, String) {
        let (path, folder, mut runtime, project_id) = runtime_with_empty_project();
        install_step_routine(&mut runtime, &project_id);
        (path, folder, runtime, project_id)
    }

    fn milestone_value() -> Value {
        json!({
            "id": "pr-approved",
            "title": "PR approved",
            "gate": "human",
            "retryDelaySeconds": 600,
            "completeWhen": "PR review projection shows an approval.",
            "whileWaiting": {"mode":"off","instructions":""},
            "approver": "ferit"
        })
    }

    fn document_milestone_value() -> Value {
        json!({
            "id": "pr-approved",
            "title": "PR approved",
            "gate": "human",
            "routineId": "routine-pr",
            "retryDelaySeconds": 600,
            "completeWhen": "Check the Task's pull request.",
            "whileWaiting": {"mode":"off","instructions":""},
            "approver": "ferit"
        })
    }

    fn apply_playbook(
        runtime: &mut CoreRuntime,
        mut params: Value,
        updated_at_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        params["expectedRevision"] = json!(runtime.state_revision());
        runtime.update_playbook(
            params,
            (0..32)
                .map(|index| format!("generated-routine-{updated_at_epoch_ms}-{index}"))
                .collect(),
            updated_at_epoch_ms,
        )
    }

    /// A step may only name a Routine that already exists in its Project, so
    /// the fixture Project owns the on-demand Routine first.
    fn install_step_routine(runtime: &mut CoreRuntime, project_id: &str) {
        let revision = runtime.state_revision();
        runtime
            .store
            .set_tracker_configuration(
                &runtime.write_authority,
                TrackerConfiguration {
                    id: "routine-pr".into(),
                    project_id: project_id.to_owned(),
                    trigger_mode: RoutineTriggerMode::OnDemand,
                    name: "PR checker".into(),
                    prompt: "Check the Task's pull request.".into(),
                    steward_instructions: String::new(),
                    enabled: true,
                    schedule_interval_seconds: 300,
                    generation: 1,
                    context_markdown: String::new(),
                    context_revision: 1,
                    recent_source_keys: vec![],
                    related_task_ids: vec![],
                    action_handling: termloop_domain::RoutineActionHandling::Off,
                    pending_routine_findings: vec![],
                    last_check_started_at_epoch_ms: None,
                    last_attempt_at_epoch_ms: None,
                    last_successful_report_at_epoch_ms: None,
                    updated_at_epoch_ms: 1,
                },
                revision,
            )
            .unwrap();
    }

    #[test]
    fn playbook_names_refuse_unsafe_characters_before_any_write() {
        let (path, folder, mut runtime, project_id) = runtime_with_empty_project();
        let draft = |name: &str, title: &str, pipeline: &str| {
            let mut milestone = milestone_value();
            milestone["title"] = json!(title);
            json!({
                "projectId": project_id.clone(),
                "activePipelineName": name,
                "savedPipelines": [{"name": pipeline, "milestones": []}],
                "milestones": [milestone],
                "expectedPlaybookRevision": 0,
            })
        };
        let revision = runtime.state_revision();
        for (params, field) in [
            (
                draft("Ship\u{202e}", "PR approved", "Saved"),
                "activePipelineName",
            ),
            (
                draft("Ship", "PR\u{1b}[2J approved", "Saved"),
                "milestone title",
            ),
            // Playbook names refused line breaks and tabs before this rule;
            // they still do.
            (
                draft("Ship\nit", "PR approved", "Saved"),
                "activePipelineName",
            ),
            (draft("Ship", "PR\tapproved", "Saved"), "milestone title"),
            (
                draft("Ship", "PR approved", "Saved\u{200b}"),
                "saved pipeline name",
            ),
        ] {
            let error = apply_playbook(&mut runtime, params, 1).unwrap_err();
            assert!(
                matches!(&error, CoreError::InvalidParams(message)
                    if message.starts_with(&format!("{field} contains U+"))),
                "{error:?}"
            );
        }
        assert_eq!(runtime.state_revision(), revision);
        let result = apply_playbook(
            &mut runtime,
            draft("Üretime çıkış 🚢", "PR onaylandı ✅", "保存"),
            1,
        )
        .unwrap();
        assert_eq!(result["playbook"]["activePipelineName"], "Üretime çıkış 🚢");
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn executable_playbook_apply_enables_the_configured_steward() {
        let (path, folder, mut runtime, project_id) = runtime_with_empty_project();
        let revision = runtime.state_revision();
        runtime
            .store
            .set_steward_configuration(
                &runtime.write_authority,
                StewardConfiguration {
                    playbook_evaluator: Default::default(),
                    auto_compaction: Default::default(),
                    project_id: project_id.clone(),
                    agent_id: StewardAgentId::Codex,
                    model: "gpt-5.6-luna".into(),
                    permission: "bypassPermissions".into(),
                    reasoning: "medium".into(),
                    enabled: false,
                    system_prompt: String::new(),
                    executor_session_id: None,
                    generation: 1,
                    updated_at_epoch_ms: 0,
                    always_approved_actions: Vec::new(),
                },
                revision,
            )
            .unwrap();
        let milestone = milestone_value();

        runtime
            .update_playbook(
                json!({
                    "projectId": project_id.clone(),
                    "activePipelineName": "Draft",
                    "savedPipelines": [],
                    "milestones": [],
                    "expectedPlaybookRevision": 0,
                    "expectedRevision": runtime.state_revision(),
                }),
                Vec::new(),
                1,
            )
            .unwrap();
        assert!(!runtime.store.steward_configurations()[0].enabled);

        let result = runtime
            .update_playbook(
                json!({
                    "projectId": project_id.clone(),
                    "activePipelineName": "Ship to production",
                    "savedPipelines": [],
                    "milestones": [milestone.clone()],
                    "expectedPlaybookRevision": 1,
                    "expectedRevision": runtime.state_revision(),
                }),
                vec!["generated-routine".into()],
                1,
            )
            .unwrap();

        assert_eq!(result["playbook"]["revision"], 2);
        assert_eq!(
            result["playbook"]["milestones"].as_array().unwrap().len(),
            1
        );
        let steward = &runtime.store.steward_configurations()[0];
        assert!(steward.enabled);
        assert_eq!(steward.generation, 2);
        assert_eq!(steward.updated_at_epoch_ms, 1);

        // Applying a later executable pipeline also restores its execution
        // capacity when the Steward was disabled after the first apply.
        let revision = runtime.state_revision();
        let mut disabled_again = steward.clone();
        disabled_again.enabled = false;
        disabled_again.generation = 3;
        disabled_again.updated_at_epoch_ms = 2;
        runtime
            .store
            .set_steward_configuration(&runtime.write_authority, disabled_again, revision)
            .unwrap();
        let revised = apply_playbook(
            &mut runtime,
            json!({
                "projectId": project_id,
                "activePipelineName": "Ship to production revised",
                "savedPipelines": [],
                "milestones": [milestone],
                "expectedPlaybookRevision": 2,
            }),
            3,
        )
        .unwrap();
        assert_eq!(revised["playbook"]["revision"], 3);
        let steward = &runtime.store.steward_configurations()[0];
        assert!(steward.enabled);
        assert_eq!(steward.generation, 4);
        assert_eq!(steward.updated_at_epoch_ms, 3);

        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn playbook_materializes_more_than_the_legacy_sixteen_routines() {
        let (path, folder, mut runtime, project_id) = runtime_with_empty_project();
        let milestones = (0..20)
            .map(|index| {
                let mut milestone = milestone_value();
                milestone["id"] = json!(format!("stage-{index}"));
                milestone["title"] = json!(format!("Stage {index}"));
                milestone
            })
            .collect::<Vec<_>>();

        let result = apply_playbook(
            &mut runtime,
            json!({
                "projectId": project_id,
                "activePipelineName": "Ship to production",
                "savedPipelines": [],
                "milestones": milestones,
                "expectedPlaybookRevision": 0,
            }),
            1,
        )
        .unwrap();

        assert_eq!(
            result["playbook"]["milestones"].as_array().unwrap().len(),
            20
        );
        assert_eq!(runtime.store.tracker_configurations().len(), 20);
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn playbook_update_is_replace_only_with_document_revision_cas() {
        let (path, folder, mut runtime, project_id) = runtime_with_project();

        // Create requires expectedPlaybookRevision 0.
        assert!(matches!(
            apply_playbook(
                &mut runtime,
                json!({
                    "projectId": project_id,
                    "activePipelineName": "Ship to production",
                    "savedPipelines": [],
                    "milestones": [milestone_value()],
                    "expectedPlaybookRevision": 3,
                }),
                1,
            ),
            Err(CoreError::RevisionConflict)
        ));
        let created = apply_playbook(
            &mut runtime,
            json!({
                "projectId": project_id,
                "activePipelineName": "Ship to production",
                "savedPipelines": [],
                "milestones": [milestone_value()],
                "expectedPlaybookRevision": 0,
            }),
            1,
        )
        .unwrap();
        assert_eq!(created["playbook"]["revision"], 1);
        let created_routine_id = created["playbook"]["milestones"][0]["routineId"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut created_routine = runtime
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == created_routine_id)
            .cloned()
            .unwrap();
        created_routine.action_handling = termloop_domain::RoutineActionHandling::Ask;
        created_routine.steward_instructions =
            "If approval is still missing, consider asking the named approver.".into();
        created_routine.updated_at_epoch_ms = 2;
        let revision = runtime.state_revision();
        runtime
            .store
            .set_tracker_configuration(&runtime.write_authority, created_routine, revision)
            .unwrap();
        let read = runtime
            .handle("playbook.get", json!({"projectId": project_id}))
            .unwrap();
        assert_eq!(read["playbook"]["milestones"][0]["id"], "pr-approved");
        assert_eq!(
            runtime
                .playbook_projection_for_executor(&project_id, &[])
                .unwrap()["playbook"]["revision"],
            1
        );
        let executor_projection = runtime
            .playbook_projection_for_executor(&project_id, &[])
            .unwrap();
        assert_eq!(
            executor_projection["runtime"]["activePipelineName"],
            "Ship to production"
        );
        assert_eq!(
            executor_projection["runtime"]["stateRevision"],
            runtime.state_revision()
        );

        // Replace requires the exact current document revision.
        assert!(matches!(
            apply_playbook(
                &mut runtime,
                json!({
                    "projectId": project_id,
                    "activePipelineName": "Ship to production",
                    "savedPipelines": [],
                    "milestones": [milestone_value()],
                    "expectedPlaybookRevision": 0,
                }),
                2,
            ),
            Err(CoreError::RevisionConflict)
        ));
        let mut renamed = milestone_value();
        renamed["title"] = json!("Is the PR approved?");
        renamed["whileWaiting"]["instructions"] = json!(
            "If approval is still missing, propose asking the named approver and ask Ferit whether to send it."
        );
        renamed["whileWaiting"]["mode"] = json!("ask");
        let replaced = apply_playbook(
            &mut runtime,
            json!({
                "projectId": project_id,
                "activePipelineName": "Ship to production",
                "savedPipelines": [],
                "milestones": [renamed.clone()],
                "expectedPlaybookRevision": 1,
            }),
            2,
        )
        .unwrap();
        assert_eq!(replaced["playbook"]["revision"], 2);
        let replaced_routine_id = replaced["playbook"]["milestones"][0]["routineId"]
            .as_str()
            .unwrap()
            .to_owned();
        // Editing a step keeps its check, so answers that point at it stay
        // valid; the edit bumps the generation to retire any running claim.
        assert_eq!(replaced_routine_id, created_routine_id);
        let replaced_routine = runtime
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == replaced_routine_id)
            .unwrap();
        assert_eq!(replaced_routine.generation, 2);
        assert_eq!(replaced_routine.name, "Is the PR approved?");
        assert_eq!(
            replaced_routine.action_handling,
            termloop_domain::RoutineActionHandling::Ask
        );
        assert_eq!(
            replaced_routine.steward_instructions,
            "If approval is still missing, propose asking the named approver and ask Ferit whether to send it."
        );

        // An identical document is a no-op that keeps the document revision.
        let unchanged = apply_playbook(
            &mut runtime,
            json!({
                "projectId": project_id,
                "activePipelineName": "Ship to production",
                "savedPipelines": [],
                "milestones": [renamed],
                "expectedPlaybookRevision": 2,
            }),
            3,
        )
        .unwrap();
        assert_eq!(unchanged["playbook"]["revision"], 2);
        assert_eq!(
            unchanged["playbook"]["milestones"][0]["routineId"],
            replaced_routine_id
        );

        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn clearing_the_board_needs_no_provider_cli() {
        let (path, folder, mut runtime, project_id) = runtime_with_project();
        apply_playbook(
            &mut runtime,
            json!({
                "projectId": project_id,
                "activePipelineName": "Ship to production",
                "savedPipelines": [],
                "milestones": [milestone_value()],
                "expectedPlaybookRevision": 0,
            }),
            1,
        )
        .unwrap();
        let result = runtime
            .update_playbook(
                json!({
                    "projectId": project_id,
                    "activePipelineName": "Ship to production",
                    "savedPipelines": [],
                    "milestones": [],
                    "expectedPlaybookRevision": 1,
                    "expectedRevision": runtime.state_revision(),
                }),
                vec![],
                2,
            )
            .unwrap();
        assert!(
            result["playbook"]["milestones"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn playbook_rejects_unknown_projects_and_invalid_documents() {
        let (path, folder, mut runtime, project_id) = runtime_with_project();

        assert!(matches!(
            apply_playbook(
                &mut runtime,
                json!({
                    "projectId": "missing-project",
                    "activePipelineName": "Ship to production",
                    "savedPipelines": [],
                    "milestones": [],
                    "expectedPlaybookRevision": 0,
                }),
                1,
            ),
            Err(CoreError::NotFound)
        ));

        // An approver on an automatic gate fails domain validation.
        let mut automatic = milestone_value();
        automatic["gate"] = json!("automatic");
        assert!(matches!(
            apply_playbook(&mut runtime,
                json!({
                    "projectId": project_id,
                    "activePipelineName": "Ship to production",
                    "savedPipelines": [],
                    "milestones": [automatic],
                    "expectedPlaybookRevision": 0,
                }),
                1,
            ),
            Err(CoreError::InvalidParams(field)) if field == "playbook"
        ));

        // Human gates must name the approver whose visible action can satisfy
        // the milestone; otherwise the Steward could never prove the gate.
        let mut human_without_approver = milestone_value();
        human_without_approver
            .as_object_mut()
            .unwrap()
            .remove("approver");
        assert!(matches!(
            apply_playbook(&mut runtime,
                json!({
                    "projectId": project_id,
                    "activePipelineName": "Ship to production",
                    "savedPipelines": [],
                    "milestones": [human_without_approver],
                    "expectedPlaybookRevision": 0,
                }),
                1,
            ),
            Err(CoreError::InvalidParams(field)) if field == "playbook"
        ));

        // An actionable waiting policy is incomplete unless the Steward knows
        // what bounded response it may offer or perform.
        let mut missing_steward_policy = milestone_value();
        missing_steward_policy["whileWaiting"]["mode"] = json!("ask");
        assert!(matches!(
            apply_playbook(
                &mut runtime,
                json!({
                    "projectId": project_id,
                    "activePipelineName": "Ship to production",
                    "savedPipelines": [],
                    "milestones": [missing_steward_policy],
                    "expectedPlaybookRevision": 0,
                }),
                1,
            ),
            Err(CoreError::InvalidParams(field)) if field == "playbook"
        ));

        assert!(matches!(
            runtime.handle("playbook.get", json!({"projectId": "missing-project"})),
            Err(CoreError::NotFound)
        ));
        assert_eq!(
            runtime
                .handle("playbook.get", json!({"projectId": project_id}))
                .unwrap()["playbook"],
            Value::Null
        );

        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_kept_playbook_step_prevents_its_routine_from_being_deleted() {
        let (path, folder, mut runtime, project_id) = runtime_with_project();
        apply_playbook(
            &mut runtime,
            json!({
                "projectId": project_id,
                "activePipelineName": "Ship to production",
                "savedPipelines": [],
                "milestones": [milestone_value()],
                "expectedPlaybookRevision": 0,
            }),
            1,
        )
        .unwrap();

        // Park the pipeline so the question survives only in a pipeline the
        // Project keeps. A kept question used to be the hardest hold to escape:
        // the sidebar showed the Routine as unasked, while the store still
        // refused to delete it.
        apply_playbook(
            &mut runtime,
            json!({
                "projectId": project_id,
                "activePipelineName": "Ship to production",
                "savedPipelines": [{"name": "Parked", "milestones": [milestone_value()]}],
                "milestones": [],
                "expectedPlaybookRevision": 1,
            }),
            2,
        )
        .unwrap();

        let routine_id = runtime
            .store
            .playbook_for_project(&project_id)
            .unwrap()
            .saved_pipelines[0]
            .milestones[0]
            .routine_id
            .clone();
        let mut routine = runtime
            .store
            .tracker_configurations()
            .iter()
            .find(|candidate| candidate.id == routine_id)
            .unwrap()
            .clone();
        routine.enabled = false;
        let revision = runtime.state_revision();
        runtime
            .store
            .set_tracker_configuration(&runtime.write_authority, routine, revision)
            .unwrap();
        assert!(matches!(
            runtime.delete_tracker_configuration(&routine_id, runtime.state_revision()),
            Err(CoreError::PlaybookStepRoutineHeld { .. })
        ));

        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(folder);
    }

    fn two_step_milestones(first_delay: u64, second_delay: u64, second_condition: &str) -> Value {
        json!([
            {
                "id": "pr-open",
                "title": "PR open",
                "gate": "automatic",
                "retryDelaySeconds": first_delay,
                "completeWhen": "The Task has an open pull request.",
                "whileWaiting": {"mode":"off","instructions":""}
            },
            {
                "id": "ci-green",
                "title": "CI green",
                "gate": "automatic",
                "retryDelaySeconds": second_delay,
                "completeWhen": second_condition,
                "whileWaiting": {"mode":"off","instructions":""}
            }
        ])
    }

    fn save_two_steps(
        runtime: &mut CoreRuntime,
        project_id: &str,
        milestones: Value,
        updated_at_epoch_ms: u64,
    ) -> Value {
        let expected = runtime
            .store
            .playbook_for_project(project_id)
            .map_or(0, |playbook| playbook.revision);
        apply_playbook(
            runtime,
            json!({
                "projectId": project_id,
                "activePipelineName": "Ship",
                "savedPipelines": [],
                "milestones": milestones,
                "expectedPlaybookRevision": expected,
            }),
            updated_at_epoch_ms,
        )
        .unwrap()
    }

    #[test]
    fn a_saved_watch_must_be_generic_and_one_no_step_names_is_dropped() {
        let (path, folder, mut runtime, project_id) = runtime_with_empty_project();
        let milestones = two_step_milestones(600, 600, "CI is green: read the `ci-runs` watch.");
        let save = |runtime: &mut CoreRuntime, watches: Value, at: u64| {
            let expected = runtime
                .store
                .playbook_for_project(&project_id)
                .map_or(0, |playbook| playbook.revision);
            apply_playbook(
                runtime,
                json!({
                    "projectId": project_id,
                    "activePipelineName": "Ship",
                    "savedPipelines": [],
                    "milestones": milestones,
                    "watches": watches,
                    "expectedPlaybookRevision": expected,
                }),
                at,
            )
        };
        let ci_runs = json!({
            "id": "ci-runs",
            "title": "CI runs",
            "command": "gh api repos/o/r/commits/{ref}/check-runs --jq .check_runs[].conclusion",
        });
        let unused = json!({
            "id": "slot",
            "title": "Slot state",
            "command": "az webapp show -n {ref} --query state",
        });
        save(&mut runtime, json!([ci_runs, unused]), 10).unwrap();
        let playbook = runtime.store.playbook_for_project(&project_id).unwrap();
        assert_eq!(
            playbook
                .watches
                .iter()
                .map(|watch| watch.id.as_str())
                .collect::<Vec<_>>(),
            ["ci-runs"]
        );
        for refused in [
            json!({"id": "pr673-gate", "title": "Gate", "command": "gh api {ref}"}),
            json!({"id": "gate", "title": "Gate", "command": "gh api repos/o/r/actions/runs"}),
            json!({"id": "gate", "title": "Gate", "command": "gh run view {ref} --json status"}),
        ] {
            assert!(matches!(
                save(&mut runtime, json!([ci_runs, refused]), 11),
                Err(CoreError::InvalidParams(_))
            ));
        }
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn editing_a_step_keeps_task_positions_and_reschedules_only_waiting_answers() {
        let (path, folder, mut runtime, project_id) = runtime_with_empty_project();
        runtime
            .store
            .insert_task(
                &runtime.write_authority,
                termloop_domain::TaskRecord {
                    id: "task-1".into(),
                    project_id: project_id.clone(),
                    title: "Fix search".into(),
                    brief: None,
                    developer_notes: vec![],
                    status: termloop_domain::TaskStatus::Open,
                    archived_at_epoch_ms: None,
                    branch: None,
                    worktree: None,
                    worktree_generation: 0,
                    steward_brief_markdown: String::new(),
                    steward_brief_revision: 1,
                    rank: 0,
                    created_at_epoch_ms: 1,
                    updated_at_epoch_ms: 1,
                },
            )
            .unwrap();
        let created = save_two_steps(
            &mut runtime,
            &project_id,
            two_step_milestones(300, 300, "CI checks pass."),
            1,
        );
        let routine_ids = |value: &Value| {
            value["playbook"]["milestones"]
                .as_array()
                .unwrap()
                .iter()
                .map(|milestone| milestone["routineId"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let original_routines = routine_ids(&created);
        let revision = runtime.state_revision();
        runtime
            .store
            .record_playbook_step_progress(
                &runtime.write_authority,
                &project_id,
                vec![
                    PlaybookStepProgress {
                        reviewed_head_oid: None,
                        hand_decision: None,
                        reading_only: false,
                        task_id: "task-1".into(),
                        milestone_id: "pr-open".into(),
                        routine_id: original_routines[0].clone(),
                        verdict: PlaybookStepVerdict::Passed,
                        evidence: "PR #12 is open.".into(),
                        decided_at_epoch_ms: 1_000,
                        next_attempt_at_epoch_ms: None,
                        evaluator: termloop_domain::PlaybookStepEvaluator::Routine,
                        deterministic_fallback: None,
                        rewind_count: 0,
                        pull_request_number: None,
                        due_at_epoch_ms: None,
                        steward_request: None,
                        steward_request_count: 0,
                        on_enter_sent_at_epoch_ms: None,
                        backoff_delay_ms: None,
                        waiting_on: None,
                        waiting_since_epoch_ms: None,
                        answered_for: None,
                        technical_error: None,
                    },
                    PlaybookStepProgress {
                        reviewed_head_oid: None,
                        hand_decision: None,
                        reading_only: false,
                        task_id: "task-1".into(),
                        milestone_id: "ci-green".into(),
                        routine_id: original_routines[1].clone(),
                        verdict: PlaybookStepVerdict::Waiting,
                        evidence: "CI is still running.".into(),
                        decided_at_epoch_ms: 2_000,
                        next_attempt_at_epoch_ms: Some(302_000),
                        evaluator: termloop_domain::PlaybookStepEvaluator::Routine,
                        deterministic_fallback: None,
                        rewind_count: 0,
                        pull_request_number: None,
                        due_at_epoch_ms: None,
                        steward_request: None,
                        steward_request_count: 0,
                        on_enter_sent_at_epoch_ms: None,
                        backoff_delay_ms: None,
                        waiting_on: None,
                        waiting_since_epoch_ms: None,
                        answered_for: None,
                        technical_error: None,
                    },
                ],
                revision,
            )
            .unwrap();
        let answer = |runtime: &CoreRuntime, milestone_id: &str| {
            runtime
                .store
                .playbook_step_progress()
                .iter()
                .find(|answer| answer.milestone_id == milestone_id)
                .cloned()
                .unwrap()
        };
        let passed_before = answer(&runtime, "pr-open");

        // Changing the first step's delay must not send the Task back to it.
        let edited = save_two_steps(
            &mut runtime,
            &project_id,
            two_step_milestones(3_600, 300, "CI checks pass."),
            5_000,
        );
        assert_eq!(routine_ids(&edited), original_routines);
        assert_eq!(answer(&runtime, "pr-open"), passed_before);
        assert_eq!(
            answer(&runtime, "ci-green").next_attempt_at_epoch_ms,
            Some(302_000)
        );
        let standing = runtime
            .handle("playbook.runtime", json!({"projectId": project_id}))
            .unwrap();
        assert_eq!(standing["steps"][1]["waitingTaskIds"], json!(["task-1"]));

        // A shorter delay on the step the Task waits at applies to that wait.
        save_two_steps(
            &mut runtime,
            &project_id,
            two_step_milestones(3_600, 60, "CI checks pass."),
            6_000,
        );
        assert_eq!(
            answer(&runtime, "ci-green").next_attempt_at_epoch_ms,
            Some(62_000)
        );
        assert_eq!(
            answer(&runtime, "ci-green").evidence,
            "CI is still running."
        );

        // A new completion condition is asked again now; passed work stays passed.
        let generation_before = runtime
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == original_routines[1])
            .unwrap()
            .generation;
        let reworded = save_two_steps(
            &mut runtime,
            &project_id,
            two_step_milestones(3_600, 60, "All required CI checks pass on the PR head."),
            7_000,
        );
        assert_eq!(routine_ids(&reworded), original_routines);
        assert_eq!(
            answer(&runtime, "ci-green").next_attempt_at_epoch_ms,
            Some(7_000)
        );
        assert_eq!(answer(&runtime, "pr-open"), passed_before);
        let routine = runtime
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == original_routines[1])
            .unwrap();
        assert_eq!(routine.generation, generation_before + 1);
        assert_eq!(
            routine.prompt,
            "All required CI checks pass on the PR head."
        );

        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_new_step_behind_a_task_counts_as_passed_and_never_sends_it_back() {
        let (path, folder, mut runtime, project_id) = runtime_with_empty_project();
        for task_id in ["fresh", "at-ci", "done"] {
            runtime
                .store
                .insert_task(
                    &runtime.write_authority,
                    termloop_domain::TaskRecord {
                        id: task_id.into(),
                        project_id: project_id.clone(),
                        title: task_id.into(),
                        brief: None,
                        developer_notes: vec![],
                        status: termloop_domain::TaskStatus::Open,
                        archived_at_epoch_ms: None,
                        branch: None,
                        worktree: None,
                        worktree_generation: 0,
                        steward_brief_markdown: String::new(),
                        steward_brief_revision: 1,
                        rank: 0,
                        created_at_epoch_ms: 1,
                        updated_at_epoch_ms: 1,
                    },
                )
                .unwrap();
        }
        let created = save_two_steps(
            &mut runtime,
            &project_id,
            two_step_milestones(300, 300, "CI checks pass."),
            1,
        );
        let routine = |index: usize| {
            created["playbook"]["milestones"][index]["routineId"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let passed = |task_id: &str, milestone_id: &str, routine_id: String| PlaybookStepProgress {
            reviewed_head_oid: None,
            hand_decision: None,
            reading_only: false,
            task_id: task_id.into(),
            milestone_id: milestone_id.into(),
            routine_id,
            verdict: PlaybookStepVerdict::Passed,
            evidence: "Checked.".into(),
            decided_at_epoch_ms: 1_000,
            next_attempt_at_epoch_ms: None,
            evaluator: termloop_domain::PlaybookStepEvaluator::Routine,
            deterministic_fallback: None,
            rewind_count: 0,
            pull_request_number: None,
            due_at_epoch_ms: None,
            steward_request: None,
            steward_request_count: 0,
            on_enter_sent_at_epoch_ms: None,
            backoff_delay_ms: None,
            waiting_on: None,
            waiting_since_epoch_ms: None,
            answered_for: None,
            technical_error: None,
        };
        let revision = runtime.state_revision();
        runtime
            .store
            .record_playbook_step_progress(
                &runtime.write_authority,
                &project_id,
                vec![
                    passed("at-ci", "pr-open", routine(0)),
                    passed("done", "pr-open", routine(0)),
                    passed("done", "ci-green", routine(1)),
                ],
                revision,
            )
            .unwrap();

        // One step goes between the two, and one after the last.
        let mut milestones = two_step_milestones(300, 300, "CI checks pass.");
        let step = |id: &str| {
            json!({
                "id": id,
                "title": id,
                "gate": "automatic",
                "retryDelaySeconds": 300,
                "completeWhen": format!("The {id} condition holds."),
                "whileWaiting": {"mode":"off","instructions":""}
            })
        };
        milestones
            .as_array_mut()
            .unwrap()
            .insert(1, step("reviewed"));
        milestones.as_array_mut().unwrap().push(step("shipped"));
        save_two_steps(&mut runtime, &project_id, milestones, 9_000);

        let standing = runtime
            .handle("playbook.runtime", json!({"projectId": project_id}))
            .unwrap();
        let waiting = |index: usize| standing["steps"][index]["waitingTaskIds"].clone();
        // A Task that has not started is asked the new step like any other.
        assert_eq!(waiting(0), json!(["fresh"]));
        assert_eq!(waiting(1), json!([]));
        // A Task past the insertion point keeps its place.
        assert_eq!(waiting(2), json!(["at-ci"]));
        // A finished Task stays finished, even with a step added at the end.
        assert_eq!(waiting(3), json!([]));
        assert_eq!(standing["doneTaskIds"], json!(["done"]));
        let inserted = runtime
            .store
            .playbook_step_progress()
            .iter()
            .filter(|answer| answer.decided_at_epoch_ms == 9_000)
            .map(|answer| (answer.task_id.as_str(), answer.milestone_id.as_str()))
            .collect::<HashSet<_>>();
        assert_eq!(
            inserted,
            HashSet::from([
                ("at-ci", "reviewed"),
                ("done", "reviewed"),
                ("done", "shipped")
            ])
        );
        assert!(
            runtime
                .store
                .playbook_step_progress()
                .iter()
                .filter(|answer| answer.decided_at_epoch_ms == 9_000)
                .all(|answer| answer.evidence
                    == "Added to the pipeline after this Task had already moved past it.")
        );

        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn domain_playbook_round_trips_through_wire_field_names() {
        // The domain serde shape is the wire shape: gate and verdict names must
        // match the generated contract enums exactly.
        let milestone: PlaybookMilestone =
            serde_json::from_value(document_milestone_value()).unwrap();
        assert_eq!(milestone.gate, PlaybookGateKind::Human);
        assert_eq!(milestone.routine_id, "routine-pr");
        assert_eq!(milestone.retry_delay_seconds, 600);
        assert_eq!(
            serde_json::to_value([
                termloop_domain::PlaybookStepVerdict::Passed,
                termloop_domain::PlaybookStepVerdict::Waiting,
            ])
            .unwrap(),
            json!(["passed", "waiting"])
        );
        assert_eq!(
            serde_json::to_value([PlaybookGateKind::Automatic, PlaybookGateKind::Human]).unwrap(),
            json!(["automatic", "human"])
        );
    }

    #[test]
    fn deterministic_checks_round_trip_through_update_get_and_saved_pipelines() {
        let (path, folder, mut runtime, project_id) = runtime_with_empty_project();
        let mut milestones = two_step_milestones(600, 600, "CI is green on the Task's PR.");
        milestones[1]["deterministicCheck"] =
            json!({"kind": "pullRequestChecksPassing", "baseBranch": "develop"});
        let mut parked = milestones[1].clone();
        parked["deterministicCheck"] = json!({"kind": "pullRequestMerged", "baseBranch": null});
        let saved = apply_playbook(
            &mut runtime,
            json!({
                "projectId": project_id,
                "activePipelineName": "Ship",
                "savedPipelines": [{"name": "Parked", "milestones": [parked]}],
                "milestones": milestones,
                "expectedPlaybookRevision": 0,
            }),
            1,
        )
        .unwrap();
        let read = runtime
            .get_playbook(json!({"projectId": project_id}))
            .unwrap();
        for playbook in [&saved["playbook"], &read["playbook"]] {
            // A step written without the field reads back as an explicit null.
            assert_eq!(playbook["milestones"][0]["deterministicCheck"], Value::Null);
            assert_eq!(
                playbook["milestones"][1]["deterministicCheck"],
                json!({"kind": "pullRequestChecksPassing", "baseBranch": "develop"})
            );
            assert_eq!(
                playbook["savedPipelines"][0]["milestones"][0]["deterministicCheck"],
                json!({"kind": "pullRequestMerged", "baseBranch": null})
            );
        }

        // Changing only the check is a real edit of the step.
        let mut edited = two_step_milestones(600, 600, "CI is green on the Task's PR.");
        edited[1]["deterministicCheck"] = json!({"kind": "pullRequestOpen", "baseBranch": null});
        let saved = save_two_steps(&mut runtime, &project_id, edited, 2);
        assert_eq!(saved["playbook"]["revision"], 2);
        assert_eq!(
            saved["playbook"]["milestones"][1]["deterministicCheck"]["kind"],
            "pullRequestOpen"
        );

        // A human gate never carries a check, and a base branch is bounded and
        // non-blank.
        let rejected = |runtime: &mut CoreRuntime, milestone: Value| {
            let expected = runtime
                .store
                .playbook_for_project(&project_id)
                .map_or(0, |playbook| playbook.revision);
            apply_playbook(
                runtime,
                json!({
                    "projectId": project_id,
                    "activePipelineName": "Ship",
                    "savedPipelines": [],
                    "milestones": [milestone],
                    "expectedPlaybookRevision": expected,
                }),
                3,
            )
        };
        let mut human = milestone_value();
        human["deterministicCheck"] = json!({"kind": "pullRequestMerged", "baseBranch": null});
        assert!(matches!(
            rejected(&mut runtime, human),
            Err(CoreError::InvalidParams(field)) if field == "playbook"
        ));
        for base in [json!(""), json!("   "), json!("b".repeat(256))] {
            let mut automatic = two_step_milestones(600, 600, "x")[0].clone();
            automatic["deterministicCheck"] =
                json!({"kind": "pullRequestOpen", "baseBranch": base});
            assert!(rejected(&mut runtime, automatic).is_err());
        }
        let mut unknown = two_step_milestones(600, 600, "x")[0].clone();
        unknown["deterministicCheck"] = json!({"kind": "jiraDone", "baseBranch": null});
        assert!(rejected(&mut runtime, unknown).is_err());
        assert_eq!(
            runtime
                .store
                .playbook_for_project(&project_id)
                .unwrap()
                .revision,
            2
        );

        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn active_hours_round_trip_survive_a_client_that_omits_them_and_need_a_known_zone() {
        let (path, folder, mut runtime, project_id) = runtime_with_empty_project();
        let office = json!({
            "startMinute": 540, "endMinute": 1020, "timeZone": "Europe/Istanbul",
            "weekdays": ["monday", "tuesday", "wednesday", "thursday", "friday"],
        });
        let night = json!({"startMinute": 1320, "endMinute": 360, "timeZone": "Europe/Berlin"});
        let mut milestones = two_step_milestones(600, 600, "CI is green on the Task's PR.");
        milestones[1]["activeHours"] = night.clone();
        let save =
            |runtime: &mut CoreRuntime, hours: Option<Value>, milestones: &Value, at: u64| {
                let expected = runtime
                    .store
                    .playbook_for_project(&project_id)
                    .map_or(0, |playbook| playbook.revision);
                let mut params = json!({
                    "projectId": project_id,
                    "activePipelineName": "Ship",
                    "savedPipelines": [],
                    "milestones": milestones,
                    "expectedPlaybookRevision": expected,
                });
                if let Some(hours) = hours {
                    params["activeHours"] = hours;
                }
                apply_playbook(runtime, params, at)
            };
        let saved = save(&mut runtime, Some(office.clone()), &milestones, 1).unwrap();
        let read = runtime
            .get_playbook(json!({"projectId": project_id}))
            .unwrap();
        for playbook in [&saved["playbook"], &read["playbook"]] {
            assert_eq!(playbook["activeHours"], office);
            assert_eq!(playbook["milestones"][0]["activeHours"], Value::Null);
            assert_eq!(playbook["milestones"][1]["activeHours"], night);
        }

        // A client that predates the window keeps it; an explicit null clears it.
        let kept = save(&mut runtime, None, &milestones, 2).unwrap();
        assert_eq!(kept["playbook"]["activeHours"], office);
        let cleared = save(&mut runtime, Some(Value::Null), &milestones, 3).unwrap();
        assert_eq!(cleared["playbook"]["activeHours"], Value::Null);

        // A zone the time zone database does not know is refused.
        let unknown = json!({"startMinute": 540, "endMinute": 1020, "timeZone": "Mars/Olympus"});
        assert!(save(&mut runtime, Some(unknown.clone()), &milestones, 4).is_err());
        let no_days =
            json!({"startMinute": 540, "endMinute": 1020, "timeZone": "UTC", "weekdays": []});
        assert!(save(&mut runtime, Some(no_days), &milestones, 4).is_err());
        let mut unknown_step = milestones.clone();
        unknown_step[0]["activeHours"] = unknown;
        assert!(save(&mut runtime, None, &unknown_step, 5).is_err());
        assert!(
            runtime
                .store
                .playbook_for_project(&project_id)
                .unwrap()
                .milestones[0]
                .active_hours
                .is_none()
        );
        std::fs::remove_file(path).ok();
        std::fs::remove_dir_all(folder).ok();
    }

    #[test]
    fn a_send_back_rule_round_trips_and_must_point_to_an_earlier_step() {
        let (path, folder, mut runtime, project_id) = runtime_with_empty_project();
        let rule = json!({
            "toMilestoneId": "pr-open",
            "when": "A new fix pull request from the Task branch is open.",
            "maxTimes": 2,
        });
        let mut milestones = two_step_milestones(600, 600, "CI is green on the Task's PR.");
        milestones[1]["rewind"] = rule.clone();
        milestones[0]["restartOnNewPullRequest"] = json!(true);
        let models = json!({"codexModel": "gpt-6-sol", "claudeModel": null});
        milestones[1]["evaluatorModels"] = models.clone();
        let saved = save_two_steps(&mut runtime, &project_id, milestones, 1);
        let read = runtime
            .get_playbook(json!({"projectId": project_id}))
            .unwrap();
        for playbook in [&saved["playbook"], &read["playbook"]] {
            assert_eq!(playbook["milestones"][0]["rewind"], Value::Null);
            assert_eq!(playbook["milestones"][1]["rewind"], rule);
            assert_eq!(playbook["milestones"][0]["restartOnNewPullRequest"], true);
            assert_eq!(playbook["milestones"][1]["restartOnNewPullRequest"], false);
            assert_eq!(playbook["milestones"][0]["evaluatorModels"], Value::Null);
            assert_eq!(playbook["milestones"][1]["evaluatorModels"], models);
        }

        // Pointing forward, or at itself, is refused and keeps the document,
        // as is a step model that overrides no provider.
        for target in ["ci-green", "missing", "no-model"] {
            let mut milestones = two_step_milestones(600, 600, "CI is green on the Task's PR.");
            if target == "no-model" {
                milestones[1]["evaluatorModels"] = json!({"codexModel": null, "claudeModel": null});
            } else {
                milestones[1]["rewind"] =
                    json!({"toMilestoneId": target, "when": "x", "maxTimes": 1});
            }
            let expected = runtime
                .store
                .playbook_for_project(&project_id)
                .unwrap()
                .revision;
            assert!(
                apply_playbook(
                    &mut runtime,
                    json!({
                        "projectId": project_id,
                        "activePipelineName": "Ship",
                        "savedPipelines": [],
                        "milestones": milestones,
                        "expectedPlaybookRevision": expected,
                    }),
                    2,
                )
                .is_err(),
                "{target}"
            );
        }
        assert_eq!(
            runtime
                .store
                .playbook_for_project(&project_id)
                .unwrap()
                .milestones[1]
                .rewind
                .as_ref()
                .unwrap()
                .max_times,
            2
        );

        // Removing the rule is a real edit of the step.
        let saved = save_two_steps(
            &mut runtime,
            &project_id,
            two_step_milestones(600, 600, "CI is green on the Task's PR."),
            3,
        );
        assert_eq!(saved["playbook"]["milestones"][1]["rewind"], Value::Null);
        assert_eq!(saved["playbook"]["revision"], 2);

        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(folder);
    }
}
