//! What an agent may do outside TermLoop once a Playbook step is answered.
//!
//! The agent uses tools it already has through its own account, for example a
//! connected chat service. An admin allows each of them by its exact name for
//! the whole server; an action names a part of those.

use serde::{Deserialize, Serialize};

/// The most tools an admin can allow on one server.
pub const OUTSIDE_TOOLS_MAX: usize = 200;
/// The most services an admin can allow as a whole.
pub const OUTSIDE_SERVICES_MAX: usize = 50;
/// The most services one action or Team agent names as a whole.
pub const OUTSIDE_ACTION_SERVICES_MAX: usize = 4;
/// The most tools one run gets once its services were resolved.
pub const OUTSIDE_RUN_TOOLS_MAX: usize = 300;
pub const OUTSIDE_SERVICE_NAME_MAX_CHARS: usize = 80;
/// The most tools one action, or one Team agent that decides steps, can use.
pub const OUTSIDE_ACTION_TOOLS_MAX: usize = 12;
pub const OUTSIDE_TOOL_NAME_MAX_BYTES: usize = 200;
pub const OUTSIDE_ACTION_INSTRUCTIONS_MAX_BYTES: usize = 4 * 1024;
pub const OUTSIDE_ACTION_MESSAGE_MAX_BYTES: usize = 500;

/// The name every launch gives TermLoop's own tools. They are never outside
/// tools.
const OWN_SERVER: &str = "termloop_next";

/// Whether `name` is the exact name of one tool of one service, as
/// `mcp__<service>__<tool>`: no pattern, no whole service, none of
/// TermLoop's own.
pub fn valid_outside_tool(name: &str) -> bool {
    let part = |part: &str| {
        (1..=128).contains(&part.len())
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    };
    name.len() <= OUTSIDE_TOOL_NAME_MAX_BYTES
        && name.strip_prefix("mcp__").is_some_and(|rest| {
            let mut parts = rest.split("__");
            matches!(
                (parts.next(), parts.next(), parts.next()),
                (Some(service), Some(tool), None)
                    if part(service) && part(tool) && service != OWN_SERVER
            )
        })
}

/// Whether `name` can name a whole service the way people do, like
/// "Payments Log": one plain line, never a pattern or a tool.
pub fn valid_outside_service(name: &str) -> bool {
    name.trim() == name
        && name.chars().count() <= OUTSIDE_SERVICE_NAME_MAX_CHARS
        && !name.starts_with("mcp__")
        && !name
            .chars()
            .any(|character| character.is_control() || character == '*')
        && !matches!(
            outside_service_key(name).as_str(),
            "" | "termloop" | "termloopnext"
        )
}

/// What two spellings of one service's name have in common: its letters and
/// digits, without the prefix an account's own connectors carry.
pub fn outside_service_key(name: &str) -> String {
    let name = name.trim().to_lowercase();
    name.strip_prefix("claude.ai ")
        .unwrap_or(&name)
        .chars()
        .filter(|character| character.is_alphanumeric())
        .collect()
}

pub(crate) fn valid_services(services: &[String], max: usize) -> bool {
    services.len() <= max
        && services.iter().enumerate().all(|(index, service)| {
            valid_outside_service(service) && !names_service(&services[..index], service)
        })
}

fn names_service(services: &[String], service: &str) -> bool {
    let key = outside_service_key(service);
    services
        .iter()
        .any(|named| outside_service_key(named) == key)
}

pub(crate) fn valid_tools(tools: &[String], max: usize) -> bool {
    tools.len() <= max
        && tools
            .iter()
            .enumerate()
            .all(|(index, tool)| valid_outside_tool(tool) && !tools[..index].contains(tool))
}

/// Names only. What they reach, and with which credential, stays with the
/// agent's own account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutsideToolSettings {
    pub revision: u64,
    /// Sorted.
    pub allowed: Vec<String>,
    /// Services allowed as a whole, by the name people use, because their
    /// tools were not known. Sorted. A run still gets exact tools only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_services: Vec<String>,
}

impl OutsideToolSettings {
    pub fn is_unused(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_valid(&self) -> bool {
        valid_tools(&self.allowed, OUTSIDE_TOOLS_MAX)
            && self.allowed.is_sorted()
            && valid_services(&self.allowed_services, OUTSIDE_SERVICES_MAX)
            && self.allowed_services.is_sorted()
    }

    /// The first of `tools` that is not allowed now.
    pub fn first_refused<'a>(&self, tools: &'a [String]) -> Option<&'a str> {
        tools
            .iter()
            .find(|tool| !self.allowed.contains(tool))
            .map(String::as_str)
    }

    /// The first of `services` that is not allowed as a whole now.
    pub fn first_refused_service<'a>(&self, services: &'a [String]) -> Option<&'a str> {
        services
            .iter()
            .find(|service| !self.allows_service(service))
            .map(String::as_str)
    }

    pub fn allows_service(&self, service: &str) -> bool {
        names_service(&self.allowed_services, service)
    }
}

/// An agent that acts once its step is answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookAgentAction {
    /// The Job it was copied from. For people only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    pub name: String,
    /// The Team agent whose provider and model it runs with. Its own
    /// instructions are for judging or changing code and are not used. `None`
    /// is Claude with its defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_agent_id: Option<String>,
    pub instructions: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// Absent: whomever its instructions name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient: Option<crate::PlaybookActionRecipient>,
    /// Services it uses as a whole, see `OutsideToolSettings`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outside_services: Vec<String>,
    /// It also works in a private checkout with TermLoop's own Git and GitHub
    /// tools. Without this it reaches neither.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub repository: bool,
    /// The step whose conversation it goes on with: its own or an earlier
    /// one, answered by the same Team agent. Absent: it starts fresh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues_step: Option<String>,
}

impl PlaybookAgentAction {
    /// What is wrong with it by itself. Whether its tools are allowed is up
    /// to the server.
    pub fn problem(&self) -> Option<&'static str> {
        if self.name.trim().is_empty()
            || self.name.chars().count() > crate::PLAYBOOK_CHECK_NAME_MAX_CHARS
            || self.name.chars().any(char::is_control)
        {
            return Some("the agent action needs a name of 1 to 80 characters on one line");
        }
        if self
            .job_id
            .as_deref()
            .is_some_and(|id| !crate::valid_playbook_check_id(id))
            || self
                .team_agent_id
                .as_deref()
                .is_some_and(|id| !crate::valid_team_agent_id(id))
        {
            return Some("the agent action names a Job or a Team agent that cannot exist");
        }
        if !valid_outside_action_instructions(&self.instructions) {
            return Some("the agent action needs instructions of 1 to 4096 bytes of plain text");
        }
        if !valid_services(&self.outside_services, OUTSIDE_ACTION_SERVICES_MAX) {
            return Some("the agent action names at most 4 services, each once and in plain words");
        }
        if (self.tools.is_empty() && self.outside_services.is_empty() && !self.repository)
            || !valid_tools(&self.tools, OUTSIDE_ACTION_TOOLS_MAX)
        {
            return Some(
                "the agent action needs 1 to 12 tools, each once and by its exact name mcp__service__tool",
            );
        }
        None
    }
}

pub fn valid_outside_action_instructions(instructions: &str) -> bool {
    !instructions.trim().is_empty()
        && instructions.len() <= OUTSIDE_ACTION_INSTRUCTIONS_MAX_BYTES
        && !instructions
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
}

/// An agent's sentence as it is kept: one bounded line of plain text, or
/// nothing when none is left.
pub fn outside_action_message(text: &str) -> Option<String> {
    let mut line = String::new();
    for word in text
        .split(|character: char| character.is_whitespace() || character.is_control())
        .filter(|word| !word.is_empty())
    {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    let end = (0..=line.len().min(OUTSIDE_ACTION_MESSAGE_MAX_BYTES))
        .rev()
        .find(|end| line.is_char_boundary(*end))?;
    line.truncate(end);
    let line = line.trim_end().to_owned();
    (!line.is_empty()).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEND: &str = "mcp__claude_ai_Chat__send_message";

    fn action(tools: &[&str]) -> PlaybookAgentAction {
        PlaybookAgentAction {
            job_id: None,
            name: "Tell the team".into(),
            team_agent_id: None,
            instructions: "Write to #releases.\nOne line.".into(),
            tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
            recipient: None,
            outside_services: vec![],
            repository: false,
            continues_step: None,
        }
    }

    #[test]
    fn a_tool_is_one_exact_tool_of_one_other_service() {
        assert!(valid_outside_tool(SEND));
        for wrong in [
            "",
            "Bash",
            "Bash(*)",
            "mcp__claude_ai_Chat",
            "mcp__claude_ai_Chat__",
            "mcp__claude_ai_Chat__*",
            "mcp__claude_ai_Chat__send,Bash",
            "mcp__claude_ai_Chat__send message",
            "mcp__a__b__c",
            "mcp__termloop_next__outside_action_report",
        ] {
            assert!(!valid_outside_tool(wrong), "{wrong}");
        }
        assert!(!valid_outside_tool(&format!("mcp__a__{}", "x".repeat(200))));
    }

    #[test]
    fn settings_hold_sorted_unique_names_and_name_what_they_refuse() {
        let settings = |allowed: &[&str]| OutsideToolSettings {
            revision: 1,
            allowed: allowed.iter().map(|tool| (*tool).to_owned()).collect(),
            allowed_services: vec![],
        };
        assert!(settings(&["mcp__a__b", "mcp__a__c"]).is_valid());
        assert!(!settings(&["mcp__a__c", "mcp__a__b"]).is_valid());
        assert!(!settings(&["mcp__a__b", "mcp__a__b"]).is_valid());
        assert!(!settings(&["mcp__a__*"]).is_valid());
        assert_eq!(
            settings(&["mcp__a__b"]).first_refused(&["mcp__a__b".into(), "mcp__a__c".into()]),
            Some("mcp__a__c")
        );
        assert_eq!(
            OutsideToolSettings::default().first_refused(&[SEND.into()]),
            Some(SEND)
        );
    }

    #[test]
    fn a_service_is_one_plain_name_and_matches_however_it_is_written() {
        for good in ["New Logs", "claude.ai New Logs", "Ödeme Kayıtları"] {
            assert!(valid_outside_service(good), "{good}");
        }
        for wrong in [
            "",
            " Logs",
            "Logs*",
            "a\nb",
            "mcp__logs__query",
            "termloop_next",
            "--",
        ] {
            assert!(!valid_outside_service(wrong), "{wrong}");
        }
        assert!(!valid_outside_service(&"x".repeat(81)));
        let settings = OutsideToolSettings {
            allowed_services: vec!["New Logs".into()],
            ..OutsideToolSettings::default()
        };
        assert!(settings.allows_service("claude.ai new-logs"));
        assert_eq!(
            settings.first_refused_service(&["New Logs".into(), "Logs".into()]),
            Some("Logs")
        );
        // An action may have only services.
        let mut by_service = action(&[]);
        by_service.outside_services = vec!["New Logs".into()];
        assert_eq!(by_service.problem(), None);
        by_service.outside_services.push("new logs".into());
        assert!(by_service.problem().is_some());
    }

    #[test]
    fn an_action_needs_a_name_instructions_and_exact_tools() {
        assert_eq!(action(&[SEND]).problem(), None);
        for wrong in [
            action(&[]),
            action(&[SEND, SEND]),
            action(&["mcp__claude_ai_Chat__*"]),
            PlaybookAgentAction {
                name: "two\nlines".into(),
                ..action(&[SEND])
            },
            PlaybookAgentAction {
                instructions: " ".into(),
                ..action(&[SEND])
            },
            PlaybookAgentAction {
                instructions: "x".repeat(OUTSIDE_ACTION_INSTRUCTIONS_MAX_BYTES + 1),
                ..action(&[SEND])
            },
            PlaybookAgentAction {
                team_agent_id: Some("Not An Id".into()),
                ..action(&[SEND])
            },
        ] {
            assert!(wrong.problem().is_some(), "{wrong:?}");
        }
    }

    #[test]
    fn only_one_that_works_with_the_repository_needs_no_outside_tool() {
        let repository = |tools: &[&str]| PlaybookAgentAction {
            repository: true,
            ..action(tools)
        };
        assert_eq!(repository(&[]).problem(), None);
        assert_eq!(repository(&[SEND]).problem(), None);
        assert!(repository(&["mcp__claude_ai_Chat__*"]).problem().is_some());
    }

    #[test]
    fn a_reported_sentence_becomes_one_bounded_plain_line() {
        assert_eq!(
            outside_action_message(" Sent\nto \u{1b}[31mDana\u{0}. ").as_deref(),
            Some("Sent to [31mDana .")
        );
        assert_eq!(outside_action_message("\n\t"), None);
        let long = outside_action_message(&"é".repeat(400)).unwrap();
        assert_eq!(long.len(), OUTSIDE_ACTION_MESSAGE_MAX_BYTES);
    }
}
