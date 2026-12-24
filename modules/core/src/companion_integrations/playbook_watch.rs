//! What a waiting Playbook step does between evaluator runs.
//!
//! A step whose evaluator named a watchable wait (`waitingOn`) is watched by
//! Core itself: one read-only command per distinct wait, shared by every Task
//! waiting on it, with no model involved. Only a change in that command's
//! output brings the Task's step check forward; an unchanged wait leaves the
//! evaluator on its slow fallback.
//!
//! A step with an "on enter" instruction hands it to the Task's Agent once
//! per arrival, after the step's delay. Core sends it; the Steward is not
//! involved.
//!
//! Both follow the core rule: plan under the lock, observe outside it, then
//! apply under the lock after revalidation.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use sha2::{Digest, Sha256};
use termloop_domain::{PlaybookPosition, PlaybookStepVerdict};

use serde_json::{Value, json};

use super::playbook_watch_admission::{PlaybookWatchDryRun, bounded};
use crate::{CoreError, CoreRuntime};

/// How often one watched wait is read.
const WATCH_POLL_INTERVAL_MS: u64 = 2 * 60 * 1_000;
/// How long one watch read may run.
pub const WATCH_COMMAND_TIMEOUT: Duration = Duration::from_secs(20);
/// The most output one watch read keeps for its fingerprint.
const WATCH_OUTPUT_LIMIT: usize = 64 * 1024;
/// The most distinct waits read in one pass.
const WATCH_PROBES_MAX: usize = 32;
/// The most remembered wait fingerprints.
const WATCH_FINGERPRINTS_MAX: usize = 256;

/// Runtime-only watch state. A daemon restart forgets every fingerprint, so
/// the first read after it counts as a change and checks the step once.
#[derive(Debug, Default)]
pub struct PlaybookWatchRuntime {
    fingerprints: HashMap<WatchKey, String>,
    next_poll_at: HashMap<WatchKey, u64>,
    /// The Projects whose latest watch read with a program failed, by
    /// program: there a built-in watch cannot be relied on.
    unreadable: HashSet<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct WatchKey {
    pub(super) cwd: String,
    pub(super) arguments: Vec<String>,
}

/// One read-only command the server runs outside the core lock, and the
/// Tasks it is read for.
#[derive(Clone)]
pub struct PlaybookWatchProbe {
    key: WatchKey,
    task_ids: Vec<String>,
    /// Set for a pull request wait: Core first reads it through its own Git
    /// host clients, GitHub or Azure DevOps, checks included, and runs the
    /// command only when that read cannot find the pull request.
    pull_request: Option<PullRequestProbe>,
}

/// A pull request read from the Task branches' own pull requests.
#[derive(Clone)]
struct PullRequestProbe {
    number: u64,
    snapshot: super::TaskSnapshot,
    github: Option<termloop_providers::GitHubClient>,
    azure: Option<termloop_providers::AzureDevOpsClient>,
}

impl PullRequestProbe {
    /// A fingerprint of everything that decides a pull request wait: its
    /// state, checks, review, mergeability, and branches. `None` when the
    /// Task branches have no pull request with this number.
    fn read(&self) -> Option<String> {
        let super::playbook_deterministic::PullRequestRead::Read { pull_requests, .. } =
            super::playbook_deterministic::read_task_branch_pull_requests(
                &self.snapshot,
                &self.github,
                &self.azure,
                true,
            )
        else {
            return None;
        };
        let pull_request = pull_requests
            .iter()
            .find(|pull_request| pull_request.number == self.number)?;
        Some(fingerprint(
            format!(
                "{:?}|{:?}|{:?}|{:?}|{}|{}",
                pull_request.state,
                pull_request.checks,
                pull_request.review,
                pull_request.mergeability,
                pull_request.base_branch,
                pull_request.head_branch,
            )
            .as_bytes(),
        ))
    }
}

/// One wait a Task stands on that Core reads itself.
struct WatchedWait {
    task_id: String,
    key: WatchKey,
    /// The pull request number of a pull request wait.
    pull_request: Option<u64>,
}

/// What one watch read saw: a fingerprint of its output, or nothing when the
/// command could not run or failed.
#[derive(Debug)]
pub struct PlaybookWatchObservation {
    key: WatchKey,
    task_ids: Vec<String>,
    fingerprint: Option<String>,
}

impl PlaybookWatchProbe {
    /// Runs the watch command without a shell, in the Task's folder, bounded
    /// in time and output. Blocking: call it outside the core lock.
    pub fn observe(self) -> PlaybookWatchObservation {
        let fingerprint = self
            .pull_request
            .as_ref()
            .and_then(PullRequestProbe::read)
            .or_else(|| run_watch(&self.key));
        PlaybookWatchObservation {
            key: self.key,
            task_ids: self.task_ids,
            fingerprint,
        }
    }
}

fn run_watch(key: &WatchKey) -> Option<String> {
    read_watch_output(key).map(|stdout| fingerprint(&stdout))
}

/// The standard output of one successful watch read.
pub(super) fn read_watch_output(key: &WatchKey) -> Option<Vec<u8>> {
    let (program, arguments) = key.arguments.split_first()?;
    let executable = termloop_platform::resolve_executable(program).ok()?;
    let outcome = termloop_platform::run_command(
        termloop_platform::CommandRequest::new(executable.path())
            .args(arguments)
            .cwd(PathBuf::from(&key.cwd))
            .timeout(WATCH_COMMAND_TIMEOUT)
            .output_limit(WATCH_OUTPUT_LIMIT),
    )
    .ok()?;
    outcome.success().then_some(outcome.stdout)
}

fn fingerprint(bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(bytes);
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Where a Task's watch reads run: its worktree, else its Project's folder.
pub(super) fn watch_folder(task: &termloop_domain::TaskRecord, project_folder: &str) -> String {
    task.worktree.as_ref().map_or_else(
        || project_folder.to_owned(),
        |worktree| worktree.path.clone(),
    )
}

/// One "on enter" instruction due for a Task's Agent.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlaybookOnEnterDelivery {
    pub project_id: String,
    pub task_id: String,
    pub milestone_id: String,
    pub arrived_at_epoch_ms: u64,
    /// The Task's one Agent, when it has any.
    pub session_id: Option<String>,
    pub instruction: String,
}

impl CoreRuntime {
    /// The distinct watched waits due a read now, each with the Tasks
    /// waiting on it. Tasks waiting on the same thing share one read.
    pub fn plan_playbook_watches(&mut self, now_epoch_ms: u64) -> Vec<PlaybookWatchProbe> {
        let mut probes = BTreeMap::<WatchKey, (Vec<String>, Option<u64>)>::new();
        for wait in self.watched_waits() {
            let entry = probes.entry(wait.key).or_default();
            entry.0.push(wait.task_id);
            entry.1 = entry.1.or(wait.pull_request);
        }
        let live = probes.keys().cloned().collect::<HashSet<_>>();
        self.playbook_watches
            .fingerprints
            .retain(|key, _| live.contains(key));
        self.playbook_watches
            .next_poll_at
            .retain(|key, _| live.contains(key));
        let mut due = Vec::new();
        for (key, (task_ids, pull_request)) in probes {
            if due.len() >= WATCH_PROBES_MAX
                || self
                    .playbook_watches
                    .next_poll_at
                    .get(&key)
                    .is_some_and(|due| *due > now_epoch_ms)
            {
                continue;
            }
            self.playbook_watches.next_poll_at.insert(
                key.clone(),
                now_epoch_ms.saturating_add(WATCH_POLL_INTERVAL_MS),
            );
            let pull_request = pull_request.and_then(|number| {
                let task = self
                    .store
                    .tasks()
                    .iter()
                    .find(|task| Some(&task.id) == task_ids.first())?;
                let mut snapshot = super::snapshot(task);
                snapshot.recorded_branches = self.recorded_task_branches(task);
                Some(PullRequestProbe {
                    number,
                    snapshot,
                    github: self.github_client.clone(),
                    azure: self.azure_devops_client.clone(),
                })
            });
            due.push(PlaybookWatchProbe {
                key,
                task_ids,
                pull_request,
            });
        }
        due
    }

    /// Records each read and brings forward the step check of every Task
    /// whose wait changed. Returns whether any step became due earlier.
    pub fn apply_playbook_watch_observations(
        &mut self,
        observations: Vec<PlaybookWatchObservation>,
        now_epoch_ms: u64,
    ) -> bool {
        let current = self
            .watched_waits()
            .into_iter()
            .map(|wait| ((wait.task_id, wait.key), wait.pull_request))
            .collect::<HashMap<_, _>>();
        let mut changed = Vec::new();
        let mut unseen = Vec::new();
        for observation in observations {
            self.record_watch_readability(&observation);
            // A failed read says nothing about the wait; the evaluator's slow
            // fallback still covers it.
            let Some(fingerprint) = observation.fingerprint else {
                continue;
            };
            let previous = self
                .playbook_watches
                .fingerprints
                .insert(observation.key.clone(), fingerprint.clone());
            // A first read has nothing to compare with: the wait may already
            // have moved between the evaluator's answer (or a daemon restart)
            // and this read, so it brings the check forward once.
            if previous.as_ref() == Some(&fingerprint) {
                continue;
            }
            for task_id in observation.task_ids {
                let step = (task_id, observation.key.clone());
                let Some(pull_request) = current.get(&step) else {
                    continue;
                };
                changed.push(step.0.clone());
                // What an answer was given for shows whether the Task's own
                // pull request moved; nothing shows it for any other wait.
                if previous.is_some()
                    || pull_request.is_none()
                    || *pull_request != self.own_pull_request_number(&step.0)
                {
                    unseen.push(step.0);
                }
            }
        }
        if self.playbook_watches.fingerprints.len() > WATCH_FINGERPRINTS_MAX {
            self.playbook_watches.fingerprints.clear();
        }
        self.forget_answered_steps(&unseen);
        !changed.is_empty() && self.nudge_playbook_steps(&changed, now_epoch_ms)
    }

    /// Applies a read of what this Task waits for, as if it was just made.
    #[cfg(test)]
    pub(crate) fn observe_own_pull_request_for_test(
        &mut self,
        task_id: &str,
        fingerprint: &str,
        now_epoch_ms: u64,
    ) {
        let wait = self
            .watched_waits()
            .into_iter()
            .find(|wait| wait.task_id == task_id)
            .expect("the Task waits for its pull request");
        let observation = PlaybookWatchObservation {
            key: wait.key,
            task_ids: vec![wait.task_id],
            fingerprint: Some(fingerprint.into()),
        };
        assert!(self.apply_playbook_watch_observations(vec![observation], now_epoch_ms));
    }

    fn record_watch_readability(&mut self, observation: &PlaybookWatchObservation) {
        let Some(program) = observation.key.arguments.first() else {
            return;
        };
        let Some(project_id) = observation.task_ids.first().and_then(|task_id| {
            self.store
                .tasks()
                .iter()
                .find(|task| &task.id == task_id)
                .map(|task| task.project_id.clone())
        }) else {
            return;
        };
        let key = (project_id, program.clone());
        let unreadable = &mut self.playbook_watches.unreadable;
        if observation.fingerprint.is_some() {
            unreadable.remove(&key);
        } else {
            if unreadable.len() >= WATCH_FINGERPRINTS_MAX {
                unreadable.clear();
            }
            unreadable.insert(key);
        }
    }

    /// Whether Core already reads this kind of wait itself in the Project:
    /// the kind has a built-in watch, and the Project's latest read with its
    /// program did not fail. Unknown counts as readable; a failed read makes
    /// a proposed watch for the kind worth offering again.
    pub(crate) fn reads_wait_kind_itself(
        &self,
        project_id: &str,
        kind: termloop_domain::PlaybookWaitingOnKind,
    ) -> bool {
        let Some(program) = termloop_domain::builtin_watch_command(kind)
            .and_then(|command| command.split_whitespace().next())
        else {
            return false;
        };
        !self
            .playbook_watches
            .unreadable
            .contains(&(project_id.to_owned(), program.to_owned()))
    }

    /// Every open Task standing at a step whose latest answer waits on
    /// something Core can watch, with the folder and command to read it.
    fn watched_waits(&self) -> Vec<WatchedWait> {
        let mut waits = Vec::new();
        for playbook in self.store.playbook_configurations() {
            let Some(project) = self
                .store
                .projects()
                .iter()
                .find(|project| project.id == playbook.project_id)
            else {
                continue;
            };
            for (task, milestone) in self.tasks_at_steps(playbook) {
                if self.task_belongs_to_teams(&task.id) {
                    continue;
                }
                let Some(waiting_on) = self.current_wait(&task.id, milestone) else {
                    continue;
                };
                let Some(arguments) = waiting_on.watch_arguments(&playbook.watches) else {
                    continue;
                };
                let cwd = watch_folder(task, &project.folder_path);
                let pull_request = (waiting_on.kind
                    == termloop_domain::PlaybookWaitingOnKind::PullRequest)
                    .then_some(waiting_on.reference.as_deref())
                    .flatten()
                    .and_then(|reference| reference.trim_start_matches('#').parse().ok());
                waits.push(WatchedWait {
                    task_id: task.id.clone(),
                    key: WatchKey { cwd, arguments },
                    pull_request,
                });
            }
        }
        waits
    }

    fn current_wait(
        &self,
        task_id: &str,
        milestone: &termloop_domain::PlaybookMilestone,
    ) -> Option<&termloop_domain::PlaybookWaitingOn> {
        self.store
            .playbook_step_progress()
            .iter()
            .find(|answer| {
                answer.task_id == task_id
                    && answer.milestone_id == milestone.id
                    && answer.routine_id == milestone.routine_id
                    && answer.verdict != PlaybookStepVerdict::Passed
            })
            .and_then(|answer| answer.waiting_on.as_ref())
    }

    /// Open Tasks and the steps each one is asked, one per line at most.
    fn tasks_at_steps<'a>(
        &'a self,
        playbook: &'a termloop_domain::PlaybookConfiguration,
    ) -> Vec<(
        &'a termloop_domain::TaskRecord,
        &'a termloop_domain::PlaybookMilestone,
    )> {
        self.pipeline_standings(playbook)
            .into_iter()
            .filter(|standing| standing.asks)
            .filter_map(|standing| match standing.position {
                PlaybookPosition::At(index) => Some((standing.task, &playbook.milestones[index])),
                PlaybookPosition::Done | PlaybookPosition::Stopped => None,
            })
            .collect()
    }

    /// The "on enter" instructions due now: each Task that has waited at a
    /// step with one for at least its delay, and has not been sent it since
    /// arriving there.
    pub fn due_playbook_on_enter_deliveries(
        &self,
        now_epoch_ms: u64,
    ) -> Vec<PlaybookOnEnterDelivery> {
        let mut deliveries = Vec::new();
        for playbook in self.store.playbook_configurations() {
            if !self.playbook_automation_enabled(&playbook.project_id) {
                continue;
            }
            for (task, milestone) in self.tasks_at_steps(playbook) {
                let Some(on_enter) = milestone.on_enter.as_ref() else {
                    continue;
                };
                if self.playbook_task_left_out(&playbook.project_id, &task.id) {
                    continue;
                }
                let Some(answer) = self.store.playbook_step_progress().iter().find(|answer| {
                    answer.task_id == task.id
                        && answer.milestone_id == milestone.id
                        && answer.routine_id == milestone.routine_id
                        && answer.verdict != PlaybookStepVerdict::Passed
                }) else {
                    continue;
                };
                let Some(arrived_at) = answer.waiting_since_epoch_ms else {
                    continue;
                };
                if answer.on_enter_sent_at_epoch_ms.is_some()
                    || now_epoch_ms
                        < arrived_at.saturating_add(on_enter.delay_seconds.saturating_mul(1_000))
                {
                    continue;
                }
                deliveries.push(PlaybookOnEnterDelivery {
                    project_id: playbook.project_id.clone(),
                    task_id: task.id.clone(),
                    milestone_id: milestone.id.clone(),
                    arrived_at_epoch_ms: arrived_at,
                    session_id: self.task_delivery_agent(&playbook.project_id, &task.id),
                    instruction: on_enter.instruction.clone(),
                });
            }
        }
        deliveries
    }

    /// Marks one arrival's "on enter" instruction as sent, so it is sent once,
    /// and records it as the step's latest request to the Agent. Refused when
    /// the Task has since left the step or arrived there again.
    pub fn record_playbook_on_enter_sent(
        &mut self,
        delivery: &PlaybookOnEnterDelivery,
        sent_at_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        let Some(mut answer) = self
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| {
                answer.task_id == delivery.task_id
                    && answer.milestone_id == delivery.milestone_id
                    && answer.verdict != PlaybookStepVerdict::Passed
                    && answer.waiting_since_epoch_ms == Some(delivery.arrived_at_epoch_ms)
                    && answer.on_enter_sent_at_epoch_ms.is_none()
            })
            .cloned()
        else {
            return Err(CoreError::TrackerReportStale);
        };
        answer.on_enter_sent_at_epoch_ms = Some(sent_at_epoch_ms);
        let revision = self.store.revision();
        self.store
            .record_playbook_step_progress(
                &self.write_authority,
                &delivery.project_id,
                vec![answer],
                revision,
            )
            .map_err(crate::store_error)?;
        if let Some(session_id) = delivery.session_id.as_deref() {
            let _ = self.record_playbook_steward_request_at(
                &delivery.project_id,
                &delivery.task_id,
                Some(&delivery.milestone_id),
                termloop_domain::PlaybookStewardRequestKind::Message,
                session_id,
                &delivery.instruction,
                sent_at_epoch_ms,
            );
        }
        Ok(())
    }

    /// Hands one due "on enter" instruction to its Task's Agent, revalidated
    /// against current state. A live Agent receives it now and the arrival is
    /// marked sent; a stopped one must be resumed first and asked again.
    pub fn deliver_playbook_on_enter(
        &mut self,
        delivery: &PlaybookOnEnterDelivery,
        now_epoch_ms: u64,
    ) -> Result<super::steward::AgentMessageDelivery, CoreError> {
        let current = self
            .due_playbook_on_enter_deliveries(now_epoch_ms)
            .into_iter()
            .find(|due| due == delivery)
            .ok_or(CoreError::TrackerReportStale)?;
        let session_id = current.session_id.as_deref().ok_or(CoreError::NotFound)?;
        let prompt = termloop_invocation::steward_agent_message_prompt(&current.instruction)
            .map_err(|_| CoreError::InvalidParams("onEnter.instruction".into()))?;
        let delivered = self.deliver_project_agent_input(
            &current.project_id,
            session_id,
            prompt.terminal_submission(),
        )?;
        if delivered == super::steward::AgentMessageDelivery::Submitting {
            self.record_playbook_on_enter_sent(&current, now_epoch_ms)?;
        }
        Ok(delivered)
    }

    /// Turns an evaluator's proposed watch into one Steward proposal the user
    /// approves, unless the Playbook already has it, the Steward is off, or
    /// another proposal still awaits the user. A watch that breaks a rule for
    /// new watches, or whose dry run on its sample reference failed, printed
    /// nothing, or printed different output twice, is refused with the reason
    /// the evaluator reads back.
    pub fn propose_playbook_watch(
        &mut self,
        task_id: &str,
        step_id: Option<&str>,
        watch: termloop_domain::PlaybookWatch,
        dry_run: Option<&PlaybookWatchDryRun>,
        created_at_epoch_ms: u64,
    ) -> Result<Option<Value>, CoreError> {
        if !watch.is_valid() {
            return Err(CoreError::InvalidParams("proposedWatch".into()));
        }
        let Some(task) = self.store.tasks().iter().find(|task| task.id == task_id) else {
            return Ok(None);
        };
        let project_id = task.project_id.clone();
        let task_title = task.title.clone();
        let Some(playbook) = self.store.playbook_for_project(&project_id) else {
            return Ok(None);
        };
        if playbook
            .watches
            .iter()
            .any(|current| current.id == watch.id || current.command == watch.command)
        {
            return Ok(None);
        }
        let refusal = watch
            .admission(&playbook.watches)
            .err()
            .map(termloop_domain::PlaybookWatchRefusal::guidance)
            .or_else(|| match dry_run {
                None => Some("send sampleReference, the reference this step waits on now, so TermLoop can read the command before the user sees it"),
                Some(dry_run) => dry_run.refusal(),
            });
        if let Some(refusal) = refusal {
            return Ok(Some(json!({ "refused": refusal })));
        }
        let steward_enabled = self
            .store
            .steward_configurations()
            .iter()
            .any(|configuration| configuration.project_id == project_id && configuration.enabled);
        if !steward_enabled
            || self
                .current_pending_companion_proposal(&project_id)
                .is_some()
        {
            return Ok(None);
        }
        let evidence_limit = termloop_domain::CompanionProposedAction::EVIDENCE_MAX_BYTES;
        let mut evidence = vec![
            bounded(&format!("Watch: {}", watch.title), evidence_limit),
            bounded(&format!("Command: {}", watch.command), evidence_limit),
            bounded(&format!("Proposed for: {task_title}"), evidence_limit),
        ];
        if let Some(PlaybookWatchDryRun::Stable(output)) = dry_run {
            evidence.push(bounded(&format!("Reads: {output}"), evidence_limit));
        }
        let appended = self.append_companion_message_input(
            &project_id,
            super::transcript::CompanionMessageAppendInput {
                author: "steward".into(),
                kind: "proposal".into(),
                input_mode: "text".into(),
                refs: super::transcript::CompanionMessageRefsInput {
                    task_id: Some(task_id.to_owned()),
                    ..Default::default()
                },
                action: Some(super::transcript::CompanionProposedActionInput {
                    kind: "playbookWatchAdd".into(),
                    evidence,
                    watch: Some(watch.clone()),
                    step_id: step_id.map(str::to_owned),
                }),
                content: format!(
                    "Add the Playbook watch `{}` ({}) with the read-only command `{}`, so TermLoop reads this wait itself instead of re-running the evaluator. On approval, call playbook_watch_add with exactly this id, title, and command.",
                    watch.id, watch.title, watch.command
                ),
            },
            created_at_epoch_ms,
        )?;
        let proposal_id = appended["message"]["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| CoreError::Store("proposal message has no ID".into()))?;
        let auto_approved = self.proposal_is_always_approved(&project_id, &proposal_id);
        if auto_approved {
            self.respond_to_companion_proposal(
                &project_id,
                &proposal_id,
                "approveAutomatically",
                created_at_epoch_ms,
            )?;
        }
        Ok(Some(json!({
            "projectId": project_id,
            "proposalMessageId": proposal_id,
            "autoApproved": auto_approved,
        })))
    }

    /// The Steward adds a watch only as the user approved it: the newest
    /// playbookWatchAdd proposal must name this exact command and have been
    /// answered by an approval.
    pub fn add_playbook_watch_for_steward(
        &mut self,
        steward_session_id: &str,
        project_id: &str,
        watch: termloop_domain::PlaybookWatch,
        updated_at_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        if !self.is_current_steward_session(project_id, steward_session_id) {
            return Err(CoreError::CapabilityDenied);
        }
        let messages = self
            .store
            .companion_messages()
            .iter()
            .filter(|message| message.project_id == project_id)
            .collect::<Vec<_>>();
        let proposal_index = messages
            .iter()
            .rposition(|message| {
                message.kind == termloop_domain::CompanionMessageKind::Proposal
                    && message.action.as_ref().is_some_and(|action| {
                        action.kind
                            == termloop_domain::CompanionProposedActionKind::PlaybookWatchAdd
                    })
            })
            .ok_or(CoreError::CapabilityDenied)?;
        let approved = messages[proposal_index + 1..]
            .iter()
            .find(|message| message.author == termloop_domain::CompanionMessageAuthor::User)
            .is_some_and(|message| message.kind == termloop_domain::CompanionMessageKind::Approval);
        // The user approved one exact watch: id, title, and command all match
        // the typed proposal, never a phrase found in its prose.
        let action = messages[proposal_index].action.as_ref();
        let proposed = action.and_then(|action| action.watch.as_ref());
        let step_id = action.and_then(|action| action.step_id.clone());
        if !approved || proposed != Some(&watch) {
            return Err(CoreError::CapabilityDenied);
        }
        // An approval adds a new watch; it never rewrites one the Project
        // already defines under that id.
        if self
            .store
            .playbook_for_project(project_id)
            .is_some_and(|playbook| {
                playbook
                    .watches
                    .iter()
                    .any(|current| current.id == watch.id && *current != watch)
            })
        {
            return Err(CoreError::CapabilityDenied);
        }
        self.add_playbook_watch(project_id, watch, step_id.as_deref(), updated_at_epoch_ms)
    }

    /// `add_playbook_watch_for_steward` from generated MCP arguments.
    pub fn add_playbook_watch_for_steward_json(
        &mut self,
        steward_session_id: &str,
        project_id: &str,
        arguments: Value,
        updated_at_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        let watch = serde_json::from_value::<termloop_domain::PlaybookWatch>(arguments)
            .map_err(|_| CoreError::InvalidParams("watch".into()))?;
        self.add_playbook_watch_for_steward(
            steward_session_id,
            project_id,
            watch,
            updated_at_epoch_ms,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_watch_read_has_no_fingerprint() {
        let observation = PlaybookWatchProbe {
            key: WatchKey {
                cwd: ".".into(),
                arguments: vec!["termloop-no-such-watch-command".into()],
            },
            task_ids: vec!["task-1".into()],
            pull_request: None,
        }
        .observe();
        assert!(observation.fingerprint.is_none());
    }

    #[test]
    fn a_built_in_wait_stops_counting_as_read_once_its_program_fails_in_the_project() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let pull_request = termloop_domain::PlaybookWaitingOnKind::PullRequest;
        let observation = |fingerprint: Option<&str>| PlaybookWatchObservation {
            key: WatchKey {
                cwd: ".".into(),
                arguments: vec!["gh".into(), "pr".into(), "view".into(), "1".into()],
            },
            task_ids: vec!["task-1".into()],
            fingerprint: fingerprint.map(str::to_owned),
        };
        assert!(runtime.reads_wait_kind_itself(&project_id, pull_request));
        assert!(
            !runtime
                .reads_wait_kind_itself(&project_id, termloop_domain::PlaybookWaitingOnKind::Other)
        );
        runtime.apply_playbook_watch_observations(vec![observation(None)], NOW);
        assert!(!runtime.reads_wait_kind_itself(&project_id, pull_request));
        assert!(runtime.reads_wait_kind_itself("another-project", pull_request));
        runtime.apply_playbook_watch_observations(vec![observation(Some("open"))], NOW);
        assert!(runtime.reads_wait_kind_itself(&project_id, pull_request));
        std::fs::remove_dir_all(root).unwrap();
    }

    use crate::companion_integrations::playbook_runtime::tests::{
        pipeline_runtime, report_wait_on,
    };
    use crate::companion_integrations::transcript::{
        CompanionMessageRefsInput, CompanionProposedActionInput,
    };
    use termloop_domain::{CompanionProposedActionKind, PlaybookWatch};

    const NOW: u64 = 1_000_000;

    fn stable() -> PlaybookWatchDryRun {
        PlaybookWatchDryRun::Stable("{\"status\": \"inProgress\"}".into())
    }

    fn routine_prompt(runtime: &CoreRuntime, routine_id: &str) -> String {
        runtime
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == routine_id)
            .unwrap()
            .prompt
            .clone()
    }

    fn release_watch() -> PlaybookWatch {
        PlaybookWatch {
            id: "release".into(),
            title: "Release pipeline".into(),
            command: "az pipelines runs show --id {ref} --query status".into(),
        }
    }

    fn propose_task_close(runtime: &mut CoreRuntime, project_id: &str, at: u64) -> Value {
        runtime
            .append_steward_suggestion_with_action(
                "steward-session",
                project_id,
                "proposal",
                CompanionMessageRefsInput {
                    task_id: Some("task-1".into()),
                    ..Default::default()
                },
                Some(CompanionProposedActionInput {
                    kind: "taskClose".into(),
                    evidence: vec!["Jira: Done".into()],
                    watch: None,
                    step_id: None,
                }),
                "Close it.".into(),
                at,
            )
            .unwrap()
    }

    fn always_approved(
        runtime: &CoreRuntime,
        project_id: &str,
    ) -> Vec<CompanionProposedActionKind> {
        runtime
            .store
            .steward_configurations()
            .iter()
            .find(|configuration| configuration.project_id == project_id)
            .unwrap()
            .always_approved_actions
            .clone()
    }

    #[test]
    fn approving_a_kind_always_approves_its_later_proposals_as_they_are_posted() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let first = propose_task_close(&mut runtime, &project_id, NOW);
        assert!(first.get("autoApproved").is_none());
        let proposal_id = first["message"]["id"].as_str().unwrap().to_owned();
        runtime
            .respond_to_companion_proposal(&project_id, &proposal_id, "approveAlways", NOW + 1)
            .unwrap();
        assert_eq!(
            always_approved(&runtime, &project_id),
            [CompanionProposedActionKind::TaskClose]
        );

        let second = propose_task_close(&mut runtime, &project_id, NOW + 2);
        assert_eq!(second["autoApproved"], true);
        assert!(!runtime.companion_has_pending_proposal(&project_id));
        let last = runtime.store.companion_messages().last().unwrap();
        assert_eq!(last.kind, termloop_domain::CompanionMessageKind::Approval);
        assert!(last.content.contains("task_close"));

        runtime
            .set_steward_always_approved_action(
                &project_id,
                CompanionProposedActionKind::TaskClose,
                false,
                NOW + 3,
            )
            .unwrap();
        let third = propose_task_close(&mut runtime, &project_id, NOW + 4);
        assert!(third.get("autoApproved").is_none());
        assert!(runtime.companion_has_pending_proposal(&project_id));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unnamed_action_can_never_be_always_approved() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let proposal = runtime
            .append_steward_suggestion_with_action(
                "steward-session",
                &project_id,
                "proposal",
                CompanionMessageRefsInput::default(),
                Some(CompanionProposedActionInput {
                    kind: "other".into(),
                    evidence: vec![],
                    watch: None,
                    step_id: None,
                }),
                "Do something.".into(),
                NOW,
            )
            .unwrap();
        let proposal_id = proposal["message"]["id"].as_str().unwrap();
        assert!(matches!(
            runtime.respond_to_companion_proposal(&project_id, proposal_id, "approveAlways", NOW),
            Err(CoreError::InvalidParams(_))
        ));
        assert!(always_approved(&runtime, &project_id).is_empty());
        assert!(runtime.companion_has_pending_proposal(&project_id));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_proposed_watch_is_added_only_after_the_user_approves_it() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let proposal = runtime
            .propose_playbook_watch(
                "task-1",
                Some("deployed"),
                release_watch(),
                Some(&stable()),
                NOW,
            )
            .unwrap()
            .expect("a new watch is proposed");
        assert_eq!(proposal["autoApproved"], false);
        // One proposal at a time: the next evaluator's proposal waits.
        assert!(
            runtime
                .propose_playbook_watch(
                    "task-1",
                    Some("deployed"),
                    release_watch(),
                    Some(&stable()),
                    NOW + 1
                )
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            runtime.add_playbook_watch_for_steward(
                "steward-session",
                &project_id,
                release_watch(),
                NOW + 2
            ),
            Err(CoreError::CapabilityDenied)
        ));

        runtime
            .respond_to_companion_proposal(
                &project_id,
                proposal["proposalMessageId"].as_str().unwrap(),
                "approve",
                NOW + 3,
            )
            .unwrap();
        // Only the exact approved watch: a changed command, or a title that
        // merely contains the approved text, is refused.
        let mut altered = release_watch();
        altered.command = "az pipelines runs list".into();
        let mut retitled = release_watch();
        retitled.title = "Release".into();
        for watch in [altered, retitled] {
            assert!(matches!(
                runtime.add_playbook_watch_for_steward(
                    "steward-session",
                    &project_id,
                    watch,
                    NOW + 4
                ),
                Err(CoreError::CapabilityDenied)
            ));
        }
        let added = runtime
            .add_playbook_watch_for_steward(
                "steward-session",
                &project_id,
                release_watch(),
                NOW + 4,
            )
            .unwrap();
        assert_eq!(added["status"], "added");
        let playbook = runtime.store.playbook_for_project(&project_id).unwrap();
        assert_eq!(playbook.revision, 2);
        assert_eq!(playbook.watches, [release_watch()]);
        // The approval ties the watch to the step that proposed it.
        assert!(release_watch().is_named_in(&routine_prompt(&runtime, "routine-deploy")));
        assert!(!release_watch().is_named_in(&routine_prompt(&runtime, "routine-pr")));
        let again = runtime
            .add_playbook_watch_for_steward(
                "steward-session",
                &project_id,
                release_watch(),
                NOW + 5,
            )
            .unwrap();
        assert_eq!(again["status"], "unchanged");
        // A watch the Playbook already has is never proposed again.
        assert!(
            runtime
                .propose_playbook_watch(
                    "task-1",
                    Some("deployed"),
                    release_watch(),
                    Some(&stable()),
                    NOW + 6
                )
                .unwrap()
                .is_none()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_watch_proposal_is_never_approved_for_good() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        for kind in [
            CompanionProposedActionKind::PlaybookWatchAdd,
            CompanionProposedActionKind::TaskDelete,
        ] {
            assert!(matches!(
                runtime.set_steward_always_approved_action(&project_id, kind, true, NOW),
                Err(CoreError::InvalidParams(_))
            ));
        }
        let proposal = runtime
            .propose_playbook_watch(
                "task-1",
                Some("deployed"),
                release_watch(),
                Some(&stable()),
                NOW,
            )
            .unwrap()
            .unwrap();
        assert_eq!(proposal["autoApproved"], false);
        assert!(matches!(
            runtime.respond_to_companion_proposal(
                &project_id,
                proposal["proposalMessageId"].as_str().unwrap(),
                "approveAlways",
                NOW + 1,
            ),
            Err(CoreError::InvalidParams(_))
        ));
        assert!(runtime.companion_has_pending_proposal(&project_id));
        // The proposal carries the exact watch and shows its command.
        let message = runtime.store.companion_messages().last().unwrap();
        let action = message.action.as_ref().unwrap();
        assert_eq!(action.watch.as_ref(), Some(&release_watch()));
        assert!(
            action
                .evidence
                .iter()
                .any(|item| item.starts_with("Command: az pipelines"))
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_approved_watch_never_rewrites_one_the_project_already_defines() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let proposal = runtime
            .propose_playbook_watch(
                "task-1",
                Some("deployed"),
                release_watch(),
                Some(&stable()),
                NOW,
            )
            .unwrap()
            .unwrap();
        runtime
            .respond_to_companion_proposal(
                &project_id,
                proposal["proposalMessageId"].as_str().unwrap(),
                "approve",
                NOW + 1,
            )
            .unwrap();
        // The Builder defined the same id meanwhile.
        let mut builder_watch = release_watch();
        builder_watch.command = "az pipelines runs show --id {ref} --query result".into();
        runtime
            .add_playbook_watch(
                &project_id,
                builder_watch.clone(),
                Some("deployed"),
                NOW + 2,
            )
            .unwrap();
        assert!(matches!(
            runtime.add_playbook_watch_for_steward(
                "steward-session",
                &project_id,
                release_watch(),
                NOW + 3
            ),
            Err(CoreError::CapabilityDenied)
        ));
        let playbook = runtime.store.playbook_for_project(&project_id).unwrap();
        assert_eq!(playbook.watches, [builder_watch]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_first_watch_read_checks_the_step_once_and_an_unchanged_read_never_does() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        runtime
            .add_playbook_watch(
                &project_id,
                PlaybookWatch {
                    id: "status".into(),
                    title: "Status".into(),
                    command: "echo {ref}".into(),
                },
                Some("pr-open"),
                NOW,
            )
            .unwrap();
        report_wait_on(
            &mut runtime,
            &project_id,
            "check-1",
            "Waiting on the status.",
            None,
            Some(termloop_domain::PlaybookWaitingOn {
                kind: termloop_domain::PlaybookWaitingOnKind::Watch,
                reference: Some("1".into()),
                watch_id: Some("status".into()),
            }),
            NOW,
        );
        let read = |runtime: &mut CoreRuntime, at: u64| {
            let probes = runtime.plan_playbook_watches(at);
            let observations = probes
                .into_iter()
                .map(PlaybookWatchProbe::observe)
                .collect::<Vec<_>>();
            assert!(!observations.is_empty());
            runtime.apply_playbook_watch_observations(observations, at)
        };
        assert!(read(&mut runtime, NOW + 1_000));
        // Read again only after the poll interval, and the same output
        // brings nothing forward.
        assert!(runtime.plan_playbook_watches(NOW + 2_000).is_empty());
        assert!(!read(&mut runtime, NOW + 1_000 + WATCH_POLL_INTERVAL_MS));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_watch_that_breaks_a_rule_or_its_dry_run_is_refused_back_to_the_evaluator() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let mut one_pull_request = release_watch();
        one_pull_request.id = "pr673-build-gate".into();
        let mut builtin = release_watch();
        builtin.command = "gh pr view {ref} --json statusCheckRollup".into();
        let unstable = PlaybookWatchDryRun::Unstable;
        for (watch, dry_run) in [
            (one_pull_request, Some(&stable())),
            (builtin, Some(&stable())),
            (release_watch(), None),
            (release_watch(), Some(&PlaybookWatchDryRun::Failed)),
            (release_watch(), Some(&PlaybookWatchDryRun::Empty)),
            (release_watch(), Some(&unstable)),
        ] {
            let answer = runtime
                .propose_playbook_watch("task-1", Some("deployed"), watch, dry_run, NOW)
                .unwrap()
                .expect("a refusal the evaluator reads");
            assert!(answer["refused"].is_string(), "{answer}");
        }
        assert!(!runtime.companion_has_pending_proposal(&project_id));
        // A proposal that passes shows what its sample read printed.
        runtime
            .propose_playbook_watch(
                "task-1",
                Some("deployed"),
                release_watch(),
                Some(&stable()),
                NOW,
            )
            .unwrap()
            .unwrap();
        let action = runtime
            .store
            .companion_messages()
            .last()
            .unwrap()
            .action
            .clone()
            .unwrap();
        assert_eq!(action.step_id.as_deref(), Some("deployed"));
        assert!(
            action
                .evidence
                .iter()
                .any(|item| item.starts_with("Reads: {\"status\""))
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_watch_no_step_names_is_dropped_without_asking() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        runtime
            .add_playbook_watch(&project_id, release_watch(), Some("deployed"), NOW)
            .unwrap();
        // A watch written before watches were tied to steps.
        let mut playbook = runtime
            .store
            .playbook_for_project(&project_id)
            .unwrap()
            .clone();
        playbook.watches.push(PlaybookWatch {
            id: "pr673-build-gate".into(),
            title: "PR 673 build-gate status".into(),
            command: "gh api repos/o/r/commits/{ref}/check-runs".into(),
        });
        let revision = runtime.store.revision();
        runtime
            .store
            .set_playbook_configuration(&runtime.write_authority, playbook, revision)
            .unwrap();
        // Without a step there is nothing to keep a new watch in use.
        let mut loose = release_watch();
        loose.id = "slot".into();
        loose.command = "az webapp show -n {ref} --query state".into();
        assert!(matches!(
            runtime.add_playbook_watch(&project_id, loose, None, NOW + 1),
            Err(CoreError::InvalidParams(_))
        ));

        assert!(runtime.prune_unused_playbook_watches(NOW + 2));
        let playbook = runtime.store.playbook_for_project(&project_id).unwrap();
        assert_eq!(playbook.watches, [release_watch()]);
        assert!(!runtime.prune_unused_playbook_watches(NOW + 3));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn projections_omit_absent_on_enter_and_waits_instead_of_null() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        report_wait_on(
            &mut runtime,
            &project_id,
            "check-1",
            "Open.",
            None,
            None,
            NOW,
        );
        let read = runtime
            .get_playbook(json!({"projectId": project_id}))
            .unwrap();
        for milestone in read["playbook"]["milestones"].as_array().unwrap() {
            assert!(milestone.get("onEnter").is_none(), "{milestone}");
        }
        let board = runtime
            .playbook_runtime(json!({"projectId": project_id}))
            .unwrap();
        let rows = board["steps"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|step| step["progress"].as_array().unwrap().iter())
            .collect::<Vec<_>>();
        assert!(!rows.is_empty());
        for row in rows {
            assert!(row.get("waitingOn").is_none(), "{row}");
            assert!(
                row.get("waitingSinceEpochMs").is_none_or(Value::is_u64),
                "{row}"
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_on_enter_instruction_comes_due_once_per_arrival_after_its_delay() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let mut playbook = runtime
            .store
            .playbook_for_project(&project_id)
            .unwrap()
            .clone();
        playbook.milestones[0].on_enter = Some(termloop_domain::PlaybookStepOnEnter {
            delay_seconds: 60,
            instruction: "Run /investigate on production.".into(),
        });
        let revision = runtime.store.revision();
        runtime
            .store
            .set_playbook_configuration(&runtime.write_authority, playbook, revision)
            .unwrap();
        report_wait_on(
            &mut runtime,
            &project_id,
            "check-1",
            "Open.",
            None,
            None,
            NOW,
        );
        let arrived = NOW + 1_000;

        assert!(
            runtime
                .due_playbook_on_enter_deliveries(arrived + 59_000)
                .is_empty()
        );
        let due = runtime.due_playbook_on_enter_deliveries(arrived + 60_000);
        let task_1 = due
            .iter()
            .find(|delivery| delivery.task_id == "task-1")
            .expect("task-1 has waited long enough")
            .clone();
        assert_eq!(task_1.instruction, "Run /investigate on production.");
        assert_eq!(task_1.arrived_at_epoch_ms, arrived);
        // Without any Agent there is nobody to deliver it to yet.
        assert!(matches!(
            runtime.deliver_playbook_on_enter(&task_1, arrived + 60_000),
            Err(CoreError::NotFound)
        ));

        runtime
            .record_playbook_on_enter_sent(&task_1, arrived + 60_000)
            .unwrap();
        assert!(
            runtime
                .due_playbook_on_enter_deliveries(arrived + 120_000)
                .iter()
                .all(|delivery| delivery.task_id != "task-1")
        );
        assert!(matches!(
            runtime.record_playbook_on_enter_sent(&task_1, arrived + 120_000),
            Err(CoreError::TrackerReportStale)
        ));
        std::fs::remove_dir_all(root).unwrap();
    }
}
