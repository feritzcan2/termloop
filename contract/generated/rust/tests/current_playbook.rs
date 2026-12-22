use serde_json::json;
use termloop_contract::current::{
    COMPANION_METHODS, MCP_STEWARD_TOOLS, METHODS, READ_ONLY_METHODS, validate_mcp_tool_params,
    validate_mcp_tool_result, validate_method_params, validate_method_result,
};

fn milestone() -> serde_json::Value {
    json!({
        "id": "pr-approved",
        "title": "PR approved",
        "gate": "human",
        "routineId": "routine-pr",
        "retryDelaySeconds": 600,
        "completeWhen": "PR review projection shows an approval by the named approver.",
        "whileWaiting": {
            "mode": "ask",
            "instructions": "Propose asking the reviewer and ask the user whether to send it."
        },
        "approver": "ferit",
        "deterministicCheck": null,
        "agentReport": "signal"
    })
}

fn milestone_draft() -> serde_json::Value {
    json!({
        "id": "pr-approved",
        "title": "PR approved",
        "gate": "human",
        "completeWhen": "PR review projection shows an approval by the named approver.",
        "whileWaiting": {
            "mode": "ask",
            "instructions": "If approval is still missing, propose asking the reviewer and ask the user whether to send it."
        },
        "retryDelaySeconds": 600,
        "approver": "ferit",
        "deterministicCheck": null
    })
}

#[test]
fn playbook_surface_is_strict_and_scoped() {
    assert!(METHODS.contains(&"playbook.get"));
    assert!(METHODS.contains(&"playbook.update"));
    assert!(METHODS.contains(&"playbook.taskPositionSet"));
    assert!(READ_ONLY_METHODS.contains(&"playbook.get"));
    assert!(!READ_ONLY_METHODS.contains(&"playbook.update"));
    assert!(!READ_ONLY_METHODS.contains(&"playbook.taskPositionSet"));
    assert!(!COMPANION_METHODS.contains(&"playbook.get"));
    assert!(!COMPANION_METHODS.contains(&"playbook.update"));
    assert!(!COMPANION_METHODS.contains(&"playbook.taskPositionSet"));

    assert!(validate_method_params(
        "playbook.get",
        &json!({"projectId": "project-1"})
    ));
    assert!(!validate_method_params("playbook.get", &json!({})));

    assert!(validate_method_params(
        "playbook.taskPositionSet",
        &json!({
            "projectId": "project-1",
            "taskId": "task-1",
            "passedMilestoneCount": 2,
            "expectedPlaybookRevision": 4,
            "expectedRevision": 9
        })
    ));
    assert!(!validate_method_params(
        "playbook.taskPositionSet",
        &json!({
            "projectId": "project-1",
            "taskId": "task-1",
            "passedMilestoneCount": 25,
            "expectedPlaybookRevision": 4,
            "expectedRevision": 9
        })
    ));
    assert!(validate_method_result(
        "playbook.taskPositionSet",
        &json!({
            "taskId": "task-1",
            "passedMilestoneCount": 2,
            "stateRevision": 10
        })
    ));

    assert!(validate_method_params(
        "playbook.update",
        &json!({
            "projectId": "project-1",
            "activePipelineName": "Ship to production",
            "savedPipelines": [],
            "milestones": [milestone_draft()],
            "expectedPlaybookRevision": 0,
            "expectedRevision": 4
        })
    ));

    let mut human_without_approver = milestone_draft();
    human_without_approver
        .as_object_mut()
        .unwrap()
        .remove("approver");
    assert!(!validate_method_params(
        "playbook.update",
        &json!({
            "projectId": "project-1",
            "activePipelineName": "Ship to production",
            "savedPipelines": [],
            "milestones": [human_without_approver],
            "expectedPlaybookRevision": 0,
            "expectedRevision": 4
        })
    ));

    let mut automatic = milestone_draft();
    automatic["gate"] = json!("automatic");
    automatic["approver"] = serde_json::Value::Null;
    automatic["deterministicCheck"] =
        json!({"kind": "pullRequestChecksPassing", "baseBranch": "develop"});
    let mut unknown_check = automatic.clone();
    unknown_check["deterministicCheck"] = json!({"kind": "jiraInReview", "baseBranch": null});
    assert!(!validate_method_params(
        "playbook.update",
        &json!({
            "projectId": "project-1",
            "activePipelineName": "Ship to production",
            "savedPipelines": [],
            "milestones": [unknown_check],
            "expectedPlaybookRevision": 0,
            "expectedRevision": 4
        })
    ));
    assert!(validate_method_params(
        "playbook.update",
        &json!({
            "projectId": "project-1",
            "activePipelineName": "Ship to production",
            "savedPipelines": [],
            "milestones": [automatic],
            "expectedPlaybookRevision": 0,
            "expectedRevision": 4
        })
    ));

    // Entry IDs are bounded slugs.
    let mut bad_id = milestone_draft();
    bad_id["id"] = json!("no spaces");
    assert!(!validate_method_params(
        "playbook.update",
        &json!({
            "projectId": "project-1",
            "activePipelineName": "Ship to production",
            "savedPipelines": [],
            "milestones": [bad_id],
            "expectedPlaybookRevision": 1,
            "expectedRevision": 4
        })
    ));
    // The retired rules surface is gone from the wire: a document still
    // carrying one is refused, not quietly accepted and dropped.
    assert!(!validate_method_params(
        "playbook.update",
        &json!({
            "projectId": "project-1",
            "activePipelineName": "Ship to production",
            "savedPipelines": [],
            "milestones": [],
            "rules": [{"id": "deploy-watch"}],
            "expectedPlaybookRevision": 1,
            "expectedRevision": 4
        })
    ));

    let playbook = json!({
        "projectId": "project-1",
        "revision": 2,
        "activePipelineName": "Ship to production",
        "savedPipelines": [],
        "milestones": [milestone()],
        "updatedAtEpochMs": 5
    });
    assert!(validate_method_result(
        "playbook.get",
        &json!({"playbook": playbook, "stateRevision": 9})
    ));
    assert!(validate_method_result(
        "playbook.get",
        &json!({"playbook": null, "stateRevision": 9})
    ));
    assert!(validate_method_result(
        "playbook.update",
        &json!({"playbook": playbook, "stateRevision": 9})
    ));
    assert!(!validate_method_result(
        "playbook.update",
        &json!({"playbook": null, "stateRevision": 9})
    ));
}

#[test]
fn playbook_and_brief_tools_are_steward_only_and_strict() {
    assert!(MCP_STEWARD_TOOLS.contains(&"playbook_read"));
    assert!(MCP_STEWARD_TOOLS.contains(&"task_set_steward_brief"));

    assert!(validate_mcp_tool_params("playbook_read", &json!({})));
    assert!(!validate_mcp_tool_params(
        "playbook_read",
        &json!({"projectId": "project-1"})
    ));

    assert!(validate_mcp_tool_params(
        "task_set_steward_brief",
        &json!({
            "taskId": "task-1",
            "briefMarkdown": "## Observed\n- tests green (a3f19c2)",
            "expectedBriefRevision": 1
        })
    ));
    assert!(!validate_mcp_tool_params(
        "task_set_steward_brief",
        &json!({"taskId": "task-1", "briefMarkdown": "x"})
    ));
    assert!(!validate_mcp_tool_params(
        "task_set_steward_brief",
        &json!({
            "taskId": "task-1",
            "briefMarkdown": "x".repeat(8001),
            "expectedBriefRevision": 1
        })
    ));
    assert!(validate_mcp_tool_result(
        "task_set_steward_brief",
        &json!({"taskId": "task-1", "status": "updated", "briefRevision": 2})
    ));
    assert!(!validate_mcp_tool_result(
        "task_set_steward_brief",
        &json!({"taskId": "task-1", "status": "updated"})
    ));
}

#[test]
fn task_dto_carries_optional_steward_brief_fields() {
    let task = json!({
        "id": "task-1",
        "project_id": "project-1",
        "title": "Task",
        "brief": null,
        "jira_url": null,
        "status": "open",
        "archived_at_epoch_ms": null,
        "branch": null,
        "worktree": null,
        "rank": 0,
        "created_at_epoch_ms": 1,
        "updated_at_epoch_ms": 1,
        "steward_brief_markdown": "## Observed\n- CI green",
        "steward_brief_revision": 3
    });
    assert!(validate_method_result("task.create", &task));
    let mut zero_revision = task.clone();
    zero_revision["steward_brief_revision"] = json!(0);
    assert!(!validate_method_result("task.create", &zero_revision));
}

#[test]
fn playbook_step_carries_its_completion_policy_and_retry_delay() {
    // Mutation input describes completion intent; internal Routine identity is
    // materialized by Core and appears only in the read projection.
    let mut without_check = milestone_draft();
    without_check
        .as_object_mut()
        .unwrap()
        .remove("completeWhen");
    assert!(!validate_method_params(
        "playbook.update",
        &json!({
            "projectId": "project-1",
            "activePipelineName": "Ship to production",
            "savedPipelines": [],
            "milestones": [without_check],
            "expectedPlaybookRevision": 0,
            "expectedRevision": 4
        })
    ));

    // The retry delay is bounded like every other cadence on the wire.
    for delay in [30, 90_000] {
        let mut out_of_range = milestone_draft();
        out_of_range["retryDelaySeconds"] = json!(delay);
        assert!(!validate_method_params(
            "playbook.update",
            &json!({
                "projectId": "project-1",
                "activePipelineName": "Ship to production",
                "savedPipelines": [],
                "milestones": [out_of_range],
                "expectedPlaybookRevision": 0,
                "expectedRevision": 4
            })
        ));
    }

    // A step carries one typed check; it has no second sensor vocabulary.
    let mut step_with_sensor = milestone_draft();
    step_with_sensor["sensorKind"] = json!("pullRequest");
    assert!(!validate_method_params(
        "playbook.update",
        &json!({
            "projectId": "project-1",
            "activePipelineName": "Ship to production",
            "savedPipelines": [],
            "milestones": [step_with_sensor],
            "expectedPlaybookRevision": 0,
            "expectedRevision": 4
        })
    ));
}

#[test]
fn routine_trigger_mode_is_a_closed_wire_choice() {
    for mode in ["schedule", "onDemand"] {
        assert!(validate_method_params(
            "routine.configurationCreate",
            &json!({
                "projectId": "project-1",
                "triggerMode": mode,
                "name": "PR checker",
                "scheduleIntervalSeconds": 900,
                "whileWaiting": {"mode":"off","instructions":""},
                "expectedRevision": 7
            })
        ));
    }
    assert!(!validate_method_params(
        "routine.configurationCreate",
        &json!({
            "projectId": "project-1",
            "triggerMode": "whenever",
            "name": "PR checker",
            "scheduleIntervalSeconds": 900,
            "whileWaiting": {"mode":"off","instructions":""},
            "expectedRevision": 7
        })
    ));
}

#[test]
fn a_playbook_keeps_the_pipelines_it_is_not_walking() {
    let kept = json!({
        "name": "Code review",
        "milestones": [milestone_draft()]
    });
    assert!(validate_method_params(
        "playbook.update",
        &json!({
            "projectId": "project-1",
            "activePipelineName": "Ship to production",
            "milestones": [milestone_draft()],
            "savedPipelines": [kept],
            "expectedPlaybookRevision": 1,
            "expectedRevision": 4
        })
    ));

    // The active pipeline always has a name, and a kept one always has both a
    // name and its own questions: switching needs to know what it is switching
    // to, so neither half is optional on the wire.
    assert!(!validate_method_params(
        "playbook.update",
        &json!({
            "projectId": "project-1",
            "milestones": [],
            "savedPipelines": [],
            "expectedPlaybookRevision": 0,
            "expectedRevision": 4
        })
    ));
    assert!(!validate_method_params(
        "playbook.update",
        &json!({
            "projectId": "project-1",
            "activePipelineName": "",
            "milestones": [],
            "savedPipelines": [],
            "expectedPlaybookRevision": 0,
            "expectedRevision": 4
        })
    ));
    assert!(!validate_method_params(
        "playbook.update",
        &json!({
            "projectId": "project-1",
            "activePipelineName": "Ship to production",
            "milestones": [],
            "savedPipelines": [{"name": "Code review"}],
            "expectedPlaybookRevision": 0,
            "expectedRevision": 4
        })
    ));

    // A read reports the same shape, so the board can list what to switch to.
    assert!(validate_method_result(
        "playbook.get",
        &json!({
            "playbook": {
                "projectId": "project-1",
                "revision": 2,
                "activePipelineName": "Ship to production",
                "milestones": [milestone()],
                "savedPipelines": [{"name": "Code review", "milestones": [milestone()]}],
                "updatedAtEpochMs": 5
            },
            "stateRevision": 9
        })
    ));
}

#[test]
fn the_board_reads_where_every_task_is_standing() {
    assert!(METHODS.contains(&"playbook.runtime"));
    // Reading where Tasks stand changes nothing, so it belongs to the
    // read-only scope beside `playbook.get`.
    assert!(READ_ONLY_METHODS.contains(&"playbook.runtime"));
    assert!(!COMPANION_METHODS.contains(&"playbook.runtime"));

    assert!(validate_method_params(
        "playbook.runtime",
        &json!({"projectId": "project-1"})
    ));
    assert!(!validate_method_params("playbook.runtime", &json!({})));

    let step = json!({
        "milestoneId": "pr-approved",
        "routineId": "routine-pr",
        "waitingTaskIds": ["task-2"],
        "agentReports": [{
            "taskId": "task-2",
            "sessionId": "session-2",
            "status": "reached",
            "evidence": "Opened PR #13 for review.",
            "reportedAtEpochMs": 30
        }],
        "progress": [{
            "taskId": "task-1",
            "verdict": "passed",
            "evidence": "PR #12 is approved by ferit.",
            "decidedAtEpochMs": 20,
            "nextAttemptAtEpochMs": null,
            "evaluator": "deterministic",
            "deterministicFallback": null
        }, {
            "taskId": "task-2",
            "verdict": "waiting",
            "evidence": "No branch has been pushed yet.",
            "decidedAtEpochMs": 20,
            "nextAttemptAtEpochMs": 620,
            "evaluator": "routine",
            "deterministicFallback": "checksUnsupported"
        }],
        "nextAttemptAtEpochMs": 620
    });
    assert!(validate_method_result(
        "playbook.runtime",
        &json!({
            "activePipelineName": "Ship to production",
            "evaluation": null,
            "processingTaskId": "task-2",
            "processingTaskIds": ["task-2", "task-1"],
            "evaluations": [],
            "steps": [step],
            "doneTaskIds": [],
            "stateRevision": 9
        })
    ));
    assert!(validate_method_result(
        "playbook.runtime",
        &json!({
            "activePipelineName": "Ship to production",
            "evaluation": null,
            "processingTaskId": null,
            "processingTaskIds": [],
            "evaluations": [],
            "steps": [],
            "doneTaskIds": [],
            "stateRevision": 9
        })
    ));
    assert!(!validate_method_result(
        "playbook.runtime",
        &json!({
            "activePipelineName": "Ship to production",
            "evaluation": null,
            "processingTaskId": null,
            "processingTaskIds": ["task-1", "task-1"],
            "evaluations": [],
            "steps": [],
            "doneTaskIds": [],
            "stateRevision": 9
        })
    ));
    assert!(!validate_method_result(
        "playbook.runtime",
        &json!({
            "activePipelineName": "Ship to production",
            "evaluation": null,
            "steps": [],
            "doneTaskIds": [],
            "stateRevision": 9
        })
    ));

    // A verdict is a closed two-value answer, never free text.
    let mut invented = step.clone();
    invented["progress"][0]["verdict"] = json!("probably");
    assert!(!validate_method_result(
        "playbook.runtime",
        &json!({
            "activePipelineName": "Ship to production",
            "evaluation": null,
            "processingTaskId": null,
            "processingTaskIds": [],
            "evaluations": [],
            "steps": [invented],
            "doneTaskIds": [],
            "stateRevision": 9
        })
    ));
}

#[test]
fn a_step_check_uses_the_single_steward_assignment_outcome() {
    assert!(MCP_STEWARD_TOOLS.contains(&"steward_complete_assignment"));
    // MCP-only tools never enter the control method enum.
    assert!(!METHODS.contains(&"steward_complete_assignment"));

    for status in ["satisfied", "pending", "blocked"] {
        assert!(validate_mcp_tool_params(
            "steward_complete_assignment",
            &json!({
                "checkId": "check-1",
                "status": status,
                "evidence": "Current provider evidence was inspected.",
                "sourceReferences": [],
                "findings": [],
                "relatedTaskIds": []
            })
        ));
    }

    // Task identity is claim-derived, so the completion call accepts no Task
    // selector and cannot recreate the retired stage-wide verdict batch.
    let mut with_task = json!({
        "checkId": "check-1", "status": "satisfied", "evidence": "Seen.",
        "sourceReferences": [], "findings": [], "relatedTaskIds": []
    });
    with_task["taskId"] = json!("task-1");
    assert!(!validate_mcp_tool_params(
        "steward_complete_assignment",
        &with_task
    ));

    for incomplete in [
        json!({"checkId":"check-1", "status":"satisfied", "sourceReferences":[], "findings":[], "relatedTaskIds":[]}),
        json!({"checkId":"check-1", "status":"satisfied", "evidence":"", "sourceReferences":[], "findings":[], "relatedTaskIds":[]}),
        json!({"checkId":"check-1", "evidence":"Seen.", "sourceReferences":[], "findings":[], "relatedTaskIds":[]}),
    ] {
        assert!(!validate_mcp_tool_params(
            "steward_complete_assignment",
            &incomplete
        ));
    }

    for status in ["completed", "completedContextPreserved"] {
        for review_required in [false, true] {
            assert!(validate_mcp_tool_result(
                "steward_complete_assignment",
                &json!({"status": status, "stewardReviewRequired": review_required})
            ));
        }
    }
    for invalid in [
        json!({"status": "completed"}),
        json!({"status": "satisfied", "stewardReviewRequired": false}),
        json!({"status": "completed", "stewardReviewRequired": "true"}),
        json!({"status": "completed", "stewardReviewRequired": true, "taskId": "other-task"}),
    ] {
        assert!(!validate_mcp_tool_result(
            "steward_complete_assignment",
            &invalid
        ));
    }
}

#[test]
fn a_task_agent_reports_its_step_through_two_interactive_tools() {
    use termloop_contract::current::MCP_INTERACTIVE_TOOLS;
    assert!(MCP_INTERACTIVE_TOOLS.contains(&"playbook_step_read"));
    assert!(MCP_INTERACTIVE_TOOLS.contains(&"playbook_step_report"));
    assert!(!MCP_STEWARD_TOOLS.contains(&"playbook_step_report"));
    assert!(!METHODS.contains(&"playbook_step_report"));

    assert!(validate_mcp_tool_params("playbook_step_read", &json!({})));
    let report = json!({
        "milestoneId": "pr-open",
        "playbookRevision": 3,
        "status": "reached",
        "evidence": "Opened PR #12 against develop."
    });
    assert!(validate_mcp_tool_params("playbook_step_report", &report));
    let mut extra = report.clone();
    extra["taskId"] = json!("task-1");
    assert!(!validate_mcp_tool_params("playbook_step_report", &extra));
    assert!(validate_mcp_tool_result(
        "playbook_step_report",
        &json!({"outcome": "verificationRequested", "milestoneId": "pr-open", "stateRevision": 9})
    ));

    // Older drafts without a policy remain valid; a stored step always has one.
    let mut draft = milestone_draft();
    draft["agentReport"] = json!("trusted");
    assert!(validate_method_params(
        "playbook.update",
        &json!({
            "projectId": "project-1",
            "activePipelineName": "Ship to production",
            "savedPipelines": [],
            "milestones": [draft],
            "expectedPlaybookRevision": 0,
            "expectedRevision": 4
        })
    ));
    let mut stored = milestone();
    stored.as_object_mut().unwrap().remove("agentReport");
    assert!(!validate_method_result(
        "playbook.get",
        &json!({"playbook": {
            "projectId": "project-1",
            "revision": 2,
            "activePipelineName": "Ship to production",
            "savedPipelines": [],
            "milestones": [stored],
            "updatedAtEpochMs": 5
        }, "stateRevision": 9})
    ));
}

#[test]
fn a_step_takes_two_optional_exits_and_the_playbook_an_entry_limit() {
    let params = |on_yes: serde_json::Value, on_no: serde_json::Value, limit: serde_json::Value| {
        let mut draft = milestone_draft();
        draft["onYes"] = on_yes;
        draft["onNo"] = on_no;
        json!({
            "projectId": "project-1",
            "activePipelineName": "Ship to production",
            "savedPipelines": [],
            "milestones": [draft],
            "maxStepEntries": limit,
            "expectedPlaybookRevision": 0,
            "expectedRevision": 4
        })
    };
    let go_to = json!({"kind": "goTo", "milestoneId": "fix"});
    for (on_yes, on_no, limit, valid) in [
        (
            json!({"kind": "next"}),
            json!({"kind": "stay"}),
            json!(1),
            true,
        ),
        (
            json!({"kind": "done"}),
            json!({"kind": "stop"}),
            json!(10),
            true,
        ),
        (go_to.clone(), go_to.clone(), json!(null), true),
        (
            json!({"kind": "stop"}),
            json!({"kind": "stay"}),
            json!(3),
            false,
        ),
        (
            json!({"kind": "next"}),
            json!({"kind": "done"}),
            json!(3),
            false,
        ),
        (go_to.clone(), json!("fix"), json!(3), false),
        (go_to.clone(), go_to.clone(), json!(0), false),
        (go_to.clone(), go_to.clone(), json!(11), false),
    ] {
        assert_eq!(
            validate_method_params("playbook.update", &params(on_yes, on_no, limit)),
            valid
        );
    }
}

#[test]
fn checks_are_strict_and_a_step_may_name_one() {
    let save = |extra: serde_json::Value| {
        let mut params = json!({
            "projectId": "project-1", "name": "Docs updated", "kind": "agent", "expectedRevision": 0
        });
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        validate_method_params("playbookCheck.save", &params)
    };
    assert!(save(json!({"question": "The docs describe it."})));
    assert!(save(
        json!({"id": "check-1", "kind": "deterministic", "deterministicCheck": {"kind": "pullRequestMerged", "baseBranch": null}})
    ));
    assert!(!save(json!({"question": "x", "builtIn": true})));
    assert!(!save(json!({"question": "x".repeat(9217)})));
    assert!(!save(json!({"id": "Not An Id", "question": "x"})));

    // As the daemon answers them.
    assert!(validate_method_result(
        "playbookCheck.list",
        &json!({"revision": 1, "checks": [
            {"id": "pr-review", "name": "PR review", "kind": "agent", "question": "x", "builtIn": true},
            {"id": "pr-merged", "name": "PR is merged", "kind": "deterministic",
             "deterministicCheck": {"kind": "pullRequestMerged", "baseBranch": null}, "builtIn": true}
        ]})
    ));
    assert!(validate_method_params(
        "playbookCheck.delete",
        &json!({"projectId": "project-1", "id": "check-1", "expectedRevision": 1})
    ));
    assert!(validate_method_result(
        "playbookCheck.delete",
        &json!({"revision": 2})
    ));

    let mut step = milestone_draft();
    step["checkId"] = json!("check-1");
    let update = |step: serde_json::Value| {
        validate_method_params(
            "playbook.update",
            &json!({
                "projectId": "project-1", "activePipelineName": "Ship", "savedPipelines": [],
                "milestones": [step], "expectedPlaybookRevision": 0, "expectedRevision": 4
            }),
        )
    };
    assert!(update(step.clone()));
    step["checkId"] = json!("not an id");
    assert!(!update(step));
}
