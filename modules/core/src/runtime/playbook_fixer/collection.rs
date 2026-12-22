//! What a fixer changed, checked before any of it is used.
//!
//! The container ran code nobody reviewed, so the names and bytes it hands
//! out are hostile until proven plain. Everything about names, kinds, counts
//! and sizes is decided from the listing; only then is any content read. One
//! change that may not be made refuses them all: a commit is never something
//! else than what the agent believes it submitted.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use sha2::{Digest as _, Sha256};
use termloop_domain::{ChangePathProblem, change_path_problem, fold_case, is_protected_path};
use termloop_gitio::{PreparedChange, PreparedFileMode, PreparedRepository};

use crate::runtime::playbook_evaluation::run_container::changed_files::{
    ChangeReadFailure, ChangeSource,
};

pub const CHANGE_FILES_MAX: usize = 100;
pub const CHANGE_FILE_MAX_BYTES: usize = 1_024 * 1_024;
pub const CHANGE_TOTAL_MAX_BYTES: usize = 8 * 1_024 * 1_024;
/// All reads of one submission together.
pub(crate) const CHANGE_READ_DEADLINE: Duration = Duration::from_secs(5 * 60);
/// New folders the listing leaves out because the commit ignores them.
const LEFT_OUT_FOLDERS_MAX: usize = 200;
/// Paths one answer names before it only counts the rest.
const NAMED_PATHS_MAX: usize = 5;
const NAMED_PATH_MAX_BYTES: usize = 120;
/// Stands for anything inside a folder when the ignore rules are asked.
const INSIDE_FOLDER: &str = "termloop-content";

/// Why a change was not taken. The agent and people read it; the paths in it
/// are untrusted and quoted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChangeRefusal(pub(crate) String);

impl ChangeRefusal {
    fn naming(problem: &str, paths: &[&str]) -> Self {
        let named = paths[..paths.len().min(NAMED_PATHS_MAX)]
            .iter()
            .map(|path| quoted(path))
            .collect::<Vec<_>>()
            .join(", ");
        let more = match paths.len().saturating_sub(NAMED_PATHS_MAX) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        Self(format!("{problem}: {named}{more}"))
    }
}

/// A path as one bounded, visible, quoted word.
fn quoted(path: &str) -> String {
    let mut shown = String::new();
    for character in path.chars() {
        if shown.len() >= NAMED_PATH_MAX_BYTES {
            shown.push_str("...");
            break;
        }
        shown.extend(character.escape_default());
    }
    format!("\"{shown}\"")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Regular,
    Executable,
    Symlink,
    Special,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Side {
    kind: Kind,
    digest: String,
}

#[derive(Debug, Default)]
struct Difference {
    before: Option<Side>,
    after: Option<Side>,
}

/// What the change may touch, besides what no change may.
pub(crate) struct ChangeLimits<'a> {
    /// The Project's folder below its repository's root, with `/` and
    /// without one at its end. Empty for the root.
    pub(crate) folder: &'a str,
    pub(crate) protected_paths: &'a [String],
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CollectedChange {
    pub(crate) changes: Vec<PreparedChange>,
    /// New files and folders the commit's own ignore rules leave out.
    pub(crate) ignored: usize,
}

/// Reads and checks everything the run changed. In this order: names, ignore
/// rules, kinds, protected paths, count, fit with the commit's own tree, sizes,
/// and only then content.
pub(crate) fn collect_changes(
    source: &impl ChangeSource,
    repository: &PreparedRepository<'_>,
    limits: &ChangeLimits<'_>,
) -> Result<CollectedChange, ChangeRefusal> {
    let started = Instant::now();
    let left_out = ignored_folders(source, repository, limits.folder)?;
    let listed = source
        .differences(
            &left_out
                .iter()
                .map(|folder| format!("./{folder}"))
                .collect::<Vec<_>>(),
        )
        .map_err(listing_failure)?;
    let mut differences = parse_differences(&listed)?;

    // Nothing is asked of Git or the container about a name before this.
    let internal = differences
        .iter()
        .filter(|(path, _)| {
            change_path_problem(&joined(limits.folder, path))
                == Some(ChangePathProblem::GitInternal)
        })
        .map(|(path, _)| path.as_str())
        .collect::<Vec<_>>();
    if !internal.is_empty() {
        return Err(ChangeRefusal::naming(
            "The change contains Git's own files, which are never taken",
            &internal,
        ));
    }
    let not_plain = differences
        .iter()
        .filter(|(path, _)| {
            change_path_problem(&joined(limits.folder, path))
                == Some(ChangePathProblem::NotNormalized)
        })
        .map(|(path, _)| path.as_str())
        .collect::<Vec<_>>();
    if !not_plain.is_empty() {
        return Err(ChangeRefusal::naming(
            "The change contains names that are no plain relative path of a permitted length",
            &not_plain,
        ));
    }

    // A new file the commit itself ignores is a leftover of a build, as it
    // would be for anybody else committing there.
    let added = differences
        .iter()
        .filter(|(_, difference)| difference.before.is_none())
        .map(|(path, _)| joined(limits.folder, path))
        .collect::<Vec<_>>();
    let ignored = repository
        .ignored(&added)
        .map_err(git_failure)?
        .into_iter()
        .collect::<HashSet<_>>();
    differences.retain(|(path, difference)| {
        difference.before.is_some() || !ignored.contains(&joined(limits.folder, path))
    });
    let ignored = ignored.len() + left_out.len();

    let named = |wanted: &dyn Fn(&str, &Difference) -> bool| {
        differences
            .iter()
            .filter(|(path, difference)| wanted(path, difference))
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>()
    };
    let not_files = named(&|_, difference| {
        [&difference.before, &difference.after]
            .into_iter()
            .flatten()
            .any(|side| !matches!(side.kind, Kind::Regular | Kind::Executable))
    });
    if !not_files.is_empty() {
        return Err(ChangeRefusal::naming(
            "The change adds, changes or removes something that is no regular file, such as a symlink",
            &not_files,
        ));
    }
    let ambiguous = named(&|path, _| change_path_problem(&joined(limits.folder, path)).is_some());
    if !ambiguous.is_empty() {
        return Err(ChangeRefusal::naming(
            "The change contains names that read differently on another system",
            &ambiguous,
        ));
    }
    let protected =
        named(&|path, _| is_protected_path(limits.protected_paths, &joined(limits.folder, path)));
    if !protected.is_empty() {
        return Err(ChangeRefusal::naming(
            "The change touches paths this Project protects from agents",
            &protected,
        ));
    }
    if differences.is_empty() {
        return Err(ChangeRefusal(
            "No file in /workspace differs from the commit, so there is nothing to submit".into(),
        ));
    }
    if differences.len() > CHANGE_FILES_MAX {
        return Err(ChangeRefusal(format!(
            "The change has {} files; at most {CHANGE_FILES_MAX} are taken. Remove build output and make a smaller change",
            differences.len()
        )));
    }
    let modes = fit_tree(&differences, repository, limits.folder)?;

    let written = differences
        .iter()
        .filter(|(_, difference)| difference.after.is_some())
        .map(|(path, _)| path.clone())
        .collect::<Vec<_>>();
    let full = written
        .iter()
        .map(|path| joined(limits.folder, path))
        .collect::<Vec<_>>();
    let converted = repository.converted(&full).map_err(git_failure)?;
    if !converted.is_empty() {
        return Err(ChangeRefusal::naming(
            "The change touches files Git stores in another form, such as LFS content or CRLF text, which is not supported",
            &converted.iter().map(String::as_str).collect::<Vec<_>>(),
        ));
    }
    check_sizes(source, &written)?;

    let mut changes = Vec::with_capacity(differences.len());
    let mut total = 0;
    for (path, difference) in &differences {
        let full = joined(limits.folder, path);
        let Some(after) = &difference.after else {
            changes.push(PreparedChange {
                path: full,
                content: None,
            });
            continue;
        };
        if started.elapsed() > CHANGE_READ_DEADLINE {
            return Err(ChangeRefusal(
                "Reading the change out of the container took too long".into(),
            ));
        }
        let content = source
            .read(&format!("./{path}"), CHANGE_FILE_MAX_BYTES)
            .map_err(|failure| match failure {
                ChangeReadFailure::TooLong => too_large(&[path.as_str()]),
                ChangeReadFailure::Failed => {
                    ChangeRefusal::naming("A changed file could not be read", &[path.as_str()])
                }
            })?;
        total += content.len();
        if total > CHANGE_TOTAL_MAX_BYTES {
            return Err(too_large_together());
        }
        if hex(&Sha256::digest(&content)) != after.digest {
            return Err(ChangeRefusal::naming(
                "A file changed while it was read; submit again",
                &[path.as_str()],
            ));
        }
        changes.push(PreparedChange {
            content: Some((modes[path.as_str()], content)),
            path: full,
        });
    }
    Ok(CollectedChange { changes, ignored })
}

fn joined(folder: &str, path: &str) -> String {
    if folder.is_empty() {
        path.to_owned()
    } else {
        format!("{folder}/{path}")
    }
}

/// New folders, such as installed dependencies, that the commit's ignore
/// rules leave out as a whole. They are not even listed.
fn ignored_folders(
    source: &impl ChangeSource,
    repository: &PreparedRepository<'_>,
    folder: &str,
) -> Result<Vec<String>, ChangeRefusal> {
    let listed = source.new_folders().map_err(listing_failure)?;
    // A name that is no plain one is left to the listing, which refuses it.
    let candidates = listed
        .split(|byte| *byte == b'\n')
        .filter_map(|line| std::str::from_utf8(line).ok()?.strip_prefix("./"))
        .filter(|path| {
            change_path_problem(&joined(folder, path)).is_none()
                && !path.contains(['*', '?', '[', ']'])
        })
        .take(LEFT_OUT_FOLDERS_MAX)
        .collect::<Vec<_>>();
    let inside = |path: &str| format!("{}/{INSIDE_FOLDER}", joined(folder, path));
    let ignored = repository
        .ignored(
            &candidates
                .iter()
                .map(|path| inside(path))
                .collect::<Vec<_>>(),
        )
        .map_err(git_failure)?
        .into_iter()
        .collect::<HashSet<_>>();
    Ok(candidates
        .into_iter()
        .filter(|path| ignored.contains(&inside(path)))
        .map(str::to_owned)
        .collect())
}

fn parse_differences(listed: &[u8]) -> Result<Vec<(String, Difference)>, ChangeRefusal> {
    let unreadable = || {
        ChangeRefusal(
            "The change contains a file name that is no plain text on one line; rename or remove it"
                .into(),
        )
    };
    let text = std::str::from_utf8(listed).map_err(|_| unreadable())?;
    let mut found = Vec::<(String, Difference)>::new();
    let mut positions = HashMap::<String, usize>::new();
    for line in text.split('\n').filter(|line| !line.is_empty()) {
        let (line, workspace) = match line.strip_prefix('\t') {
            Some(line) => (line, true),
            None => (line, false),
        };
        let mut parts = line.splitn(2, ' ');
        let kind = match parts.next() {
            Some("f") => Kind::Regular,
            Some("x") => Kind::Executable,
            Some("l") => Kind::Symlink,
            Some("o") => Kind::Special,
            _ => return Err(unreadable()),
        };
        let (digest, path) = parts
            .next()
            .and_then(|rest| rest.split_once("  ./"))
            .ok_or_else(unreadable)?;
        let digest_is_plain = if kind == Kind::Special {
            digest == "-"
        } else {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        };
        if !digest_is_plain {
            return Err(unreadable());
        }
        let position = *positions.entry(path.to_owned()).or_insert_with(|| {
            found.push((path.to_owned(), Difference::default()));
            found.len() - 1
        });
        let difference = &mut found[position].1;
        let side = if workspace {
            &mut difference.after
        } else {
            &mut difference.before
        };
        if side.is_some() {
            return Err(unreadable());
        }
        *side = Some(Side {
            kind,
            digest: digest.to_owned(),
        });
    }
    Ok(found)
}

/// Checks the change against the commit's own tree, which alone says what a
/// name already stands for there, and gives each written file its mode.
fn fit_tree<'a>(
    differences: &'a [(String, Difference)],
    repository: &PreparedRepository<'_>,
    folder: &str,
) -> Result<HashMap<&'a str, PreparedFileMode>, ChangeRefusal> {
    let entries = repository.tracked_entries().map_err(git_failure)?;
    let mut tracked = HashMap::new();
    let mut folders = HashSet::new();
    // Every file and folder name of the tree, by how a file system without
    // case would see it.
    let mut spelled = HashMap::<String, HashSet<String>>::new();
    for entry in &entries {
        // One that is no text can be neither changed nor met by a new name.
        let Ok(path) = std::str::from_utf8(&entry.path) else {
            continue;
        };
        tracked.insert(path, entry.mode.as_str());
        folders.extend(with_parents(path).skip(1));
        for name in with_parents(path) {
            spelled
                .entry(fold_case(name))
                .or_default()
                .insert(name.to_owned());
        }
    }
    let mut modes = HashMap::new();
    for (path, difference) in differences {
        let full = joined(folder, path);
        let known = tracked.get(full.as_str()).copied();
        let refuse = |problem: &str| {
            Err(ChangeRefusal::naming(
                problem,
                std::slice::from_ref(&path.as_str()),
            ))
        };
        if difference.before.is_some() != known.is_some()
            || known.is_some_and(|mode| !matches!(mode, "100644" | "100755"))
        {
            return refuse("The change does not fit the commit it was made from");
        }
        if difference.before.is_none() {
            for parent in with_parents(&full).skip(1) {
                if tracked.contains_key(parent) {
                    return refuse(
                        "The change puts a file below something that is no folder in the commit, such as a file, a symlink or a submodule",
                    );
                }
            }
            for name in with_parents(&full) {
                let others = spelled.entry(fold_case(name)).or_default();
                others.insert(name.to_owned());
                if others.len() > 1 {
                    return refuse(
                        "The change adds a name that differs from another one only in case",
                    );
                }
            }
            if folders.contains(full.as_str()) {
                return refuse("The change puts a file in the place of a folder");
            }
        }
        if let Some(after) = &difference.after {
            let unchanged_mode = difference
                .before
                .as_ref()
                .is_some_and(|before| before.kind == after.kind);
            let executable = if unchanged_mode {
                known == Some("100755")
            } else {
                after.kind == Kind::Executable
            };
            modes.insert(
                path.as_str(),
                if executable {
                    PreparedFileMode::Executable
                } else {
                    PreparedFileMode::Regular
                },
            );
        }
    }
    Ok(modes)
}

/// `a/b/c`, `a/b`, `a`.
fn with_parents(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(path), |path| {
        path.rsplit_once('/').map(|(parent, _)| parent)
    })
}

fn check_sizes(source: &impl ChangeSource, written: &[String]) -> Result<(), ChangeRefusal> {
    if written.is_empty() {
        return Ok(());
    }
    let answer = source
        .sizes(
            &written
                .iter()
                .map(|path| format!("./{path}"))
                .collect::<Vec<_>>(),
        )
        .map_err(|_| ChangeRefusal("The changed files could not be measured".into()))?;
    let sizes = String::from_utf8_lossy(&answer)
        .lines()
        .map(|line| line.trim().parse::<u64>())
        .collect::<Result<Vec<_>, _>>()
        .ok()
        .filter(|sizes| sizes.len() == written.len())
        .ok_or_else(|| ChangeRefusal("The changed files could not be measured".into()))?;
    let large = written
        .iter()
        .zip(&sizes)
        .filter(|(_, size)| **size > CHANGE_FILE_MAX_BYTES as u64)
        .map(|(path, _)| path.as_str())
        .collect::<Vec<_>>();
    if !large.is_empty() {
        return Err(too_large(&large));
    }
    if sizes.iter().sum::<u64>() > CHANGE_TOTAL_MAX_BYTES as u64 {
        return Err(too_large_together());
    }
    Ok(())
}

fn too_large(paths: &[&str]) -> ChangeRefusal {
    ChangeRefusal::naming(
        &format!("A changed file may have at most {CHANGE_FILE_MAX_BYTES} bytes"),
        paths,
    )
}

fn too_large_together() -> ChangeRefusal {
    ChangeRefusal(format!(
        "The changed files together may have at most {CHANGE_TOTAL_MAX_BYTES} bytes"
    ))
}

fn listing_failure(failure: ChangeReadFailure) -> ChangeRefusal {
    ChangeRefusal(
        match failure {
            ChangeReadFailure::TooLong => {
                "Too many files in /workspace differ from the commit. Remove build output and installed dependencies the repository does not ignore"
            }
            ChangeReadFailure::Failed => {
                "The changes in /workspace could not be listed. Every file and folder there must be readable, and the image needs find, sha256sum, sort, comm, sed and mktemp"
            }
        }
        .into(),
    )
}

fn git_failure(_: termloop_gitio::GitError) -> ChangeRefusal {
    ChangeRefusal("The server could not check the change against the commit".into())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

#[cfg(test)]
mod tests;
