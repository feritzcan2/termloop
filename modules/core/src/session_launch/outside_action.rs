//! The launch of an agent that does something outside TermLoop: unattended,
//! in an empty folder of its own, with exactly the tools its action names.

use termloop_domain::{AgentLaunchSelection, PlaybookStepConversation, ResumeRef};
use termloop_invocation::{AgentConversationLaunch, EarlierWork};

use super::{AgentLaunchPlan, AgentMcpRole};
use crate::{CoreError, CoreRuntime};

pub(super) struct ContinuedStep {
    source: ResumeRef,
    /// The id a fresh conversation would get. The copy's own is the
    /// provider's choice.
    fresh: Option<ResumeRef>,
}

impl CoreRuntime {
    /// `None` when the agent cannot start.
    pub(crate) fn plan_outside_action(
        &self,
        run_id: &str,
        project_id: &str,
        directory: String,
        selection: AgentLaunchSelection,
        context: termloop_invocation::OutsideActionContext,
    ) -> Result<Option<AgentLaunchPlan>, CoreError> {
        let Some(mut plan) =
            self.plan_evaluator_launch_in(project_id, directory, None, "claude", selection)?
        else {
            return Ok(None);
        };
        plan.mcp_role = AgentMcpRole::OutsideAction {
            run_id: run_id.to_owned(),
        };
        plan.fork_name = Some("Outside action".into());
        plan.outside_action_context = Some(context);
        Ok(Some(plan))
    }

    pub(super) fn revalidate_outside_action_launch(
        &self,
        plan: &AgentLaunchPlan,
    ) -> Result<(), CoreError> {
        let AgentMcpRole::OutsideAction { run_id } = &plan.mcp_role else {
            return Ok(());
        };
        let may_start = plan.outside_action_context.as_ref().is_some_and(|context| {
            self.outside_action_may_start(
                run_id,
                &plan.session_id,
                plan.runtime_epoch,
                &context.tools,
            )
        });
        if may_start {
            Ok(())
        } else {
            Err(CoreError::TrackerReportStale)
        }
    }
}

impl AgentLaunchPlan {
    /// Begins with a copy of `known` where this launch runs with the same
    /// provider and account. Its limits stay those of a fresh one.
    pub(crate) fn continue_step_conversation(
        &mut self,
        known: &PlaybookStepConversation,
        earlier: EarlierWork,
    ) -> bool {
        let account = self.account.as_ref().map(|account| &account.account_id);
        let same = account == known.account_id.as_ref()
            && self
                .resume_ref
                .as_ref()
                .is_some_and(|fresh| fresh.provider == known.resume_ref.provider);
        if same && let Some(context) = &mut self.outside_action_context {
            context.earlier = Some(earlier);
            self.continued_step = Some(ContinuedStep {
                source: known.resume_ref.clone(),
                fresh: self.resume_ref.take(),
            });
        }
        same
    }

    /// Reads the disk: never call it under the core lock. A conversation that
    /// is not certainly there is let go and the launch is a fresh one, which
    /// is safe only because nothing was started yet. Returns whether it was.
    pub fn let_go_of_lost_conversation(&mut self) -> bool {
        let environment = termloop_platform::LaunchEnvironment::os_baseline();
        let lost = self.continued_step.take_if(|continued| {
            !termloop_agents::claude_conversation_is_kept(
                self.account.as_ref(),
                &continued.source,
                &environment,
            )
        });
        let Some(lost) = lost else {
            return false;
        };
        self.resume_ref = lost.fresh;
        if let Some(context) = &mut self.outside_action_context {
            context.earlier = None;
        }
        true
    }

    /// What a later action could go on with, once this check was answered.
    pub(crate) fn began_conversation(&self) -> Option<(ResumeRef, Option<String>)> {
        let account = self.account.as_ref();
        Some((
            self.resume_ref.clone()?,
            account.map(|account| account.account_id.clone()),
        ))
    }
}

pub(super) fn outside_action_launch(
    plan: &AgentLaunchPlan,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<termloop_invocation::AgentObservationLaunch<'_>>,
    mcp: termloop_invocation::AgentMcpLaunch<'_>,
) -> Result<termloop_invocation::LaunchPayload, termloop_invocation::InvocationError> {
    let conversation = match &plan.continued_step {
        Some(continued) => AgentConversationLaunch::Fork {
            source_ref: &continued.source,
        },
        None => conversation,
    };
    termloop_invocation::outside_action_headless(
        &plan.agent_id,
        &plan.cwd,
        &plan.interactive_options.clone().unwrap_or_default(),
        conversation.in_account(plan.account.as_ref()),
        observation,
        mcp,
        plan.outside_action_context
            .as_ref()
            .ok_or(termloop_invocation::InvocationError::InvalidPromptBinding)?,
    )
}
