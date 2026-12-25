#![forbid(unsafe_code)]

mod journal;
mod migration;
mod provider_cache;
mod records;
mod run_history;
pub use run_history::ProjectRunHistory;

pub use records::{
    AttributedApplication, ChangePullRequestUpdate, PlaybookApply, ProjectAssistantReset,
    PullRequestLandingUpdate, TaskSourceRemoteUpdate,
};
mod schema_version;
mod transaction;
mod validation;
pub use transaction::StoreTransaction;

pub use provider_cache::{
    CachedPullRequest, ProviderCacheFailure, ProviderCacheHandle, ProviderCacheRow,
};

use migration::decode_and_migrate_state;
use schema_version::CURRENT_SCHEMA_VERSION;

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use termloop_domain::{
    AgentConversationReadiness, AgentConversationReadinessRecord, CompanionMessage,
    ConfigurationVersion, ConfigurationVersionSelection, DeletedSessionRecord, DurableAgentPlan,
    IssueLink, KeepAwakePreference, ManagedWorktreeProof, McpToolDescriptionOverride,
    PlaybookConfiguration, PlaybookStepProgress, ProjectRecord, ProjectTaskAutomationConfiguration,
    RunConfiguration, RunSetupMark, SavedAgentLaunchSelection, SessionArchiveOperation,
    SessionRecord, SessionRelocationOperation, SessionRelocationReceipt, StewardConfiguration,
    StewardConversationRef, TaskArchiveOperation, TaskArchiveSuspension, TaskBranchBinding,
    TaskBranchSet, TaskRecord, TaskSourceConfiguration, TaskWorktreeBinding, TrackerConfiguration,
    WorkflowConfiguration, WorkflowExecution, WorktreeCleanupOperation, WorktreeCleanupReceipt,
    WorktreeProvisioningOperation, WorktreeRepairOperation, WorktreeRepairReceipt,
    WorktreeStaleResolutionOperation, WorktreeStaleResolutionReceipt,
};

// Schema 20 was independently assigned to Ask-To continuation and IssueLink
// sidecars before the branches met; 21 was already written by the Ask-To
// no-expiry migration. Version 22 is the first integrated current schema.
// Version 32 was then independently assigned twice in the same way — once to
// run configurations and setup marks, once to the per-Project delivery
// Playbook — so 33 is the version that means both, and a state file written
// as 32 by either branch migrates into it. Version 34 retires Playbook rules
// and adds per-Task step verdicts. Version 35 adds the explicit persistent
// assistant permission selection. Version 36 repairs orphaned assistant
// conversation-readiness sidecars left by early descriptor cleanup. Version
// 37 added bounded Routine action candidates. Version 38 restores the Worker
// boundary: factual findings are pending Steward review, and each Routine has
// separate Worker-check and Steward-response instructions. Version 39 adds the
// 30-day current Deleted Agent recycle bin. Version 40 adds bounded immutable
// user-configuration versions; it does not retain execution or Task history.
// Version 41 separates the active snapshot pointer from immutable versions so
// moving between existing versions does not append synthetic history. Version
// 42 adds Jira Task Sources. Version 43 moves provider-neutral Task automation
// from each source to one Project sidecar. Version 44 adds the source-owned
// active-Task WIP limit for automatic import. Version 45 adds explicit Task
// automation launch options. Version 46 adds the permission selection.
// Version 47 adds the managed Task branch/worktree prefix. Version 48 adds the
// bounded current set of branches observed in each managed Task worktree.
// Version 49 adds the selected remote base ref to Project Task automation.
// Version 50 removes the retired Routine provider kind from durable state.
// Version 51 removes persistent Workers and binds Routine execution directly
// to the Project Steward. Version 52 adds personal agent profiles and pinned
// current Session instructions. Version 53 permits user overrides of built-in
// agent profiles in the same bounded library. Versions 51 through 55 were also
// independently used by the workflow branch for configurations, executions,
// sidebar results, parallel review routing, and fresh-helper launch selections.
// Version 54 adds the current Agent Creator Session target.
// Version 57 is the first integrated state containing all three feature families.
// Version 58 centralizes Session mutation completion and activation. Version 59
// adds optional Agent Library profile references to workflow helper steps.
// Version 60 adds an optional workflow selection to Project Task automation.
// Version 61 removes orphan conversation readiness left by archived Task deletion.
// Version 63 removes orphan branch sets left by Project deletion.
// Version 64 adds bounded, user-requested Playbook fork evaluation receipts.
// Version 65 adds close-parked Agent sidecars for Tasks closed with a checkout.
// Version 66 adds the native fork source Session ID to Session descriptors.
// Version 67 marks Agents whose provider ended without an explicit stop for
// automatic resume on the next daemon start.
// Version 68 is 67 holding data of TermLoop Teams; see `schema_version.rs`.

pub struct CoreWriteAuthority {
    _private: (),
}

#[doc(hidden)]
pub fn issue_core_write_authority_for_composition() -> CoreWriteAuthority {
    CoreWriteAuthority { _private: () }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CurrentState {
    schema_version: u32,
    #[serde(default)]
    agent_library: termloop_domain::AgentLibrary,
    #[serde(default)]
    session_agent_profiles: Vec<termloop_domain::SessionAgentProfile>,
    revision: u64,
    #[serde(default)]
    mcp_tool_description_overrides: Vec<McpToolDescriptionOverride>,
    projects: Vec<ProjectRecord>,
    #[serde(default)]
    tasks: Vec<TaskRecord>,
    #[serde(default)]
    task_branch_sets: Vec<TaskBranchSet>,
    #[serde(default)]
    task_archive_operations: Vec<TaskArchiveOperation>,
    #[serde(default)]
    task_archive_suspensions: Vec<TaskArchiveSuspension>,
    #[serde(default)]
    session_archive_operations: Vec<SessionArchiveOperation>,
    #[serde(default)]
    session_relocation_operations: Vec<SessionRelocationOperation>,
    #[serde(default)]
    session_relocation_receipts: Vec<SessionRelocationReceipt>,
    #[serde(default)]
    issue_links: Vec<IssueLink>,
    #[serde(default)]
    task_source_configurations: Vec<TaskSourceConfiguration>,
    /// Where pull-request Tasks' changes landed. Omitted when empty, so
    /// state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    task_landings: Vec<termloop_domain::TaskLanding>,
    /// Whose changes a Project works on. Omitted when empty, so state without
    /// any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    project_developers: Vec<termloop_domain::ProjectDevelopers>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pull_request_carrier_decisions: Vec<termloop_domain::PullRequestCarrierDecision>,
    /// What is known about direct merges between tracked branches. Omitted
    /// when empty, so state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    direct_merge_starts: Vec<termloop_domain::DirectMergeStart>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    direct_merge_absences: Vec<termloop_domain::DirectMergeAbsence>,
    /// The later pull requests that take changes to the next branch. Omitted
    /// when empty, so state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    task_change_pull_requests: Vec<termloop_domain::TaskChangePullRequest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unmatched_change_pull_requests: Vec<termloop_domain::UnmatchedChangePullRequest>,
    /// What was last published back to each pull-request Task's pull request.
    /// Omitted when empty, so state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pull_request_verdict_publications: Vec<termloop_domain::PullRequestVerdictPublication>,
    #[serde(default)]
    project_task_automation_configurations: Vec<ProjectTaskAutomationConfiguration>,
    /// How each Project's agents run commands. Omitted when no Project set
    /// one up, so state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    project_run_environments: Vec<termloop_domain::ProjectRunEnvironment>,
    /// Their networks were chosen since runs can use the internet. Omitted
    /// until one is saved, so earlier state stays as it was.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    runs_know_the_internet: bool,
    /// Omitted until an admin chose any, so earlier state stays as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shared_run_limits: Option<termloop_domain::SharedRunLimits>,
    /// Omitted while no Project had one, so earlier state stays as it was.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    environment_setups: Vec<termloop_domain::EnvironmentSetup>,
    /// The newest run of each Project's step helper. Omitted when there was
    /// none, so state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    step_helps: Vec<termloop_domain::StepHelpRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    environment_automations: Vec<termloop_domain::EnvironmentAutomation>,
    /// The dependency caches of Projects that warmed one. Omitted when there
    /// is none, so state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    project_run_caches: Vec<termloop_domain::ProjectRunCache>,
    /// Runs of steps' fixers. Omitted when there was none, so state without
    /// any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    playbook_fixer_runs: Vec<termloop_domain::PlaybookFixerRunRecord>,
    /// What steps did or have to do about their answers. Omitted when there
    /// was none, so state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    playbook_action_runs: Vec<termloop_domain::PlaybookActionRun>,
    /// What an agent action can go on with. Never sent to a client. Omitted
    /// when there is none, so state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    playbook_step_conversations: Vec<termloop_domain::PlaybookStepConversation>,
    /// Work people asked Team agents for, in the order it was asked. Omitted
    /// when there was none, so state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    agent_work: Vec<termloop_domain::AgentWorkRecord>,
    /// Admins' conversations about their Project's workflow. Omitted when
    /// there is none, so state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    workflow_assistant_conversations: Vec<termloop_domain::WorkflowAssistantConversation>,
    /// What people asked for in a thread. Omitted when there is none, so
    /// state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    requests: Vec<termloop_domain::RequestRecord>,
    /// Who builds Projects' approved requests. Omitted while no admin ever
    /// said so, so earlier state serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    request_flows: Vec<termloop_domain::RequestFlow>,
    /// How Projects' changes really travel, as counted. Omitted when nobody
    /// asked, so state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    project_change_histories: Vec<termloop_domain::ProjectChangeHistory>,
    #[serde(default)]
    provisioning_operations: Vec<WorktreeProvisioningOperation>,
    #[serde(default)]
    managed_worktrees: Vec<ManagedWorktreeProof>,
    #[serde(default)]
    cleanup_operations: Vec<WorktreeCleanupOperation>,
    #[serde(default)]
    cleanup_receipts: Vec<WorktreeCleanupReceipt>,
    #[serde(default)]
    repair_operations: Vec<WorktreeRepairOperation>,
    #[serde(default)]
    repair_receipts: Vec<WorktreeRepairReceipt>,
    #[serde(default)]
    stale_resolution_operations: Vec<WorktreeStaleResolutionOperation>,
    #[serde(default)]
    stale_resolution_receipts: Vec<WorktreeStaleResolutionReceipt>,
    #[serde(default)]
    companion_messages: Vec<CompanionMessage>,
    #[serde(default)]
    steward_configurations: Vec<StewardConfiguration>,
    #[serde(default)]
    steward_conversation_refs: Vec<StewardConversationRef>,
    #[serde(default)]
    tracker_configurations: Vec<TrackerConfiguration>,
    #[serde(default)]
    playbook_configurations: Vec<PlaybookConfiguration>,
    /// Projects' own Checks. Omitted when no Project saved one, so state
    /// without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    playbook_check_libraries: Vec<termloop_domain::PlaybookCheckLibrary>,
    #[serde(default)]
    playbook_step_progress: Vec<PlaybookStepProgress>,
    #[serde(default)]
    playbook_evaluations: Vec<termloop_domain::PlaybookEvaluationRecord>,
    /// Each Task's last hand-given pipeline move. Omitted when empty, so
    /// state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    playbook_manual_moves: Vec<termloop_domain::PlaybookManualMove>,
    /// Each Task's path through a Playbook with exits. Omitted when empty, so
    /// state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    playbook_task_routes: Vec<termloop_domain::PlaybookTaskRoute>,
    /// What the watch of each Task's pull request must remember. Omitted when
    /// empty, so state without any serializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    playbook_pull_request_watches: Vec<termloop_domain::PlaybookPullRequestWatch>,
    /// The server's Team agents: added ones and edited built-ins. Omitted
    /// until one is saved, so state without any serializes exactly as before.
    #[serde(
        default,
        skip_serializing_if = "termloop_domain::TeamAgentLibrary::is_unused"
    )]
    team_agents: termloop_domain::TeamAgentLibrary,
    /// The outside tools an admin lets agent actions use. Names only. Omitted
    /// until one was allowed, so earlier state serializes exactly as before.
    #[serde(
        default,
        skip_serializing_if = "termloop_domain::OutsideToolSettings::is_unused"
    )]
    outside_tools: termloop_domain::OutsideToolSettings,
    /// Which Slack channels ask for work in which Project. Omitted when there
    /// is none, so earlier state serializes exactly as before.
    #[serde(default, skip_serializing_if = "termloop_domain::SlackLinks::is_empty")]
    slack_links: termloop_domain::SlackLinks,
    /// Migration-only input. Schema 51 never writes persistent Worker state.
    #[serde(default, skip_serializing)]
    worker_configurations: Vec<serde_json::Value>,
    #[serde(default)]
    run_configurations: Vec<RunConfiguration>,
    #[serde(default)]
    workflow_configurations: Vec<WorkflowConfiguration>,
    #[serde(default)]
    workflow_executions: Vec<WorkflowExecution>,
    #[serde(default)]
    configuration_versions: Vec<ConfigurationVersion>,
    #[serde(default)]
    configuration_version_selections: Vec<ConfigurationVersionSelection>,
    #[serde(default)]
    run_setup_marks: Vec<RunSetupMark>,
    #[serde(default)]
    last_agent_launch_selection: Option<SavedAgentLaunchSelection>,
    #[serde(default = "termloop_domain::default_agent_accounts")]
    agent_accounts: Vec<termloop_domain::AgentAccount>,
    #[serde(default)]
    keep_awake_preference: KeepAwakePreference,
    #[serde(default)]
    agent_fork_preference: termloop_domain::AgentForkPreference,
    #[serde(default)]
    agent_restart_preference: termloop_domain::AgentRestartPreference,
    #[serde(default)]
    agent_plans: Vec<DurableAgentPlan>,
    #[serde(default)]
    agent_conversation_readiness: Vec<AgentConversationReadinessRecord>,
    sessions: Vec<SessionRecord>,
    #[serde(default)]
    deleted_sessions: Vec<DeletedSessionRecord>,
    /// Runs this change takes out of the state. Never part of the document.
    #[serde(skip)]
    pending_runs: run_history::Pending,
}

impl Default for CurrentState {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            agent_library: Default::default(),
            session_agent_profiles: vec![],
            revision: 0,
            mcp_tool_description_overrides: vec![],
            projects: vec![],
            tasks: vec![],
            task_branch_sets: vec![],
            task_archive_operations: vec![],
            task_archive_suspensions: vec![],
            session_archive_operations: vec![],
            session_relocation_operations: vec![],
            session_relocation_receipts: vec![],
            issue_links: vec![],
            task_source_configurations: vec![],
            task_landings: vec![],
            project_developers: vec![],
            pull_request_carrier_decisions: vec![],
            direct_merge_starts: vec![],
            direct_merge_absences: vec![],
            task_change_pull_requests: vec![],
            unmatched_change_pull_requests: vec![],
            pull_request_verdict_publications: vec![],
            project_task_automation_configurations: vec![],
            project_run_environments: vec![],
            runs_know_the_internet: false,
            shared_run_limits: None,
            environment_setups: vec![],
            step_helps: vec![],
            environment_automations: vec![],
            project_run_caches: vec![],
            playbook_fixer_runs: vec![],
            playbook_action_runs: vec![],
            playbook_step_conversations: vec![],
            agent_work: vec![],
            workflow_assistant_conversations: vec![],
            requests: vec![],
            request_flows: vec![],
            project_change_histories: vec![],
            provisioning_operations: vec![],
            managed_worktrees: vec![],
            cleanup_operations: vec![],
            cleanup_receipts: vec![],
            repair_operations: vec![],
            repair_receipts: vec![],
            stale_resolution_operations: vec![],
            stale_resolution_receipts: vec![],
            companion_messages: vec![],
            steward_configurations: vec![],
            steward_conversation_refs: vec![],
            tracker_configurations: vec![],
            playbook_configurations: vec![],
            playbook_check_libraries: vec![],
            playbook_step_progress: vec![],
            playbook_evaluations: vec![],
            playbook_manual_moves: vec![],
            playbook_task_routes: vec![],
            playbook_pull_request_watches: vec![],
            team_agents: Default::default(),
            outside_tools: Default::default(),
            slack_links: Default::default(),
            worker_configurations: vec![],
            run_configurations: vec![],
            workflow_configurations: vec![],
            workflow_executions: vec![],
            configuration_versions: vec![],
            configuration_version_selections: vec![],
            run_setup_marks: vec![],
            last_agent_launch_selection: None,
            agent_accounts: termloop_domain::default_agent_accounts(),
            keep_awake_preference: KeepAwakePreference::default(),
            agent_fork_preference: termloop_domain::AgentForkPreference::default(),
            agent_restart_preference: termloop_domain::AgentRestartPreference::default(),
            agent_plans: vec![],
            agent_conversation_readiness: vec![],
            sessions: vec![],
            deleted_sessions: vec![],
            pending_runs: Default::default(),
        }
    }
}

pub struct Store {
    path: PathBuf,
    state: CurrentState,
    persisted_bytes: usize,
    run_history: run_history::RunHistory,
    /// Writes stay in memory until `commit_transaction`.
    in_transaction: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("unsupported state schema {0}")]
    UnsupportedSchema(u32),
    #[error("record already exists")]
    AlreadyExists,
    #[error("record not found")]
    NotFound,
    #[error("project has Task worktrees")]
    ProjectHasWorktrees,
    #[error("constraint violation")]
    ConstraintViolation,
    #[error("revision conflict")]
    RevisionConflict,
    #[error("resume reference is invalid")]
    InvalidResumeRef,
    #[error("resume provider does not match the Session provider")]
    ResumeProviderMismatch,
    #[error("a different resume reference is already established")]
    ResumeRefReplacement,
    #[error("session cannot be closed while a runtime may exist")]
    SessionNotClosable,
    #[error("Companion transcript quota exceeded")]
    CompanionTranscriptQuotaExceeded,
    #[error("operation ID {operation_id} was reused with a different specification")]
    OperationIdReused { operation_id: String },
    #[error("provisioning operation {operation_id} is already in progress")]
    JournalConflict { operation_id: String },
    #[error("worktree path is held by Task {task_id}")]
    WorktreePathHeld { task_id: String },
    #[error("branch is held by Task {task_id}")]
    BranchHeld { task_id: String },
    #[error("managed worktree proof changed for Task {task_id}")]
    ManagedWorktreeProofChanged { task_id: String },
    #[error("corrupt current-state record")]
    CorruptRecord,
    #[error("the change would leave invalid {rule}")]
    InvalidState { rule: &'static str },
    #[error("storage error: {0}")]
    Io(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BeginProvisioningOutcome {
    Started(WorktreeProvisioningOperation),
    Current(WorktreeProvisioningOperation),
    Completed(ManagedWorktreeProof),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BeginStaleResolutionOutcome {
    Started(WorktreeStaleResolutionOperation),
    Current(WorktreeStaleResolutionOperation),
    Completed(WorktreeStaleResolutionReceipt),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BeginCleanupOutcome {
    Started(WorktreeCleanupOperation),
    Current(WorktreeCleanupOperation),
    Completed(WorktreeCleanupReceipt),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BeginRepairOutcome {
    Started(WorktreeRepairOperation),
    Current(WorktreeRepairOperation),
    Completed(WorktreeRepairReceipt),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupCommit {
    pub task: TaskRecord,
    pub receipt: WorktreeCleanupReceipt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleResolutionCommit {
    pub task: TaskRecord,
    pub receipt: WorktreeStaleResolutionReceipt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairCommit {
    pub task: TaskRecord,
    pub proof: ManagedWorktreeProof,
    pub receipt: WorktreeRepairReceipt,
}

pub struct ProvisioningCommit {
    pub branch: TaskBranchBinding,
    pub worktree: TaskWorktreeBinding,
    pub proof: ManagedWorktreeProof,
    pub updated_at_epoch_ms: u64,
}

impl Store {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let path = path.into();
        let (state, migrated) = if path.exists() {
            decode_and_migrate_state(&fs::read(&path).map_err(io_error)?)?
        } else if let Some(recovered) = recover_interrupted_replace(&path)? {
            // Persist the recovered state under the real name right away.
            (recovered, true)
        } else {
            (CurrentState::default(), false)
        };
        let persisted_bytes = fs::metadata(&path)
            .ok()
            .and_then(|metadata| usize::try_from(metadata.len()).ok())
            .unwrap_or(0);
        let run_history = run_history::RunHistory::new(state_directory_of(&path));
        let mut store = Self {
            path,
            state,
            persisted_bytes,
            run_history,
            in_transaction: false,
        };
        if migrated {
            store.persist()?;
        }
        Ok(store)
    }

    pub fn open_provider_cache(&self) -> Result<ProviderCacheHandle, StoreError> {
        ProviderCacheHandle::open(self.state_directory().join("provider-cache.v1.json"))
    }

    pub fn revision(&self) -> u64 {
        self.state.revision
    }
    /// Whether a daemon from before TermLoop Teams would lose anything here.
    pub fn holds_teams_data(&self) -> bool {
        schema_version::holds_teams_data(&self.state)
    }
    pub fn projects(&self) -> &[ProjectRecord] {
        &self.state.projects
    }
    pub fn mcp_tool_description_overrides(&self) -> &[McpToolDescriptionOverride] {
        &self.state.mcp_tool_description_overrides
    }
    pub fn keep_awake_preference(&self) -> KeepAwakePreference {
        self.state.keep_awake_preference
    }

    pub fn agent_fork_preference(&self) -> termloop_domain::AgentForkPreference {
        self.state.agent_fork_preference
    }

    pub fn agent_restart_preference(&self) -> termloop_domain::AgentRestartPreference {
        self.state.agent_restart_preference
    }
    pub fn tasks(&self) -> &[TaskRecord] {
        &self.state.tasks
    }
    pub fn task_branch_sets(&self) -> &[TaskBranchSet] {
        &self.state.task_branch_sets
    }
    pub fn task_archive_operations(&self) -> &[TaskArchiveOperation] {
        &self.state.task_archive_operations
    }
    pub fn task_archive_suspensions(&self) -> &[TaskArchiveSuspension] {
        &self.state.task_archive_suspensions
    }
    pub fn session_archive_operations(&self) -> &[SessionArchiveOperation] {
        &self.state.session_archive_operations
    }
    pub fn session_relocation_operations(&self) -> &[SessionRelocationOperation] {
        &self.state.session_relocation_operations
    }
    pub fn session_relocation_receipts(&self) -> &[SessionRelocationReceipt] {
        &self.state.session_relocation_receipts
    }
    pub fn issue_links(&self) -> &[IssueLink] {
        &self.state.issue_links
    }
    pub fn task_source_configurations(&self) -> &[TaskSourceConfiguration] {
        &self.state.task_source_configurations
    }
    pub fn project_task_automation_configurations(&self) -> &[ProjectTaskAutomationConfiguration] {
        &self.state.project_task_automation_configurations
    }
    pub fn sessions(&self) -> &[SessionRecord] {
        &self.state.sessions
    }
    pub fn deleted_sessions(&self) -> &[DeletedSessionRecord] {
        &self.state.deleted_sessions
    }
    pub fn agent_plans(&self) -> &[DurableAgentPlan] {
        &self.state.agent_plans
    }
    pub fn agent_conversation_readiness(
        &self,
        session_id: &str,
    ) -> Option<AgentConversationReadiness> {
        self.state
            .agent_conversation_readiness
            .iter()
            .find(|record| record.session_id == session_id)
            .map(|record| record.readiness)
    }
    pub fn agent_last_activity_at(&self, session_id: &str) -> Option<u64> {
        self.state
            .agent_conversation_readiness
            .iter()
            .find(|record| record.session_id == session_id)
            .and_then(|record| record.last_activity_at_epoch_ms)
    }
    pub fn agent_accounts(&self) -> &[termloop_domain::AgentAccount] {
        &self.state.agent_accounts
    }

    pub fn state_directory(&self) -> &Path {
        state_directory_of(&self.path)
    }

    pub fn last_agent_launch_selection(&self) -> Option<&SavedAgentLaunchSelection> {
        self.state.last_agent_launch_selection.as_ref()
    }
    pub fn provisioning_operations(&self) -> &[WorktreeProvisioningOperation] {
        &self.state.provisioning_operations
    }
    pub fn managed_worktrees(&self) -> &[ManagedWorktreeProof] {
        &self.state.managed_worktrees
    }
    pub fn cleanup_operations(&self) -> &[WorktreeCleanupOperation] {
        &self.state.cleanup_operations
    }
    pub fn cleanup_receipts(&self) -> &[WorktreeCleanupReceipt] {
        &self.state.cleanup_receipts
    }
    pub fn repair_operations(&self) -> &[WorktreeRepairOperation] {
        &self.state.repair_operations
    }

    pub fn stale_resolution_operations(&self) -> &[WorktreeStaleResolutionOperation] {
        &self.state.stale_resolution_operations
    }

    pub fn stale_resolution_receipts(&self) -> &[WorktreeStaleResolutionReceipt] {
        &self.state.stale_resolution_receipts
    }
    pub fn repair_receipts(&self) -> &[WorktreeRepairReceipt] {
        &self.state.repair_receipts
    }

    fn commit_or_restore(&mut self, previous: CurrentState) -> Result<u64, StoreError> {
        match self.commit() {
            Ok(revision) => Ok(revision),
            Err(error) => {
                self.state = previous;
                Err(error)
            }
        }
    }

    fn commit(&mut self) -> Result<u64, StoreError> {
        records::agent_library::prune_session_profiles(&mut self.state);
        // A write must never persist state the store would refuse to load:
        // one bad record would then refuse every later write, in every
        // Project, until it is repaired by hand.
        if let Some(rule) = validation::invalid_state_rule(&self.state) {
            return Err(StoreError::InvalidState { rule });
        }
        self.state.revision += 1;
        if self.in_transaction {
            return Ok(self.state.revision);
        }
        self.persist()?;
        Ok(self.state.revision)
    }
}

fn state_directory_of(path: &Path) -> &Path {
    path.parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// A missing state file is not proof of a first run: an interrupted atomic
/// replace can remove the current name while its bytes survive in a sibling.
/// Starting empty would then overwrite every Project on the next write, so the
/// newest decodable leftover is adopted instead.
fn recover_interrupted_replace(path: &Path) -> Result<Option<CurrentState>, StoreError> {
    let leftovers = termloop_platform::interrupted_replace_leftovers(path).map_err(io_error)?;
    let mut newest: Option<CurrentState> = None;
    for leftover in leftovers {
        let Ok(bytes) = fs::read(&leftover) else {
            continue;
        };
        let Ok((state, _)) = decode_and_migrate_state(&bytes) else {
            continue;
        };
        if newest
            .as_ref()
            .is_none_or(|current| state.revision > current.revision)
        {
            newest = Some(state);
        }
    }
    Ok(newest)
}

fn persist_state(
    path: &Path,
    state: &CurrentState,
    previous_size: usize,
) -> Result<usize, StoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }
    // Current state is rewritten atomically, but it does not need presentation
    // whitespace. Compact JSON materially shortens the serialized core-lock
    // hold, and reusing the prior file size avoids repeated large allocations.
    let mut bytes = Vec::with_capacity(previous_size.max(4 * 1024));
    serde_json::to_writer(&mut bytes, state).map_err(|error| StoreError::Io(error.to_string()))?;
    termloop_platform::atomic_replace_private_file(path, &bytes)
        .map_err(|error| StoreError::Io(error.to_string()))?;
    Ok(bytes.len())
}

fn operation_id_owned_by_provisioning(state: &CurrentState, operation_id: &str) -> bool {
    state
        .provisioning_operations
        .iter()
        .any(|operation| operation.operation_id == operation_id)
        || state
            .managed_worktrees
            .iter()
            .any(|proof| proof.operation_id == operation_id)
}

fn operation_id_owned_by_cleanup(state: &CurrentState, operation_id: &str) -> bool {
    state.cleanup_operations.iter().any(|operation| {
        operation.operation_id == operation_id
            || operation.managed_worktree_operation_id == operation_id
    }) || state.cleanup_receipts.iter().any(|receipt| {
        receipt.operation_id == operation_id
            || receipt.managed_worktree_operation_id == operation_id
    })
}

fn operation_id_owned_anywhere(state: &CurrentState, operation_id: &str) -> bool {
    state
        .task_archive_operations
        .iter()
        .any(|operation| operation.operation_id == operation_id)
        || state
            .session_archive_operations
            .iter()
            .any(|operation| operation.operation_id == operation_id)
        || state
            .session_relocation_operations
            .iter()
            .any(|operation| operation.operation_id == operation_id)
        || state
            .session_relocation_receipts
            .iter()
            .any(|receipt| receipt.operation_id == operation_id)
        || operation_id_owned_by_provisioning(state, operation_id)
        || operation_id_owned_by_cleanup(state, operation_id)
        || state.repair_operations.iter().any(|operation| {
            operation.operation_id == operation_id
                || operation.managed_worktree_operation_id == operation_id
        })
        || state.repair_receipts.iter().any(|receipt| {
            receipt.operation_id == operation_id
                || receipt.managed_worktree_operation_id == operation_id
        })
        || state.stale_resolution_operations.iter().any(|operation| {
            operation.operation_id == operation_id
                || operation.managed_worktree_operation_id.as_deref() == Some(operation_id)
        })
        || state.stale_resolution_receipts.iter().any(|receipt| {
            receipt.operation_id == operation_id
                || receipt.managed_worktree_operation_id.as_deref() == Some(operation_id)
        })
}

fn ensure_stale_resolution_tuple(
    state: &CurrentState,
    operation: &WorktreeStaleResolutionOperation,
) -> Result<(), StoreError> {
    let task = state
        .tasks
        .iter()
        .find(|task| task.id == operation.task_id)
        .ok_or(StoreError::NotFound)?;
    let proof = state
        .managed_worktrees
        .iter()
        .find(|proof| proof.task_id == operation.task_id);
    let matches = task.worktree_generation == operation.worktree_generation
        && task
            .worktree
            .as_ref()
            .is_some_and(|binding| binding.path == operation.target_path)
        && match (&operation.managed_worktree_operation_id, proof) {
            (Some(expected), Some(proof)) => {
                operation.worktree_generation > 0
                    && proof.worktree_generation == operation.worktree_generation
                    && proof.operation_id == *expected
                    && proof.registered_worktree_path == operation.target_path
            }
            (None, None) => operation.worktree_generation == 0 && task.branch.is_some(),
            _ => false,
        };
    matches
        .then_some(())
        .ok_or_else(|| StoreError::ManagedWorktreeProofChanged {
            task_id: operation.task_id.clone(),
        })
}

fn ensure_repair_tuple(
    state: &CurrentState,
    operation: &WorktreeRepairOperation,
) -> Result<(), StoreError> {
    let task = state
        .tasks
        .iter()
        .find(|task| task.id == operation.task_id)
        .ok_or(StoreError::NotFound)?;
    let proof = state
        .managed_worktrees
        .iter()
        .find(|proof| proof.task_id == operation.task_id)
        .ok_or(StoreError::ManagedWorktreeProofChanged {
            task_id: operation.task_id.clone(),
        })?;
    let binding = task
        .worktree
        .as_ref()
        .ok_or(StoreError::ManagedWorktreeProofChanged {
            task_id: operation.task_id.clone(),
        })?;
    if task.worktree_generation != operation.expected_worktree_generation
        || proof.worktree_generation != operation.expected_worktree_generation
        || proof.operation_id != operation.managed_worktree_operation_id
        || binding.path != proof.registered_worktree_path
    {
        return Err(StoreError::ManagedWorktreeProofChanged {
            task_id: operation.task_id.clone(),
        });
    }
    Ok(())
}

fn io_error(error: std::io::Error) -> StoreError {
    StoreError::Io(error.to_string())
}

pub fn default_state_path(state_directory: &Path) -> PathBuf {
    state_directory.join("state.v1.json")
}

#[cfg(test)]
mod tests;
