use serde::{Deserialize, Serialize};

/// The built-in Team agents. They always exist, can be edited, and cannot be
/// deleted; a new built-in needs its default definition in `invocation`.
pub const TEAM_AGENT_PR_REVIEWER_ID: &str = "pr-reviewer";
pub const TEAM_AGENT_ENVIRONMENT_VERIFIER_ID: &str = "environment-verifier";
pub const BUILT_IN_TEAM_AGENT_IDS: [&str; 2] = [
    TEAM_AGENT_PR_REVIEWER_ID,
    TEAM_AGENT_ENVIRONMENT_VERIFIER_ID,
];

pub const TEAM_AGENTS_MAX: usize = 50;
pub const TEAM_AGENT_NAME_MAX_CHARS: usize = 80;
pub const TEAM_AGENT_DESCRIPTION_MAX_CHARS: usize = 240;
pub const TEAM_AGENT_INSTRUCTIONS_MAX_BYTES: usize = 8 * 1024;
const TEAM_AGENT_ID_MAX_BYTES: usize = 64;

/// What a Team agent may do while it decides a step. A wider level is a new
/// variant here and in the contract, and must never be accepted before the
/// launch enforces it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TeamAgentPermission {
    #[default]
    Read,
    /// Also runs commands, only inside its run's own container. The agent
    /// itself reads exactly what `Read` does.
    Run,
    /// Everything `Run` does, and may hand its container's changed files to
    /// TermLoop, which commits them to the pull request. Only a step's fixer
    /// has it; an agent that decides a step never does.
    Write,
}

/// A named agent of this server that decides the Playbook steps naming it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamAgent {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Plain text added to what the agent is told when it decides a step.
    pub instructions: String,
    /// `claude` or `codex`.
    pub provider: String,
    /// `None` uses the provider's default model.
    #[serde(default)]
    pub model: Option<String>,
    /// `None` uses the provider's default reasoning.
    #[serde(default)]
    pub reasoning: Option<String>,
    #[serde(default)]
    pub permission: TeamAgentPermission,
}

impl TeamAgent {
    pub fn is_valid(&self) -> bool {
        valid_team_agent_id(&self.id)
            && one_line(&self.name, TEAM_AGENT_NAME_MAX_CHARS)
            && one_line(&self.description, TEAM_AGENT_DESCRIPTION_MAX_CHARS)
            && !self.instructions.trim().is_empty()
            && self.instructions.len() <= TEAM_AGENT_INSTRUCTIONS_MAX_BYTES
            && !self
                .instructions
                .chars()
                .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
            && matches!(self.provider.as_str(), "claude" | "codex")
            && [&self.model, &self.reasoning]
                .into_iter()
                .flatten()
                .all(|value| one_line(value, 80))
    }
}

/// The durable part of the server's Team agents: the added ones, and each
/// built-in once it was edited. A built-in that is absent has its default
/// definition.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamAgentLibrary {
    pub revision: u64,
    pub agents: Vec<TeamAgent>,
}

impl TeamAgentLibrary {
    pub fn is_unused(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_valid(&self) -> bool {
        self.agents
            .iter()
            .filter(|agent| !is_built_in_team_agent(&agent.id))
            .count()
            <= TEAM_AGENTS_MAX - BUILT_IN_TEAM_AGENT_IDS.len()
            && self.agents.iter().enumerate().all(|(index, agent)| {
                agent.is_valid()
                    && !self.agents[..index]
                        .iter()
                        .any(|earlier| earlier.id == agent.id)
            })
    }
}

pub fn is_built_in_team_agent(id: &str) -> bool {
    BUILT_IN_TEAM_AGENT_IDS.contains(&id)
}

pub fn valid_team_agent_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= TEAM_AGENT_ID_MAX_BYTES
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn one_line(value: &str, max_chars: usize) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= max_chars
        && !value.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str) -> TeamAgent {
        TeamAgent {
            id: id.into(),
            name: "Release Checker".into(),
            description: "Checks releases".into(),
            instructions: "Check the release.\n\t- twice".into(),
            provider: "claude".into(),
            model: None,
            reasoning: None,
            permission: TeamAgentPermission::Read,
        }
    }

    #[test]
    fn an_agent_is_bounded_plain_text_on_a_known_provider() {
        assert!(agent("release-1").is_valid());
        for broken in [
            TeamAgent {
                id: "Release".into(),
                ..agent("a")
            },
            TeamAgent {
                id: "x".repeat(65),
                ..agent("a")
            },
            TeamAgent {
                name: " ".into(),
                ..agent("a")
            },
            TeamAgent {
                name: "two\nlines".into(),
                ..agent("a")
            },
            TeamAgent {
                description: "x".repeat(241),
                ..agent("a")
            },
            TeamAgent {
                instructions: "x".repeat(8 * 1024 + 1),
                ..agent("a")
            },
            TeamAgent {
                instructions: "bell\u{7}".into(),
                ..agent("a")
            },
            TeamAgent {
                provider: "gemini".into(),
                ..agent("a")
            },
            TeamAgent {
                model: Some(String::new()),
                ..agent("a")
            },
        ] {
            assert!(!broken.is_valid(), "{broken:?}");
        }
    }

    #[test]
    fn edited_built_ins_take_no_added_agent_slot() {
        let mut library = TeamAgentLibrary {
            revision: 1,
            agents: (0..TEAM_AGENTS_MAX - 2)
                .map(|index| agent(&format!("agent-{index}")))
                .collect(),
        };
        library.agents.extend(BUILT_IN_TEAM_AGENT_IDS.map(agent));
        assert!(library.is_valid());
        library.agents.push(agent("one-too-many"));
        assert!(!library.is_valid());
        library.agents.pop();
        library.agents[0].id = "agent-1".into();
        assert!(!library.is_valid());
    }
}
