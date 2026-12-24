//! Who moved a Task along its pipeline by hand, and why.
//!
//! The server names the connection a decision arrived on; core never learns
//! more about connections than that value. On a Teams server a paired remote
//! device must say why it decided; the server's own connection may stay
//! silent. The attribution lives on the answers the decision created, as
//! current state, and is projected beside them. The Task's last manual move
//! keeps the same attribution for every hand-given move, including one
//! backward or to the same position, which creates no answer.

use serde_json::{Value, json};
use termloop_domain::{
    DaemonProduct, PlaybookConfiguration, PlaybookDecisionActor, PlaybookHandDecision,
    PlaybookManualMove, PlaybookStepProgress,
};

use crate::CoreError;

/// The decision as recorded: its reason trimmed, an empty reason absent, a
/// remote decision without one refused, and every field within bounds.
///
/// Who decided and why is a record for a team. A Desktop daemon has one person
/// on all its connections: it asks their phone for no reason and records every
/// move alike, so its state stays one an older Desktop can open.
pub(super) fn admitted(
    product: DaemonProduct,
    mut decision: PlaybookHandDecision,
) -> Result<PlaybookHandDecision, CoreError> {
    if !product.is_teams() {
        return Ok(PlaybookHandDecision::local());
    }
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

/// The record of one hand-given move from `from_passed` to `to_passed` steps.
pub(super) fn manual_move(
    task_id: &str,
    decision: PlaybookHandDecision,
    from_passed: usize,
    to_passed: usize,
    playbook: &PlaybookConfiguration,
    moved_at_epoch_ms: u64,
) -> PlaybookManualMove {
    PlaybookManualMove {
        task_id: task_id.to_owned(),
        decision,
        from_passed_milestone_count: u32::try_from(from_passed).unwrap_or(u32::MAX),
        to_passed_milestone_count: u32::try_from(to_passed).unwrap_or(u32::MAX),
        playbook_revision: playbook.revision,
        moved_at_epoch_ms,
    }
}

/// One `lastManualMoves` row of the runtime view.
pub(super) fn project_manual_move(manual_move: &PlaybookManualMove) -> Value {
    let mut row = json!({
        "taskId": manual_move.task_id,
        "movedBy": actor_projection(&manual_move.decision.actor),
        "fromPassedMilestoneCount": manual_move.from_passed_milestone_count,
        "toPassedMilestoneCount": manual_move.to_passed_milestone_count,
        "playbookRevision": manual_move.playbook_revision,
        "movedAtEpochMs": manual_move.moved_at_epoch_ms,
    });
    if let Some(reason) = &manual_move.decision.reason {
        row["reason"] = json!(reason);
    }
    row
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
        DaemonProduct, PlaybookDecisionActor, PlaybookHandDecision, PlaybookPosition,
        PlaybookStepEvaluator, PlaybookStepVerdict,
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
    fn a_desktop_daemon_takes_a_phones_move_as_its_own() {
        let (teams, root, project_id) = super::super::tests::pipeline_runtime();
        drop(teams);
        let mut desktop = CoreRuntime::open_for(
            DaemonProduct::Desktop,
            root.join("state.json"),
            termloop_terminal::TerminalService::default(),
            1,
        )
        .unwrap();
        for (task_id, reason) in [("task-1", None), ("task-2", Some("Shipped by hand."))] {
            let revision = desktop.state_revision();
            desktop
                .set_task_playbook_position_by(
                    &project_id,
                    task_id,
                    1,
                    1,
                    revision,
                    device(reason),
                    NOW,
                )
                .unwrap();
            assert_eq!(
                desktop.task_playbook_position(task_id).unwrap().0,
                PlaybookPosition::At(1)
            );
            let row = progress_row(&desktop, &project_id, task_id, 0);
            assert_eq!(row["decidedBy"], json!({"kind": "local"}));
            assert!(row.get("decisionReason").is_none());
        }
        // An older Desktop still opens this state.
        assert!(!desktop.holds_teams_data());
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

    fn manual_moves(runtime: &CoreRuntime, project_id: &str) -> serde_json::Value {
        runtime
            .playbook_runtime(json!({"projectId": project_id}))
            .unwrap()
            .get("lastManualMoves")
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    }

    #[test]
    fn every_hand_given_move_records_the_last_manual_move() {
        let (mut runtime, root, project_id) = super::super::tests::pipeline_runtime();
        // No move yet: the runtime view carries no field at all.
        assert_eq!(manual_moves(&runtime, &project_id), serde_json::Value::Null);
        let rows_before = runtime.store.playbook_step_progress().to_vec();

        // Forward: past both steps.
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position_by(
                &project_id,
                "task-1",
                2,
                1,
                revision,
                device(Some("Shipped.")),
                NOW,
            )
            .unwrap();
        assert_eq!(
            manual_moves(&runtime, &project_id),
            json!([{
                "taskId": "task-1",
                "movedBy": {"kind": "device", "deviceId": DEVICE, "deviceName": "Ayşe"},
                "reason": "Shipped.",
                "fromPassedMilestoneCount": 0,
                "toPassedMilestoneCount": 2,
                "playbookRevision": 1,
                "movedAtEpochMs": NOW,
            }])
        );
        let passed_rows = runtime.store.playbook_step_progress().len();
        assert_eq!(passed_rows, rows_before.len() + 2);

        // Backward: no new answer is written, and the record still names who
        // sent it back and why.
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position_by(
                &project_id,
                "task-1",
                1,
                1,
                revision,
                device(Some("Deploy failed.")),
                NOW + 1,
            )
            .unwrap();
        let moves = manual_moves(&runtime, &project_id);
        assert_eq!(moves.as_array().unwrap().len(), 1);
        assert_eq!(moves[0]["fromPassedMilestoneCount"], 2);
        assert_eq!(moves[0]["toPassedMilestoneCount"], 1);
        assert_eq!(moves[0]["reason"], "Deploy failed.");
        assert_eq!(moves[0]["movedAtEpochMs"], NOW + 1);
        assert_eq!(
            runtime
                .store
                .playbook_step_progress()
                .iter()
                .filter(|answer| answer.task_id == "task-1")
                .count(),
            1
        );

        // The same position, from the server's own connection without a
        // reason: recorded, and the absent reason is omitted.
        let revision = runtime.state_revision();
        let answers_before = runtime.store.playbook_step_progress().to_vec();
        runtime
            .set_task_playbook_position(&project_id, "task-1", 1, 1, revision, NOW + 2)
            .unwrap();
        assert_eq!(runtime.store.playbook_step_progress(), answers_before);
        let moves = manual_moves(&runtime, &project_id);
        assert_eq!(
            moves[0],
            json!({
                "taskId": "task-1",
                "movedBy": {"kind": "local"},
                "fromPassedMilestoneCount": 1,
                "toPassedMilestoneCount": 1,
                "playbookRevision": 1,
                "movedAtEpochMs": NOW + 2,
            })
        );

        // A remote move without a reason is still refused and records nothing.
        let revision = runtime.state_revision();
        assert!(matches!(
            runtime.set_task_playbook_position_by(
                &project_id,
                "task-1",
                0,
                1,
                revision,
                device(None),
                NOW + 3,
            ),
            Err(CoreError::InvalidParams(_))
        ));
        assert_eq!(
            manual_moves(&runtime, &project_id)[0]["movedAtEpochMs"],
            NOW + 2
        );
        assert_eq!(runtime.state_revision(), revision);

        // It survives a restart.
        drop(runtime);
        let mut reopened = CoreRuntime::open(
            root.join("state.json"),
            termloop_terminal::TerminalService::default(),
            1,
        )
        .unwrap();
        assert_eq!(manual_moves(&reopened, &project_id), moves);

        // Deleting the Task takes its record with it.
        reopened
            .store
            .delete_task(&reopened.write_authority, "task-1")
            .unwrap();
        assert!(reopened.store.playbook_manual_moves().is_empty());
        assert_eq!(
            manual_moves(&reopened, &project_id),
            serde_json::Value::Null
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
