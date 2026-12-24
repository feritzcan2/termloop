//! Named files near the root of one exact commit: bounded in depth, count and
//! size, without a checkout and without running anything of the repository.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use crate::{GitError, GitOperation, GitRunner, ObjectId};

const TREE_FILES_DEADLINE: Duration = Duration::from_secs(20);
/// One listing. A repository with more entries near its root is refused.
const LISTING_MAX_BYTES: usize = 4 * 1024 * 1024;
/// The listing of a whole commit.
const WHOLE_LISTING_MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct TreeFileLimits {
    /// Folders below the root that are looked into: zero is the root alone.
    pub depth: usize,
    /// Folders of one level.
    pub folders: usize,
    pub files: usize,
    pub file_bytes: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeFiles {
    /// By path below the folder that was read. `None` for a file over its
    /// limit.
    pub files: BTreeMap<String, Option<Vec<u8>>>,
    /// The same for the content of each, whatever its size: two files with the
    /// same one are equal.
    pub blobs: BTreeMap<String, String>,
    /// A limit left a folder or a file out.
    pub truncated: bool,
}

/// One regular file of a commit, found by its exact path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitFile {
    /// From the root of the repository.
    pub path: String,
    /// Two files with the same one have the same content.
    pub blob: ObjectId,
    pub bytes: usize,
}

struct Entry {
    path: String,
    is_folder: bool,
    oid: ObjectId,
    size: usize,
}

impl GitRunner {
    /// Regular files of `commit` whose names `wants` accepts, in `folder` and
    /// in the folders below it whose names `enters` accepts. Neither a link
    /// nor a submodule is followed, and a name that is no text is left out.
    pub fn tree_files(
        &self,
        folder: &Path,
        commit: &ObjectId,
        limits: TreeFileLimits,
        mut enters: impl FnMut(&str) -> bool,
        mut wants: impl FnMut(&str) -> bool,
    ) -> Result<TreeFiles, GitError> {
        let runner = self
            .clone()
            .with_limits(TREE_FILES_DEADLINE, LISTING_MAX_BYTES);
        let mut found = TreeFiles::default();
        let mut wanted = Vec::new();
        let mut folders = Vec::new();
        for level in 0..=limits.depth {
            let mut below = Vec::new();
            for entry in runner.tree_entries(folder, commit, &folders)? {
                let name = entry.path.rsplit('/').next().unwrap_or_default();
                if entry.is_folder {
                    if level < limits.depth && enters(name) {
                        below.push(entry.path);
                    }
                } else if wants(name) {
                    wanted.push(entry);
                }
            }
            found.truncated |= below.len() > limits.folders;
            below.truncate(limits.folders);
            if below.is_empty() {
                break;
            }
            folders = below;
        }
        found.truncated |= wanted.len() > limits.files;
        wanted.truncate(limits.files);
        let reader = runner.with_limits(TREE_FILES_DEADLINE, limits.file_bytes);
        for entry in wanted {
            let content = if entry.size > limits.file_bytes {
                None
            } else {
                let read = reader.checked(
                    GitOperation::ReadPreImage,
                    folder,
                    ["cat-file", "blob", entry.oid.as_hex()],
                )?;
                Some(read.stdout)
            };
            found
                .blobs
                .insert(entry.path.clone(), entry.oid.as_hex().to_owned());
            found.files.insert(entry.path, content);
        }
        Ok(found)
    }

    /// Tells `visit` the path below `folder` and the size of every regular
    /// file of `commit`, by its listing alone. Nothing is fetched: a partial
    /// clone that lacks a size is refused, like a listing that is too long.
    pub fn visit_tree(
        &self,
        folder: &Path,
        commit: &ObjectId,
        mut visit: impl FnMut(&str, usize),
    ) -> Result<(), GitError> {
        let runner = self
            .clone()
            .with_limits(TREE_FILES_DEADLINE, WHOLE_LISTING_MAX_BYTES);
        let listed = runner.read_held(
            GitOperation::ReadPreImage,
            folder,
            ["ls-tree", "-r", "-z", "-l", commit.as_hex()].map(OsString::from),
        )?;
        for record in records(&listed) {
            if let Some(file) = entry(record)?.filter(|entry| !entry.is_folder) {
                visit(&file.path, file.size);
            }
        }
        Ok(())
    }

    /// Which of these exact `paths`, counted from the root of the repository
    /// that holds `folder`, are regular files of `commit`. A link, a
    /// submodule, and anything behind one is no such file. Nothing is fetched.
    pub fn commit_files(
        &self,
        folder: &Path,
        commit: &ObjectId,
        paths: &[String],
    ) -> Result<Vec<CommitFile>, GitError> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let mut arguments = ["ls-tree", "--full-tree", "-z", "-l", commit.as_hex(), "--"]
            .map(OsString::from)
            .to_vec();
        arguments.extend(
            paths
                .iter()
                .map(|path| OsString::from(format!(":(literal){path}"))),
        );
        let listed = self.read_held(GitOperation::ReadPreImage, folder, arguments)?;
        let mut files = Vec::new();
        for record in records(&listed) {
            if let Some(file) = entry(record)?.filter(|entry| !entry.is_folder) {
                files.push(CommitFile {
                    path: file.path,
                    blob: file.oid,
                    bytes: file.size,
                });
            }
        }
        Ok(files)
    }

    /// The whole content of such a file; more than the runner's output limit
    /// is refused. Nothing is fetched.
    pub fn commit_file_content(
        &self,
        folder: &Path,
        file: &CommitFile,
    ) -> Result<Vec<u8>, GitError> {
        self.read_held(
            GitOperation::ReadPreImage,
            folder,
            ["cat-file", "blob", file.blob.as_hex()].map(OsString::from),
        )
    }

    /// Every path that differs between two commits, from the root of the
    /// repository; a renamed file is there under both its names. Nothing is
    /// fetched.
    pub fn changed_paths(
        &self,
        folder: &Path,
        before: &ObjectId,
        after: &ObjectId,
    ) -> Result<Vec<Vec<u8>>, GitError> {
        let listed = self.read_held(
            GitOperation::CommitChanges,
            folder,
            [
                "diff-tree",
                "-r",
                "-z",
                "--name-only",
                "--no-renames",
                before.as_hex(),
                after.as_hex(),
                "--",
            ]
            .map(OsString::from),
        )?;
        Ok(records(&listed).map(<[u8]>::to_vec).collect())
    }

    /// Runs a read that uses only what the repository holds: a partial clone
    /// that lacks an object fails instead of fetching it.
    fn read_held(
        &self,
        operation: GitOperation,
        folder: &Path,
        arguments: impl IntoIterator<Item = OsString>,
    ) -> Result<Vec<u8>, GitError> {
        let read = self.execute_with_environment(
            operation,
            folder,
            arguments,
            &[("GIT_NO_LAZY_FETCH", "1")],
            TREE_FILES_DEADLINE,
        )?;
        if read.success() {
            Ok(read.stdout)
        } else {
            Err(crate::error::command_failure(
                operation,
                read.termination,
                &read.stderr,
            ))
        }
    }

    /// The entries of the root, or of all `folders`.
    fn tree_entries(
        &self,
        root: &Path,
        commit: &ObjectId,
        folders: &[String],
    ) -> Result<Vec<Entry>, GitError> {
        let mut arguments = ["ls-tree", "-z", "-l", commit.as_hex(), "--"]
            .map(OsString::from)
            .to_vec();
        arguments.extend(
            folders
                .iter()
                .map(|folder| OsString::from(format!(":(literal){folder}/"))),
        );
        let listed = self.checked(GitOperation::ReadPreImage, root, arguments)?;
        records(&listed.stdout)
            .filter_map(|record| entry(record).transpose())
            .collect()
    }
}

fn records(listing: &[u8]) -> impl Iterator<Item = &[u8]> {
    listing
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
}

/// `<mode> SP <type> SP <oid> SP+ <size or -> TAB <path>`.
fn entry(record: &[u8]) -> Result<Option<Entry>, GitError> {
    const PARSE: GitError = GitError::ParseFailed {
        operation: GitOperation::ReadPreImage,
    };
    let tab = record.iter().position(|byte| *byte == b'\t').ok_or(PARSE)?;
    let facts = std::str::from_utf8(&record[..tab]).map_err(|_| PARSE)?;
    let mut facts = facts.split_ascii_whitespace();
    let (Some(mode), Some(_), Some(oid), Some(size)) =
        (facts.next(), facts.next(), facts.next(), facts.next())
    else {
        return Err(PARSE);
    };
    let is_folder = mode == "040000";
    let Ok(path) = std::str::from_utf8(&record[tab + 1..]) else {
        return Ok(None);
    };
    if !is_folder && !matches!(mode, "100644" | "100755") {
        return Ok(None);
    }
    Ok(Some(Entry {
        path: path.to_owned(),
        is_folder,
        oid: ObjectId::from_hex(oid.as_bytes().to_vec())?,
        size: if is_folder {
            0
        } else {
            size.parse().map_err(|_| PARSE)?
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HeadState, test_support};

    const LIMITS: TreeFileLimits = TreeFileLimits {
        depth: 2,
        folders: 10,
        files: 10,
        file_bytes: 100,
    };

    #[test]
    fn only_named_files_near_the_root_are_read_and_nothing_is_checked_out() {
        let root = std::env::temp_dir().join(format!(
            "termloop-tree-{}",
            termloop_platform::generate_opaque_id()
        ));
        for folder in ["a/b/c", "skipped", "[x]"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let runner = GitRunner::discover().unwrap();
        test_support::initialize_repository(&runner, &root).unwrap();
        for file in [
            "wanted",
            "other",
            "a/wanted",
            "a/b/wanted",
            "a/b/c/wanted",
            "skipped/wanted",
            "[x]/wanted",
        ] {
            std::fs::write(root.join(file), file).unwrap();
        }
        std::fs::write(root.join("a/large"), "x".repeat(101)).unwrap();
        test_support::commit_all(&runner, &root, "files").unwrap();
        let HeadState::Attached { oid, .. } = runner.inspect_repository(&root).unwrap().head else {
            panic!("a commit");
        };
        std::fs::remove_file(root.join("wanted")).unwrap();
        let read = |folder: &Path, limits| {
            runner
                .tree_files(
                    folder,
                    &oid,
                    limits,
                    |name| name != "skipped",
                    |name| matches!(name, "wanted" | "large"),
                )
                .unwrap()
        };
        let found = read(&root, LIMITS);
        assert!(!found.truncated);
        assert_eq!(
            found.files.keys().collect::<Vec<_>>(),
            ["[x]/wanted", "a/b/wanted", "a/large", "a/wanted", "wanted"]
        );
        assert_eq!(found.files["wanted"].as_deref(), Some(&b"wanted"[..]));
        assert_eq!(found.files["a/large"], None);
        // A Project may be a folder inside its repository.
        let inside = read(&root.join("a"), LIMITS);
        assert_eq!(
            inside.files["b/c/wanted"].as_deref(),
            Some(&b"a/b/c/wanted"[..])
        );
        // The whole commit, as deep as it goes, and only what is below the folder.
        let mut whole = BTreeMap::new();
        runner
            .visit_tree(&root.join("a"), &oid, |path, bytes| {
                whole.insert(path.to_owned(), bytes);
            })
            .unwrap();
        assert_eq!(
            whole.into_iter().collect::<Vec<_>>(),
            [
                ("b/c/wanted".to_owned(), 12),
                ("b/wanted".to_owned(), 10),
                ("large".to_owned(), 101),
                ("wanted".to_owned(), 8),
            ]
        );
        let few = read(&root, TreeFileLimits { files: 1, ..LIMITS });
        assert!(few.truncated && few.files.len() == 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn exact_files_and_changed_paths_come_from_the_commits_alone() {
        let root = std::env::temp_dir().join(format!(
            "termloop-exact-{}",
            termloop_platform::generate_opaque_id()
        ));
        std::fs::create_dir_all(root.join("a/[x]")).unwrap();
        std::fs::create_dir_all(root.join("folder")).unwrap();
        let runner = GitRunner::discover().unwrap();
        test_support::initialize_repository(&runner, &root).unwrap();
        for file in ["rules", "a/rules", "a/[x]/rules", "a/x", "folder/inner"] {
            std::fs::write(root.join(file), "same").unwrap();
        }
        let head = || match runner.inspect_repository(&root).unwrap().head {
            HeadState::Attached { oid, .. } => oid,
            _ => panic!("a commit"),
        };
        test_support::commit_all(&runner, &root, "one").unwrap();
        let before = head();
        std::fs::rename(root.join("a/x"), root.join("a/[x]/y")).unwrap();
        std::fs::write(root.join("rules"), "changed").unwrap();
        test_support::commit_all(&runner, &root, "two").unwrap();
        let after = head();
        // A folder inside the repository changes nothing about the paths.
        let inside = root.join("a");
        let paths = ["rules", "a/rules", "a/[x]/rules", "a/none", "folder"].map(str::to_owned);
        let files = runner.commit_files(&inside, &before, &paths).unwrap();
        let mut found = files
            .iter()
            .map(|file| (file.path.as_str(), file.bytes))
            .collect::<Vec<_>>();
        found.sort_unstable();
        assert_eq!(found, [("a/[x]/rules", 4), ("a/rules", 4), ("rules", 4)]);
        assert!(files.iter().all(|file| file.blob == files[0].blob));
        assert_eq!(
            runner.commit_file_content(&inside, &files[0]).unwrap(),
            b"same"
        );
        assert!(
            runner
                .clone()
                .with_limits(TREE_FILES_DEADLINE, 3)
                .commit_file_content(&inside, &files[0])
                .is_err()
        );
        assert!(
            runner
                .commit_files(&inside, &before, &[])
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            runner.changed_paths(&inside, &before, &after).unwrap(),
            [&b"a/[x]/y"[..], b"a/x", b"rules"]
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
