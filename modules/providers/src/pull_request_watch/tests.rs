use super::*;

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

fn repository() -> GitHubRepository {
    GitHubRepository {
        owner: "acme".into(),
        name: "widgets".into(),
    }
}

fn by(login: &str, kind: &str, association: &str) -> Value {
    json!({
        "id": format!("id-{login}"),
        "author": {"__typename": kind, "login": login},
        "authorAssociation": association,
        "submittedAt": "2026-01-02T03:04:05Z",
        "createdAt": "2026-01-02T03:04:05Z",
        "replyTo": null,
    })
}

fn with(mut value: Value, key: &str, field: Value) -> Value {
    value[key] = field;
    value
}

fn pull_request() -> Value {
    json!({
        "state": "OPEN", "headRefOid": HEAD, "mergeable": "MERGEABLE",
        "author": {"login": "writer"},
        "latestOpinionatedReviews": {"nodes": []},
        "reviewThreads": {"nodes": []},
        "commits": {"nodes": [{"commit": {"oid": HEAD, "statusCheckRollup": null}}]},
    })
}

fn parse(node: Value) -> WatchedPullRequest {
    let bytes = serde_json::to_vec(&json!({"data": {
        "repository": {"n0": node}, "rateLimit": {"remaining": 100, "resetAt": null}
    }}))
    .unwrap();
    parse_watched(&[7], &bytes, 1).unwrap().remove(0)
}

fn with_checks(nodes: Value) -> Value {
    let mut node = pull_request();
    node["commits"]["nodes"][0]["commit"]["statusCheckRollup"] =
        json!({"contexts": {"nodes": nodes}});
    node
}

fn run(name: &str, status: &str, conclusion: Option<&str>) -> Value {
    json!({
        "__typename": "CheckRun", "name": name, "status": status, "conclusion": conclusion,
        "completedAt": "2026-01-02T03:04:05Z", "checkSuite": {"workflowRun": null},
    })
}

fn status(context: &str, state: &str) -> Value {
    json!({
        "__typename": "StatusContext", "context": context, "state": state,
        "createdAt": "2026-01-02T03:04:05Z",
    })
}

#[test]
fn only_finished_red_checks_of_others_are_failures() {
    let read = parse(with_checks(json!([
        run("build", "COMPLETED", Some("FAILURE")),
        run("slow", "COMPLETED", Some("TIMED_OUT")),
        run("lint", "COMPLETED", Some("SUCCESS")),
        run("stopped", "COMPLETED", Some("CANCELLED")),
        run("e2e", "IN_PROGRESS", None),
        run("again", "COMPLETED", Some("FAILURE")),
        run("again", "QUEUED", None),
        status("ci/jenkins", "ERROR"),
        status("ci/other", "PENDING"),
        status("termloop/review", "FAILURE"),
    ])));
    let names = read
        .failed_checks
        .iter()
        .map(|check| check.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, ["build", "slow", "ci/jenkins"]);
    assert_eq!(read.failed_checks[0].failed_at_epoch_ms, 1_767_323_045_000);
}

#[test]
fn checks_of_a_commit_that_is_not_the_head_are_ignored() {
    let mut node = with_checks(json!([run("build", "COMPLETED", Some("FAILURE"))]));
    node["commits"]["nodes"][0]["commit"]["oid"] = json!("f".repeat(40));
    assert!(parse(node).failed_checks.is_empty());
}

#[test]
fn a_conflict_is_unknown_until_github_worked_it_out() {
    for (mergeable, expected) in [
        ("CONFLICTING", Some(true)),
        ("MERGEABLE", Some(false)),
        ("UNKNOWN", None),
    ] {
        let read = parse(with(pull_request(), "mergeable", json!(mergeable)));
        assert_eq!(read.conflicting, expected);
        assert!(read.open);
    }
    assert!(!parse(with(pull_request(), "state", json!("MERGED"))).open);
}

#[test]
fn only_people_the_repository_trusts_give_feedback() {
    let authors = json!([
        by("owner", "User", "OWNER"),
        by("member", "User", "MEMBER"),
        by("collaborator", "User", "COLLABORATOR"),
        by("contributor", "User", "CONTRIBUTOR"),
        by("stranger", "User", "NONE"),
        by("termloop", "Bot", "MEMBER"),
        {"id": "gone", "author": null, "authorAssociation": "MEMBER",
         "createdAt": "2026-01-02T03:04:05Z", "submittedAt": "2026-01-02T03:04:05Z"},
    ]);
    let mut node = pull_request();
    node["reviewThreads"]["nodes"] = json!([
        {"isResolved": false, "path": "a.rs", "line": 3, "comments": {"nodes": authors}},
        {"isResolved": true, "path": "b.rs", "line": 1,
         "comments": {"nodes": [by("resolved", "User", "OWNER")]}},
    ]);
    node["latestOpinionatedReviews"]["nodes"] = authors
        .as_array()
        .unwrap()
        .iter()
        .map(|review| with(review.clone(), "state", json!("CHANGES_REQUESTED")))
        .chain([with(
            by("approver", "User", "OWNER"),
            "state",
            json!("APPROVED"),
        )])
        .collect();
    let read = parse(node);
    for kind in [
        ReviewFeedbackKind::ChangesRequested,
        ReviewFeedbackKind::Comment,
    ] {
        let of_kind = read
            .feedback
            .iter()
            .filter(|item| item.kind == kind)
            .map(|item| item.author.as_str())
            .collect::<Vec<_>>();
        assert_eq!(of_kind, ["owner", "member", "collaborator"]);
    }
    let comment = read.feedback.last().unwrap();
    assert_eq!(
        (comment.path.as_deref(), comment.line),
        (Some("a.rs"), Some(3))
    );
}

#[test]
fn an_answer_of_the_author_is_not_feedback_but_their_own_conversation_is() {
    let mut node = pull_request();
    let writer = by("writer", "User", "MEMBER");
    node["reviewThreads"]["nodes"] = json!([{
        "isResolved": false, "path": "a.rs", "line": null,
        "comments": {"nodes": [writer.clone(), with(writer, "replyTo", json!({"id": "x"}))]},
    }]);
    let replies = parse(node)
        .feedback
        .iter()
        .map(|item| item.author_reply)
        .collect::<Vec<_>>();
    assert_eq!(replies, [false, true]);
}

#[test]
fn a_used_up_limit_and_an_unknown_number_are_told_apart() {
    let limited = json!({"data": {"repository": {"n0": null},
        "rateLimit": {"remaining": 0, "resetAt": "2026-01-02T03:04:05Z"}}});
    assert_eq!(
        parse_watched(
            &[7],
            &serde_json::to_vec(&limited).unwrap(),
            1_767_323_000_000
        )
        .unwrap_err(),
        (ProviderFailure::RateLimited, Some(1_767_323_060_000))
    );
    let unknown = json!({"data": {"repository": {"n0": null, "n1": pull_request()},
        "rateLimit": {"remaining": 9, "resetAt": null}},
        "errors": [{"type": "NOT_FOUND", "path": ["repository", "n0"]}]});
    let read = parse_watched(&[7, 8], &serde_json::to_vec(&unknown).unwrap(), 1).unwrap();
    assert_eq!(read.iter().map(|read| read.number).collect::<Vec<_>>(), [8]);
    assert_eq!(
        parse_watched(&[7], b"{}", 1).unwrap_err().0,
        ProviderFailure::MalformedResponse
    );
}

#[test]
fn requests_carry_values_as_variables_and_are_bounded() {
    let body: Value = serde_json::from_slice(&watch_body(&repository(), &[7, 8]).unwrap()).unwrap();
    let query = body["query"].as_str().unwrap();
    assert_eq!(query.matches('{').count(), query.matches('}').count());
    assert!(!query.contains("acme") && !query.contains("body"));
    assert_eq!(body["variables"]["n1"], 8);
    assert!(watch_body(&repository(), &[]).is_err());
    assert!(watch_body(&repository(), &[0]).is_err());
    assert!(watch_body(&repository(), &[1; MAX_WATCHED_PULL_REQUESTS + 1]).is_err());
    let ids = vec!["a".to_owned(); MAX_FEEDBACK_TEXTS + 1];
    assert!(texts_body(&repository(), &ids).is_err());
    let texts = json!({"data": {"nodes": [null, {"id": "a", "body": "Rename it"}]}});
    assert_eq!(
        parse_texts(&serde_json::to_vec(&texts).unwrap(), 1).unwrap(),
        [("a".to_owned(), "Rename it".to_owned())]
    );
}

#[test]
fn a_comment_counts_from_the_moment_its_review_was_submitted() {
    let mut node = pull_request();
    let typed = by("reviewer", "User", "MEMBER");
    let submitted = with(
        typed.clone(),
        "pullRequestReview",
        json!({"submittedAt": "2026-01-02T05:04:05Z"}),
    );
    node["reviewThreads"]["nodes"] = json!([{
        "isResolved": false, "path": "a.rs", "line": 1, "comments": {"nodes": [typed, submitted]}
    }]);
    let feedback = parse(node).feedback;
    assert_eq!(
        feedback[1].given_at_epoch_ms - feedback[0].given_at_epoch_ms,
        2 * 3_600_000
    );
}
