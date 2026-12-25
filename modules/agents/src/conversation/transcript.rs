//! What an agent says while it works, read on from where the last look ended.

use std::sync::atomic::AtomicBool;

use serde_json::Value;
use termloop_domain::{ResumeProvider, ResumeRef};
use termloop_platform::{
    BoundedHistoryFile, discover_bounded_history_files_cancellable, read_bounded_history_file_after,
};

use super::{
    HEAD_BYTES, find_conversation, provider_root, utc_timestamp_epoch_ms, visible_message,
};
use crate::{AgentAccountContext, AgentHistoryPreviewRole};

const PART_BYTES: usize = 1024 * 1024;
/// Of one look; the next one goes on.
const PARTS_MAX: usize = 8;

/// Text the agent wrote, not what it thought or what its tools did.
#[derive(Debug, PartialEq, Eq)]
pub struct AgentStatement {
    pub at_epoch_ms: u64,
    pub text: String,
}

pub struct AgentTranscript {
    file: BoundedHistoryFile,
    conversation: ResumeRef,
    position: u64,
}

impl AgentTranscript {
    /// Blocking: it walks the provider's folder. `None` while there is none.
    pub fn find(
        account: &AgentAccountContext,
        conversation: &ResumeRef,
        cancellation: &AtomicBool,
    ) -> Option<Self> {
        Some(Self {
            file: find_conversation(account, conversation, cancellation)?,
            conversation: conversation.clone(),
            position: 0,
        })
    }

    /// The record of the one agent of Codex that began in `folder` since then.
    /// Codex tells nobody the name of its conversation. Blocking; `None` also
    /// when there are several, for nobody could say which it is.
    pub fn find_codex(
        account: &AgentAccountContext,
        folder: &str,
        since_epoch_ms: u64,
        cancellation: &AtomicBool,
    ) -> Option<Self> {
        if account.agent_id != "codex" {
            return None;
        }
        let sessions = provider_root(account)?.join("sessions");
        // Codex records its folder with every link resolved.
        let folder = std::fs::canonicalize(folder)
            .ok()
            .and_then(|folder| folder.into_os_string().into_string().ok())
            .unwrap_or_else(|| folder.to_owned());
        let files =
            discover_bounded_history_files_cancellable(&sessions, "jsonl", 5, 20_000, cancellation)
                .ok()?;
        let mut found = files
            .into_iter()
            .filter(|file| file.modified_at_epoch_ms >= since_epoch_ms)
            .filter_map(|file| {
                let id = began_in(&file, &folder, since_epoch_ms)?;
                let conversation = ResumeRef::for_provider(ResumeProvider::Codex, id)?;
                Some(Self {
                    file,
                    conversation,
                    position: 0,
                })
            });
        let only = found.next()?;
        found.next().is_none().then_some(only)
    }

    /// Blocking. A line that is still being written is read the next time.
    pub fn read_on(&mut self) -> Vec<AgentStatement> {
        let mut statements = Vec::new();
        for _ in 0..PARTS_MAX {
            let Ok(part) = read_bounded_history_file_after(&self.file, self.position, PART_BYTES)
            else {
                break;
            };
            let Some(end) = part.iter().rposition(|byte| *byte == b'\n') else {
                if part.len() < PART_BYTES {
                    break;
                }
                // A picture or a long output; its rest is no record either.
                self.position += part.len() as u64;
                continue;
            };
            self.position += end as u64 + 1;
            let lines = part[..end].split(|byte| *byte == b'\n');
            statements.extend(lines.filter_map(|line| self.statement(line)));
        }
        statements
    }

    fn statement(&self, line: &[u8]) -> Option<AgentStatement> {
        let record = serde_json::from_slice::<Value>(line).ok()?;
        let message = visible_message(&record, &self.conversation)?;
        (message.role == AgentHistoryPreviewRole::Assistant).then_some(())?;
        Some(AgentStatement {
            at_epoch_ms: utc_timestamp_epoch_ms(record.get("timestamp")?.as_str()?)?,
            text: message.text,
        })
    }
}

/// The conversation of `file` when an agent that no other one started began it
/// in `folder` since then.
fn began_in(file: &BoundedHistoryFile, folder: &str, since_epoch_ms: u64) -> Option<String> {
    let head = read_bounded_history_file_after(file, 0, HEAD_BYTES).ok()?;
    let line = head.split(|byte| *byte == b'\n').next()?;
    let record = serde_json::from_slice::<Value>(line).ok()?;
    let began = record.get("payload")?;
    let text = |name: &str| began.get(name).and_then(Value::as_str);
    let is_its = record.get("type")?.as_str()? == "session_meta"
        && text("cwd")? == folder
        && utc_timestamp_epoch_ms(record.get("timestamp")?.as_str()?)? >= since_epoch_ms
        && text("thread_source").is_none_or(|source| source == "user")
        && began.pointer("/source/subagent").is_none();
    is_its.then(|| text("id").map(str::to_owned)).flatten()
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;
    use serde_json::json;

    const ID: &str = "019f1dae-3bf3-73d1-b3c7-08ddbbd1f035";

    #[test]
    fn it_reads_only_what_is_new_and_only_what_the_agent_said() {
        let root = std::env::temp_dir().join(format!(
            "termloop-transcript-{}",
            termloop_platform::generate_uuid_v4()
        ));
        let folder = root.join("projects/one");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join(format!("{ID}.jsonl"));
        let account = AgentAccountContext {
            agent_id: "claude".into(),
            account_id: "one".into(),
            name: "One".into(),
            config_directory: Some(root.clone()),
        };
        let conversation = ResumeRef::for_provider(ResumeProvider::Claude, ID.into()).unwrap();
        let cancellation = AtomicBool::new(false);
        assert!(AgentTranscript::find(&account, &conversation, &cancellation).is_none());

        let record = |role: &str, second: u32, content: Value| {
            json!({
                "sessionId": ID, "type": role, "timestamp": format!("1970-01-01T00:00:0{second}Z"),
                "message": {"role": role, "content": content},
            })
            .to_string()
        };
        let mut file = std::fs::File::create(&path).unwrap();
        let text = |text: &str| json!([{"type": "text", "text": text}]);
        writeln!(file, "{}", record("user", 1, text("Set it up."))).unwrap();
        writeln!(file, "{}", record("assistant", 2, text("I look at it."))).unwrap();
        let thinks = json!([{"type": "thinking", "thinking": "Hm."}]);
        writeln!(file, "{}", record("assistant", 3, thinks)).unwrap();
        let mut transcript = AgentTranscript::find(&account, &conversation, &cancellation).unwrap();
        let said = |at_epoch_ms: u64, text: &str| AgentStatement {
            at_epoch_ms,
            text: text.into(),
        };
        assert_eq!(transcript.read_on(), [said(2_000, "I look at it.")]);
        assert_eq!(transcript.read_on(), []);

        // One line is longer than what is read at once, the last not whole.
        let long = json!([{"type": "tool_result", "content": "x".repeat(PART_BYTES * 2)}]);
        writeln!(file, "{}", record("user", 4, long)).unwrap();
        writeln!(file, "{}", record("assistant", 5, text("It builds."))).unwrap();
        let last = record("assistant", 6, text("Done."));
        write!(file, "{}", &last[..40]).unwrap();
        assert_eq!(transcript.read_on(), [said(5_000, "It builds.")]);
        writeln!(file, "{}", &last[40..]).unwrap();
        assert_eq!(transcript.read_on(), [said(6_000, "Done.")]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_agent_of_codex_is_found_by_its_folder_and_start() {
        let root = std::env::temp_dir().join(format!(
            "termloop-codex-transcript-{}",
            termloop_platform::generate_uuid_v4()
        ));
        let folder = root.join("sessions/2026/12/25");
        std::fs::create_dir_all(&folder).unwrap();
        let account = AgentAccountContext {
            agent_id: "codex".into(),
            account_id: "one".into(),
            name: "One".into(),
            config_directory: Some(root.clone()),
        };
        let write = |id: &str, second: u32, cwd: &str, more: Value| {
            let stamp = format!("1970-01-01T00:00:{second:02}Z");
            let mut began = json!({"id": id, "cwd": cwd});
            began
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            let lines = [
                json!({"timestamp": stamp, "type": "session_meta", "payload": began}),
                json!({"timestamp": stamp, "type": "response_item", "payload": {
                    "type": "message", "role": "assistant",
                    "content": [{"type": "output_text", "text": format!("From {id}.")}],
                }}),
            ];
            let text = lines.map(|line| format!("{line}\n")).concat();
            std::fs::write(folder.join(format!("rollout-{id}.jsonl")), text).unwrap();
        };
        let find =
            || AgentTranscript::find_codex(&account, "/work/1", 10_000, &AtomicBool::new(false));
        write("earlier", 9, "/work/1", json!({}));
        write("elsewhere", 12, "/work/2", json!({}));
        let helper = json!({"source": {"subagent": "review"}});
        write("helper", 12, "/work/1", helper);
        assert!(find().is_none());
        write(ID, 11, "/work/1", json!({"source": "exec"}));
        let said = find().unwrap().read_on();
        assert_eq!(said[0].text, format!("From {ID}."));
        // Two at once in one folder cannot be told apart.
        write("another", 13, "/work/1", json!({}));
        assert!(find().is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
