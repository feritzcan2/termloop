//! Who moved a Task along its pipeline by hand, and why.
//!
//! The server names the connection a decision arrived on; core never learns
//! more about connections than that value. A paired remote device must say
//! why it decided; the server's own connection may stay silent, so the
//! desktop keeps working unchanged. The attribution lives on the answers the
//! decision created, as current state, and is projected beside them.

use serde_json::{Value, json};
use termloop_domain::{PlaybookDecisionActor, PlaybookHandDecision, PlaybookStepProgress};

use crate::CoreError;

/// The decision as recorded: its reason trimmed, an empty reason absent, a
/// remote decision without one refused, and every field within bounds.
pub(super) fn admitted(
    mut decision: PlaybookHandDecision,
) -> Result<PlaybookHandDecision, CoreError> {
    decision.reason = decision
        .reason
        .map(|reason| reason.trim().to_owned())
        .filter(|reason| !reason.is_empty());
    if matches!(decision.actor, PlaybookDecisionActor::Device { .. }) && decision.reason.is_none() {
        return Err(CoreError::InvalidParams(
            "reason is required for a decision from a paired device".into(),
        ));
    }
    if !decision.is_valid() {
        return Err(CoreError::InvalidParams("reason".into()));
    }
    Ok(decision)
}

/// Adds `decidedBy` and `decisionReason` to one projected answer when a
/// person gave it. Both stay absent otherwise, so older state reads as before.
pub(crate) fn project(answer: &PlaybookStepProgress, row: &mut Value) {
    let Some(decision) = &answer.hand_decision else {
        return;
    };
    row["decidedBy"] = actor_projection(&decision.actor);
    if let Some(reason) = &decision.reason {
        row["decisionReason"] = json!(reason);
    }
}

fn actor_projection(actor: &PlaybookDecisionActor) -> Value {
    match actor {
        PlaybookDecisionActor::Local => json!({"kind": "local"}),
        PlaybookDecisionActor::Device {
            device_id,
            device_name,
        } => json!({"kind": "device", "deviceId": device_id, "deviceName": device_name}),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use termloop_domain::{
        PlaybookDecisionActor, PlaybookHandDecision, PlaybookPosition, PlaybookStepEvaluator,
        PlaybookStepVerdict,
    };

    use super::super::tests::{
        HEAD_A, HEAD_B, import_pull_request_task, refresh_pull_request_seven,
    };
    use crate::{CoreError, CoreRuntime};

    const NOW: u64 = 1_000_000;
    const DEVICE: &str = "0123456789abcdef0123456789abcdef";

    fn device(reason: Option<&str>) -> PlaybookHandDecision {
        PlaybookHandDecision {
            actor: PlaybookDecisionActor::Device {
                device_id: DEVICE.into(),
                device_name: "Ayşe".into(),
            },
            reason: reason.map(str::to_owned),
        }
    }

    fn progress_row(
        runtime: &CoreRuntime,
        project_id: &str,
        task_id: &str,
        step: usize,
    ) -> serde_json::Value {
        let view = runtime
            .playbook_runtime(json!({"projectId": project_id}))
            .unwrap();
        view["steps"][step]["progress"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["taskId"] == task_id)
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    }

    #[test]
    fn a_remote_decision_is_attributed_and_projected() {
        let (mut runtime, root, project_id) = super::super::tests::pipeline_runtime();
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position_by(
                &project_id,
                "task-1",
                1,
                1,
                revision,
                device(Some("  Checked the release notes.  ")),
                NOW,
            )
            .unwrap();
        let answer = runtime
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| answer.task_id == "task-1")
            .unwrap()
            .clone();
        assert_eq!(answer.evaluator, PlaybookStepEvaluator::User);
        assert_eq!(
            answer.hand_decision,
            Some(device(Some("Checked the release notes.")))
        );
        // Not a pull-request Task: nothing binds the pass to a commit.
        assert_eq!(answer.reviewed_head_oid, None);
        let row = progress_row(&runtime, &project_id, "task-1", 0);
        assert_eq!(
            row["decidedBy"],
            json!({"kind": "device", "deviceId": DEVICE, "deviceName": "Ayşe"})
        );
        assert_eq!(row["decisionReason"], "Checked the release notes.");
        let timeline = runtime
            .playbook_task_timeline(json!({"projectId": project_id, "taskId": "task-1"}))
            .unwrap();
        let decision = timeline["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["kind"] == "decision")
            .unwrap();
        assert_eq!(decision["decision"]["decidedBy"]["deviceName"], "Ayşe");
        assert_eq!(
            decision["decision"]["decisionReason"],
            "Checked the release notes."
        );

        // It survives a restart.
        drop(runtime);
        let reopened = CoreRuntime::open(
            root.join("state.json"),
            termloop_terminal::TerminalService::default(),
            1,
        )
        .unwrap();
        assert_eq!(
            reopened
                .store
                .playbook_step_progress()
                .iter()
                .find(|answer| answer.task_id == "task-1")
                .unwrap()
                .hand_decision,
            Some(device(Some("Checked the release notes.")))
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_local_decision_is_attributed_with_an_optional_reason() {
        let (mut runtime, root, project_id) = super::super::tests::pipeline_runtime();
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-1", 1, 1, revision, NOW)
            .unwrap();
        let row = progress_row(&runtime, &project_id, "task-1", 0);
        assert_eq!(row["decidedBy"], json!({"kind": "local"}));
        assert!(row.get("decisionReason").is_none());

        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position_by(
                &project_id,
                "task-2",
                1,
                1,
                revision,
                PlaybookHandDecision {
                    actor: PlaybookDecisionActor::Local,
                    reason: Some("Shipped by hand.".into()),
                },
                NOW,
            )
            .unwrap();
        let row = progress_row(&runtime, &project_id, "task-2", 0);
        assert_eq!(row["decidedBy"], json!({"kind": "local"}));
        assert_eq!(row["decisionReason"], "Shipped by hand.");
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_remote_decision_without_a_reason_is_refused_and_changes_nothing() {
        let (mut runtime, root, project_id) = super::super::tests::pipeline_runtime();
        let revision = runtime.state_revision();
        for reason in [None, Some("   ")] {
            assert!(matches!(
                runtime.set_task_playbook_position_by(
                    &project_id,
                    "task-1",
                    1,
                    1,
                    revision,
                    device(reason),
                    NOW,
                ),
                Err(CoreError::InvalidParams(_))
            ));
        }
        let oversized = "x".repeat(termloop_domain::PLAYBOOK_DECISION_REASON_MAX_BYTES + 1);
        assert!(matches!(
            runtime.set_task_playbook_position_by(
                &project_id,
                "task-1",
                1,
                1,
                revision,
                device(Some(&oversized)),
                NOW,
            ),
            Err(CoreError::InvalidParams(_))
        ));
        assert_eq!(runtime.state_revision(), revision);
        assert!(
            runtime
                .store
                .playbook_step_progress()
                .iter()
                .all(|answer| answer.task_id != "task-1")
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_hand_pass_on_a_pull_request_holds_for_its_head_only() {
        let (mut runtime, root, project_id) = super::super::tests::pipeline_runtime();
        import_pull_request_task(&mut runtime, &root, &project_id, Some(HEAD_A));
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position_by(
                &project_id,
                "pr-task",
                1,
                1,
                revision,
                device(Some("Reviewed the diff.")),
                NOW,
            )
            .unwrap();
        let passed = runtime
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| answer.task_id == "pr-task")
            .unwrap()
            .clone();
        assert_eq!(passed.verdict, PlaybookStepVerdict::Passed);
        assert_eq!(passed.reviewed_head_oid.as_deref(), Some(HEAD_A));
        assert_eq!(
            runtime.task_playbook_position("pr-task").unwrap().0,
            PlaybookPosition::At(1)
        );

        // The same head keeps it.
        refresh_pull_request_seven(&mut runtime, &root, Some(HEAD_A), 2_000, NOW + 10);
        assert_eq!(
            runtime.task_playbook_position("pr-task").unwrap().0,
            PlaybookPosition::At(1)
        );

        // A new commit releases it, and the released wait names nobody.
        refresh_pull_request_seven(&mut runtime, &root, Some(HEAD_B), 2_001, NOW + 20);
        let released = runtime
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| {
                answer.task_id == "pr-task" && answer.milestone_id == passed.milestone_id
            })
            .unwrap()
            .clone();
        assert_eq!(released.verdict, PlaybookStepVerdict::Waiting);
        assert_eq!(released.reviewed_head_oid, None);
        assert_eq!(released.hand_decision, None);
        assert_eq!(
            runtime.task_playbook_position("pr-task").unwrap().0,
            PlaybookPosition::At(0)
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn state_without_attribution_reads_and_projects_as_before() {
        let (mut runtime, root, project_id) = super::super::tests::pipeline_runtime();
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-1", 1, 1, revision, NOW)
            .unwrap();
        let mut answer = runtime
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| answer.task_id == "task-1")
            .unwrap()
            .clone();
        answer.hand_decision = None;
        let encoded = serde_json::to_value(&answer).unwrap();
        assert!(encoded.get("handDecision").is_none());
        let decoded: termloop_domain::PlaybookStepProgress =
            serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, answer);
        let mut row = json!({});
        super::project(&answer, &mut row);
        assert_eq!(row, json!({}));
        std::fs::remove_dir_all(root).ok();
    }
}
