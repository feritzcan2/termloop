//! The repository's own rules, its `CLAUDE.md` and `AGENTS.md` files, for the
//! agents that judge or change a pull request. They are read at a commit of
//! the target branch and never from the checkout, whose copy the pull request
//! may have rewritten to pass its own review. Read off the core lock while the
//! workspace is prepared. Like the CI results they cannot fail a run: what
//! cannot be read is given as exactly that.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::time::Duration;

use termloop_gitio::{GitError, GitRunner, ObjectId};
use termloop_invocation::{RepositoryRuleFile, RepositoryRules};

use super::workspace::EvaluationWorkspace;

const NAMES: [&str; 2] = ["CLAUDE.md", "AGENTS.md"];
/// Everything read here for one run.
const READ_DEADLINE: Duration = Duration::from_secs(10);
/// One listing, and so also the paths of the change. A longer one leaves the
/// folders out and keeps the root.
const LISTING_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Folders looked into, the outer ones first, and their names together: they
/// become arguments of one command.
const FOLDERS_MAX: usize = 100;
const FOLDER_NAMES_MAX_BYTES: usize = 8 * 1024;
/// Different texts that are read.
const TEXTS_MAX: usize = 12;
/// More of a file is not read, not even to show its beginning.
const FILE_READ_MAX_BYTES: usize = 256 * 1024;

pub(super) fn read(project_folder: &Path, workspace: &EvaluationWorkspace) -> RepositoryRules {
    let Some(commit) = &workspace.rules_commit else {
        return RepositoryRules::Unavailable;
    };
    read_at(project_folder, workspace, commit).unwrap_or(RepositoryRules::Unavailable)
}

fn read_at(
    project_folder: &Path,
    workspace: &EvaluationWorkspace,
    commit: &str,
) -> Result<RepositoryRules, GitError> {
    let runner = GitRunner::discover()?
        .with_limits(READ_DEADLINE, LISTING_MAX_BYTES)
        .with_absolute_timeout(READ_DEADLINE)?;
    let repository = runner.inspect_repository(project_folder)?;
    let at = ObjectId::from_hex(commit.as_bytes().to_vec())?;
    // A Project may be a folder inside its repository.
    let project = repository
        .worktree_root
        .as_deref()
        .and_then(|root| repository.resolved_path.strip_prefix(root).ok())
        .map(|inside| {
            inside
                .iter()
                .map(|name| name.to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_default();
    let changed = match &workspace.base_commit {
        Some(base) => ObjectId::from_hex(base.as_bytes().to_vec()).and_then(|base| {
            let head = ObjectId::from_hex(workspace.commit.as_bytes().to_vec())?;
            runner.changed_paths(&repository.resolved_path, &base, &head)
        }),
        None => Ok(Vec::new()),
    };
    // The rules at the root are worth having without the others.
    let mut more = changed.is_err();
    let (folders, cut) = folders(&project, &changed.unwrap_or_default());
    more |= cut;
    let paths = folders
        .iter()
        .flat_map(|folder| NAMES.map(|name| format!("{folder}{name}")))
        .collect::<Vec<_>>();
    let mut found = runner
        .commit_files(&repository.resolved_path, &at, &paths)?
        .into_iter()
        .map(|file| (file.path.clone(), file))
        .collect::<HashMap<_, _>>();
    let reader = runner.with_limits(READ_DEADLINE, FILE_READ_MAX_BYTES);
    let mut files = Vec::<RepositoryRuleFile>::new();
    let mut left_out = Vec::new();
    // By content: the text's place in `files`, or none for one left out.
    let mut seen = HashMap::<String, Option<usize>>::new();
    for path in paths {
        let Some(file) = found.remove(&path) else {
            continue;
        };
        if let Some(known) = seen.get(file.blob.as_hex()) {
            match known {
                Some(index) => files[*index].paths.push(path),
                None => left_out.push(path),
            }
            continue;
        }
        let text = if file.bytes > FILE_READ_MAX_BYTES || files.len() == TEXTS_MAX {
            None
        } else {
            let content = reader.commit_file_content(&repository.resolved_path, &file)?;
            String::from_utf8(content).ok()
        };
        seen.insert(
            file.blob.as_hex().to_owned(),
            text.is_some().then_some(files.len()),
        );
        match text {
            Some(text) => files.push(RepositoryRuleFile {
                paths: vec![path],
                text,
            }),
            None => left_out.push(path),
        }
    }
    if files.is_empty() && left_out.is_empty() && !more {
        return Ok(RepositoryRules::None);
    }
    Ok(RepositoryRules::Read {
        commit: commit.to_owned(),
        files,
        left_out,
        more,
    })
}

/// The folders whose rules are about the change, each empty or ending in a
/// slash: the root, the Project's own, and those above every changed file,
/// outer ones first. And whether some had to be left out.
fn folders(project: &str, changed: &[Vec<u8>]) -> (Vec<String>, bool) {
    let mut all = BTreeSet::from([(0, String::new())]);
    let mut add = |path: &str| {
        for (depth, (end, _)) in path.match_indices('/').enumerate() {
            all.insert((depth + 1, path[..=end].to_owned()));
        }
    };
    if !project.is_empty() {
        add(&format!("{project}/"));
    }
    let mut more = false;
    for path in changed {
        let folder = path
            .iter()
            .rposition(|byte| *byte == b'/')
            .map_or(&[][..], |end| &path[..=end]);
        match std::str::from_utf8(folder) {
            Ok(folder) => add(folder),
            Err(_) => more = true,
        }
    }
    let mut bytes = 0;
    let count = all.len();
    let kept = all
        .into_iter()
        .map(|(_, folder)| folder)
        .take(FOLDERS_MAX)
        .take_while(|folder| {
            bytes += folder.len();
            bytes <= FOLDER_NAMES_MAX_BYTES
        })
        .collect::<Vec<_>>();
    more |= kept.len() < count;
    (kept, more)
}

#[cfg(test)]
mod tests;
