use serde_json::json;
use termloop_domain::{
    CONFIGURATION_HISTORY_MAX, CONFIGURATION_HISTORY_MAX_BYTES, ConfigurationVersion,
    ConfigurationVersionSelection, ImproverSessionTarget, ImproverSessionTargetKind,
    PlaybookConfiguration, PlaybookDecisionActor, PlaybookMilestone, PlaybookPipeline,
    RunConfiguration, StewardConfiguration, TrackerConfiguration,
};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

impl Store {
    pub fn configuration_versions(&self) -> &[ConfigurationVersion] {
        &self.state.configuration_versions
    }

    pub fn active_configuration_version(
        &self,
        project_id: &str,
        target: &ImproverSessionTarget,
    ) -> Option<&ConfigurationVersion> {
        active_version(&self.state, project_id, target)
    }

    /// Selects an already recorded immutable snapshot after its content has
    /// been applied by the owning command. Owned commands may have recorded a
    /// transient generic snapshot while saving; remove only that exact new
    /// head before moving the active pointer to the requested version.
    pub fn select_configuration_version(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        target: &ImproverSessionTarget,
        expected_previous_version_id: Option<&str>,
        selected_version_id: &str,
        applied_content: &str,
    ) -> Result<ConfigurationVersion, StoreError> {
        let selected = self
            .state
            .configuration_versions
            .iter()
            .find(|version| {
                version.id == selected_version_id
                    && version.project_id == project_id
                    && &version.target == target
                    && version.content == applied_content
            })
            .cloned()
            .ok_or(StoreError::NotFound)?;
        let current = active_version(&self.state, project_id, target).cloned();
        let current_is_transient_save = current.as_ref().is_some_and(|version| {
            Some(version.id.as_str()) != expected_previous_version_id
                && version.id != selected_version_id
                && version.content == applied_content
                && version.source_session_id.is_none()
        });
        if current.as_ref().map(|version| version.id.as_str()) != expected_previous_version_id
            && !current_is_transient_save
        {
            return Err(StoreError::RevisionConflict);
        }

        let previous = self.state.clone();
        if current_is_transient_save && let Some(current) = current {
            self.state
                .configuration_versions
                .retain(|version| version.id != current.id);
        }
        set_active_version(
            &mut self.state,
            project_id,
            target.clone(),
            selected_version_id,
        );
        self.commit_or_restore(previous)?;
        Ok(selected)
    }

    /// Synchronizes a configuration whose source of truth lives outside the
    /// store (currently skill and prompt files, plus the effective MCP copy).
    /// Opening an improver records the exact observed baseline, and records a
    /// new head only when that external value changed since the last snapshot.
    pub fn sync_external_configuration_version(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        target: ImproverSessionTarget,
        content: String,
        observed_at_epoch_ms: u64,
    ) -> Result<ConfigurationVersion, StoreError> {
        if !self
            .state
            .projects
            .iter()
            .any(|project| project.id == project_id)
            || !target.is_well_formed()
            || content.is_empty()
            || content.len() > termloop_domain::CONFIGURATION_VERSION_CONTENT_MAX_BYTES
        {
            return Err(StoreError::ConstraintViolation);
        }
        if let Some(active) = active_version(&self.state, project_id, &target)
            && active.content == content
        {
            return Ok(active.clone());
        }
        let previous = self.state.clone();
        let version = record_version(
            &mut self.state,
            project_id,
            target,
            content,
            VersionRecord {
                summary: "Current configuration",
                source_session_id: None,
                created_at_epoch_ms: observed_at_epoch_ms.max(1),
            },
        )
        .expect("different external content creates a version");
        self.commit_or_restore(previous)?;
        Ok(version)
    }

    /// Finalizes an Agent commit after the target's named command has saved its
    /// complete content. Normal editors already create a generic version in
    /// that command; this transaction attributes that exact newest version.
    /// A no-op leaves the existing immutable snapshot untouched.
    #[allow(clippy::too_many_arguments)]
    pub fn finalize_configuration_activation(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        target: &ImproverSessionTarget,
        expected_previous_version_id: Option<&str>,
        content: &str,
        summary: &str,
        source_session_id: Option<&str>,
        created_at_epoch_ms: u64,
    ) -> Result<ConfigurationVersion, StoreError> {
        let active = active_version(&self.state, project_id, target).cloned();
        if active.is_none() && expected_previous_version_id.is_some()
            || active.as_ref().is_some_and(|active| {
                active.id != expected_previous_version_id.unwrap_or_default()
                    && active.content != content
            })
        {
            return Err(StoreError::RevisionConflict);
        }
        let active_matches_expected =
            active.as_ref().map(|version| version.id.as_str()) == expected_previous_version_id;
        if active_matches_expected
            && active
                .as_ref()
                .is_some_and(|version| version.content == content)
        {
            return active.ok_or(StoreError::NotFound);
        }
        let previous = self.state.clone();
        if active_matches_expected {
            record_version(
                &mut self.state,
                project_id,
                target.clone(),
                content.to_owned(),
                VersionRecord {
                    summary,
                    source_session_id: source_session_id.map(ToOwned::to_owned),
                    created_at_epoch_ms: created_at_epoch_ms.max(1),
                },
            );
        }
        let active_id = active_version(&self.state, project_id, target)
            .map(|version| version.id.clone())
            .ok_or(StoreError::NotFound)?;
        let active = self
            .state
            .configuration_versions
            .iter_mut()
            .find(|version| version.id == active_id)
            .ok_or(StoreError::NotFound)?;
        active.summary = summary.to_owned();
        active.source_session_id = source_session_id.map(ToOwned::to_owned);
        active.created_at_epoch_ms = created_at_epoch_ms.max(1);
        let result = active.clone();
        self.commit_or_restore(previous)?;
        Ok(result)
    }
}

/// Who applied a proposed change, and what it was.
pub struct AttributedApplication {
    pub applied_by: PlaybookDecisionActor,
    pub summary: String,
    pub also_changed: Vec<String>,
    pub applied_at_epoch_ms: u64,
}

impl Store {
    /// Keeps the Project's active workflow version when the next one replaces
    /// it, so an admin can go back to it.
    pub fn keep_active_playbook_version(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
    ) -> Result<(), StoreError> {
        let Some(id) = active_version(&self.state, project_id, &playbook_target())
            .filter(|version| !version.in_history)
            .map(|version| version.id.clone())
        else {
            return Ok(());
        };
        let previous = self.state.clone();
        for version in &mut self.state.configuration_versions {
            version.in_history |= version.id == id;
        }
        self.commit_or_restore(previous).map(|_| ())
    }

    /// Records the workflow as it stands now as the version an admin applied.
    /// A change that left the workflow alone gets a version of its own too:
    /// it is what names the change in the history.
    pub fn attribute_playbook_version(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        previous_version_id: Option<&str>,
        application: AttributedApplication,
    ) -> Result<(), StoreError> {
        let target = playbook_target();
        let Some(active) = active_version(&self.state, project_id, &target).cloned() else {
            // No workflow yet: there is nothing to go back to.
            return Ok(());
        };
        let previous = self.state.clone();
        let id = if Some(active.id.as_str()) == previous_version_id {
            let id = termloop_platform::generate_opaque_id();
            let sequence = newest_version(&self.state, project_id, &target)
                .map_or(1, |version| version.sequence.saturating_add(1));
            self.state
                .configuration_versions
                .push(ConfigurationVersion {
                    id: id.clone(),
                    sequence,
                    ..active
                });
            set_active_version(&mut self.state, project_id, target.clone(), &id);
            id
        } else {
            active.id
        };
        for version in &mut self.state.configuration_versions {
            if version.id == id {
                version.summary = application.summary.clone();
                version.source_session_id = None;
                version.created_at_epoch_ms = application.applied_at_epoch_ms.max(1);
                version.applied_by = Some(application.applied_by.clone());
                version.also_changed = application.also_changed.clone();
                version.in_history = true;
            }
        }
        prune_versions(&mut self.state, project_id, &target);
        self.commit_or_restore(previous).map(|_| ())
    }
}

fn playbook_target() -> ImproverSessionTarget {
    ImproverSessionTarget {
        target_kind: ImproverSessionTargetKind::Playbook,
        target_id: None,
    }
}

pub(crate) fn initialize_configuration_versions(state: &mut CurrentState) {
    if !state.configuration_versions.is_empty() {
        return;
    }
    let steward = state.steward_configurations.clone();
    let routines = state.tracker_configurations.clone();
    let playbooks = state.playbook_configurations.clone();
    let runs = state.run_configurations.clone();
    for configuration in &steward {
        record_steward_version(state, configuration, None, "Initial configuration");
    }
    for configuration in &routines {
        record_routine_version(state, configuration, None, "Initial configuration");
    }
    for configuration in &playbooks {
        record_playbook_version(state, configuration, None, "Initial configuration");
    }
    for configuration in &runs {
        record_run_configuration_version(state, configuration, None, "Initial configuration");
    }
}

pub(crate) fn initialize_configuration_version_selections(state: &mut CurrentState) {
    state.configuration_version_selections.clear();
    let versions = state.configuration_versions.clone();
    for version in versions {
        let newest = state
            .configuration_versions
            .iter()
            .filter(|candidate| {
                candidate.project_id == version.project_id && candidate.target == version.target
            })
            .max_by_key(|candidate| candidate.sequence);
        if newest.is_some_and(|candidate| candidate.id == version.id) {
            set_active_version(state, &version.project_id, version.target, &version.id);
        }
    }
    let selections = std::mem::take(&mut state.configuration_version_selections);
    state.configuration_versions.retain(|version| {
        selections
            .iter()
            .any(|selection| selection.version_id == version.id)
    });
    state.configuration_version_selections = selections;
}

pub(crate) fn record_steward_version(
    state: &mut CurrentState,
    configuration: &StewardConfiguration,
    source_session_id: Option<String>,
    summary: &str,
) {
    let target = ImproverSessionTarget {
        target_kind: ImproverSessionTargetKind::StewardInstructions,
        target_id: None,
    };
    let content = serde_json::to_string(&json!({
        "agentId": configuration.agent_id,
        "model": configuration.model,
        "permission": configuration.permission,
        "reasoning": configuration.reasoning,
        "enabled": configuration.enabled,
        "systemPrompt": configuration.system_prompt,
    }))
    .expect("Steward configuration snapshot serializes");
    record_version(
        state,
        &configuration.project_id,
        target,
        content,
        VersionRecord {
            summary,
            source_session_id,
            created_at_epoch_ms: configuration.updated_at_epoch_ms.max(1),
        },
    );
}

pub(crate) fn record_routine_version(
    state: &mut CurrentState,
    configuration: &TrackerConfiguration,
    source_session_id: Option<String>,
    summary: &str,
) {
    let target = ImproverSessionTarget {
        target_kind: ImproverSessionTargetKind::RoutineInstructions,
        target_id: Some(configuration.id.clone()),
    };
    let content = serde_json::to_string(&json!({
        "triggerMode": configuration.trigger_mode,
        "name": configuration.name,
        "instructions": configuration.prompt,
        "whileWaiting": {
            "mode": configuration.action_handling,
            "instructions": configuration.steward_instructions,
        },
        "enabled": configuration.enabled,
        "scheduleIntervalSeconds": configuration.schedule_interval_seconds,
    }))
    .expect("Routine configuration snapshot serializes");
    record_version(
        state,
        &configuration.project_id,
        target,
        content,
        VersionRecord {
            summary,
            source_session_id,
            created_at_epoch_ms: configuration.updated_at_epoch_ms.max(1),
        },
    );
}

pub(crate) fn record_playbook_version(
    state: &mut CurrentState,
    configuration: &PlaybookConfiguration,
    source_session_id: Option<String>,
    summary: &str,
) {
    let target = ImproverSessionTarget {
        target_kind: ImproverSessionTargetKind::Playbook,
        target_id: None,
    };
    let milestones = configuration
        .milestones
        .iter()
        .map(|milestone| playbook_milestone_snapshot(state, configuration, milestone))
        .collect::<Vec<_>>();
    let saved_pipelines = configuration
        .saved_pipelines
        .iter()
        .map(|pipeline| playbook_pipeline_snapshot(state, configuration, pipeline))
        .collect::<Vec<_>>();
    let mut snapshot = json!({
        "activePipelineName": configuration.active_pipeline_name,
        "milestones": milestones,
        "savedPipelines": saved_pipelines,
    });
    // Present only when set, so versions saved before Playbook hours keep
    // comparing equal to an unchanged document.
    if let Some(hours) = &configuration.active_hours {
        snapshot["activeHours"] = json!(hours);
    }
    if !configuration.watches.is_empty() {
        snapshot["watches"] = json!(configuration.watches);
    }
    if let Some(max) = configuration.max_step_entries {
        snapshot["maxStepEntries"] = json!(max);
    }
    if let Some(path) = configuration.change_path {
        snapshot["changePath"] = json!(path);
    }
    if configuration.independent_lines.is_some() {
        snapshot["independentLines"] = json!(true);
    }
    let content =
        serde_json::to_string(&snapshot).expect("Playbook configuration snapshot serializes");
    record_version(
        state,
        &configuration.project_id,
        target,
        content,
        VersionRecord {
            summary,
            source_session_id,
            created_at_epoch_ms: configuration.updated_at_epoch_ms.max(1),
        },
    );
}

fn playbook_pipeline_snapshot(
    state: &CurrentState,
    configuration: &PlaybookConfiguration,
    pipeline: &PlaybookPipeline,
) -> serde_json::Value {
    json!({
        "name": pipeline.name,
        "milestones": pipeline
            .milestones
            .iter()
            .map(|milestone| playbook_milestone_snapshot(state, configuration, milestone))
            .collect::<Vec<_>>(),
    })
}

fn playbook_milestone_snapshot(
    state: &CurrentState,
    configuration: &PlaybookConfiguration,
    milestone: &PlaybookMilestone,
) -> serde_json::Value {
    let routine = tracker_for_milestone(state, configuration, milestone)
        .expect("validated Playbook milestone has one same-Project Routine");
    let mut snapshot = json!({
        "id": milestone.id,
        "title": milestone.title,
        "gate": milestone.gate,
        "completeWhen": routine.prompt,
        "whileWaiting": {
            "mode": routine.action_handling,
            "instructions": routine.steward_instructions,
        },
        "retryDelaySeconds": milestone.retry_delay_seconds,
        "approver": milestone.approver,
        "deterministicCheck": milestone.deterministic_check,
        "agentReport": milestone.agent_report,
    });
    // Present only when set, so versions saved before send-backs existed keep
    // comparing equal to an unchanged document.
    if milestone.restart_on_new_pull_request {
        snapshot["restartOnNewPullRequest"] = json!(true);
    }
    if milestone.keep_watching {
        snapshot["keepWatching"] = json!(true);
    }
    if let Some(rewind) = &milestone.rewind {
        snapshot["rewind"] = json!(rewind);
    }
    if let Some(models) = &milestone.evaluator_models {
        snapshot["evaluatorModels"] = json!(models);
    }
    if let Some(team_agent_id) = &milestone.team_agent_id {
        snapshot["teamAgentId"] = json!(team_agent_id);
    }
    if let Some(fixer) = &milestone.fixer_team_agent_id {
        snapshot["fixerTeamAgentId"] = json!(fixer);
    }
    if let Some(job) = &milestone.fixer_job {
        snapshot["fixerJob"] = json!(job);
    }
    if let Some(hours) = &milestone.active_hours {
        snapshot["activeHours"] = json!(hours);
    }
    if milestone.steward_delivery != termloop_domain::PlaybookStewardDelivery::default() {
        snapshot["stewardDelivery"] = json!(milestone.steward_delivery);
    }
    if let Some(on_enter) = &milestone.on_enter {
        snapshot["onEnter"] = json!(on_enter);
    }
    if let Some(check_id) = &milestone.check_id {
        snapshot["checkId"] = json!(check_id);
    }
    if !milestone.on_yes.is_default() {
        snapshot["onYes"] = json!(milestone.on_yes);
    }
    if !milestone.on_no.is_default() {
        snapshot["onNo"] = json!(milestone.on_no);
    }
    if !milestone.on_yes_actions.is_empty() {
        snapshot["onYesActions"] = json!(milestone.on_yes_actions);
    }
    if !milestone.on_no_actions.is_empty() {
        snapshot["onNoActions"] = json!(milestone.on_no_actions);
    }
    snapshot
}

fn tracker_for_milestone<'a>(
    state: &'a CurrentState,
    configuration: &PlaybookConfiguration,
    milestone: &PlaybookMilestone,
) -> Option<&'a TrackerConfiguration> {
    state.tracker_configurations.iter().find(|routine| {
        routine.id == milestone.routine_id && routine.project_id == configuration.project_id
    })
}

pub(crate) fn record_run_configuration_version(
    state: &mut CurrentState,
    configuration: &RunConfiguration,
    source_session_id: Option<String>,
    summary: &str,
) {
    let target = ImproverSessionTarget {
        target_kind: ImproverSessionTargetKind::RunConfiguration,
        target_id: Some(configuration.id.clone()),
    };
    let content = serde_json::to_string(&json!({
        "name": configuration.name,
        "kind": configuration.kind,
        "command": configuration.command,
        "workingDirectory": configuration.working_directory,
        "env": configuration.env,
        "setupCommand": configuration.setup_command,
        "setupPolicy": configuration.setup_policy,
        "urlAutoDetect": configuration.url_auto_detect,
        "fallbackUrls": configuration.fallback_urls,
        "autoOpenFirstUrl": configuration.auto_open_first_url,
    }))
    .expect("Run configuration snapshot serializes");
    record_version(
        state,
        &configuration.project_id,
        target,
        content,
        VersionRecord {
            summary,
            source_session_id,
            created_at_epoch_ms: configuration.updated_at_epoch_ms.max(1),
        },
    );
}

fn active_version<'a>(
    state: &'a CurrentState,
    project_id: &str,
    target: &ImproverSessionTarget,
) -> Option<&'a ConfigurationVersion> {
    let active_id = state
        .configuration_version_selections
        .iter()
        .find(|selection| selection.project_id == project_id && &selection.target == target)
        .map(|selection| selection.version_id.as_str())?;
    state
        .configuration_versions
        .iter()
        .find(|version| version.id == active_id)
}

fn newest_version<'a>(
    state: &'a CurrentState,
    project_id: &str,
    target: &ImproverSessionTarget,
) -> Option<&'a ConfigurationVersion> {
    state
        .configuration_versions
        .iter()
        .filter(|version| version.project_id == project_id && &version.target == target)
        .max_by_key(|version| version.sequence)
}

fn set_active_version(
    state: &mut CurrentState,
    project_id: &str,
    target: ImproverSessionTarget,
    version_id: &str,
) {
    if let Some(selection) = state
        .configuration_version_selections
        .iter_mut()
        .find(|selection| selection.project_id == project_id && selection.target == target)
    {
        selection.version_id = version_id.to_owned();
    } else {
        state
            .configuration_version_selections
            .push(ConfigurationVersionSelection {
                project_id: project_id.to_owned(),
                target,
                version_id: version_id.to_owned(),
            });
    }
}

struct VersionRecord<'a> {
    summary: &'a str,
    source_session_id: Option<String>,
    created_at_epoch_ms: u64,
}

fn record_version(
    state: &mut CurrentState,
    project_id: &str,
    target: ImproverSessionTarget,
    content: String,
    record: VersionRecord<'_>,
) -> Option<ConfigurationVersion> {
    let active = active_version(state, project_id, &target);
    if active.is_some_and(|version| version.content == content) {
        return None;
    }
    let sequence = newest_version(state, project_id, &target)
        .map_or(1, |version| version.sequence.saturating_add(1));
    let version = ConfigurationVersion {
        id: termloop_platform::generate_opaque_id(),
        project_id: project_id.to_owned(),
        target: target.clone(),
        sequence,
        content,
        summary: record.summary.to_owned(),
        source_session_id: record.source_session_id,
        created_at_epoch_ms: record.created_at_epoch_ms,
        applied_by: None,
        also_changed: Vec::new(),
        in_history: false,
    };
    state.configuration_versions.push(version.clone());
    set_active_version(state, project_id, target.clone(), &version.id);
    prune_versions(state, project_id, &target);
    Some(version)
}

/// Keeps the active version and the newest ones of the history within its
/// bounds. The active one counts among them, so a version is never dropped
/// between saving a restore of it and selecting it.
fn prune_versions(state: &mut CurrentState, project_id: &str, target: &ImproverSessionTarget) {
    let active_id = active_version(state, project_id, target).map(|version| version.id.clone());
    let mut history = state
        .configuration_versions
        .iter()
        .filter(|version| {
            version.project_id == project_id && &version.target == target && version.in_history
        })
        .map(|version| (version.sequence, version.id.clone(), version.content.len()))
        .collect::<Vec<_>>();
    history.sort_by_key(|(sequence, ..)| std::cmp::Reverse(*sequence));
    let mut bytes = 0;
    let kept = history
        .into_iter()
        .take(CONFIGURATION_HISTORY_MAX)
        .take_while(|(_, _, length)| {
            bytes += length;
            bytes <= CONFIGURATION_HISTORY_MAX_BYTES
        })
        .map(|(_, id, _)| id)
        .chain(active_id)
        .collect::<Vec<_>>();
    state.configuration_versions.retain(|version| {
        version.project_id != project_id || &version.target != target || kept.contains(&version.id)
    });
}

pub(crate) fn remove_configuration_target_state(
    state: &mut CurrentState,
    project_id: &str,
    target: &ImproverSessionTarget,
) {
    state
        .configuration_versions
        .retain(|version| version.project_id != project_id || &version.target != target);
    state
        .configuration_version_selections
        .retain(|selection| selection.project_id != project_id || &selection.target != target);
}
