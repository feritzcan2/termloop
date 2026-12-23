use super::*;
use crate::companion_integrations::playbook_runtime::tests::pipeline_runtime_with_steward;

fn draft(project: &str, name: &str, revision: u64) -> Value {
    json!({
        "projectId": project,
        "name": name,
        "kind": "agent",
        "question": "The docs describe the change.",
        "expectedRevision": revision,
    })
}

fn refused(result: Result<Value, CoreError>) -> String {
    match result {
        Err(CoreError::InvalidParams(message)) => message,
        other => panic!("expected a refusal: {other:?}"),
    }
}

#[test]
fn built_in_checks_are_offered_and_cannot_change() {
    let (mut runtime, root, project) = pipeline_runtime_with_steward(false);
    let list = runtime
        .handle("playbookCheck.list", json!({"projectId": project}))
        .unwrap();
    assert_eq!(list["revision"], 0);
    let checks = list["checks"].as_array().unwrap();
    assert!(
        built_in_checks()
            .iter()
            .all(termloop_domain::PlaybookCheck::is_valid)
    );
    assert_eq!(
        checks
            .iter()
            .map(|check| (check["name"].as_str().unwrap(), check["builtIn"] == true))
            .collect::<Vec<_>>(),
        [
            ("PR review", true),
            ("Tests cover the change?", true),
            ("PR is merged", true),
            ("CI is green", true)
        ]
    );
    assert_eq!(checks[0]["question"], PR_REVIEW_CRITERIA);
    assert_eq!(checks[2]["deterministicCheck"]["kind"], "pullRequestMerged");

    let mut edited = draft(&project, "Mine", 0);
    edited["id"] = json!("pr-review");
    assert!(refused(runtime.handle("playbookCheck.save", edited)).contains("built-in"));
    let delete = json!({"projectId": project, "id": "ci-green", "expectedRevision": 0});
    assert!(refused(runtime.handle("playbookCheck.delete", delete)).contains("built-in"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_projects_checks_are_saved_replaced_and_deleted_at_the_expected_revision() {
    let (mut runtime, root, project) = pipeline_runtime_with_steward(false);
    let saved = runtime
        .handle("playbookCheck.save", draft(&project, " Docs  updated ", 0))
        .unwrap();
    assert_eq!(saved["revision"], 1);
    assert_eq!(saved["check"]["builtIn"], false);
    let id = saved["check"]["id"].as_str().unwrap().to_owned();

    // Someone else's change is never overwritten.
    assert!(matches!(
        runtime.handle("playbookCheck.save", draft(&project, "Other", 0)),
        Err(CoreError::RevisionConflict)
    ));
    let mut replaced = json!({
        "projectId": project,
        "id": id,
        "name": "Released",
        "kind": "deterministic",
        "deterministicCheck": {"kind": "changeReachedBranch", "baseBranch": "release"},
        "expectedRevision": 1,
    });
    let result = runtime
        .handle("playbookCheck.save", replaced.clone())
        .unwrap();
    assert_eq!(result["revision"], 2);
    assert!(result["check"].get("question").is_none());
    // The same content again changes nothing.
    replaced["expectedRevision"] = json!(2);
    let again = runtime.handle("playbookCheck.save", replaced).unwrap();
    assert_eq!(again["revision"], 2);

    let listed = runtime
        .handle("playbookCheck.list", json!({"projectId": project}))
        .unwrap();
    assert_eq!(listed["checks"].as_array().unwrap().len(), 5);

    let delete =
        |revision: u64| json!({"projectId": project, "id": id, "expectedRevision": revision});
    assert!(matches!(
        runtime.handle("playbookCheck.delete", delete(1)),
        Err(CoreError::RevisionConflict)
    ));
    assert_eq!(
        runtime.handle("playbookCheck.delete", delete(2)).unwrap()["revision"],
        3
    );
    assert!(matches!(
        runtime.handle("playbookCheck.delete", delete(3)),
        Err(CoreError::NotFound)
    ));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_check_that_is_unclear_too_many_or_elsewhere_is_refused() {
    let (mut runtime, root, project) = pipeline_runtime_with_steward(false);
    for (field, value) in [
        ("name", json!(" ")),
        ("name", json!("x".repeat(81))),
        ("name", json!("pr REVIEW")),
        ("question", json!(" ")),
        (
            "question",
            json!("x".repeat(PLAYBOOK_CHECK_QUESTION_MAX_BYTES + 1)),
        ),
        ("question", json!("a\u{7}")),
        ("question", Value::Null),
        ("kind", json!("deterministic")),
        ("deterministicCheck", json!({"kind": "pullRequestMerged"})),
        ("unknown", json!(1)),
    ] {
        let mut params = draft(&project, "Docs", 0);
        params[field] = value;
        refused(runtime.handle("playbookCheck.save", params));
    }
    assert!(matches!(
        runtime.handle("playbookCheck.save", draft("elsewhere", "Docs", 0)),
        Err(CoreError::NotFound)
    ));
    for index in 0..PLAYBOOK_CHECKS_MAX {
        runtime
            .handle(
                "playbookCheck.save",
                draft(&project, &format!("Check {index}"), index as u64),
            )
            .unwrap();
    }
    let over = draft(&project, "One more", PLAYBOOK_CHECKS_MAX as u64);
    assert!(refused(runtime.handle("playbookCheck.save", over)).contains("at most 50"));
    std::fs::remove_dir_all(root).unwrap();
}

/// A step names the Check it copied and keeps its copy without it: the name
/// alone never restarts the step's evaluation.
#[test]
fn a_step_keeps_its_question_and_its_check_id() {
    let (mut runtime, root, project) = pipeline_runtime_with_steward(false);
    let step = |check_id: Option<&str>| {
        let mut step = json!({
            "id": "docs",
            "title": "Docs updated",
            "gate": "automatic",
            "completeWhen": "The docs describe the change.",
            "whileWaiting": {"mode": "off", "instructions": ""},
            "retryDelaySeconds": 600,
            "approver": null,
            "deterministicCheck": null,
        });
        if let Some(id) = check_id {
            step["checkId"] = json!(id);
        }
        step
    };
    let mut apply = |check_id: Option<&str>| {
        let playbook = runtime
            .handle("playbook.get", json!({"projectId": project}))
            .unwrap();
        let document = json!({
            "projectId": project,
            "activePipelineName": "Pipeline",
            "savedPipelines": [],
            "milestones": [step(check_id)],
            "expectedPlaybookRevision": playbook["playbook"]["revision"],
            "expectedRevision": runtime.state_revision(),
        });
        let ids = (0..4).map(|_| uuid::Uuid::new_v4().to_string()).collect();
        runtime
            .update_playbook(document, ids, 1)
            .map(|result| result["playbook"]["milestones"][0].clone())
    };
    let plain = apply(None).unwrap();
    assert!(plain.get("checkId").is_none());
    let named = apply(Some("check-gone")).unwrap();
    assert_eq!(named["checkId"], "check-gone");
    assert_eq!(named["completeWhen"], plain["completeWhen"]);
    assert_eq!(named["routineId"], plain["routineId"]);
    std::fs::remove_dir_all(root).unwrap();
}
