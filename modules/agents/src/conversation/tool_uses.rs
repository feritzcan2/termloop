//! The uses of tools in a provider's record, by one rule for every tool: its
//! name, its inputs, and whether it failed, never what it answered.

use serde::Deserialize;
use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::Value;
use termloop_domain::{ResumeProvider, ResumeRef};

use super::is_main_claude_message;

/// A value of a built-in tool is kept up to this length.
const SHORT_BYTES: usize = 300;
/// The server whose tools the server itself answers and shows.
const OWN_SERVER: &str = "termloop_next";
/// Looking up what a tool is called says nothing about the work.
const TOOL_SEARCH: &str = "toolsearch";
/// Fields that hold a part of a file, however short it is.
const FILE_CONTENTS: [&str; 6] = ["content", "string", "source", "edit", "patch", "diff"];

/// Its texts are the provider's own: neither bounded nor free of secrets.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentToolUse {
    /// What its end is known by.
    pub id: String,
    /// `None` for a tool of the agent program itself.
    pub server: Option<String>,
    pub tool: String,
    /// In the order the agent gave them.
    pub inputs: Vec<(String, Value)>,
}

#[derive(Debug, PartialEq)]
pub(super) enum ToolRecord {
    Began(AgentToolUse),
    Ended { id: String, failed: bool },
}

/// `line` is `record` as it was written. What has no known shape is left out.
pub(super) fn tool_records(
    line: &[u8],
    record: &Value,
    conversation: &ResumeRef,
) -> Vec<ToolRecord> {
    match conversation.provider {
        ResumeProvider::Claude if is_main_claude_message(record, conversation) => {
            of_claude(line, record)
        }
        ResumeProvider::Codex => of_codex(record).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// The use that a line too long to be read is the end of, from its start or
/// its rest.
pub(super) fn ended_by_long_line(piece: &[u8]) -> Option<String> {
    let piece = String::from_utf8_lossy(piece);
    // Within a text of the record its quotes would be escaped.
    ["\"tool_use_id\":\"", "\"call_id\":\""]
        .into_iter()
        .find_map(|name| {
            let (_, rest) = piece.split_once(name)?;
            rest.split_once('"').map(|(id, _)| id.to_owned())
        })
}

fn text<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value.get(name).and_then(Value::as_str)
}

fn of_claude(line: &[u8], record: &Value) -> Vec<ToolRecord> {
    let parts = record.pointer("/message/content").and_then(Value::as_array);
    let mut in_order = None;
    parts
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, part)| {
            let kind = text(part, "type")?;
            if kind.ends_with("tool_result") {
                return Some(ToolRecord::Ended {
                    id: text(part, "tool_use_id")?.to_owned(),
                    failed: part.get("is_error").and_then(Value::as_bool) == Some(true),
                });
            }
            if !kind.ends_with("tool_use") {
                return None;
            }
            let inputs = in_order
                .get_or_insert_with(|| {
                    serde_json::from_slice::<ClaudeLine>(line)
                        .map(|line| line.message.content)
                        .unwrap_or_default()
                })
                .get_mut(index)
                .map(|part| std::mem::take(&mut part.input.0))
                .unwrap_or_else(|| fields_of(part.get("input")));
            began(text(part, "id")?, text(part, "name")?, inputs)
        })
        .collect()
}

fn of_codex(record: &Value) -> Option<ToolRecord> {
    let payload = record.get("payload")?;
    let id = text(payload, "call_id")?;
    match (text(record, "type")?, text(payload, "type")?) {
        ("response_item", "function_call" | "custom_tool_call") => {
            let name = text(payload, "name")?;
            let name = match text(payload, "namespace") {
                Some(server) if server.starts_with("mcp__") => {
                    format!("{}__{name}", server.trim_end_matches('_'))
                }
                _ => name.to_owned(),
            };
            let input = payload.get("arguments").or_else(|| payload.get("input"));
            let inputs = match input {
                Some(Value::String(written)) => serde_json::from_str::<Fields>(written)
                    .map(|fields| fields.0)
                    .unwrap_or_else(|_| vec![("input".to_owned(), Value::from(written.as_str()))]),
                other => fields_of(other),
            };
            began(id, &name, inputs)
        }
        ("response_item", "function_call_output" | "custom_tool_call_output") => {
            Some(ToolRecord::Ended {
                id: id.to_owned(),
                failed: payload.get("output").is_some_and(codex_output_failed),
            })
        }
        // It alone says of a tool of a server whether it failed, and comes
        // before the output.
        ("event_msg", "mcp_tool_call_end") => {
            let result = payload.get("result")?;
            let failed = result.get("Err").is_some()
                || ["/Ok/isError", "/Ok/is_error"]
                    .iter()
                    .any(|at| result.pointer(at).and_then(Value::as_bool) == Some(true));
            Some(ToolRecord::Ended {
                id: id.to_owned(),
                failed,
            })
        }
        _ => None,
    }
}

fn codex_output_failed(output: &Value) -> bool {
    if output.get("success").and_then(Value::as_bool) == Some(false) {
        return true;
    }
    let Some(printed) = output.as_str().or_else(|| text(output, "content")) else {
        return false;
    };
    if let Ok(told) = serde_json::from_str::<Value>(printed)
        && let Some(code) = told.pointer("/metadata/exit_code").and_then(Value::as_i64)
    {
        return code != 0;
    }
    // Codex's own lines, above what the tool printed.
    printed
        .lines()
        .take_while(|line| *line != "Output:")
        .take(6)
        .filter_map(|line| {
            line.strip_prefix("Exit code: ")
                .or_else(|| line.strip_prefix("Process exited with code "))
        })
        .any(|code| code.trim() != "0")
}

fn fields_of(input: Option<&Value>) -> Vec<(String, Value)> {
    let fields = input.and_then(Value::as_object).into_iter().flatten();
    fields
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// `None` for the tools that are not shown.
fn began(id: &str, name: &str, mut inputs: Vec<(String, Value)>) -> Option<ToolRecord> {
    let (server, tool) = match name
        .strip_prefix("mcp__")
        .and_then(|name| name.split_once("__"))
    {
        Some((OWN_SERVER, _)) => return None,
        Some((server, tool)) => (Some(server), tool),
        None => (None, name),
    };
    let server = server.map(|server| server.strip_prefix("claude_ai_").unwrap_or(server));
    let tool = match server {
        Some(server) => without_server(tool, server),
        None => {
            if tool
                .replace(['_', '-'], "")
                .eq_ignore_ascii_case(TOOL_SEARCH)
            {
                return None;
            }
            inputs.retain(|(name, value)| is_plain(name, value));
            tool
        }
    };
    let words = |name: &str| name.replace(['_', '-'], " ").trim().to_owned();
    let tool = words(tool);
    (!tool.is_empty()).then(|| {
        ToolRecord::Began(AgentToolUse {
            id: id.to_owned(),
            server: server.map(words).filter(|server| !server.is_empty()),
            tool,
            inputs,
        })
    })
}

/// `slack_send_message` of the server `Slack` is `send_message`.
fn without_server<'a>(tool: &'a str, server: &str) -> &'a str {
    let is_repeated = tool.len() > server.len() + 1
        && tool
            .bytes()
            .zip(server.bytes().chain([b'_']))
            .all(|(one, other)| {
                let plain = |byte: u8| match byte {
                    b'-' => b'_',
                    byte => byte.to_ascii_lowercase(),
                };
                plain(one) == plain(other)
            });
    // A `_` or `-` was the last that is the same, so this is a boundary.
    if is_repeated {
        &tool[server.len() + 1..]
    } else {
        tool
    }
}

/// What a built-in tool may show: it can hold a whole file.
fn is_plain(name: &str, value: &Value) -> bool {
    let name = name.to_ascii_lowercase();
    let is_short = |value: &Value| match value {
        Value::String(text) => text.len() <= SHORT_BYTES && !text.trim().contains(['\n', '\r']),
        Value::Number(_) | Value::Bool(_) => true,
        _ => false,
    };
    !FILE_CONTENTS.iter().any(|content| name.contains(content))
        && match value {
            Value::Array(values) => {
                !values.is_empty()
                    && values.iter().all(is_short)
                    && value.to_string().len() <= SHORT_BYTES
            }
            value => is_short(value),
        }
}

#[derive(Deserialize)]
struct ClaudeLine {
    message: ClaudeMessage,
}

#[derive(Deserialize)]
struct ClaudeMessage {
    content: Vec<ClaudePart>,
}

#[derive(Deserialize)]
struct ClaudePart {
    #[serde(default)]
    input: Fields,
}

/// The fields of an object in the order they were written.
#[derive(Default)]
struct Fields(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct InOrder;
        impl<'de> Visitor<'de> for InOrder {
            type Value = Fields;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Fields, A::Error> {
                let mut fields = Vec::new();
                while let Some(field) = map.next_entry()? {
                    fields.push(field);
                }
                Ok(Fields(fields))
            }
        }
        deserializer.deserialize_map(InOrder)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ID: &str = "019f1dae-3bf3-73d1-b3c7-08ddbbd1f035";

    fn read(provider: ResumeProvider, line: &str) -> Vec<ToolRecord> {
        let conversation = ResumeRef::for_provider(provider, ID.into()).unwrap();
        let record = serde_json::from_str(line).unwrap();
        tool_records(line.as_bytes(), &record, &conversation)
    }

    fn claude(content: &str) -> Vec<ToolRecord> {
        read(
            ResumeProvider::Claude,
            &format!(
                r#"{{"sessionId":"{ID}","type":"assistant","message":{{"content":[{content}]}}}}"#
            ),
        )
    }

    fn codex(kind: &str, payload: Value) -> Vec<ToolRecord> {
        let line = json!({"type": kind, "payload": payload}).to_string();
        read(ResumeProvider::Codex, &line)
    }

    fn one_use(mut records: Vec<ToolRecord>) -> AgentToolUse {
        assert_eq!(records.len(), 1);
        match records.remove(0) {
            ToolRecord::Began(tool_use) => tool_use,
            other => panic!("{other:?}"),
        }
    }

    fn named(name: &str) -> Option<(Option<String>, String)> {
        match began("1", name, Vec::new())? {
            ToolRecord::Began(tool_use) => Some((tool_use.server, tool_use.tool)),
            ToolRecord::Ended { .. } => None,
        }
    }

    #[test]
    fn one_rule_names_every_tool() {
        let of = |server: &str, tool: &str| Some((Some(server.to_owned()), tool.to_owned()));
        assert_eq!(
            named("mcp__claude_ai_Slack__slack_send_message"),
            of("Slack", "send message")
        );
        assert_eq!(
            named("mcp__acme-tickets__Acme_Tickets-find"),
            of("acme tickets", "find")
        );
        assert_eq!(named("mcp__acme__acmes_list"), of("acme", "acmes list"));
        assert_eq!(named("mcp__acme__acme"), of("acme", "acme"));
        assert_eq!(named("mcp__ağ__ağ_é"), of("ağ", "é"));
        assert_eq!(named("Read"), Some((None, "Read".into())));
        for left_out in [
            "mcp__termloop_next__ask_to",
            "ToolSearch",
            "tool_search",
            "_",
        ] {
            assert_eq!(named(left_out), None, "{left_out}");
        }
    }

    #[test]
    fn inputs_stay_in_their_order_and_a_result_only_says_whether_it_failed() {
        let tool_use = one_use(claude(
            r#"{"type":"text","text":"I tell them."},{"type":"tool_use","id":"t1","name":"mcp__acme__post","input":{"to":"dana","body":"a\nb","at":{"z":1}}}"#,
        ));
        assert_eq!(
            tool_use.inputs,
            [
                ("to".to_owned(), json!("dana")),
                ("body".to_owned(), json!("a\nb")),
                ("at".to_owned(), json!({"z": 1})),
            ]
        );
        assert_eq!(
            claude(
                r#"{"type":"tool_result","tool_use_id":"t1","content":"private"},{"type":"tool_result","tool_use_id":"t2","is_error":true}"#
            ),
            [("t1", false), ("t2", true)].map(|(id, failed)| ToolRecord::Ended {
                id: id.into(),
                failed
            })
        );
    }

    #[test]
    fn what_has_no_known_shape_is_left_out() {
        for content in [
            "7",
            r#"{"type":"tool_use","name":"Read"}"#,
            r#"{"type":"tool_use","id":"t","name":7,"input":{}}"#,
            r#"{"type":"thinking","thinking":"Hm."}"#,
        ] {
            assert_eq!(claude(content), [], "{content}");
        }
        // Beside an odd part a use is still known.
        let odd = r#"{"type":"other","input":7},{"type":"tool_use","id":"t","name":"mcp__acme__post","input":{"a":1}}"#;
        assert_eq!(one_use(claude(odd)).inputs, [("a".to_owned(), json!(1))]);
        assert_eq!(codex("response_item", json!({"type": "function_call"})), []);
        assert_eq!(codex("response_item", json!([])), []);
        // Of a helper of the agent.
        let line = json!({"sessionId": ID, "type": "assistant", "isSidechain": true, "message":
            {"content": [{"type": "tool_use", "id": "t", "name": "Read", "input": {}}]}});
        assert_eq!(read(ResumeProvider::Claude, &line.to_string()), []);
    }

    #[test]
    fn a_built_in_tool_shows_no_part_of_a_file() {
        let tool_use = one_use(claude(
            r#"{"type":"tool_use","id":"t","name":"Edit","input":{"file_path":"src/pay.ts","old_string":"a","new_string":"b","replace_all":true,"note":"x\ny","edits":[{"to":"b"}],"more":[{"b":"c"}],"paths":["a","b"]}}"#,
        ));
        let names = tool_use.inputs.iter().map(|(name, _)| name.as_str());
        assert_eq!(
            names.collect::<Vec<_>>(),
            ["file_path", "replace_all", "paths"]
        );
        let patch = json!({"type": "custom_tool_call", "call_id": "p", "name": "apply_patch",
            "input": "*** Begin Patch\n+secret"});
        assert_eq!(one_use(codex("response_item", patch)).inputs, []);
        assert!(!is_plain("command", &json!("x".repeat(SHORT_BYTES + 1))));
    }

    #[test]
    fn the_records_of_codex_say_the_same() {
        let call = |name: &str, more: Value| {
            let mut call = json!({"type": "function_call", "call_id": "c", "name": name,
                "arguments": r#"{"to":"dana","body":"Hi"}"#});
            call.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            one_use(codex("response_item", call))
        };
        let whole = call("mcp__acme__post", json!({}));
        assert_eq!(whole.server.as_deref(), Some("acme"));
        assert_eq!(whole.inputs[0], ("to".to_owned(), json!("dana")));
        assert_eq!(call("post", json!({"namespace": "mcp__acme"})), whole);

        let failed = |kind: &str, payload: Value| match codex(kind, payload).remove(0) {
            ToolRecord::Ended { failed, .. } => failed,
            other => panic!("{other:?}"),
        };
        for (output, expected) in [
            (
                json!("Exit code: 0\nWall time: 1 seconds\nOutput:\nok"),
                false,
            ),
            (
                json!("Wall time: 1\nProcess exited with code 2\nOutput:\n"),
                true,
            ),
            (json!("Wall time: 1\nOutput:\nExit code: 1"), false),
            (json!(r#"{"output":"","metadata":{"exit_code":1}}"#), true),
            (json!({"content": "x", "success": false}), true),
            (json!([{"type": "input_image"}]), false),
        ] {
            let ended = json!({"type": "function_call_output", "call_id": "c", "output": output});
            assert_eq!(failed("response_item", ended), expected, "{output}");
        }
        for (result, expected) in [
            (json!({"Ok": {"content": []}}), false),
            (json!({"Ok": {"isError": true}}), true),
            (json!({"Err": "gone"}), true),
        ] {
            let ended = json!({"type": "mcp_tool_call_end", "call_id": "c", "result": result});
            assert_eq!(failed("event_msg", ended), expected, "{result}");
        }
    }
}
