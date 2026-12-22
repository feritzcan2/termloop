use super::*;

const OID: &str = "0123456789abcdef0123456789abcdef01234567";

fn repository() -> GitHubRepository {
    GitHubRepository {
        owner: "acme".into(),
        name: "widgets".into(),
    }
}

fn response(nodes: Value, page_info: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"data": {
        "repository": {"object": {"__typename": "Commit", "statusCheckRollup": {
            "contexts": {"pageInfo": page_info, "nodes": nodes}
        }}}
    }}))
    .unwrap()
}

fn last_page(nodes: Value) -> Vec<u8> {
    response(nodes, json!({"hasNextPage": false, "endCursor": null}))
}

fn run(status: &str, conclusion: Option<&str>, app: &str) -> Value {
    json!({
        "__typename": "CheckRun", "databaseId": 42, "name": "build",
        "status": status, "conclusion": conclusion,
        "detailsUrl": "https://github.com/acme/widgets/actions/runs/1/job/42",
        "checkSuite": {
            "app": {"slug": app},
            "workflowRun": (app == "github-actions").then(|| json!({"workflow": {"name": "CI"}})),
        }
    })
}

fn status(context: &str, state: &str) -> Value {
    json!({
        "__typename": "StatusContext", "context": context, "state": state,
        "targetUrl": "https://ci.example.com/1"
    })
}

#[test]
fn check_runs_and_statuses_are_one_list_without_termloop_verdicts() {
    let page = parse_checks_page(&last_page(json!([
        run("COMPLETED", Some("FAILURE"), "github-actions"),
        run("COMPLETED", Some("FAILURE"), "azure-pipelines"),
        status("ci/jenkins", "SUCCESS"),
        status("termloop/review", "FAILURE"),
        status("termloop/merged", "SUCCESS"),
    ])))
    .unwrap();
    assert!(page.complete);
    assert_eq!(
        page.checks,
        vec![
            CommitCheck {
                name: "CI / build".into(),
                state: CommitCheckState::Failed,
                details_url: Some("https://github.com/acme/widgets/actions/runs/1/job/42".into()),
                actions_job_id: Some(42),
            },
            // Another CI system's log is not GitHub's to give.
            CommitCheck {
                name: "build".into(),
                state: CommitCheckState::Failed,
                details_url: Some("https://github.com/acme/widgets/actions/runs/1/job/42".into()),
                actions_job_id: None,
            },
            CommitCheck {
                name: "ci/jenkins".into(),
                state: CommitCheckState::Passed,
                details_url: Some("https://ci.example.com/1".into()),
                actions_job_id: None,
            },
        ]
    );
}

#[test]
fn every_state_is_typed_and_an_unknown_one_is_never_passed() {
    use CommitCheckState as State;
    for (status, conclusion, expected) in [
        ("COMPLETED", Some("SUCCESS"), State::Passed),
        ("COMPLETED", Some("FAILURE"), State::Failed),
        ("COMPLETED", Some("STARTUP_FAILURE"), State::Failed),
        ("COMPLETED", Some("TIMED_OUT"), State::TimedOut),
        ("COMPLETED", Some("CANCELLED"), State::Cancelled),
        ("COMPLETED", Some("ACTION_REQUIRED"), State::ActionRequired),
        ("COMPLETED", Some("SKIPPED"), State::Skipped),
        ("COMPLETED", Some("NEUTRAL"), State::Neutral),
        ("COMPLETED", Some("STALE"), State::Stale),
        ("COMPLETED", Some("BRAND_NEW"), State::Unknown),
        ("COMPLETED", None, State::Unknown),
        ("IN_PROGRESS", None, State::Running),
        ("QUEUED", None, State::Queued),
        ("WAITING", None, State::Queued),
        ("BRAND_NEW", None, State::Unknown),
    ] {
        assert_eq!(
            check_run(&run(status, conclusion, "github-actions"))
                .unwrap()
                .state,
            expected,
            "{status} {conclusion:?}"
        );
    }
    for (state, expected) in [
        ("SUCCESS", State::Passed),
        ("FAILURE", State::Failed),
        ("ERROR", State::Failed),
        ("PENDING", State::Pending),
        ("EXPECTED", State::Pending),
        ("BRAND_NEW", State::Unknown),
    ] {
        assert_eq!(
            status_context(&status("ci", state)).unwrap().state,
            expected
        );
    }
}

#[test]
fn no_checks_is_never_confused_with_an_unreadable_answer() {
    let commit = |object: Value| {
        serde_json::to_vec(&json!({"data": {"repository": {"object": object}}})).unwrap()
    };
    let none = parse_checks_page(&commit(
        json!({"__typename": "Commit", "statusCheckRollup": null}),
    ))
    .unwrap();
    assert!(none.checks.is_empty() && none.complete);
    // Only TermLoop's own statuses: no CI has reported.
    let own = parse_checks_page(&last_page(json!([status("termloop/review", "PENDING")]))).unwrap();
    assert!(own.checks.is_empty() && own.complete);

    // An unknown commit, a missing field, or an error is a failure.
    for bytes in [
        commit(Value::Null),
        commit(json!({"__typename": "Tree"})),
        commit(json!({"__typename": "Commit"})),
        serde_json::to_vec(&json!({
            "data": {"repository": {"object": {
                "__typename": "Commit", "statusCheckRollup": null
            }}},
            "errors": [{"type": "FORBIDDEN", "path": ["repository", "object", "statusCheckRollup"]}]
        }))
        .unwrap(),
        b"<html>".to_vec(),
    ] {
        let failure = parse_checks_page(&bytes).err().expect("not an empty list");
        // Nor does it pause every other GitHub read.
        assert!(!matches!(
            failure,
            ProviderFailure::Unauthorized | ProviderFailure::RateLimited
        ));
    }
    // A check that cannot be read makes the list incomplete.
    let hidden = parse_checks_page(&last_page(json!([null, status("ci", "SUCCESS")]))).unwrap();
    assert_eq!(hidden.checks.len(), 1);
    assert!(!hidden.complete);
}

#[test]
fn pages_are_followed_up_to_a_bound() {
    let page = |next: Option<&str>| {
        parse_checks_page(&response(
            json!([status("ci", "SUCCESS")]),
            json!({"hasNextPage": next.is_some(), "endCursor": next}),
        ))
    };
    let mut cursors = Vec::new();
    let two = collect_pages(|cursor| {
        cursors.push(cursor.map(str::to_owned));
        page(cursor.is_none().then_some("next"))
    })
    .unwrap();
    assert_eq!(cursors, [None, Some("next".to_owned())]);
    assert_eq!(two.checks.len(), 2);
    assert!(two.complete);

    let endless = collect_pages(|_| page(Some("next"))).unwrap();
    assert_eq!(endless.checks.len(), MAX_CHECK_PAGES);
    assert!(!endless.complete);

    let broken = collect_pages(|cursor| match cursor {
        None => page(Some("next")),
        Some(_) => Err(ProviderFailure::Timeout),
    })
    .unwrap();
    assert_eq!(broken.checks.len(), 1);
    assert!(!broken.complete);
    assert_eq!(
        collect_pages(|_| Err(ProviderFailure::Offline)).err(),
        Some(ProviderFailure::Offline)
    );
}

#[test]
fn requests_only_read_and_name_only_validated_values() {
    let body: Value =
        serde_json::from_slice(&checks_body(&repository(), OID, None).unwrap()).unwrap();
    let query = body["query"].as_str().unwrap();
    assert!(query.starts_with("query "));
    assert!(!query.contains(OID) && !query.contains("acme"));
    assert_eq!(query.matches('{').count(), query.matches('}').count());
    assert_eq!(body["variables"]["oid"], OID);
    assert_eq!(
        job_log_endpoint(&repository(), 42).unwrap(),
        "repos/acme/widgets/actions/jobs/42/logs"
    );
    assert!(job_log_endpoint(&repository(), 0).is_err());
    for oid in ["", "HEAD", "0123456", &OID.to_uppercase()] {
        assert!(checks_body(&repository(), oid, None).is_err(), "{oid:?}");
    }
    let evil = GitHubRepository {
        owner: "acme/evil".into(),
        name: "widgets".into(),
    };
    assert!(checks_body(&evil, OID, None).is_err());
    assert!(job_log_endpoint(&evil, 42).is_err());
}

#[test]
fn a_log_excerpt_ends_at_the_failure_and_keeps_its_tail() {
    let stamp = "2026-01-02T03:04:05.1234567Z ";
    let log = format!(
        "\u{feff}{stamp}setup\n{stamp}\u{1b}[31mFAIL\u{1b}[0m login.test.ts\r\n{stamp}\u{1b}]8;;https://x.example\u{7}link\u{1b}]8;;\u{1b}\\ end\n{stamp}##[error]Process completed with exit code 1.\n{stamp}Post job cleanup.\n{stamp}git config --unset\n"
    );
    assert_eq!(
        job_log_tail(&log, 4096),
        "setup\nFAIL login.test.ts\nlink end\n##[error]Process completed with exit code 1."
    );
    assert_eq!(
        job_log_tail(&log, 60),
        "link end\n##[error]Process completed with exit code 1."
    );
    // Without a marked error, the plain end of the log.
    assert_eq!(job_log_tail("one\ntwo\nthree\n", 9), "two\nthree");
    // One huge line keeps its end, on a character boundary.
    let huge = job_log_tail(&"ş".repeat(5_000), 101);
    assert_eq!(huge, "ş".repeat(50));
    assert_eq!(job_log_tail("", 100), "");
    // An unterminated escape sequence cannot loop or leak.
    assert_eq!(job_log_tail("a\u{1b}[31", 100), "a");
}
