use super::*;
use crate::runtime::agent_work::submission::tests::{BRANCH, submission};
use crate::runtime::playbook_fixer::submission::tests::Fixture;

#[test]
fn work_ends_in_a_repository_and_a_file_on_this_machine() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    fixture.write("app/page.txt", "new page");
    let (mut submission, _) = submission(&fixture);
    let folder = fixture.root.join("host");
    let host = Arc::new(LocalWorkHost {
        folder: folder.clone(),
    });
    let repository = submission.destination.repository.clone();
    submission.destination.host = host.clone();
    // Nothing is made for a repository nobody prepared.
    assert_eq!(
        host.contents_access(&repository),
        Ok(GitHubAppContentsAccess::NotInstalled)
    );
    std::fs::create_dir_all(folder.join("acme")).unwrap();
    std::fs::rename(
        fixture.root.join("remote.git"),
        folder.join("acme/widgets.git"),
    )
    .unwrap();

    let outcome = submission.execute(|| true).unwrap();
    assert_eq!(outcome.pull_request, Ok(FIRST_NUMBER));
    let commit = host.branch_commit(&repository, BRANCH).unwrap();
    assert_eq!(commit.as_ref(), Some(&outcome.pushed.commit));
    let file = folder.join(format!("acme/widgets.pulls/{FIRST_NUMBER}.json"));
    let written = std::fs::read_to_string(file).unwrap();
    let written: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(written["headCommit"], outcome.pushed.commit);
    assert_eq!(written["baseBranch"], "develop");
    // The branch is there now, as on GitHub.
    assert!(submission.execute(|| true).unwrap_err().failure.last);
}
