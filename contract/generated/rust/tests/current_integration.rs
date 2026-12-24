use serde_json::json;
use termloop_contract::current::{
    COMPANION_METHODS, CONTRACT_IDENTITY, ControlRequest, GitHubTokenDiscoverParams,
    GitHubTokenListing, GitHubTokenSetParams, METHODS, READ_ONLY_METHODS, SlackConnectParams,
    validate_method_params, validate_method_result,
};

fn github_status() -> serde_json::Value {
    json!({
        "provider": "github",
        "target": "github.com",
        "state": "connected",
        "account": "octocat",
        "credentialSource": "cli",
        "capabilities": [
            {"capability": "pullRequests", "available": true},
            {"capability": "checks", "available": true}
        ],
        "retryAfterEpochMs": null,
        "checkedAtEpochMs": 10
    })
}

#[test]
fn integration_status_is_full_control_only_and_strict() {
    for method in ["integration.statusList", "integration.azureDevOpsTokenSet"] {
        assert!(METHODS.contains(&method));
        assert!(!READ_ONLY_METHODS.contains(&method));
        assert!(!COMPANION_METHODS.contains(&method));
    }

    assert!(validate_method_params(
        "integration.statusList",
        &json!({"refresh": true})
    ));
    assert!(!validate_method_params(
        "integration.statusList",
        &json!({})
    ));
    assert!(validate_method_result(
        "integration.statusList",
        &json!({"integrations": [github_status()]})
    ));

    let mut unknown_state = github_status();
    unknown_state["state"] = json!("probablyFine");
    assert!(!validate_method_result(
        "integration.statusList",
        &json!({"integrations": [unknown_state]})
    ));
    let mut leaked_field = github_status();
    leaked_field["token"] = json!("secret");
    assert!(!validate_method_result(
        "integration.statusList",
        &json!({"integrations": [leaked_field]})
    ));

    assert!(validate_method_params(
        "integration.azureDevOpsTokenSet",
        &json!({"token": "pat-value"})
    ));
    assert!(validate_method_params(
        "integration.azureDevOpsTokenSet",
        &json!({"token": null})
    ));
    assert!(!validate_method_params(
        "integration.azureDevOpsTokenSet",
        &json!({"token": ""})
    ));
    assert!(!validate_method_params(
        "integration.azureDevOpsTokenSet",
        &json!({"token": "x".repeat(1025)})
    ));
}

#[test]
fn a_github_token_is_write_only_admin_only_and_never_printed() {
    for method in [
        "githubToken.set",
        "githubToken.discover",
        "githubToken.choose",
        "githubToken.choiceCancel",
        "githubToken.check",
        "githubToken.remove",
    ] {
        assert!(METHODS.contains(&method));
        assert!(!READ_ONLY_METHODS.contains(&method));
        assert!(!COMPANION_METHODS.contains(&method));
    }
    assert!(METHODS.contains(&"githubApp.repositories"));
    assert!(!READ_ONLY_METHODS.contains(&"githubApp.repositories"));
    assert!(validate_method_result(
        "githubApp.repositories",
        &json!({
            "connected": true, "more": true,
            "owners": [{ "owner": "acme", "onlyPublicRepositories": true, "repositories": [
                { "repository": "acme/site", "private": false, "projectId": "p1" }
            ]}],
            "failures": [{ "source": "token", "owner": "octo", "reason": "rateLimited" }],
        })
    ));
    let params = json!({ "repository": "acme/widgets", "token": "invented-token-value" });
    assert!(validate_method_params("githubToken.set", &params));
    assert!(!validate_method_params(
        "githubToken.set",
        &json!({ "repository": "acme/widgets" })
    ));
    let typed: GitHubTokenSetParams = serde_json::from_value(params.clone()).unwrap();
    let discover: GitHubTokenDiscoverParams =
        serde_json::from_value(json!({ "token": "invented-token-value" })).unwrap();
    let request: ControlRequest = serde_json::from_value(json!({
        "id": "1", "protocolVersion": CONTRACT_IDENTITY, "token": "c".repeat(64),
        "method": "githubToken.set", "params": params,
    }))
    .unwrap();
    let printed = format!("{typed:?} {discover:?} {request:?} {request:#?}");
    assert!(printed.contains("acme/widgets") && printed.contains("githubToken.set"));
    assert!(
        !printed.contains("invented") && !printed.contains("cccc"),
        "{printed}"
    );

    let stored = json!({
        "owner": "acme", "accountLogin": "ada", "kind": "fineGrained",
        "addedAtEpochMs": 1, "state": "accepted", "onlyPublicRepositories": true,
        "repositories": [{ "repository": "acme/widgets", "public": true, "permissions": [
            { "permission": "contents", "access": "write", "state": "unknown" }
        ]}],
    });
    assert!(validate_method_result(
        "githubToken.set",
        &json!({ "token": stored })
    ));
    assert!(validate_method_result(
        "githubApp.status",
        &json!({ "state": "notConfigured", "projects": [], "tokens": [stored] })
    ));
    let listing = json!({
        "accountLogin": "ada", "kind": "classic", "more": true, "tokens": [stored],
        "owners": [{ "owner": "acme", "repositories": [
            { "repository": "acme/widgets", "private": true, "write": "works", "projectId": "p1" }
        ]}],
        "choice": { "id": "one-time", "expiresInSeconds": 300 },
    });
    serde_json::from_value::<GitHubTokenListing>(listing.clone()).unwrap();
    assert!(validate_method_result("githubToken.choose", &listing));
    let mut leaking = stored;
    leaking["token"] = "invented-token-value".into();
    assert!(!validate_method_result(
        "githubToken.set",
        &json!({ "token": leaking })
    ));
}

#[test]
fn slack_keys_are_write_only_admin_only_and_never_printed() {
    assert!(READ_ONLY_METHODS.contains(&"slack.status"));
    for method in [
        "slack.connect",
        "slack.disconnect",
        "slack.channels",
        "slack.people",
        "slack.linkPut",
        "slack.linkRemove",
    ] {
        assert!(METHODS.contains(&method));
        assert!(!READ_ONLY_METHODS.contains(&method));
        assert!(!COMPANION_METHODS.contains(&method));
    }
    let params = json!({ "botToken": "xoxb-invented", "appToken": "xapp-invented" });
    assert!(validate_method_params("slack.connect", &params));
    let typed: SlackConnectParams = serde_json::from_value(params).unwrap();
    assert!(!format!("{typed:?}").contains("invented"));

    let status = json!({
        "state": "disconnected", "reason": "scopeMissing", "missingScopes": ["users:read"],
        "workspaceName": "Acme", "botName": "termloop", "connectedAtEpochMs": 1,
        "createAppUrl": "https://api.slack.com/apps",
        "links": [{
            "projectId": "p1", "channelId": "C1", "channelName": "payments",
            "isPrivate": true, "botInChannel": false,
            "approvers": [{ "id": "U1", "name": "Dana" }],
        }],
    });
    assert!(validate_method_result("slack.status", &status));
    assert!(validate_method_result(
        "slack.linkPut",
        &json!({ "status": status })
    ));
    let mut leaking = status;
    leaking["botToken"] = "xoxb-invented".into();
    assert!(!validate_method_result("slack.status", &leaking));
    assert!(!validate_method_params(
        "slack.linkPut",
        &json!({ "projectId": "p1", "channelId": "C1", "approverIds": vec!["U1"; 21] })
    ));
}
