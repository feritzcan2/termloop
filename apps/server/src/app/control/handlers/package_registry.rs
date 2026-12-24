//! `packageRegistry.*`: the passwords of private package registries. This
//! server keeps none yet: the list is empty and every change is refused.

use serde_json::{Value, json};
use termloop_core::CoreError;

use super::super::super::AppState;

pub(in crate::app::control) async fn package_registry(
    method: &str,
    _params: Value,
    _state: &AppState,
) -> Result<Value, CoreError> {
    let status = json!({ "registries": [], "needed": [] });
    match method {
        "packageRegistry.list" => Ok(status),
        "packageRegistry.give" | "packageRegistry.replace" | "packageRegistry.remove" => {
            Ok(json!({ "accepted": false, "refusal": "unavailable", "status": status }))
        }
        _ => Err(CoreError::MethodNotFound),
    }
}
