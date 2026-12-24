//! What the server remembers of setting a Project's run environment up by
//! itself, so that it goes on after a restart and repeats nothing that
//! already failed.

use serde::{Deserialize, Serialize};

use crate::{
    EnvironmentSetupFailure, EnvironmentSetupStep, RunEnvironmentSource,
    is_unsafe_display_character, valid_commit_oid,
};

/// Asks of one Project that are kept, answered or not.
pub const ENVIRONMENT_ASKS_MAX: usize = 20;
pub const ENVIRONMENT_ASK_TEXT_MAX_BYTES: usize = 300;
pub const ENVIRONMENT_ATTEMPTS_MAX: usize = 12;
pub const ENVIRONMENT_REASON_MAX_BYTES: usize = 400;

/// One way that did not lead to an environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentAttempt {
    pub source: RunEnvironmentSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<EnvironmentSetupStep>,
    pub failure: EnvironmentSetupFailure,
    /// What the server had no recipe for, in a few words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The end of what the failed command printed, without what looks secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvironmentAskKind {
    Credential,
    /// One on an address that is not public, which no container reaches.
    PrivateRegistry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvironmentAskState {
    Open,
    Dismissed,
}

/// Something only an admin can give. Its text is untrusted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentAsk {
    pub id: String,
    pub kind: EnvironmentAskKind,
    /// What the credential or registry is for.
    pub value: String,
    pub why: String,
    pub state: EnvironmentAskState,
    pub asked_at_epoch_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentAutomation {
    pub project_id: String,
    /// Of everything in the repository that decides the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// Of the lockfiles its dependency cache was filled from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependencies: Option<String>,
    /// The tracked branch's commit that was tried.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tried_at_epoch_ms: Option<u64>,
    /// The fingerprint has its environment.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub settled: bool,
    /// What is under way, or has to be tried next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<RunEnvironmentSource>,
    /// How often `next` began without an end: the server stopped meanwhile.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub begun: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<EnvironmentAttempt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<EnvironmentAsk>,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

/// One line of text a person can be shown.
pub fn valid_environment_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max && !text.chars().any(is_unsafe_display_character)
}

impl EnvironmentAsk {
    fn is_valid(&self) -> bool {
        valid_environment_text(&self.id, 128)
            && valid_environment_text(&self.value, ENVIRONMENT_ASK_TEXT_MAX_BYTES)
            && valid_environment_text(&self.why, ENVIRONMENT_ASK_TEXT_MAX_BYTES)
    }
}

impl EnvironmentAutomation {
    pub fn new(project_id: &str) -> Self {
        Self {
            project_id: project_id.to_owned(),
            ..Self::default()
        }
    }

    pub fn is_valid(&self) -> bool {
        !self.project_id.trim().is_empty()
            && self
                .fingerprint
                .as_deref()
                .is_none_or(|text| valid_environment_text(text, 128))
            && self.commit.as_deref().is_none_or(valid_commit_oid)
            && self.attempts.len() <= ENVIRONMENT_ATTEMPTS_MAX
            && self.attempts.iter().all(|attempt| {
                attempt
                    .output
                    .as_ref()
                    .is_none_or(|output| crate::environment_setup::valid_output(output))
                    && attempt.detail.as_deref().is_none_or(|detail| {
                        valid_environment_text(detail, ENVIRONMENT_REASON_MAX_BYTES)
                    })
            })
            && self.asks.len() <= ENVIRONMENT_ASKS_MAX
            && self.asks.iter().all(EnvironmentAsk::is_valid)
    }
}
