//! State written before a Session recorded who may replace its name. The user's
//! own names cannot be told apart in it, so an ordinary Agent's name counts as
//! derived, and only a name that says what the Session is for stays fixed.

use termloop_domain::SessionNaming;

use super::StoreError;

/// Fills `naming` in every Session that has none. Each write records the value
/// from then on, so a Session is answered here once.
pub(super) fn derive_missing_session_naming(
    value: &mut serde_json::Value,
) -> Result<bool, StoreError> {
    let mut changed = false;
    for (collection, nested) in [("sessions", None), ("deleted_sessions", Some("session"))] {
        let Some(records) = value
            .get_mut(collection)
            .and_then(serde_json::Value::as_array_mut)
        else {
            continue;
        };
        for record in records {
            let session = match nested {
                Some(key) => record.get_mut(key),
                None => Some(record),
            };
            let Some(session) = session.and_then(serde_json::Value::as_object_mut) else {
                continue;
            };
            if session.contains_key("naming") {
                continue;
            }
            let naming = serde_json::to_value(derived_naming(session))
                .map_err(|error| StoreError::Io(error.to_string()))?;
            session.insert("naming".into(), naming);
            changed = true;
        }
    }
    Ok(changed)
}

/// The answer a launch gives today, read back from what the record still says.
fn derived_naming(session: &serde_json::Map<String, serde_json::Value>) -> SessionNaming {
    if session.get("kind").and_then(serde_json::Value::as_str) != Some("Agent") {
        return SessionNaming::Fixed;
    }
    let template = session
        .get("process")
        .and_then(|process| process.get("template_ref"))
        .and_then(serde_json::Value::as_str);
    let holds = |key: &str| session.get(key).is_some_and(|value| !value.is_null());
    match template {
        // The Steward names the Agent it starts for a Task.
        Some("builtin.steward.task-assignment") if holds("name") => SessionNaming::Fixed,
        Some(
            "builtin.agent.interactive"
            | "builtin.agent.task-kickoff"
            | "builtin.steward.task-assignment",
        )
        | None => {
            if holds("fork_source_session_id") {
                SessionNaming::AgentManaged
            } else {
                SessionNaming::Automatic
            }
        }
        Some(template) if template.starts_with("builtin.quick-action.") => SessionNaming::Automatic,
        Some(template)
            if template == "builtin.agent.personal"
                || template.starts_with("builtin.agent-profile.")
                || template.starts_with("custom.agent-profile.") =>
        {
            SessionNaming::AgentManaged
        }
        Some(_) => SessionNaming::Fixed,
    }
}
