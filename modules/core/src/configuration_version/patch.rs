//! A bounded RFC 6902 JSON Patch over an Improve target's active snapshot, so
//! a small edit does not resend the whole document. The patched document goes
//! through the same write path as a complete snapshot.

use serde_json::Value;
use termloop_domain::ImproverSessionTarget;

use super::ConfigurationApplicationPlan;
use crate::{CoreError, CoreRuntime};

const CONTENT_MAX_BYTES: usize = 524_288;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonPatchOp {
    Add,
    Remove,
    Replace,
    Test,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JsonPatchOperation {
    pub op: JsonPatchOp,
    pub path: String,
    /// `None` reads as JSON `null` for operations that take a value.
    pub value: Option<Value>,
}

impl CoreRuntime {
    /// Applies `operations` to the active snapshot as the agent reads it and
    /// prepares the result exactly like a complete `configuration_version_write`.
    pub fn prepare_improver_configuration_patch(
        &self,
        session_id: &str,
        target: &ImproverSessionTarget,
        expected_active_version_id: Option<String>,
        operations: Vec<JsonPatchOperation>,
        summary: String,
    ) -> Result<ConfigurationApplicationPlan, CoreError> {
        let read = self.read_improver_configuration_version(session_id, target)?;
        if read["activeVersionId"].as_str() != expected_active_version_id.as_deref() {
            return Err(CoreError::RevisionConflict);
        }
        let Some(content) = read["content"].as_str() else {
            return Err(CoreError::InvalidParams(
                "operations: there is no active snapshot to patch; write a complete one".into(),
            ));
        };
        let document: Value = serde_json::from_str(content).map_err(|_| {
            CoreError::InvalidParams(
                "operations: the active snapshot is not JSON; write a complete one".into(),
            )
        })?;
        let patched = apply_json_patch(document, &operations).map_err(CoreError::InvalidParams)?;
        let content = serde_json::to_string_pretty(&patched)
            .map_err(|_| CoreError::InvalidParams("operations".into()))?;
        if content.len() > CONTENT_MAX_BYTES {
            return Err(CoreError::InvalidParams(
                "operations: the patched snapshot exceeds 524288 bytes".into(),
            ));
        }
        self.prepare_improver_configuration_write(
            session_id,
            target,
            expected_active_version_id,
            content,
            summary,
        )
    }
}

/// Applies every operation in order to a copy; any failure leaves nothing
/// applied and names the failing operation.
pub(crate) fn apply_json_patch(
    mut document: Value,
    operations: &[JsonPatchOperation],
) -> Result<Value, String> {
    for (index, operation) in operations.iter().enumerate() {
        apply_one(&mut document, operation)
            .map_err(|reason| format!("operations[{index}] {}: {reason}", operation.path))?;
    }
    Ok(document)
}

fn apply_one(document: &mut Value, operation: &JsonPatchOperation) -> Result<(), String> {
    let tokens = pointer_tokens(&operation.path)?;
    let value = || operation.value.clone().unwrap_or(Value::Null);
    match operation.op {
        JsonPatchOp::Test => {
            let current = document
                .pointer(&operation.path)
                .ok_or("path does not exist")?;
            if *current != value() {
                return Err("test failed: the current value differs".into());
            }
            Ok(())
        }
        JsonPatchOp::Replace => {
            let current = document
                .pointer_mut(&operation.path)
                .ok_or("path does not exist")?;
            *current = value();
            Ok(())
        }
        JsonPatchOp::Add => {
            let Some((last, parent_tokens)) = tokens.split_last() else {
                *document = value();
                return Ok(());
            };
            match parent(document, parent_tokens)? {
                Value::Object(map) => {
                    map.insert(last.clone(), value());
                    Ok(())
                }
                Value::Array(items) => {
                    let index = if last == "-" {
                        items.len()
                    } else {
                        array_index(last, items.len() + 1)?
                    };
                    items.insert(index, value());
                    Ok(())
                }
                _ => Err("parent is not an object or array".into()),
            }
        }
        JsonPatchOp::Remove => {
            let Some((last, parent_tokens)) = tokens.split_last() else {
                return Err("cannot remove the whole document".into());
            };
            match parent(document, parent_tokens)? {
                Value::Object(map) => map
                    .remove(last)
                    .map(|_| ())
                    .ok_or_else(|| "path does not exist".into()),
                Value::Array(items) => {
                    let index = array_index(last, items.len())?;
                    items.remove(index);
                    Ok(())
                }
                _ => Err("parent is not an object or array".into()),
            }
        }
    }
}

fn parent<'a>(document: &'a mut Value, tokens: &[String]) -> Result<&'a mut Value, String> {
    let mut current = document;
    for token in tokens {
        current = match current {
            Value::Object(map) => map.get_mut(token),
            Value::Array(items) => {
                let index = array_index(token, items.len())?;
                items.get_mut(index)
            }
            _ => None,
        }
        .ok_or("parent path does not exist")?;
    }
    Ok(current)
}

/// RFC 6901: "" is the whole document, otherwise "/"-separated tokens with
/// "~1" for "/" and "~0" for "~".
fn pointer_tokens(path: &str) -> Result<Vec<String>, String> {
    if path.is_empty() {
        return Ok(Vec::new());
    }
    let rest = path
        .strip_prefix('/')
        .ok_or("a JSON Pointer starts with '/'")?;
    Ok(rest
        .split('/')
        .map(|token| token.replace("~1", "/").replace("~0", "~"))
        .collect())
}

/// An array index below `bound`, written without a sign or leading zeros.
fn array_index(token: &str, bound: usize) -> Result<usize, String> {
    if token.is_empty()
        || (token.len() > 1 && token.starts_with('0'))
        || !token.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(format!("'{token}' is not an array index"));
    }
    token
        .parse::<usize>()
        .ok()
        .filter(|index| *index < bound)
        .ok_or_else(|| format!("array index {token} is out of range"))
}

#[cfg(test)]
mod tests {
    use super::{JsonPatchOp, JsonPatchOperation, apply_json_patch};
    use serde_json::json;

    fn op(op: JsonPatchOp, path: &str, value: Option<serde_json::Value>) -> JsonPatchOperation {
        JsonPatchOperation {
            op,
            path: path.into(),
            value,
        }
    }

    #[test]
    fn operations_apply_in_order_with_rfc_6901_paths() {
        let document = json!({
            "pipelines": [{ "milestones": [{ "id": "a" }, { "id": "c" }] }],
            "a/b": { "~k": 1 }
        });
        let patched = apply_json_patch(
            document,
            &[
                op(
                    JsonPatchOp::Test,
                    "/pipelines/0/milestones/0/id",
                    Some(json!("a")),
                ),
                op(
                    JsonPatchOp::Add,
                    "/pipelines/0/milestones/1",
                    Some(json!({ "id": "b" })),
                ),
                op(
                    JsonPatchOp::Add,
                    "/pipelines/0/milestones/-",
                    Some(json!({ "id": "d" })),
                ),
                op(
                    JsonPatchOp::Add,
                    "/pipelines/0/milestones/0/stewardDelivery",
                    Some(json!("everyCheck")),
                ),
                op(JsonPatchOp::Replace, "/a~1b/~0k", Some(json!(2))),
                op(JsonPatchOp::Remove, "/pipelines/0/milestones/2", None),
            ],
        )
        .unwrap();
        assert_eq!(
            patched,
            json!({
                "pipelines": [{ "milestones": [
                    { "id": "a", "stewardDelivery": "everyCheck" },
                    { "id": "b" },
                    { "id": "d" }
                ] }],
                "a/b": { "~k": 2 }
            })
        );
    }

    #[test]
    fn a_failing_operation_names_itself_and_applies_nothing() {
        let document = json!({ "name": "x", "items": [1] });
        for (operation, reason) in [
            (
                op(JsonPatchOp::Test, "/name", Some(json!("y"))),
                "test failed",
            ),
            (
                op(JsonPatchOp::Replace, "/missing", Some(json!(1))),
                "does not exist",
            ),
            (op(JsonPatchOp::Remove, "/items/1", None), "out of range"),
            (
                op(JsonPatchOp::Add, "/items/01", Some(json!(2))),
                "not an array index",
            ),
            (
                op(JsonPatchOp::Add, "name", Some(json!(2))),
                "starts with '/'",
            ),
            (op(JsonPatchOp::Remove, "", None), "whole document"),
        ] {
            let error = apply_json_patch(
                document.clone(),
                &[
                    op(JsonPatchOp::Replace, "/name", Some(json!("z"))),
                    operation,
                ],
            )
            .unwrap_err();
            assert!(error.starts_with("operations[1] "), "{error}");
            assert!(error.contains(reason), "{error}");
        }
    }
}
