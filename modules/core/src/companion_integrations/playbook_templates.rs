//! The Playbook shapes an admin picks when adding a Project from the Teams
//! dashboard, built from the branches its pull-request source tracks. The
//! result is a `playbook.update` document; nothing is stored here.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::CoreError;
use termloop_domain::{TEAM_AGENT_ENVIRONMENT_VERIFIER_ID, TEAM_AGENT_PR_REVIEWER_ID};

pub(crate) const PR_REVIEW_CRITERIA: &str = "The pull request's change has been reviewed at its current head commit: it does what its title and description say, follows the repository's existing conventions, adds or updates tests for changed behaviour, and has no defect that should block merging. Report a blocking defect as blocked with the file and reason.";
const TITLE_MAX_BYTES: usize = 120;
const ID_SLUG_MAX_BYTES: usize = 40;
const BRANCH_MAX_BYTES: usize = 255;
const BRANCHES_MAX: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookTemplate {
    /// The PR Reviewer agent reviews the pull request; one deterministic step per
    /// tracked branch waits for the change to reach it.
    ReviewAndMerges,
    /// The same, plus a step after each merge in which the Environment
    /// Verifier agent verifies the change where that branch deploys.
    ReviewMergesAndEnvironmentChecks,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TemplateParams {
    template: PlaybookTemplate,
    tracked_branches: Vec<String>,
}

/// `playbook.template`: pure, reads and writes nothing.
pub(crate) fn playbook_template(params: Value) -> Result<Value, CoreError> {
    let params = serde_json::from_value::<TemplateParams>(params)
        .map_err(|_| CoreError::InvalidParams("playbook.template".into()))?;
    build_playbook_template(params.template, &params.tracked_branches)
}

pub fn build_playbook_template(
    template: PlaybookTemplate,
    tracked_branches: &[String],
) -> Result<Value, CoreError> {
    if tracked_branches.is_empty() || tracked_branches.len() > BRANCHES_MAX {
        return Err(CoreError::InvalidParams(format!(
            "trackedBranches: name 1 to {BRANCHES_MAX} branches"
        )));
    }
    for (index, branch) in tracked_branches.iter().enumerate() {
        if branch.trim() != branch
            || branch.is_empty()
            || branch.len() > BRANCH_MAX_BYTES
            || branch
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
            || tracked_branches[..index].contains(branch)
        {
            return Err(CoreError::InvalidParams(format!(
                "trackedBranches: {index} is not a distinct branch name"
            )));
        }
    }
    let mut ids = Vec::<String>::new();
    let mut unique_id = |prefix: &str, branch: &str| {
        let base = format!("{prefix}-{}", slug(branch));
        let mut id = base.clone();
        let mut suffix = 2;
        while ids.contains(&id) {
            id = format!("{base}-{suffix}");
            suffix += 1;
        }
        ids.push(id.clone());
        id
    };
    let mut milestones = vec![milestone(
        "pr-review".to_owned(),
        "PR review".to_owned(),
        PR_REVIEW_CRITERIA.to_owned(),
        600,
        Value::Null,
        Some(TEAM_AGENT_PR_REVIEWER_ID),
    )];
    for (index, branch) in tracked_branches.iter().enumerate() {
        milestones.push(milestone(
            unique_id("merged-to", branch),
            bounded_title("Merged to ", branch),
            format!("The change has reached the {branch} branch."),
            if index == 0 { 300 } else { 600 },
            json!({ "kind": "changeReachedBranch", "baseBranch": branch }),
            None,
        ));
        if template == PlaybookTemplate::ReviewMergesAndEnvironmentChecks {
            milestones.push(milestone(
                unique_id("verified-on", branch),
                bounded_title("Verified on ", branch),
                format!(
                    "The environment that deploys from the {branch} branch runs a build that contains this change, and the behaviour the pull request describes has been observed working there (for example through its health endpoint, logs, or the feature itself) without new errors attributable to it. Name the evidence you checked."
                ),
                900,
                Value::Null,
                Some(TEAM_AGENT_ENVIRONMENT_VERIFIER_ID),
            ));
        }
    }
    let last = tracked_branches.last().expect("checked non-empty");
    Ok(json!({
        "activePipelineName": bounded_title("Pull request to ", last),
        "milestones": milestones,
        "savedPipelines": [],
    }))
}

fn milestone(
    id: String,
    title: String,
    complete_when: String,
    retry_delay_seconds: u64,
    deterministic_check: Value,
    team_agent_id: Option<&str>,
) -> Value {
    let mut milestone = json!({
        "id": id,
        "title": title,
        "gate": "automatic",
        "completeWhen": complete_when,
        "whileWaiting": { "mode": "off", "instructions": "" },
        "retryDelaySeconds": retry_delay_seconds,
        "approver": null,
        "deterministicCheck": deterministic_check,
        "agentReport": "off",
    });
    if let Some(team_agent_id) = team_agent_id {
        milestone["teamAgentId"] = json!(team_agent_id);
    }
    milestone
}

/// A step id segment from a branch name: `[A-Za-z0-9_-]` only, bounded.
fn slug(branch: &str) -> String {
    let mut slug = String::new();
    for character in branch.chars() {
        let next = if character.is_ascii_alphanumeric() || character == '_' {
            character.to_ascii_lowercase()
        } else {
            '-'
        };
        if next == '-' && (slug.is_empty() || slug.ends_with('-')) {
            continue;
        }
        if slug.len() == ID_SLUG_MAX_BYTES {
            break;
        }
        slug.push(next);
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "branch".to_owned()
    } else {
        slug.to_owned()
    }
}

/// `prefix` + `branch`, cut at a character boundary to the title bound.
fn bounded_title(prefix: &str, branch: &str) -> String {
    let mut title = prefix.to_owned();
    for character in branch.chars() {
        if title.len() + character.len_utf8() > TITLE_MAX_BYTES - '…'.len_utf8() {
            title.push('…');
            return title;
        }
        title.push(character);
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branches(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn step_titles(document: &Value) -> Vec<String> {
        document["milestones"]
            .as_array()
            .unwrap()
            .iter()
            .map(|milestone| milestone["title"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn review_and_merges_follows_the_tracked_branches_in_order() {
        let document = build_playbook_template(
            PlaybookTemplate::ReviewAndMerges,
            &branches(&["development", "master"]),
        )
        .unwrap();
        assert_eq!(
            step_titles(&document),
            ["PR review", "Merged to development", "Merged to master"]
        );
        assert_eq!(document["activePipelineName"], "Pull request to master");
        let milestones = document["milestones"].as_array().unwrap();
        assert!(milestones[0]["deterministicCheck"].is_null());
        assert_eq!(
            milestones[2]["deterministicCheck"],
            json!({ "kind": "changeReachedBranch", "baseBranch": "master" })
        );
        assert_eq!(milestones[1]["id"], "merged-to-development");
        assert_eq!(milestones[0]["teamAgentId"], "pr-reviewer");
        assert!(milestones[1].get("teamAgentId").is_none());
    }

    #[test]
    fn environment_checks_follow_each_merge_like_the_pilot() {
        let document = build_playbook_template(
            PlaybookTemplate::ReviewMergesAndEnvironmentChecks,
            &branches(&["development", "master"]),
        )
        .unwrap();
        assert_eq!(
            step_titles(&document),
            [
                "PR review",
                "Merged to development",
                "Verified on development",
                "Merged to master",
                "Verified on master"
            ]
        );
        let milestones = document["milestones"].as_array().unwrap();
        assert!(milestones[2]["deterministicCheck"].is_null());
        assert_eq!(milestones[2]["retryDelaySeconds"], 900);
        assert_eq!(milestones[2]["teamAgentId"], "environment-verifier");
    }

    #[test]
    fn ids_stay_valid_and_distinct_and_titles_stay_bounded() {
        let long = "x".repeat(200);
        let document = build_playbook_template(
            PlaybookTemplate::ReviewMergesAndEnvironmentChecks,
            &branches(&["release/1.0", "release-1.0", "ünïcode", long.as_str()]),
        )
        .unwrap();
        let mut seen = Vec::new();
        for milestone in document["milestones"].as_array().unwrap() {
            let id = milestone["id"].as_str().unwrap();
            assert!(
                id.len() <= 64
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
                "{id}"
            );
            assert!(!seen.contains(&id.to_owned()), "{id}");
            seen.push(id.to_owned());
            assert!(milestone["title"].as_str().unwrap().len() <= TITLE_MAX_BYTES);
        }
        assert!(document["activePipelineName"].as_str().unwrap().len() <= TITLE_MAX_BYTES);
    }

    #[test]
    fn refuses_empty_duplicate_and_control_branch_lists() {
        for list in [
            branches(&[]),
            branches(&["main", "main"]),
            branches(&["ma\nin"]),
            branches(&[" main"]),
            branches(&["my branch"]),
            (0..11).map(|index| format!("b{index}")).collect(),
        ] {
            assert!(
                build_playbook_template(PlaybookTemplate::ReviewAndMerges, &list).is_err(),
                "{list:?}"
            );
        }
        assert!(
            playbook_template(json!({ "template": "other", "trackedBranches": ["main"] })).is_err()
        );
    }

    #[test]
    fn every_template_is_accepted_by_playbook_update() {
        for template in [
            PlaybookTemplate::ReviewAndMerges,
            PlaybookTemplate::ReviewMergesAndEnvironmentChecks,
        ] {
            let directory = std::env::temp_dir().join(format!(
                "termloop-core-playbook-template-{}",
                uuid::Uuid::new_v4()
            ));
            std::fs::create_dir_all(&directory).unwrap();
            let store = termloop_store::Store::open(directory.join("state.json")).unwrap();
            let mut runtime = crate::CoreRuntime::new(
                store,
                termloop_store::issue_core_write_authority_for_composition(),
                termloop_terminal::TerminalService::default(),
                1,
            )
            .unwrap();
            let project = runtime
                .create_project(json!({ "name": "Template", "folderPath": directory }))
                .unwrap();
            let mut document = playbook_template(json!({
                "template": template,
                "trackedBranches": ["development", "master"],
            }))
            .unwrap();
            document["projectId"] = project["id"].clone();
            document["expectedPlaybookRevision"] = json!(0);
            document["expectedRevision"] = json!(runtime.state_revision());
            let routine_ids = (0..24).map(|_| uuid::Uuid::new_v4().to_string()).collect();
            let updated = runtime.update_playbook(document, routine_ids, 1).unwrap();
            assert_eq!(updated["playbook"]["revision"], 1, "{updated}");
            let _ = std::fs::remove_dir_all(directory);
        }
    }
}
