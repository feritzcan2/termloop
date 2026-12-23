use crate::ImproverSessionTarget;

pub const CONFIGURATION_VERSION_CONTENT_MAX_BYTES: usize = 512 * 1024;
pub const CONFIGURATION_VERSION_SUMMARY_MAX_BYTES: usize = 2 * 1024;
/// Only the active snapshot is kept. Earlier snapshots are not history the
/// product can restore: each one is a full copy of the configuration, and the
/// whole state file is rewritten on every commit.
pub const CONFIGURATION_VERSIONS_PER_TARGET_MAX: usize = 1;

/// Snapshots kept for a target an admin changes through the workflow
/// assistant, and how much they may hold together. The active one is kept
/// whether or not it is among them.
pub const CONFIGURATION_HISTORY_MAX: usize = 10;
pub const CONFIGURATION_HISTORY_MAX_BYTES: usize = 1024 * 1024;
/// Other things one application changed that a version names.
pub const CONFIGURATION_VERSION_ALSO_CHANGED_MAX: usize = 40;

/// The accepted configuration snapshot that is active for one target. Each row
/// contains the complete value; its sequence still advances on every change so
/// clients can tell a new snapshot apart from the one they last saw.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigurationVersion {
    pub id: String,
    pub project_id: String,
    pub target: ImproverSessionTarget,
    pub sequence: u64,
    pub content: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_session_id: Option<String>,
    pub created_at_epoch_ms: u64,
    /// The admin who applied it, for a change the workflow assistant proposed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_by: Option<crate::PlaybookDecisionActor>,
    /// What the same application changed outside this configuration, by
    /// name. Restoring this version or another never undoes it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_changed: Vec<String>,
    /// Kept after another version became active, within the history bounds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_history: bool,
}

/// The currently applied snapshot for one versioned configuration target.
/// Selecting an existing immutable version moves this pointer; it does not
/// manufacture another snapshot.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigurationVersionSelection {
    pub project_id: String,
    pub target: ImproverSessionTarget,
    pub version_id: String,
}

impl ConfigurationVersionSelection {
    pub fn is_well_formed(&self) -> bool {
        !self.project_id.trim().is_empty()
            && self.target.is_well_formed()
            && bounded_id(&self.version_id)
    }
}

impl ConfigurationVersion {
    pub fn is_well_formed(&self) -> bool {
        bounded_id(&self.id)
            && !self.project_id.trim().is_empty()
            && self.target.is_well_formed()
            && self.sequence > 0
            && !self.content.is_empty()
            && self.content.len() <= CONFIGURATION_VERSION_CONTENT_MAX_BYTES
            && self.summary.len() <= CONFIGURATION_VERSION_SUMMARY_MAX_BYTES
            && self.source_session_id.as_deref().is_none_or(bounded_id)
            && self.created_at_epoch_ms > 0
            && self
                .applied_by
                .as_ref()
                .is_none_or(crate::PlaybookDecisionActor::is_valid)
            && self.also_changed.len() <= CONFIGURATION_VERSION_ALSO_CHANGED_MAX
            && self.also_changed.iter().all(|name| {
                !name.trim().is_empty() && name.len() <= 512 && !name.chars().any(char::is_control)
            })
    }
}

fn bounded_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ImproverSessionTargetKind;

    fn target() -> ImproverSessionTarget {
        ImproverSessionTarget {
            target_kind: ImproverSessionTargetKind::RoutineInstructions,
            target_id: Some("routine-1".into()),
        }
    }

    #[test]
    fn version_requires_complete_bounded_content() {
        let mut version = ConfigurationVersion {
            id: "version-1".into(),
            project_id: "project-1".into(),
            target: target(),
            sequence: 1,
            content: "{}".into(),
            summary: "Initial version".into(),
            source_session_id: None,
            created_at_epoch_ms: 1,
            applied_by: None,
            also_changed: Vec::new(),
            in_history: false,
        };
        assert!(version.is_well_formed());
        version.content.clear();
        assert!(!version.is_well_formed());
    }
}
