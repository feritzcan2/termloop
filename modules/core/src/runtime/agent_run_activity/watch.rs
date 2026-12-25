//! Reads what the agents at work say from their providers' own records, and
//! hands what is over to the history. The files are read off the core lock.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;

use serde_json::Value;
use termloop_agents::{AgentAccountContext, AgentTranscript};
use termloop_domain::{
    AgentRun, AgentRunActivity, AgentRunActivityKind, AgentRunKind, EnvironmentSetupAgentRun,
    EnvironmentSetupState, PlaybookRunCommands, ResumeRef, bounded_excerpt, one_line,
};

use crate::signed_in_accounts::SignedInAccounts;
use crate::{CoreError, CoreRuntime, store_error};
use termloop_teams_containers::journals::RunJournals;

/// Finding a record walks the provider's whole folder.
const LOOKS_BETWEEN_SEARCHES: u32 = 4;

/// One run whose agent is at work.
#[derive(Clone)]
struct RunAtWork {
    run_id: String,
    project_id: String,
    kind: AgentRunKind,
    id: String,
    /// What its conversation holds from before is another run's.
    since_epoch_ms: u64,
    /// `None` until its Session is there.
    told_in: Option<ToldIn>,
}

/// Where its provider records what it says.
#[derive(Clone, PartialEq, Eq)]
struct ToldIn {
    account: AgentAccountContext,
    /// `None` for Codex, which does not tell it.
    conversation: Option<ResumeRef>,
    folder: String,
}

pub struct RunsAtWork {
    runs: Vec<RunAtWork>,
    journals: RunJournals,
    signed_in: SignedInAccounts,
}

struct Followed {
    run: RunAtWork,
    transcript: Option<AgentTranscript>,
    looks: u32,
}

impl Followed {
    fn read(
        &mut self,
        journals: &RunJournals,
        signed_in: &SignedInAccounts,
        is_last: bool,
        cancellation: &AtomicBool,
    ) {
        let Some(told_in) = &self.run.told_in else {
            return;
        };
        if self.transcript.is_none() {
            let searches = is_last || self.looks.is_multiple_of(LOOKS_BETWEEN_SEARCHES);
            self.looks = self.looks.wrapping_add(1);
            if searches {
                self.transcript = match &told_in.conversation {
                    Some(conversation) => {
                        AgentTranscript::find(&told_in.account, conversation, cancellation)
                    }
                    None => AgentTranscript::find_codex(
                        &told_in.account,
                        &told_in.folder,
                        self.run.since_epoch_ms,
                        cancellation,
                    ),
                };
            }
        }
        let Some(transcript) = &mut self.transcript else {
            return;
        };
        let mut last = self.run.since_epoch_ms;
        let statements = transcript.read_on();
        if !statements.is_empty() {
            // Somebody may have signed in since the last time.
            journals.hide(signed_in.addresses());
        }
        for statement in statements {
            if statement.at_epoch_ms >= self.run.since_epoch_ms {
                journals.said(&self.run.run_id, statement.at_epoch_ms, &statement.text);
                last = last.max(statement.at_epoch_ms + 1);
            }
        }
        self.run.since_epoch_ms = last;
    }
}

/// What the server follows from one look to the next.
#[derive(Default)]
pub struct RunWatch {
    followed: HashMap<String, Followed>,
    changes: u64,
}

pub struct EndedRunActivity {
    project_id: String,
    kind: AgentRunKind,
    id: String,
    activity: AgentRunActivity,
    run_id: String,
}

/// What one look found.
pub struct RunsLooked {
    /// Somebody who looks has something new to see.
    pub changed: bool,
    pub ended: Vec<EndedRunActivity>,
}

impl RunWatch {
    /// Whether a look has nothing to do.
    pub fn is_idle(&self, at_work: &RunsAtWork) -> bool {
        at_work.runs.is_empty()
            && self.followed.is_empty()
            && at_work.journals.changes() == self.changes
    }

    /// Blocking: it reads files.
    pub fn look(&mut self, at_work: RunsAtWork, cancellation: &AtomicBool) -> RunsLooked {
        let RunsAtWork {
            runs,
            journals,
            signed_in,
        } = at_work;
        if runs
            .iter()
            .any(|run| !self.followed.contains_key(&run.run_id))
        {
            journals.hide(signed_in.addresses());
        }
        let now = runs
            .iter()
            .map(|run| run.run_id.clone())
            .collect::<HashSet<_>>();
        for run in runs {
            match self.followed.get_mut(&run.run_id) {
                Some(followed) => {
                    if run.told_in.is_some() && run.told_in != followed.run.told_in {
                        followed.transcript = None;
                        followed.looks = 0;
                        followed.run.told_in = run.told_in;
                    }
                }
                None => {
                    journals.list_as(&run.run_id, run.kind, &run.id);
                    let followed = Followed {
                        run,
                        transcript: None,
                        looks: 0,
                    };
                    self.followed.insert(followed.run.run_id.clone(), followed);
                }
            }
        }
        let mut ended = Vec::new();
        self.followed.retain(|run_id, followed| {
            let is_over = !now.contains(run_id);
            followed.read(&journals, &signed_in, is_over, cancellation);
            if is_over && let Some(activity) = journals.activity(run_id) {
                ended.push(EndedRunActivity {
                    project_id: followed.run.project_id.clone(),
                    kind: followed.run.kind,
                    id: followed.run.id.clone(),
                    activity,
                    run_id: run_id.clone(),
                });
            }
            !is_over
        });
        journals.drop_unused(|run_id| {
            now.contains(run_id) || ended.iter().any(|ended| ended.run_id == run_id)
        });
        let changes = journals.changes();
        let changed = std::mem::replace(&mut self.changes, changes) != changes;
        RunsLooked { changed, ended }
    }
}

/// What the agent said last, on one line.
fn last_words(activity: &AgentRunActivity) -> Option<String> {
    let mut entries = activity.entries.iter().rev();
    let last = entries.find(|entry| entry.kind == AgentRunActivityKind::Said)?;
    let words = one_line(last.text.as_deref()?, usize::MAX);
    (!words.is_empty()).then_some(words)
}

impl CoreRuntime {
    /// Quick: it reads memory only.
    pub fn runs_at_work(&self) -> RunsAtWork {
        let runs = self
            .unattended_runs()
            .into_iter()
            .filter_map(|(session_id, (run_id, label))| {
                let (project_id, kind, id) = (label.project_id?, label.kind?, label.id?);
                let mut sessions = self.store.sessions().iter();
                let session = sessions.find(|session| session.id == session_id);
                Some(RunAtWork {
                    since_epoch_ms: self.run_started_at(kind, &id).unwrap_or_default(),
                    told_in: session.and_then(|session| {
                        Some(ToldIn {
                            account: self.session_agent_account(session).ok()??,
                            conversation: session.resume_ref.clone(),
                            folder: session.process.cwd.clone(),
                        })
                    }),
                    run_id: run_id.to_owned(),
                    project_id,
                    kind,
                    id,
                })
            })
            .collect();
        RunsAtWork {
            runs,
            journals: self.playbook_evaluation.journals().clone(),
            signed_in: self.signed_in_accounts(),
        }
    }

    fn run_started_at(&self, kind: AgentRunKind, id: &str) -> Option<u64> {
        fn started<'a, T>(
            mut records: impl Iterator<Item = T>,
            as_run: impl Fn(T) -> AgentRun<'a>,
            id: &str,
        ) -> Option<u64> {
            records.find_map(|record| {
                let run = as_run(record);
                (run.id() == id).then(|| run.at_epoch_ms())
            })
        }
        let store = &self.store;
        match kind {
            AgentRunKind::Check => {
                started(store.playbook_evaluations().iter(), AgentRun::Check, id)
            }
            AgentRunKind::Fix => started(store.playbook_fixer_runs().iter(), AgentRun::Fix, id),
            // Each attempt is a new agent.
            AgentRunKind::Action => {
                let mut runs = store.playbook_action_runs().iter();
                runs.find(|run| run.id == id)?.last_attempt_at_epoch_ms
            }
            AgentRunKind::Work => {
                let mut work = store.agent_work().iter();
                work.find(|work| work.id == id)?.started_at_epoch_ms
            }
            AgentRunKind::Request => {
                let mut requests = store.requests().iter();
                requests
                    .find_map(|request| {
                        self.current_request_turn(request)
                            .filter(|turn| turn.id == id)
                    })?
                    .started_at_epoch_ms
            }
            AgentRunKind::ContainerHelp => store
                .workflow_assistant_conversation(
                    termloop_domain::CONTAINER_ASSISTANT_CONVERSATION_ID,
                )?
                .turn
                .as_ref()
                .and_then(|turn| turn.started_at_epoch_ms),
            AgentRunKind::Setup => started(store.environment_setups().iter(), AgentRun::Setup, id),
            AgentRunKind::StepHelp => started(store.step_helps().iter(), AgentRun::StepHelp, id),
        }
    }

    /// Whether a run's own record says more now.
    pub fn keep_ended_run_activities(&mut self, ended: Vec<EndedRunActivity>) -> bool {
        let journals = self.playbook_evaluation.journals().clone();
        let mut told = false;
        for ended in ended {
            if let Some(words) = last_words(&ended.activity) {
                let kept = self.store.keep_last_words(
                    &self.write_authority,
                    ended.kind,
                    &ended.id,
                    |max| bounded_excerpt(&words, max),
                );
                told |= kept.unwrap_or(false);
            }
            self.store.keep_agent_run_activity(
                &self.write_authority,
                &ended.project_id,
                (ended.kind, &ended.id),
                ended.activity,
            );
            journals.forget(&ended.run_id);
        }
        told
    }

    /// The journal of a run that is at work, or was a moment ago.
    fn journal_of(&self, run: AgentRun<'_>) -> Option<String> {
        self.unattended_runs()
            .into_values()
            .find(|(_, label)| {
                label.kind == Some(run.kind()) && label.id.as_deref() == Some(run.id())
            })
            .map(|(run_id, _)| run_id.to_owned())
            .or_else(|| {
                self.playbook_evaluation
                    .journals()
                    .listed_as(run.kind(), run.id())
            })
    }

    pub(crate) fn run_now(&self, run: AgentRun<'_>) -> Option<Value> {
        if run.is_over() {
            return None;
        }
        self.playbook_evaluation
            .journals()
            .now(&self.journal_of(run)?)
    }

    /// Of a run whose record does not say it yet.
    pub(crate) fn commands_so_far(&self, run: AgentRun<'_>) -> Option<PlaybookRunCommands> {
        self.playbook_evaluation
            .journals()
            .commands(&self.journal_of(run)?)
    }

    pub(crate) fn run_activity(&self, run: AgentRun<'_>) -> Option<AgentRunActivity> {
        let live = self
            .journal_of(run)
            .and_then(|run_id| self.playbook_evaluation.journals().activity(&run_id));
        live.or_else(|| {
            self.store
                .project_run_history(run.project_id())?
                .activity(run.kind(), run.id())
                .cloned()
        })
    }

    /// From here on the setup under way is a run of an agent.
    pub(crate) fn begin_setup_agent_run(
        &mut self,
        project_id: &str,
        run_id: &str,
    ) -> Result<(), CoreError> {
        let Some(mut setup) = self
            .store
            .environment_setup(project_id)
            .filter(|setup| setup.state == EnvironmentSetupState::Running)
            .cloned()
        else {
            return Err(CoreError::NotFound);
        };
        setup.agent_run = Some(EnvironmentSetupAgentRun {
            id: run_id.to_owned(),
            started_at_epoch_ms: termloop_platform::current_epoch_ms(),
            commands: None,
        });
        self.playbook_evaluation
            .note_setup_agent_run(setup.agent_run.clone());
        self.store
            .keep_environment_setup(&self.write_authority, setup, None)
            .map_err(store_error)
    }
}

#[cfg(test)]
pub(crate) mod tests;
