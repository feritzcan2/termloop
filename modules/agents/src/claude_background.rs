//! Whether Claude still runs one conversation in its own background process.
//!
//! `/background` hands a conversation to a Claude-owned process that outlives
//! the TermLoop terminal it started in. Claude then refuses `--resume` for it
//! until it is stopped, while `claude attach` opens it without interrupting it.

use serde_json::Value;
use termloop_domain::{ResumeProvider, ResumeRef};
use termloop_platform::{process_start_identity, user_home_directory};

use crate::AgentAccountContext;

const MAX_ENTRIES: usize = 4_096;
const MAX_ENTRY_BYTES: u64 = 64 * 1024;

/// Reads Claude's own per-process session records. Missing, unreadable, or
/// stale evidence reports `false`, so the provider still decides the resume.
pub fn claude_conversation_runs_in_background(
    account: Option<&AgentAccountContext>,
    resume: &ResumeRef,
) -> bool {
    if resume.provider != ResumeProvider::Claude
        || !resume.validate()
        || account.is_some_and(|account| account.agent_id != "claude")
    {
        return false;
    }
    let Some(root) = account
        .and_then(|account| account.config_directory.clone())
        .or_else(|| user_home_directory().map(|home| home.join(".claude")))
    else {
        return false;
    };
    let Ok(entries) = std::fs::read_dir(root.join("sessions")) else {
        return false;
    };
    entries
        .take(MAX_ENTRIES)
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .filter(|entry| {
            entry
                .metadata()
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= MAX_ENTRY_BYTES)
        })
        .filter_map(|entry| std::fs::read(entry.path()).ok())
        .filter_map(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .any(|record| is_live_background_record(&record, resume))
}

fn is_live_background_record(record: &Value, resume: &ResumeRef) -> bool {
    let text = |key: &str| record.get(key).and_then(Value::as_str);
    if text("kind") != Some("bg") || text("sessionId") != Some(&resume.native_session_id) {
        return false;
    }
    let Some(process_id) = record
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid != 0)
    else {
        return false;
    };
    let Ok(Some(identity)) = process_start_identity(process_id) else {
        return false;
    };
    text("procStart").is_none_or(|recorded| starts_can_match(&identity, recorded))
}

/// Guards against a reused PID. Claude records the start in UTC and the
/// platform reports local time. Zone offsets are multiples of 15 minutes, so
/// only the position inside a quarter hour is compared. Formats without a
/// clock time are not comparable and leave the live PID as the evidence.
fn starts_can_match(identity: &str, recorded: &str) -> bool {
    match (
        quarter_hour_position(identity),
        quarter_hour_position(recorded),
    ) {
        (Some(actual), Some(recorded)) => actual == recorded,
        _ => true,
    }
}

fn quarter_hour_position(value: &str) -> Option<u32> {
    value.split_whitespace().find_map(|word| {
        let mut parts = word.split(':').map(str::parse::<u32>);
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(Ok(_)), Some(Ok(minute)), Some(Ok(second)), None) => {
                Some((minute % 15) * 60 + second)
            }
            _ => None,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_live_background_record_of_the_exact_conversation_counts() {
        let root = std::env::temp_dir().join(format!(
            "termloop-claude-background-{}",
            termloop_platform::generate_uuid_v4()
        ));
        let account = AgentAccountContext {
            agent_id: "claude".into(),
            account_id: "work".into(),
            name: "work".into(),
            config_directory: Some(root.clone()),
        };
        let id = "019f1dae-3bf3-73d1-b3c7-08ddbbd1f035";
        let resume = ResumeRef::for_provider(ResumeProvider::Claude, id.into()).unwrap();
        let runs = || claude_conversation_runs_in_background(Some(&account), &resume);
        assert!(!runs());

        let sessions = root.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(sessions.join("broken.json"), "{").unwrap();
        let record = |value: Value| {
            std::fs::write(sessions.join("1.json"), value.to_string()).unwrap();
        };
        let pid = std::process::id();
        record(json!({"pid": pid, "sessionId": id, "kind": "interactive"}));
        assert!(!runs());
        record(json!({"pid": pid, "sessionId": "another", "kind": "bg"}));
        assert!(!runs());
        record(json!({"pid": 0, "sessionId": id, "kind": "bg"}));
        assert!(!runs());
        record(json!({"pid": pid, "sessionId": id, "kind": "bg"}));
        assert!(runs());

        let codex = ResumeRef::for_provider(ResumeProvider::Codex, id.into()).unwrap();
        assert!(!claude_conversation_runs_in_background(
            Some(&account),
            &codex
        ));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_reused_pid_is_told_apart_across_time_zones() {
        let identity = "unix:Wed Dec 23 21:56:44 2026";
        assert!(starts_can_match(identity, "Wed Dec 23 20:56:44 2026"));
        assert!(starts_can_match(identity, "Thu Dec 24 02:26:44 2026"));
        assert!(!starts_can_match(identity, "Wed Dec 23 20:56:45 2026"));
        assert!(!starts_can_match(identity, "Wed Dec 23 20:57:44 2026"));
        assert!(starts_can_match("linux:123456", "123456"));
    }
}
