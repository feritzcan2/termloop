//! Who answered a Playbook step by hand, and why.
//!
//! A person moving a Task along its pipeline is the one Playbook answer no
//! evaluator gives. The server names the connection the decision arrived on;
//! the domain only carries that value and the person's own reason, both as
//! untrusted display text bounded here.

/// The longest reason a person may give with a hand decision.
pub const PLAYBOOK_DECISION_REASON_MAX_BYTES: usize = 600;
/// A paired device's display name, as the access plane bounds it.
pub const PLAYBOOK_DECISION_DEVICE_NAME_MAX_CHARS: usize = 80;

/// The connection a hand decision arrived on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum PlaybookDecisionActor {
    /// The server's own runtime credential: the desktop or CLI on the host.
    Local,
    /// A paired remote device, named as it was when the decision was made.
    #[serde(rename_all = "camelCase")]
    Device {
        device_id: String,
        device_name: String,
    },
}

/// A verdict a person gave by hand: who, and the reason they gave.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookHandDecision {
    pub actor: PlaybookDecisionActor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl PlaybookHandDecision {
    /// A decision made on the server's own connection without a reason.
    pub fn local() -> Self {
        Self {
            actor: PlaybookDecisionActor::Local,
            reason: None,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.actor.is_valid() && self.reason.as_deref().is_none_or(valid_decision_reason)
    }
}

impl PlaybookDecisionActor {
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Local => true,
            Self::Device {
                device_id,
                device_name,
            } => {
                device_id.len() == 32
                    && device_id
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
                    && !device_name.trim().is_empty()
                    && device_name.chars().count() <= PLAYBOOK_DECISION_DEVICE_NAME_MAX_CHARS
                    && !device_name.chars().any(char::is_control)
            }
        }
    }
}

/// The last time a person set one Task's pipeline position by hand: who, why,
/// from where to where, and when. Current state only: each new hand-given
/// move replaces the Task's previous record, so it is never a history.
///
/// Positions are counts of passed steps on the pipeline as it stood at
/// `playbook_revision`; a count equal to that pipeline's length is "done".
/// Unlike the attribution on passed answers, this record also survives a move
/// backward and a re-set of the same position, which create no new answer.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookManualMove {
    pub task_id: String,
    pub decision: PlaybookHandDecision,
    pub from_passed_milestone_count: u32,
    pub to_passed_milestone_count: u32,
    pub playbook_revision: u64,
    pub moved_at_epoch_ms: u64,
}

impl PlaybookManualMove {
    pub fn is_valid(&self) -> bool {
        let bound = u32::try_from(crate::PLAYBOOK_MILESTONES_MAX).unwrap_or(u32::MAX);
        !self.task_id.is_empty()
            && self.task_id.len() <= 256
            && self.decision.is_valid()
            && self.from_passed_milestone_count <= bound
            && self.to_passed_milestone_count <= bound
    }

    /// Whether this move sent the Task back to an earlier step.
    pub fn is_backward(&self) -> bool {
        self.to_passed_milestone_count < self.from_passed_milestone_count
    }
}

/// A reason is one or more lines of text, without other control characters.
pub fn valid_decision_reason(reason: &str) -> bool {
    !reason.trim().is_empty()
        && reason.len() <= PLAYBOOK_DECISION_REASON_MAX_BYTES
        && !reason
            .chars()
            .any(|character| character.is_control() && character != '\n')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_actors_and_reasons_are_refused() {
        let device = |id: &str, name: &str| PlaybookDecisionActor::Device {
            device_id: id.into(),
            device_name: name.into(),
        };
        assert!(device("0123456789abcdef0123456789abcdef", "Ayşe's laptop").is_valid());
        assert!(!device("short", "Laptop").is_valid());
        assert!(!device("0123456789ABCDEF0123456789ABCDEF", "Laptop").is_valid());
        assert!(!device("0123456789abcdef0123456789abcdef", " ").is_valid());
        assert!(!device("0123456789abcdef0123456789abcdef", "a\u{1b}[31m").is_valid());
        assert!(!device("0123456789abcdef0123456789abcdef", &"x".repeat(81)).is_valid());
        assert!(valid_decision_reason("Reviewed it myself.\nLooks right."));
        assert!(!valid_decision_reason("  "));
        assert!(!valid_decision_reason("bell\u{7}"));
        assert!(!valid_decision_reason(
            &"x".repeat(PLAYBOOK_DECISION_REASON_MAX_BYTES + 1)
        ));
    }

    #[test]
    fn manual_moves_are_bounded() {
        let mut manual_move = PlaybookManualMove {
            task_id: "task-1".into(),
            decision: PlaybookHandDecision::local(),
            from_passed_milestone_count: 2,
            to_passed_milestone_count: 0,
            playbook_revision: 3,
            moved_at_epoch_ms: 10,
        };
        assert!(manual_move.is_valid());
        assert!(manual_move.is_backward());
        manual_move.to_passed_milestone_count = 25;
        assert!(!manual_move.is_valid());
        manual_move.to_passed_milestone_count = 2;
        assert!(!manual_move.is_backward());
        manual_move.task_id.clear();
        assert!(!manual_move.is_valid());
    }
}
