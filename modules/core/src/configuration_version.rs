use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use termloop_domain::{
    ImproverSessionTarget, ImproverSessionTargetKind, McpToolDescription, PlaybookStepAction,
    RoutineActionHandling, RoutineTriggerMode, RunConfiguration, RunConfigurationEnvVar,
    RunConfigurationKind, RunSetupPolicy, StewardAgentId, StewardConfiguration,
    TrackerConfiguration,
};

mod patch;
mod run_snapshot;
pub use patch::{JsonPatchOp, JsonPatchOperation};

use crate::companion_integrations::playbook::{PlaybookMilestoneDraft, PlaybookPipelineDraft};
use crate::{
    AssistantAvailability, CoreError, CoreRuntime, StewardConfigurationUpdate, required_string,
    store_error,
};

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StewardSnapshot {
    agent_id: StewardAgentId,
    model: String,
    permission: String,
    reasoning: String,
    enabled: bool,
    system_prompt: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RoutineSnapshot {
    trigger_mode: RoutineTriggerMode,
    name: String,
    instructions: String,
    while_waiting: RoutineWhileWaitingSnapshot,
    enabled: bool,
    schedule_interval_seconds: u64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RoutineWhileWaitingSnapshot {
    mode: RoutineActionHandling,
    instructions: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PlaybookSnapshot {
    active_pipeline_name: String,
    milestones: Vec<PlaybookMilestoneDraft>,
    saved_pipelines: Vec<PlaybookPipelineDraft>,
    /// Absent in versions saved before Playbook hours, which had none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active_hours: Option<termloop_domain::PlaybookActiveHours>,
    /// Absent in versions saved before Playbook watches, and when there are
    /// none; an absent value keeps the current watches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    watches: Option<Vec<termloop_domain::PlaybookWatch>>,
    /// Absent in versions that follow the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_step_entries: Option<u32>,
    /// Absent in versions that said nothing about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    change_path: Option<termloop_domain::PlaybookChangePath>,
    /// Absent in versions with one chain of steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    independent_lines: Option<bool>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RunConfigurationSnapshot {
    name: String,
    kind: RunConfigurationKind,
    command: String,
    working_directory: String,
    env: Vec<RunConfigurationEnvVar>,
    setup_command: Option<String>,
    setup_policy: RunSetupPolicy,
    url_auto_detect: bool,
    fallback_urls: Vec<String>,
    auto_open_first_url: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewRoutineSnapshot {
    name: String,
    trigger_mode: RoutineTriggerMode,
    instructions: String,
    while_waiting: RoutineWhileWaitingSnapshot,
    enabled: bool,
    schedule_interval_seconds: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LegacyRoutineSnapshot {
    kind: String,
    trigger_mode: RoutineTriggerMode,
    name: String,
    prompt: String,
    steward_instructions: String,
    #[serde(rename = "workerId")]
    _worker_id: String,
    enabled: bool,
    schedule_interval_seconds: u64,
    action_handling: RoutineActionHandling,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LegacyNewRoutineSnapshot {
    kind: String,
    trigger_mode: RoutineTriggerMode,
    name: String,
    prompt: String,
    steward_instructions: String,
    enabled: bool,
    schedule_interval_seconds: u64,
    action_handling: RoutineActionHandling,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LegacyPlaybookSnapshot {
    active_pipeline_name: String,
    milestones: Vec<LegacyPlaybookMilestoneDraft>,
    saved_pipelines: Vec<LegacyPlaybookPipelineDraft>,
    #[serde(rename = "workerId")]
    _worker_id: Option<String>,
    #[serde(rename = "preferredWorkerAgentId")]
    _preferred_worker_agent_id: StewardAgentId,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LegacyPlaybookPipelineDraft {
    name: String,
    milestones: Vec<LegacyPlaybookMilestoneDraft>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LegacyPlaybookMilestoneDraft {
    id: String,
    title: String,
    gate: termloop_domain::PlaybookGateKind,
    check: LegacyPlaybookStepCheckDraft,
    retry_delay_seconds: u64,
    condition: String,
    approver: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LegacyPlaybookStepCheckDraft {
    kind: String,
    instructions: String,
    steward_instructions: String,
    action_handling: RoutineActionHandling,
    #[serde(rename = "workerId")]
    _worker_id: Option<String>,
}

impl TryFrom<LegacyRoutineSnapshot> for RoutineSnapshot {
    type Error = CoreError;

    fn try_from(value: LegacyRoutineSnapshot) -> Result<Self, Self::Error> {
        require_legacy_routine_kind(&value.kind)?;
        Ok(Self {
            trigger_mode: value.trigger_mode,
            name: value.name,
            instructions: value.prompt,
            while_waiting: RoutineWhileWaitingSnapshot {
                mode: value.action_handling,
                instructions: value.steward_instructions,
            },
            enabled: value.enabled,
            schedule_interval_seconds: value.schedule_interval_seconds,
        })
    }
}

impl TryFrom<LegacyNewRoutineSnapshot> for NewRoutineSnapshot {
    type Error = CoreError;

    fn try_from(value: LegacyNewRoutineSnapshot) -> Result<Self, Self::Error> {
        require_legacy_routine_kind(&value.kind)?;
        Ok(Self {
            name: value.name,
            trigger_mode: value.trigger_mode,
            instructions: value.prompt,
            while_waiting: RoutineWhileWaitingSnapshot {
                mode: value.action_handling,
                instructions: value.steward_instructions,
            },
            enabled: value.enabled,
            schedule_interval_seconds: value.schedule_interval_seconds,
        })
    }
}

impl TryFrom<LegacyPlaybookMilestoneDraft> for PlaybookMilestoneDraft {
    type Error = CoreError;

    fn try_from(value: LegacyPlaybookMilestoneDraft) -> Result<Self, Self::Error> {
        require_legacy_routine_kind(&value.check.kind)?;
        Ok(Self {
            id: value.id,
            title: value.title,
            gate: value.gate,
            complete_when: merge_legacy_complete_when(value.check.instructions, value.condition),
            while_waiting: crate::companion_integrations::playbook::PlaybookWhileWaitingDraft {
                mode: value.check.action_handling,
                instructions: value.check.steward_instructions,
            },
            retry_delay_seconds: value.retry_delay_seconds,
            approver: value.approver,
            deterministic_check: None,
            agent_report: termloop_domain::PlaybookAgentReportPolicy::default(),
            rewind: None,
            restart_on_new_pull_request: false,
            keep_watching: None,
            evaluator_models: None,
            team_agent_id: None,
            fixer_team_agent_id: None,
            fixer_job: None,
            active_hours: None,
            steward_delivery: termloop_domain::PlaybookStewardDelivery::default(),
            on_enter: None,
            check_id: None,
            on_yes: Default::default(),
            on_no: Default::default(),
            on_yes_actions: None,
            on_no_actions: None,
            ways: None,
        })
    }
}

fn merge_legacy_complete_when(instructions: String, condition: String) -> String {
    let instructions = instructions.trim();
    let condition = condition.trim();
    match (instructions.is_empty(), condition.is_empty()) {
        (false, false) => format!("{instructions}\n\nApplies when: {condition}"),
        (false, true) => instructions.to_owned(),
        (true, false) => condition.to_owned(),
        (true, true) => String::new(),
    }
}

impl TryFrom<LegacyPlaybookSnapshot> for PlaybookSnapshot {
    type Error = CoreError;

    fn try_from(value: LegacyPlaybookSnapshot) -> Result<Self, Self::Error> {
        Ok(Self {
            active_pipeline_name: value.active_pipeline_name,
            milestones: value
                .milestones
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            saved_pipelines: value
                .saved_pipelines
                .into_iter()
                .map(|pipeline| {
                    Ok(PlaybookPipelineDraft {
                        name: pipeline.name,
                        milestones: pipeline
                            .milestones
                            .into_iter()
                            .map(TryInto::try_into)
                            .collect::<Result<_, CoreError>>()?,
                    })
                })
                .collect::<Result<_, CoreError>>()?,
            active_hours: None,
            watches: None,
            max_step_entries: None,
            change_path: None,
            independent_lines: None,
        })
    }
}

fn require_legacy_routine_kind(value: &str) -> Result<(), CoreError> {
    matches!(
        value,
        "slack" | "jira" | "runtime" | "delivery" | "ciPr" | "custom"
    )
    .then_some(())
    .ok_or_else(|| CoreError::InvalidParams("content".into()))
}

#[derive(Debug, Clone)]
pub struct ConfigurationApplicationPlan {
    pub project_id: String,
    pub target: ImproverSessionTarget,
    pub content: String,
    pub summary: String,
    pub expected_previous_version_id: Option<String>,
    pub expected_current_content: Option<String>,
    pub source_session_id: Option<String>,
    pub selected_existing_version_id: Option<String>,
}

#[derive(Debug, Default)]
pub struct ConfigurationApplicationEffects {
    pub steward_change: Option<crate::CommittedStewardChange>,
    pub tracker_runtime_changed: bool,
}

pub struct ConfigurationApplicationCommit {
    pub result: Result<Value, CoreError>,
    pub effects: ConfigurationApplicationEffects,
}

impl CoreRuntime {
    pub fn sync_external_configuration_version(
        &mut self,
        project_id: &str,
        target: ImproverSessionTarget,
        content: String,
        observed_at_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        if !self.project_exists(project_id)
            || !matches!(
                target.target_kind,
                ImproverSessionTargetKind::SettingsSkill
                    | ImproverSessionTargetKind::SettingsPrompt
                    | ImproverSessionTargetKind::SettingsMcpTool
            )
        {
            return Err(CoreError::InvalidParams("target".into()));
        }
        let content = self.canonicalize_configuration_content(project_id, &target, &content)?;
        self.store
            .sync_external_configuration_version(
                &self.write_authority,
                project_id,
                target,
                content,
                observed_at_epoch_ms,
            )
            .map_err(store_error)?;
        Ok(())
    }

    pub(crate) fn list_configuration_versions(&self, params: Value) -> Result<Value, CoreError> {
        let project_id = required_string(&params, "projectId")?;
        let target = target_from_wire(&params)?;
        if !self.project_exists(&project_id) {
            return Err(CoreError::NotFound);
        }
        let versions = self
            .store
            .configuration_versions()
            .iter()
            .filter(|version| version.project_id == project_id && version.target == target)
            .map(version_value)
            .collect::<Vec<_>>();
        let active_version_id = self
            .store
            .active_configuration_version(&project_id, &target)
            .map(|version| version.id.as_str());
        Ok(json!({
            "target": target_value(&target),
            "activeVersionId": active_version_id,
            "versions": versions,
            "stateRevision": self.store.revision(),
        }))
    }

    pub fn read_improver_configuration_version(
        &self,
        session_id: &str,
        target: &ImproverSessionTarget,
    ) -> Result<Value, CoreError> {
        let session = self
            .store
            .sessions()
            .iter()
            .find(|session| session.id == session_id)
            .ok_or(CoreError::NotFound)?;
        if session.improver_target.as_ref() != Some(target) {
            return Err(CoreError::CapabilityDenied);
        }
        if target.target_kind == ImproverSessionTargetKind::WorkflowDraft {
            self.require_workflow_creator_session(session_id, target)?;
        }
        let active = self
            .store
            .active_configuration_version(&session.project_id, target);
        let content = active
            .map(|version| {
                self.canonicalize_configuration_content(
                    &session.project_id,
                    target,
                    &version.content,
                )
            })
            .transpose()?;
        Ok(json!({
            "activeVersionId": active.map(|version| version.id.as_str()),
            "content": content,
            "stateRevision": self.store.revision(),
        }))
    }

    pub fn prepare_improver_configuration_write(
        &self,
        session_id: &str,
        target: &ImproverSessionTarget,
        expected_active_version_id: Option<String>,
        content: String,
        summary: String,
    ) -> Result<ConfigurationApplicationPlan, CoreError> {
        let session = self
            .store
            .sessions()
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
            .ok_or(CoreError::NotFound)?;
        if session.improver_target.as_ref() != Some(target) {
            return Err(CoreError::CapabilityDenied);
        }
        if target.target_kind == ImproverSessionTargetKind::WorkflowDraft {
            self.require_workflow_creator_session(session_id, target)?;
            self.validate_workflow_proposal_source(&session.project_id, target, &content)?;
        }
        let active = self
            .store
            .active_configuration_version(&session.project_id, target);
        let active_id = active.map(|version| version.id.clone());
        if active_id != expected_active_version_id {
            return Err(CoreError::RevisionConflict);
        }
        let content =
            self.canonicalize_configuration_content(&session.project_id, target, &content)?;
        if target.target_kind == ImproverSessionTargetKind::Playbook {
            self.require_known_agent_actions(&session.project_id, &content)?;
        }
        Ok(ConfigurationApplicationPlan {
            project_id: session.project_id,
            target: target.clone(),
            content,
            summary: summary.trim().to_owned(),
            expected_previous_version_id: active_id,
            expected_current_content: active.map(|version| version.content.clone()),
            source_session_id: Some(session_id.to_owned()),
            selected_existing_version_id: None,
        })
    }

    /// An agent that improves a Playbook may keep or remove what an agent does
    /// outside TermLoop or as a pull request of its own, never add or change it: that takes an admin's own
    /// request.
    fn require_known_agent_actions(
        &self,
        project_id: &str,
        content: &str,
    ) -> Result<(), CoreError> {
        let snapshot: PlaybookSnapshot = parse_snapshot(content)?;
        let current = self.store.playbook_for_project(project_id);
        let is_known = |step: &PlaybookMilestoneDraft, yes: bool, action: &PlaybookStepAction| {
            current.is_some_and(|current| {
                current.all_milestones().any(|known| {
                    step.id == known.id
                        && if yes {
                            known.on_yes_actions.contains(action)
                        } else {
                            known.on_no_actions.contains(action)
                        }
                })
            })
        };
        let steps = snapshot.milestones.iter().chain(
            snapshot
                .saved_pipelines
                .iter()
                .flat_map(|pipeline| &pipeline.milestones),
        );
        for step in steps {
            if step.ways.is_some() {
                return Err(CoreError::InvalidParams(format!(
                    "step \"{}\": how it is done is not part of a version; leave ways out",
                    step.title
                )));
            }
            for (yes, actions) in [(true, &step.on_yes_actions), (false, &step.on_no_actions)] {
                if actions.iter().flatten().any(|action| {
                    !matches!(action, PlaybookStepAction::Comment { .. })
                        && !is_known(step, yes, action)
                }) {
                    return Err(CoreError::InvalidParams(format!(
                        "step \"{}\": only an admin adds or changes what an agent does outside TermLoop or as a new pull request; keep that action exactly as it is or remove it",
                        step.title
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn prepare_configuration_version_restore(
        &self,
        params: Value,
    ) -> Result<ConfigurationApplicationPlan, CoreError> {
        let project_id = required_string(&params, "projectId")?;
        let version_id = required_string(&params, "versionId")?;
        let expected_active_version_id =
            required_nullable_string(&params, "expectedActiveVersionId")?;
        let version = self
            .store
            .configuration_versions()
            .iter()
            .find(|version| version.id == version_id && version.project_id == project_id)
            .cloned()
            .ok_or(CoreError::NotFound)?;
        let active_id = self
            .store
            .active_configuration_version(&project_id, &version.target)
            .map(|active| active.id.clone());
        let expected_current_content = self
            .store
            .active_configuration_version(&project_id, &version.target)
            .map(|active| active.content.clone());
        if active_id != expected_active_version_id {
            return Err(CoreError::RevisionConflict);
        }
        let content = self.canonicalize_configuration_content(
            &project_id,
            &version.target,
            &version.content,
        )?;
        Ok(ConfigurationApplicationPlan {
            project_id,
            target: version.target,
            content,
            summary: format!("Restored version {}", version.sequence),
            expected_previous_version_id: active_id,
            expected_current_content,
            source_session_id: None,
            selected_existing_version_id: Some(version.id),
        })
    }

    pub fn finish_configuration_application(
        &mut self,
        plan: ConfigurationApplicationPlan,
        activated_target: ImproverSessionTarget,
        activated_content: String,
        created_at_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        let previous_version_id = (activated_target == plan.target)
            .then_some(plan.expected_previous_version_id.as_deref())
            .flatten();
        let version =
            if let Some(selected_version_id) = plan.selected_existing_version_id.as_deref() {
                if activated_target != plan.target {
                    return Err(CoreError::InvalidParams("versionId".into()));
                }
                self.store
                    .select_configuration_version(
                        &self.write_authority,
                        &plan.project_id,
                        &activated_target,
                        previous_version_id,
                        selected_version_id,
                        &activated_content,
                    )
                    .map_err(store_error)?
            } else {
                self.store
                    .finalize_configuration_activation(
                        &self.write_authority,
                        &plan.project_id,
                        &activated_target,
                        previous_version_id,
                        &activated_content,
                        &plan.summary,
                        plan.source_session_id.as_deref(),
                        created_at_epoch_ms,
                    )
                    .map_err(store_error)?
            };
        Ok(json!({
            "target": target_value(&activated_target),
            "activeVersion": version_value(&version),
            "stateRevision": self.store.revision(),
        }))
    }

    pub fn apply_owned_configuration_application(
        &mut self,
        plan: ConfigurationApplicationPlan,
        availability: AssistantAvailability,
        created_at_epoch_ms: u64,
    ) -> Result<ConfigurationApplicationCommit, CoreError> {
        let active = self
            .store
            .active_configuration_version(&plan.project_id, &plan.target);
        if active.map(|version| version.id.as_str()) != plan.expected_previous_version_id.as_deref()
            || active.map(|version| version.content.as_str())
                != plan.expected_current_content.as_deref()
        {
            return Err(CoreError::RevisionConflict);
        }
        let mut effects = ConfigurationApplicationEffects::default();
        let activated_target = match plan.target.target_kind {
            // A creator writes only its separate proposal. Explicit manual
            // workflow create/update commands remain the only save path.
            ImproverSessionTargetKind::WorkflowDraft => {
                if let Some(session_id) = &plan.source_session_id {
                    self.require_workflow_creator_session(session_id, &plan.target)?;
                    self.validate_workflow_proposal_source(
                        &plan.project_id,
                        &plan.target,
                        &plan.content,
                    )?;
                }
                let result = self.finish_configuration_application(
                    plan.clone(),
                    plan.target.clone(),
                    plan.content.clone(),
                    created_at_epoch_ms,
                );
                return Ok(ConfigurationApplicationCommit { result, effects });
            }
            ImproverSessionTargetKind::AgentCreator => return Err(CoreError::CapabilityDenied),
            ImproverSessionTargetKind::StewardInstructions => {
                let snapshot: StewardSnapshot = parse_snapshot(&plan.content)?;
                let commit = self.set_steward_configuration(StewardConfigurationUpdate {
                    playbook_evaluator: None,
                    auto_compaction: None,
                    project_id: &plan.project_id,
                    agent_id: agent_wire(snapshot.agent_id),
                    model: snapshot.model,
                    permission: snapshot.permission,
                    reasoning: snapshot.reasoning,
                    enabled: snapshot.enabled,
                    system_prompt: snapshot.system_prompt,
                    expected_revision: self.store.revision(),
                    capability: availability,
                    updated_at_epoch_ms: created_at_epoch_ms,
                })?;
                effects.steward_change = Some(commit.change);
                plan.target.clone()
            }
            ImproverSessionTargetKind::RoutineInstructions => {
                let snapshot: RoutineSnapshot = parse_snapshot(&plan.content)?;
                let routine_id = plan
                    .target
                    .target_id
                    .as_deref()
                    .ok_or_else(|| CoreError::InvalidParams("targetId".into()))?;
                self.apply_routine_snapshot(
                    routine_id,
                    &plan.project_id,
                    snapshot,
                    created_at_epoch_ms,
                )?;
                effects.tracker_runtime_changed = true;
                plan.target.clone()
            }
            ImproverSessionTargetKind::RoutineBuilder => {
                let snapshot: NewRoutineSnapshot = parse_snapshot(&plan.content)?;
                let routine_id = termloop_platform::generate_opaque_id();
                let routine = RoutineSnapshot {
                    trigger_mode: snapshot.trigger_mode,
                    name: snapshot.name,
                    instructions: snapshot.instructions,
                    while_waiting: snapshot.while_waiting,
                    enabled: snapshot.enabled,
                    schedule_interval_seconds: snapshot.schedule_interval_seconds,
                };
                self.apply_new_routine_snapshot(
                    &routine_id,
                    &plan.project_id,
                    routine,
                    created_at_epoch_ms,
                )?;
                effects.tracker_runtime_changed = true;
                ImproverSessionTarget {
                    target_kind: ImproverSessionTargetKind::RoutineInstructions,
                    target_id: Some(routine_id),
                }
            }
            ImproverSessionTargetKind::Playbook => {
                let snapshot: PlaybookSnapshot = parse_snapshot(&plan.content)?;
                // Going back to a version is itself something to go back from.
                if plan.selected_existing_version_id.is_some() {
                    self.store
                        .keep_active_playbook_version(&self.write_authority, &plan.project_id)
                        .map_err(store_error)?;
                }
                let current = self.store.playbook_for_project(&plan.project_id);
                let before_steward = self.capture_steward_change(&plan.project_id);
                let routine_capacity = snapshot.milestones.len()
                    + snapshot
                        .saved_pipelines
                        .iter()
                        .map(|pipeline| pipeline.milestones.len())
                        .sum::<usize>();
                let result = self.update_playbook(
                    json!({
                        "projectId": plan.project_id,
                        "activePipelineName": snapshot.active_pipeline_name,
                        "milestones": naming_actions(json!(snapshot.milestones)),
                        "savedPipelines": snapshot
                            .saved_pipelines
                            .iter()
                            .map(|pipeline| json!({
                                "name": pipeline.name,
                                "milestones": naming_actions(json!(pipeline.milestones)),
                            }))
                            .collect::<Vec<_>>(),
                        "activeHours": snapshot.active_hours,
                        "watches": snapshot.watches,
                        "maxStepEntries": snapshot.max_step_entries,
                        "changePath": snapshot.change_path,
                        "independentLines": snapshot.independent_lines.unwrap_or(false),
                        "expectedPlaybookRevision": current.map_or(0, |value| value.revision),
                        "expectedRevision": self.store.revision(),
                    }),
                    (0..routine_capacity)
                        .map(|_| termloop_platform::generate_opaque_id())
                        .collect(),
                    created_at_epoch_ms,
                )?;
                let _ = result;
                effects.tracker_runtime_changed = true;
                let steward_change = self.committed_steward_change(before_steward);
                if steward_change.changed() {
                    effects.steward_change = Some(steward_change);
                }
                plan.target.clone()
            }
            ImproverSessionTargetKind::RunConfiguration => {
                let snapshot: RunConfigurationSnapshot = parse_snapshot(&plan.content)?;
                let mut params = serde_json::to_value(snapshot)
                    .map_err(|error| CoreError::Store(error.to_string()))?;
                params["expectedRevision"] = json!(self.store.revision());
                let configuration_id = plan
                    .target
                    .target_id
                    .as_ref()
                    .ok_or_else(|| CoreError::InvalidParams("targetId".into()))?;
                params["configurationId"] = json!(configuration_id);
                self.handle("runConfiguration.update", params)?;
                plan.target.clone()
            }
            ImproverSessionTargetKind::NewRunConfiguration => {
                let snapshot: RunConfigurationSnapshot = parse_snapshot(&plan.content)?;
                let mut params = serde_json::to_value(snapshot)
                    .map_err(|error| CoreError::Store(error.to_string()))?;
                params["expectedRevision"] = json!(self.store.revision());
                params["projectId"] = json!(plan.project_id.clone());
                let result = self.handle("runConfiguration.create", params)?;
                ImproverSessionTarget {
                    target_kind: ImproverSessionTargetKind::RunConfiguration,
                    target_id: result["configuration"]["id"]
                        .as_str()
                        .map(ToOwned::to_owned),
                }
            }
            ImproverSessionTargetKind::SettingsMcpTool => {
                let tool = plan
                    .target
                    .target_id
                    .as_deref()
                    .ok_or_else(|| CoreError::InvalidParams("targetId".into()))?;
                self.update_mcp_tool_description(json!({
                    "tool": tool,
                    "description": plan.content.clone(),
                    "expectedRevision": self.store.revision(),
                }))?;
                plan.target.clone()
            }
            ImproverSessionTargetKind::SettingsSkill
            | ImproverSessionTargetKind::SettingsPrompt => {
                return Err(CoreError::InvalidParams(
                    "externalConfigurationTarget".into(),
                ));
            }
        };
        let activated_content = self
            .store
            .active_configuration_version(&plan.project_id, &activated_target)
            .map(|version| version.content.clone())
            .unwrap_or_else(|| plan.content.clone());
        let result = self.finish_configuration_application(
            plan,
            activated_target,
            activated_content,
            created_at_epoch_ms,
        );
        // The target write already committed. Preserve its effects even if
        // the subsequent version-metadata write fails.
        Ok(ConfigurationApplicationCommit { result, effects })
    }

    fn apply_routine_snapshot(
        &mut self,
        routine_id: &str,
        project_id: &str,
        snapshot: RoutineSnapshot,
        updated_at_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        let current = self
            .store
            .tracker_configurations()
            .iter()
            .find(|configuration| {
                configuration.id == routine_id && configuration.project_id == project_id
            })
            .cloned()
            .ok_or(CoreError::NotFound)?;
        let mut candidate = routine_candidate(
            routine_id,
            project_id,
            &snapshot,
            current.generation.saturating_add(1),
            updated_at_epoch_ms,
        );
        candidate.context_markdown = current.context_markdown;
        candidate.context_revision = current.context_revision;
        candidate.related_task_ids = current.related_task_ids;
        candidate.last_check_started_at_epoch_ms = current.last_check_started_at_epoch_ms;
        candidate.last_attempt_at_epoch_ms = current.last_attempt_at_epoch_ms;
        candidate.last_successful_report_at_epoch_ms = current.last_successful_report_at_epoch_ms;
        self.save_routine_snapshot(candidate, updated_at_epoch_ms)
    }

    fn apply_new_routine_snapshot(
        &mut self,
        routine_id: &str,
        project_id: &str,
        snapshot: RoutineSnapshot,
        updated_at_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        let candidate =
            routine_candidate(routine_id, project_id, &snapshot, 1, updated_at_epoch_ms);
        self.save_routine_snapshot(candidate, updated_at_epoch_ms)
    }

    fn save_routine_snapshot(
        &mut self,
        candidate: TrackerConfiguration,
        updated_at_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        if candidate.enabled {
            let steward = self
                .store
                .steward_configurations()
                .iter()
                .find(|steward| steward.project_id == candidate.project_id)
                .ok_or(CoreError::NotFound)?;
            if !steward.enabled {
                return Err(CoreError::AgentCapabilityUnproven);
            }
        }
        let routine_id = candidate.id.clone();
        let enabled = candidate.enabled;
        self.save_routine_configuration(candidate, self.store.revision())
            .map_err(store_error)?;
        self.tracker_runtime.cancel_tracker_check(&routine_id);
        if enabled {
            self.tracker_runtime
                .schedule_tracker_now(&routine_id, updated_at_epoch_ms);
        }
        Ok(())
    }

    fn canonicalize_configuration_content(
        &self,
        project_id: &str,
        target: &ImproverSessionTarget,
        content: &str,
    ) -> Result<String, CoreError> {
        let invalid = || CoreError::InvalidParams("content".into());
        match target.target_kind {
            ImproverSessionTargetKind::WorkflowDraft => {
                self.canonicalize_workflow_proposal(project_id, target, content)
            }
            ImproverSessionTargetKind::AgentCreator => Err(CoreError::CapabilityDenied),
            ImproverSessionTargetKind::StewardInstructions => {
                let snapshot: StewardSnapshot =
                    serde_json::from_str(content).map_err(|_| invalid())?;
                let current = self
                    .store
                    .steward_configurations()
                    .iter()
                    .find(|configuration| configuration.project_id == project_id)
                    .ok_or(CoreError::NotFound)?;
                termloop_invocation::validate_agent_configuration(
                    agent_wire(snapshot.agent_id),
                    &snapshot.model,
                    &snapshot.permission,
                    &snapshot.reasoning,
                )
                .map_err(|_| invalid())?;
                let candidate = StewardConfiguration {
                    project_id: project_id.to_owned(),
                    agent_id: snapshot.agent_id,
                    model: snapshot.model.clone(),
                    permission: snapshot.permission.clone(),
                    reasoning: snapshot.reasoning.clone(),
                    playbook_evaluator: current.playbook_evaluator.clone(),
                    auto_compaction: current.auto_compaction,
                    enabled: snapshot.enabled,
                    system_prompt: snapshot.system_prompt.trim().to_owned(),
                    executor_session_id: current.executor_session_id.clone(),
                    generation: current.generation,
                    updated_at_epoch_ms: current.updated_at_epoch_ms,
                    always_approved_actions: Vec::new(),
                };
                if !candidate.is_valid() {
                    return Err(invalid());
                }
                serialize(&snapshot)
            }
            ImproverSessionTargetKind::RoutineInstructions => {
                let snapshot = parse_routine_snapshot(content)?;
                let routine_id = target.target_id.as_deref().ok_or_else(invalid)?;
                let current = self
                    .store
                    .tracker_configurations()
                    .iter()
                    .find(|configuration| {
                        configuration.id == routine_id && configuration.project_id == project_id
                    })
                    .ok_or(CoreError::NotFound)?;
                let candidate = TrackerConfiguration {
                    id: current.id.clone(),
                    project_id: project_id.to_owned(),
                    trigger_mode: snapshot.trigger_mode,
                    name: snapshot.name.clone(),
                    prompt: snapshot.instructions.clone(),
                    steward_instructions: snapshot.while_waiting.instructions.clone(),
                    enabled: snapshot.enabled,
                    schedule_interval_seconds: snapshot.schedule_interval_seconds,
                    generation: current.generation,
                    context_markdown: current.context_markdown.clone(),
                    context_revision: current.context_revision,
                    recent_source_keys: current.recent_source_keys.clone(),
                    related_task_ids: current.related_task_ids.clone(),
                    action_handling: snapshot.while_waiting.mode,
                    pending_routine_findings: current.pending_routine_findings.clone(),
                    last_check_started_at_epoch_ms: current.last_check_started_at_epoch_ms,
                    last_attempt_at_epoch_ms: current.last_attempt_at_epoch_ms,
                    last_successful_report_at_epoch_ms: current.last_successful_report_at_epoch_ms,
                    updated_at_epoch_ms: current.updated_at_epoch_ms,
                };
                if !candidate.is_valid() {
                    return Err(invalid());
                }
                serialize(&snapshot)
            }
            ImproverSessionTargetKind::Playbook => {
                let snapshot = parse_playbook_snapshot(content)?;
                let milestone_count = snapshot.milestones.len()
                    + snapshot
                        .saved_pipelines
                        .iter()
                        .map(|pipeline| pipeline.milestones.len())
                        .sum::<usize>();
                if snapshot.active_pipeline_name.trim().is_empty()
                    || snapshot.milestones.len() > 24
                    || snapshot.saved_pipelines.len() > 16
                    || milestone_count > 24 * 17
                {
                    return Err(invalid());
                }
                serialize(&snapshot)
            }
            ImproverSessionTargetKind::RunConfiguration => {
                let configuration_id = target.target_id.as_deref().ok_or_else(invalid)?;
                let current = self
                    .store
                    .run_configurations()
                    .iter()
                    .find(|configuration| {
                        configuration.id == configuration_id
                            && configuration.project_id == project_id
                    })
                    .ok_or(CoreError::NotFound)?;
                serialize(&run_snapshot::parse_valid(
                    project_id,
                    current.id.clone(),
                    current.generation,
                    content,
                )?)
            }
            ImproverSessionTargetKind::NewRunConfiguration => serialize(
                &run_snapshot::parse_valid(project_id, "candidate".into(), 1, content)?,
            ),
            ImproverSessionTargetKind::RoutineBuilder => {
                let snapshot = parse_new_routine_snapshot(content)?;
                let candidate = TrackerConfiguration {
                    id: "candidate".into(),
                    project_id: project_id.to_owned(),
                    trigger_mode: snapshot.trigger_mode,
                    name: snapshot.name.clone(),
                    prompt: snapshot.instructions.clone(),
                    steward_instructions: snapshot.while_waiting.instructions.clone(),
                    enabled: snapshot.enabled,
                    schedule_interval_seconds: snapshot.schedule_interval_seconds,
                    generation: 1,
                    context_markdown: String::new(),
                    context_revision: 1,
                    recent_source_keys: vec![],
                    related_task_ids: vec![],
                    action_handling: snapshot.while_waiting.mode,
                    pending_routine_findings: vec![],
                    last_check_started_at_epoch_ms: None,
                    last_attempt_at_epoch_ms: None,
                    last_successful_report_at_epoch_ms: None,
                    updated_at_epoch_ms: 1,
                };
                if !candidate.is_valid() {
                    return Err(invalid());
                }
                serialize(&snapshot)
            }
            ImproverSessionTargetKind::SettingsMcpTool => {
                McpToolDescription::new(content.to_owned()).ok_or_else(invalid)?;
                Ok(content.to_owned())
            }
            ImproverSessionTargetKind::SettingsSkill
            | ImproverSessionTargetKind::SettingsPrompt => {
                if content.trim().is_empty()
                    || content.len() > termloop_domain::CONFIGURATION_VERSION_CONTENT_MAX_BYTES
                {
                    return Err(invalid());
                }
                Ok(content.to_owned())
            }
        }
    }
}

fn required_nullable_string(params: &Value, field: &str) -> Result<Option<String>, CoreError> {
    let value = params
        .as_object()
        .and_then(|object| object.get(field))
        .ok_or_else(|| CoreError::InvalidParams(field.into()))?;
    if value.is_null() {
        Ok(None)
    } else {
        value
            .as_str()
            .filter(|value| !value.is_empty())
            .map(|value| Some(value.to_owned()))
            .ok_or_else(|| CoreError::InvalidParams(field.into()))
    }
}

fn parse_snapshot<T: for<'de> Deserialize<'de>>(content: &str) -> Result<T, CoreError> {
    serde_json::from_str(content).map_err(|_| CoreError::InvalidParams("content".into()))
}

fn parse_routine_snapshot(content: &str) -> Result<RoutineSnapshot, CoreError> {
    if let Ok(snapshot) = serde_json::from_str(content) {
        return Ok(snapshot);
    }
    serde_json::from_str::<LegacyRoutineSnapshot>(content)
        .map_err(|_| CoreError::InvalidParams("content".into()))?
        .try_into()
}

fn parse_new_routine_snapshot(content: &str) -> Result<NewRoutineSnapshot, CoreError> {
    if let Ok(snapshot) = serde_json::from_str(content) {
        return Ok(snapshot);
    }
    serde_json::from_str::<LegacyNewRoutineSnapshot>(content)
        .map_err(|_| CoreError::InvalidParams("content".into()))?
        .try_into()
}

/// A version is the whole Playbook: a step without actions there has none and
/// one that names no watch is not watched, where an update that leaves them
/// out would keep the current ones.
pub(crate) fn naming_actions(mut milestones: Value) -> Value {
    for step in milestones.as_array_mut().into_iter().flatten() {
        for field in ["onYesActions", "onNoActions"] {
            if step.get(field).is_none() {
                step[field] = json!([]);
            }
        }
        if step.get("fixerJob").is_none() {
            step["fixerJob"] = Value::Null;
        }
        if step.get("keepWatching").is_none() {
            step["keepWatching"] = json!(false);
        }
    }
    milestones
}

fn parse_playbook_snapshot(content: &str) -> Result<PlaybookSnapshot, CoreError> {
    if let Ok(snapshot) = serde_json::from_str(content) {
        return Ok(snapshot);
    }
    serde_json::from_str::<LegacyPlaybookSnapshot>(content)
        .map_err(|_| CoreError::InvalidParams("content".into()))?
        .try_into()
}

fn routine_candidate(
    id: &str,
    project_id: &str,
    snapshot: &RoutineSnapshot,
    generation: u64,
    updated_at_epoch_ms: u64,
) -> TrackerConfiguration {
    TrackerConfiguration {
        id: id.to_owned(),
        project_id: project_id.to_owned(),
        trigger_mode: snapshot.trigger_mode,
        name: snapshot.name.clone(),
        prompt: snapshot.instructions.clone(),
        steward_instructions: snapshot.while_waiting.instructions.clone(),
        enabled: snapshot.enabled,
        schedule_interval_seconds: snapshot.schedule_interval_seconds,
        generation,
        context_markdown: String::new(),
        context_revision: 1,
        recent_source_keys: vec![],
        related_task_ids: vec![],
        action_handling: snapshot.while_waiting.mode,
        pending_routine_findings: vec![],
        last_check_started_at_epoch_ms: None,
        last_attempt_at_epoch_ms: None,
        last_successful_report_at_epoch_ms: None,
        updated_at_epoch_ms: updated_at_epoch_ms.max(1),
    }
}

pub(crate) fn target_from_wire(params: &Value) -> Result<ImproverSessionTarget, CoreError> {
    let kind = params
        .get("kind")
        .and_then(Value::as_str)
        .and_then(target_kind_from_wire)
        .ok_or_else(|| CoreError::InvalidParams("kind".into()))?;
    let target = ImproverSessionTarget {
        target_kind: kind,
        target_id: params
            .get("targetId")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
    };
    target
        .is_well_formed()
        .then_some(target)
        .ok_or_else(|| CoreError::InvalidParams("targetId".into()))
}

pub fn target_kind_wire(kind: ImproverSessionTargetKind) -> &'static str {
    match kind {
        ImproverSessionTargetKind::StewardInstructions => "stewardInstructions",
        ImproverSessionTargetKind::RoutineInstructions => "routineInstructions",
        ImproverSessionTargetKind::RoutineBuilder => "routineBuilder",
        ImproverSessionTargetKind::Playbook => "playbook",
        ImproverSessionTargetKind::RunConfiguration => "runConfiguration",
        ImproverSessionTargetKind::NewRunConfiguration => "newRunConfiguration",
        ImproverSessionTargetKind::SettingsSkill => "settingsSkill",
        ImproverSessionTargetKind::SettingsPrompt => "settingsPrompt",
        ImproverSessionTargetKind::SettingsMcpTool => "settingsMcpTool",
        ImproverSessionTargetKind::AgentCreator => "agentCreator",
        ImproverSessionTargetKind::WorkflowDraft => "workflowDraft",
    }
}

fn target_kind_from_wire(value: &str) -> Option<ImproverSessionTargetKind> {
    Some(match value {
        "stewardInstructions" => ImproverSessionTargetKind::StewardInstructions,
        "routineInstructions" => ImproverSessionTargetKind::RoutineInstructions,
        "routineBuilder" => ImproverSessionTargetKind::RoutineBuilder,
        "playbook" => ImproverSessionTargetKind::Playbook,
        "runConfiguration" => ImproverSessionTargetKind::RunConfiguration,
        "newRunConfiguration" => ImproverSessionTargetKind::NewRunConfiguration,
        "settingsSkill" => ImproverSessionTargetKind::SettingsSkill,
        "settingsPrompt" => ImproverSessionTargetKind::SettingsPrompt,
        "settingsMcpTool" => ImproverSessionTargetKind::SettingsMcpTool,
        "workflowDraft" => ImproverSessionTargetKind::WorkflowDraft,
        _ => return None,
    })
}

fn target_value(target: &ImproverSessionTarget) -> Value {
    json!({
        "kind": target_kind_wire(target.target_kind),
        "targetId": target.target_id,
    })
}

fn version_value(version: &termloop_domain::ConfigurationVersion) -> Value {
    let mut value = json!({
        "id": version.id,
        "target": target_value(&version.target),
        "sequence": version.sequence,
        "content": version.content,
        "summary": version.summary,
        "sourceSessionId": version.source_session_id,
        "createdAtEpochMs": version.created_at_epoch_ms,
    });
    if let Some(actor) = &version.applied_by {
        value["appliedBy"] = json!(actor);
    }
    if !version.also_changed.is_empty() {
        value["alsoChanged"] = json!(version.also_changed);
    }
    value
}

fn run_candidate(
    project_id: &str,
    id: String,
    generation: u64,
    snapshot: &RunConfigurationSnapshot,
) -> RunConfiguration {
    RunConfiguration {
        id,
        project_id: project_id.to_owned(),
        name: snapshot.name.clone(),
        kind: snapshot.kind,
        command: snapshot.command.clone(),
        working_directory: snapshot.working_directory.clone(),
        env: snapshot.env.clone(),
        setup_command: snapshot.setup_command.clone(),
        setup_policy: snapshot.setup_policy,
        url_auto_detect: snapshot.url_auto_detect,
        fallback_urls: snapshot.fallback_urls.clone(),
        auto_open_first_url: snapshot.auto_open_first_url,
        generation,
        updated_at_epoch_ms: 1,
    }
}

fn agent_wire(agent_id: StewardAgentId) -> &'static str {
    match agent_id {
        StewardAgentId::Claude => "claude",
        StewardAgentId::Codex => "codex",
    }
}

fn serialize(value: &impl Serialize) -> Result<String, CoreError> {
    serde_json::to_string(value).map_err(|error| CoreError::Store(error.to_string()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use termloop_domain::{ProcessDescriptor, SessionKind, SessionRecord};
    use termloop_store::{Store, issue_core_write_authority_for_composition};
    use termloop_terminal::TerminalService;

    fn runtime() -> (CoreRuntime, std::path::PathBuf, ImproverSessionTarget) {
        let state_path = std::env::temp_dir().join(format!(
            "termloop-core-configuration-version-{}-{}.json",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let project_path = state_path.with_extension("project");
        std::fs::create_dir_all(&project_path).unwrap();
        let project_folder = project_path.to_string_lossy().into_owned();
        let mut runtime = CoreRuntime::new(
            Store::open(&state_path).unwrap(),
            issue_core_write_authority_for_composition(),
            TerminalService::default(),
            1,
        )
        .unwrap();
        runtime
            .handle(
                "project.create",
                json!({"name":"Project","folderPath":project_folder.clone()}),
            )
            .unwrap();
        runtime
            .handle(
                "runConfiguration.create",
                json!({
                    "projectId": runtime.store.projects()[0].id,
                    "name": "Development",
                    "kind": "devServer",
                    "command": "npm run dev",
                    "workingDirectory": ".",
                    "env": [],
                    "setupCommand": null,
                    "setupPolicy": "never",
                    "urlAutoDetect": true,
                    "fallbackUrls": [],
                    "autoOpenFirstUrl": false,
                    "expectedRevision": runtime.state_revision()
                }),
            )
            .unwrap();
        let project_id = runtime.store.projects()[0].id.clone();
        let run_id = runtime.store.run_configurations()[0].id.clone();
        let target = ImproverSessionTarget {
            target_kind: ImproverSessionTargetKind::RunConfiguration,
            target_id: Some(run_id),
        };
        insert_improver_session(
            &mut runtime,
            "improver-session",
            project_id,
            &project_folder,
            &target,
            "builtin.improver.run-configuration",
        );
        (runtime, state_path, target)
    }

    pub(crate) fn insert_improver_session(
        runtime: &mut CoreRuntime,
        session_id: &str,
        project_id: String,
        project_folder: &str,
        target: &ImproverSessionTarget,
        template_ref: &str,
    ) {
        runtime
            .store
            .insert_session(
                &runtime.write_authority,
                SessionRecord {
                    id: session_id.into(),
                    project_id,
                    name: Some("Improve run".into()),
                    kind: SessionKind::Agent,
                    process: ProcessDescriptor {
                        program: "codex".into(),
                        args: vec![],
                        cwd: project_folder.into(),
                        agent_id: Some("codex".into()),
                        template_ref: Some(template_ref.into()),
                        template_version: Some(1),
                    },
                    launch_selection: Default::default(),
                    lifecycle_state: "running".into(),
                    runtime_epoch: 1,
                    archived_at_epoch_ms: None,
                    ask_to_source_session_id: None,
                    fork_source_session_id: None,
                    run_configuration_id: None,
                    improver_target: Some(target.clone()),
                    ask_to_continuation: None,
                    resume_ref: None,
                    resume_launch_guard: None,
                    resume_failure: None,
                    hidden_in_archive: false,
                },
            )
            .unwrap();
    }

    #[test]
    fn target_bound_agent_writes_activate_new_versions_and_drop_the_previous_snapshot() {
        let (mut runtime, state_path, target) = runtime();
        let initial = runtime
            .store
            .active_configuration_version(&runtime.store.projects()[0].id, &target)
            .unwrap()
            .clone();
        let mut snapshot: Value = serde_json::from_str(&initial.content).unwrap();
        snapshot["command"] = json!("pnpm dev");
        let plan = runtime
            .prepare_improver_configuration_write(
                "improver-session",
                &target,
                Some(initial.id.clone()),
                snapshot.to_string(),
                "Use the workspace package manager".into(),
            )
            .unwrap();
        let commit = runtime
            .apply_owned_configuration_application(plan, AssistantAvailability::Proven, 2)
            .unwrap();
        let result = commit.result.unwrap();
        let second_id = result["activeVersion"]["id"].as_str().unwrap().to_owned();
        assert_eq!(result["activeVersion"]["sequence"], 2);
        assert_eq!(
            result["activeVersion"]["sourceSessionId"],
            "improver-session"
        );
        assert!(matches!(
            runtime.prepare_improver_configuration_write(
                "improver-session",
                &target,
                Some(initial.id.clone()),
                snapshot.to_string(),
                "Stale".into(),
            ),
            Err(CoreError::RevisionConflict)
        ));

        let unchanged = runtime
            .prepare_improver_configuration_write(
                "improver-session",
                &target,
                Some(second_id.clone()),
                snapshot.to_string(),
                "No content change".into(),
            )
            .unwrap();
        let commit = runtime
            .apply_owned_configuration_application(unchanged, AssistantAvailability::Proven, 3)
            .unwrap();
        let unchanged = commit.result.unwrap();
        let unchanged_effects = commit.effects;
        assert_eq!(unchanged["activeVersion"]["id"], second_id);
        assert_eq!(runtime.store.configuration_versions().len(), 1);
        assert!(unchanged_effects.steward_change.is_none());

        let project_id = runtime.store.projects()[0].id.clone();
        // The replaced snapshot is not kept, so it cannot be restored.
        assert!(matches!(
            runtime.prepare_configuration_version_restore(json!({
                "projectId": project_id,
                "versionId": initial.id,
                "expectedActiveVersionId": second_id,
            })),
            Err(CoreError::NotFound)
        ));
        let listed = runtime
            .list_configuration_versions(json!({
                "projectId": project_id,
                "kind": "runConfiguration",
                "targetId": target.target_id,
            }))
            .unwrap();
        assert_eq!(listed["activeVersionId"], second_id);
        assert_eq!(listed["versions"].as_array().unwrap().len(), 1);
        let _ = std::fs::remove_file(&state_path);
        let _ = std::fs::remove_dir_all(state_path.with_extension("project"));
    }

    #[test]
    fn a_builder_can_remove_but_never_add_or_change_an_agent_action() {
        const SEND: &str = "mcp__claude_ai_Chat__send_message";
        let (mut runtime, state_path, _) = runtime();
        let project = runtime.store.projects()[0].clone();
        let target = ImproverSessionTarget {
            target_kind: ImproverSessionTargetKind::Playbook,
            target_id: None,
        };
        insert_improver_session(
            &mut runtime,
            "playbook-builder",
            project.id.clone(),
            &project.folder_path,
            &target,
            "builtin.builder.playbook",
        );
        runtime
            .handle(
                "outsideTool.update",
                json!({"allowed": [SEND], "expectedRevision": 0}),
            )
            .unwrap();
        let act = |instructions: &str| {
            json!([{
                "kind": "agent", "name": "Tell Dana",
                "instructions": instructions, "tools": [SEND],
            }])
        };
        let snapshot = |actions: Value| {
            json!({
                "activePipelineName": "Delivery",
                "milestones": [{
                    "id": "review",
                    "title": "Reviewed",
                    "gate": "automatic",
                    "completeWhen": "It is reviewed.",
                    "whileWaiting": {"mode": "off", "instructions": ""},
                    "retryDelaySeconds": 300,
                    "approver": null,
                    "deterministicCheck": null,
                    "agentReport": "off",
                    "onYesActions": actions,
                }],
                "savedPipelines": [],
            })
        };
        let write = |runtime: &CoreRuntime, actions: Value| {
            let active = runtime
                .read_improver_configuration_version("playbook-builder", &target)
                .unwrap()["activeVersionId"]
                .as_str()
                .map(str::to_owned);
            runtime
                .prepare_improver_configuration_write(
                    "playbook-builder",
                    &target,
                    active,
                    snapshot(actions).to_string(),
                    "Change it".into(),
                )
                .map(|_| ())
        };
        let refused = |result: Result<(), CoreError>| matches!(result, Err(CoreError::InvalidParams(problem)) if problem.contains("only an admin"));
        assert!(refused(write(&runtime, act("Write Dana."))));
        // An admin's own request may.
        let mut saved = snapshot(act("Write Dana."));
        saved["projectId"] = json!(project.id);
        saved["expectedPlaybookRevision"] = json!(0);
        saved["expectedRevision"] = json!(runtime.store.revision());
        runtime
            .update_playbook(saved, vec!["routine".into()], 5)
            .unwrap();
        write(&runtime, act("Write Dana.")).unwrap();
        write(&runtime, json!([])).unwrap();
        assert!(refused(write(&runtime, act("Write everyone."))));
        let _ = std::fs::remove_file(&state_path);
        let _ = std::fs::remove_dir_all(state_path.with_extension("project"));
    }

    #[test]
    fn a_builder_rewrite_of_its_read_keeps_step_models_reports_and_hours() {
        let (mut runtime, state_path, _) = runtime();
        let project = runtime.store.projects()[0].clone();
        let target = ImproverSessionTarget {
            target_kind: ImproverSessionTargetKind::Playbook,
            target_id: None,
        };
        insert_improver_session(
            &mut runtime,
            "playbook-builder",
            project.id.clone(),
            &project.folder_path,
            &target,
            "builtin.builder.playbook",
        );
        let hours = json!({"startMinute": 480, "endMinute": 1080, "timeZone": "Europe/Istanbul"});
        let step = json!({
            "id": "review",
            "title": "Reviewed",
            "gate": "automatic",
            "completeWhen": "The pull request has an approving review.",
            "whileWaiting": {"mode": "off", "instructions": ""},
            "retryDelaySeconds": 300,
            "approver": null,
            "deterministicCheck": null,
            "agentReport": "trusted",
            "evaluatorModels": {"codexModel": "gpt-5.5-mini", "claudeModel": null},
            "activeHours": {"startMinute": 1320, "endMinute": 360, "timeZone": "UTC", "weekdays": ["monday", "friday"]},
            "stewardDelivery": "everyCheck",
        });
        let snapshot = json!({
            "activePipelineName": "Delivery",
            "milestones": [step],
            "savedPipelines": [],
            "activeHours": hours,
        });
        let write = |runtime: &mut CoreRuntime, content: String, at: u64| {
            let active = runtime
                .read_improver_configuration_version("playbook-builder", &target)
                .unwrap()["activeVersionId"]
                .as_str()
                .map(str::to_owned);
            let plan = runtime
                .prepare_improver_configuration_write(
                    "playbook-builder",
                    &target,
                    active,
                    content,
                    "Builder write".into(),
                )
                .unwrap();
            runtime
                .apply_owned_configuration_application(plan, AssistantAvailability::Proven, at)
                .unwrap();
        };
        write(&mut runtime, snapshot.to_string(), 2);

        // The Builder copies what it read and changes only the title.
        let read = runtime
            .read_improver_configuration_version("playbook-builder", &target)
            .unwrap();
        let mut rewritten: Value = serde_json::from_str(read["content"].as_str().unwrap()).unwrap();
        assert_eq!(
            rewritten["milestones"][0]["evaluatorModels"],
            step["evaluatorModels"]
        );
        assert_eq!(
            rewritten["milestones"][0]["stewardDelivery"],
            step["stewardDelivery"]
        );
        rewritten["milestones"][0]["title"] = json!("Review approved");
        write(&mut runtime, rewritten.to_string(), 3);

        let playbook = runtime.store.playbook_for_project(&project.id).unwrap();
        let milestone = &playbook.milestones[0];
        assert_eq!(milestone.title, "Review approved");
        assert_eq!(
            milestone.agent_report,
            termloop_domain::PlaybookAgentReportPolicy::Trusted
        );
        assert_eq!(
            milestone
                .evaluator_models
                .as_ref()
                .and_then(|models| models.model_for("codex")),
            Some("gpt-5.5-mini")
        );
        assert_eq!(json!(milestone.active_hours), step["activeHours"]);
        assert_eq!(
            milestone.steward_delivery,
            termloop_domain::PlaybookStewardDelivery::EveryCheck
        );
        assert_eq!(json!(playbook.active_hours), hours);
        let _ = std::fs::remove_file(&state_path);
        let _ = std::fs::remove_dir_all(state_path.with_extension("project"));
    }

    #[test]
    fn new_run_configuration_target_uses_kind_marker_to_create_configuration() {
        let (mut runtime, state_path, _) = runtime();
        let project_id = runtime.store.projects()[0].id.clone();
        let initial_configuration_count = runtime.store.run_configurations().len();
        let target = ImproverSessionTarget {
            target_kind: ImproverSessionTargetKind::NewRunConfiguration,
            target_id: Some("devServer".into()),
        };
        let content = serialize(&RunConfigurationSnapshot {
            name: "Dev server".into(),
            kind: RunConfigurationKind::DevServer,
            command: "cargo build -p termloop-server && cargo run -p termloop-server".into(),
            working_directory: ".".into(),
            env: vec![],
            setup_command: None,
            setup_policy: RunSetupPolicy::Never,
            url_auto_detect: false,
            fallback_urls: vec![],
            auto_open_first_url: false,
        })
        .unwrap();
        let plan = ConfigurationApplicationPlan {
            project_id: project_id.clone(),
            target: target.clone(),
            content,
            summary: "Create the dev server run configuration".into(),
            expected_previous_version_id: None,
            expected_current_content: None,
            source_session_id: Some("improver-session".into()),
            selected_existing_version_id: None,
        };

        let commit = runtime
            .apply_owned_configuration_application(plan, AssistantAvailability::Proven, 2)
            .unwrap();
        let result = commit.result.unwrap();

        assert_eq!(
            runtime.store.run_configurations().len(),
            initial_configuration_count + 1
        );
        let created_id = result["target"]["targetId"].as_str().unwrap();
        assert_eq!(result["target"]["kind"], "runConfiguration");
        assert_eq!(result["activeVersion"]["target"], result["target"]);
        assert_eq!(
            result["activeVersion"]["sourceSessionId"],
            "improver-session"
        );
        assert!(
            runtime
                .store
                .run_configurations()
                .iter()
                .any(|configuration| {
                    configuration.id == created_id
                        && configuration.command.contains("termloop-server")
                })
        );
        assert!(
            runtime
                .store
                .active_configuration_version(&project_id, &target)
                .is_none()
        );
        let _ = std::fs::remove_file(&state_path);
        let _ = std::fs::remove_dir_all(state_path.with_extension("project"));
    }

    #[test]
    fn legacy_routine_snapshot_is_read_as_the_canonical_provider_neutral_shape() {
        let snapshot = parse_routine_snapshot(
            r#"{
                "kind":"ciPr",
                "triggerMode":"onDemand",
                "name":"Review approved",
                "prompt":"Inspect the live review state.",
                "stewardInstructions":"Offer to request a review.",
                "workerId":"worker-1",
                "enabled":true,
                "scheduleIntervalSeconds":300,
                "actionHandling":"ask"
            }"#,
        )
        .unwrap();
        let canonical: Value = serde_json::from_str(&serialize(&snapshot).unwrap()).unwrap();

        assert_eq!(canonical["instructions"], "Inspect the live review state.");
        assert_eq!(canonical["whileWaiting"]["mode"], "ask");
        assert_eq!(
            canonical["whileWaiting"]["instructions"],
            "Offer to request a review."
        );
        assert!(canonical.get("kind").is_none());
        assert!(canonical.get("prompt").is_none());
        assert!(canonical.get("actionHandling").is_none());
    }

    #[test]
    fn legacy_playbook_snapshot_preserves_completion_and_applicability_in_one_rule() {
        let snapshot = parse_playbook_snapshot(
            r#"{
                "activePipelineName":"Delivery",
                "milestones":[{
                    "id":"review",
                    "title":"Review approved",
                    "gate":"automatic",
                    "check":{
                        "kind":"ciPr",
                        "instructions":"Inspect the live review state.",
                        "stewardInstructions":"Offer to request a review.",
                        "actionHandling":"ask",
                        "workerId":"worker-1"
                    },
                    "retryDelaySeconds":300,
                    "condition":"The development pull request exists.",
                    "approver":null
                }],
                "savedPipelines":[],
                "workerId":"worker-1",
                "preferredWorkerAgentId":"codex"
            }"#,
        )
        .unwrap();
        let canonical: Value = serde_json::from_str(&serialize(&snapshot).unwrap()).unwrap();

        assert_eq!(
            canonical["milestones"][0]["completeWhen"],
            "Inspect the live review state.\n\nApplies when: The development pull request exists."
        );
        assert_eq!(canonical["milestones"][0]["whileWaiting"]["mode"], "ask");
        assert!(canonical["milestones"][0].get("workerId").is_none());
        assert!(canonical["milestones"][0].get("check").is_none());
        assert!(canonical["milestones"][0].get("condition").is_none());
    }
}
