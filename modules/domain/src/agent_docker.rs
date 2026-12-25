//! Whether the jobs of a Project get a Docker of their own, and who decided.
//! It has wider rights than a job, so the server gives it only for a need it
//! found itself on the tracked branch, and a person's word stands above that.

use serde::{Deserialize, Serialize};

use crate::valid_environment_text;

pub const AGENT_DOCKER_FILE_MAX_BYTES: usize = 300;

/// What looks as if tests need containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentDockerNeedKind {
    Compose,
    Testcontainers,
    Aspire,
    Dockerfile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentDockerNeed {
    pub kind: AgentDockerNeedKind,
    /// Where it was found.
    pub file: String,
    /// Tests need it for certain, and not only perhaps.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub certain: bool,
}

/// What a setup may do about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentDockerRule {
    /// It has one from its beginning.
    Has,
    /// It gets one when its agent asks.
    MayAsk,
    /// Nothing in the repository needs one.
    NotNeeded,
    /// The repository is public, or may be: only an admin allows it.
    AdminDecides,
    /// A person turned it off.
    TurnedOff,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentDocker {
    /// A person's own decision, which no setup changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<bool>,
    /// A setup worked with one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub granted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need: Option<AgentDockerNeed>,
    /// Only people of the repository can read it, as far as was asked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_private: bool,
    /// A setup ended that knew of this need.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_tried: bool,
    /// The last one that wanted one could not start it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub did_not_start: bool,
}

impl AgentDocker {
    pub fn is_on(&self) -> bool {
        self.chosen.unwrap_or(self.granted)
    }

    pub fn rule(&self) -> AgentDockerRule {
        if self.is_on() {
            return AgentDockerRule::Has;
        }
        if self.chosen == Some(false) {
            return AgentDockerRule::TurnedOff;
        }
        match &self.need {
            None => AgentDockerRule::NotNeeded,
            Some(_) if !self.is_private => AgentDockerRule::AdminDecides,
            Some(need) if need.certain => AgentDockerRule::Has,
            Some(_) => AgentDockerRule::MayAsk,
        }
    }

    /// Takes what a look at the tracked branch found. What the server gave for
    /// a need goes with that need, or once others can read the repository.
    /// `is_private` is `None` when nobody could say; the last answer counts.
    pub fn saw(&mut self, need: Option<AgentDockerNeed>, is_private: Option<bool>) {
        let could = self.rule();
        self.is_private = is_private.unwrap_or(self.is_private);
        self.granted &= need.is_some() && self.is_private;
        self.need = need;
        // Another file that says the same is no news.
        self.is_tried &= self.rule() == could || self.is_on();
    }

    /// What a person decided. Nothing but a person changes it again.
    pub fn choose(&mut self, on: bool) {
        self.chosen = Some(on);
        self.is_tried &= !on;
    }

    /// Takes the end of a setup: `started` is `None` when it used none.
    pub fn setup_ended(&mut self, started: Option<bool>) {
        if self.need.is_none() && started.is_none() {
            return;
        }
        self.is_tried = true;
        if let Some(started) = started {
            self.did_not_start = !started;
            self.granted |= started
                && matches!(self.rule(), AgentDockerRule::Has | AgentDockerRule::MayAsk)
                && self.chosen.is_none();
        }
    }

    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn is_valid(&self) -> bool {
        self.need
            .as_ref()
            .is_none_or(|need| valid_environment_text(&need.file, AGENT_DOCKER_FILE_MAX_BYTES))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn need(certain: bool) -> Option<AgentDockerNeed> {
        Some(AgentDockerNeed {
            kind: AgentDockerNeedKind::Compose,
            file: "compose.yaml".into(),
            certain,
        })
    }

    #[test]
    fn a_need_in_a_private_repository_is_enough_and_a_persons_word_is_above_it() {
        use AgentDockerRule as Rule;
        let mut docker = AgentDocker::default();
        assert_eq!(docker.rule(), Rule::NotNeeded);
        docker.saw(need(false), Some(false));
        assert_eq!(docker.rule(), Rule::AdminDecides);
        docker.saw(need(true), Some(false));
        assert_eq!(docker.rule(), Rule::AdminDecides);
        docker.saw(need(false), Some(true));
        assert_eq!(docker.rule(), Rule::MayAsk);
        docker.saw(need(true), Some(true));
        assert_eq!(docker.rule(), Rule::Has);
        // A setup may use it; jobs do once one worked with it.
        assert!(!docker.is_on());
        docker.granted = true;
        assert!(docker.is_on());
        docker.chosen = Some(false);
        assert!(!docker.is_on());
        assert_eq!(docker.rule(), Rule::TurnedOff);
    }

    #[test]
    fn what_the_server_gave_ends_with_its_reason_and_a_persons_does_not() {
        let mut docker = AgentDocker::default();
        docker.saw(need(true), Some(true));
        docker.granted = true;
        docker.saw(need(true), None);
        assert!(docker.is_on());
        docker.saw(need(true), Some(false));
        assert!(!docker.is_on());
        docker.saw(need(true), Some(true));
        docker.granted = true;
        docker.saw(None, Some(true));
        assert!(!docker.is_on());
        docker.chosen = Some(true);
        docker.saw(None, Some(false));
        assert!(docker.is_on());
    }
}
