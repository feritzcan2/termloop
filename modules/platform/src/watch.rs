use std::io;
use std::path::{Path, PathBuf};

use crate::PlatformError;

/// Owns one recursive filesystem watcher. Dropping it unregisters the OS
/// handle; callbacks carry no path data across the platform boundary.
pub struct DirectoryWatcher {
    _watcher: notify::RecommendedWatcher,
}

impl std::fmt::Debug for DirectoryWatcher {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DirectoryWatcher")
            .finish_non_exhaustive()
    }
}

pub fn watch_directory(
    path: &Path,
    on_change: impl Fn() + Send + Sync + 'static,
) -> Result<DirectoryWatcher, PlatformError> {
    watch_directories(&[path.to_path_buf()], on_change)
}

pub fn watch_directories(
    paths: &[PathBuf],
    on_change: impl Fn() + Send + Sync + 'static,
) -> Result<DirectoryWatcher, PlatformError> {
    use notify::Watcher;
    let callback = std::sync::Arc::new(on_change);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok() {
            callback();
        }
    })
    .map_err(|error| io::Error::other(error.to_string()))?;
    for path in paths {
        watcher
            .watch(path, notify::RecursiveMode::Recursive)
            .map_err(|error| io::Error::other(error.to_string()))?;
    }
    Ok(DirectoryWatcher { _watcher: watcher })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GitRepositoryWatchChange {
    pub git_configuration_or_ref_changed: bool,
    pub branch_ref_or_config_changed: bool,
}

/// Reuses one recursive watcher for worktree health and Git-host projection
/// demand while keeping filesystem event/path interpretation in platform.
pub fn watch_git_repository_directories(
    worktree_root: &Path,
    repository_common_dir: &Path,
    on_change: impl Fn(GitRepositoryWatchChange) + Send + Sync + 'static,
) -> Result<DirectoryWatcher, PlatformError> {
    use notify::Watcher;
    let callback = std::sync::Arc::new(on_change);
    let worktree_git = worktree_root.join(".git");
    let common_dir = repository_common_dir.to_path_buf();
    let admin = WorktreeAdministration::resolve(worktree_root, repository_common_dir);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        // Every linked worktree shares one common directory. Without this
        // filter an object write or another worktree's index refresh would
        // re-observe every watched worktree of the repository at once.
        let branch_ref_or_config_changed = event
            .paths
            .iter()
            .any(|path| branch_commit_event_is_relevant(path, &common_dir));
        if !branch_ref_or_config_changed
            && !event.paths.is_empty()
            && !event
                .paths
                .iter()
                .any(|path| event_affects_worktree(path, &common_dir, &admin))
        {
            return;
        }
        let git_configuration_or_ref_changed = event
            .paths
            .iter()
            .any(|path| git_repository_event_is_relevant(path, &worktree_git, &common_dir));
        callback(GitRepositoryWatchChange {
            git_configuration_or_ref_changed,
            branch_ref_or_config_changed,
        });
    })
    .map_err(|error| io::Error::other(error.to_string()))?;
    watcher
        .watch(worktree_root, notify::RecursiveMode::Recursive)
        .map_err(|error| io::Error::other(error.to_string()))?;
    watcher
        .watch(repository_common_dir, notify::RecursiveMode::Recursive)
        .map_err(|error| io::Error::other(error.to_string()))?;
    Ok(DirectoryWatcher { _watcher: watcher })
}

/// Which administrative directory inside the common directory belongs to the
/// watched worktree. `Unknown` keeps every common-directory event relevant.
#[derive(Debug, Clone, PartialEq, Eq)]
enum WorktreeAdministration {
    Main,
    Linked(std::ffi::OsString),
    Unknown,
}

impl WorktreeAdministration {
    fn resolve(worktree_root: &Path, common_dir: &Path) -> Self {
        let dot_git = worktree_root.join(".git");
        let Ok(metadata) = std::fs::symlink_metadata(&dot_git) else {
            return Self::Unknown;
        };
        if metadata.is_dir() {
            return if dot_git == common_dir {
                Self::Main
            } else {
                Self::Unknown
            };
        }
        if !metadata.is_file() || metadata.len() > 4096 {
            return Self::Unknown;
        }
        std::fs::read_to_string(&dot_git)
            .ok()
            .and_then(|contents| Self::from_gitdir_file(&contents, worktree_root, common_dir))
            .unwrap_or(Self::Unknown)
    }

    fn from_gitdir_file(contents: &str, worktree_root: &Path, common_dir: &Path) -> Option<Self> {
        let gitdir = contents.lines().next()?.strip_prefix("gitdir:")?.trim();
        let gitdir = worktree_root.join(gitdir);
        let mut components = gitdir.strip_prefix(common_dir).ok()?.components();
        if components.next()?.as_os_str() != "worktrees" {
            return None;
        }
        let name = components.next()?.as_os_str().to_owned();
        components.next().is_none().then_some(Self::Linked(name))
    }
}

/// Whether a filesystem event can change the watched worktree's health. Events
/// outside the common directory are worktree content (or an unrecognized
/// spelling) and always count.
fn event_affects_worktree(path: &Path, common_dir: &Path, admin: &WorktreeAdministration) -> bool {
    let Ok(relative) = path.strip_prefix(common_dir) else {
        return true;
    };
    let mut components = relative.components();
    let Some(first) = components
        .next()
        .and_then(|value| value.as_os_str().to_str())
    else {
        return true;
    };
    match first {
        // Shared state every worktree reads: upstream refs, ignore rules,
        // configuration, and submodule repositories.
        "config" | "config.worktree" | "packed-refs" | "refs" | "info" | "modules" => true,
        // Object writes and reflogs accompany a ref, HEAD, or index change
        // that is reported on its own.
        "objects" | "logs" => false,
        "worktrees" => match admin {
            WorktreeAdministration::Linked(name) => components
                .next()
                .is_none_or(|value| value.as_os_str() == name.as_os_str()),
            WorktreeAdministration::Main => false,
            WorktreeAdministration::Unknown => true,
        },
        // Root-level HEAD, index, and operation markers belong to the main
        // worktree only.
        _ => !matches!(admin, WorktreeAdministration::Linked(_)),
    }
}

fn branch_commit_event_is_relevant(path: &Path, common_dir: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(common_dir) else {
        return false;
    };
    let mut components = relative.components();
    let Some(first) = components
        .next()
        .and_then(|value| value.as_os_str().to_str())
    else {
        return false;
    };
    if matches!(first, "config" | "config.worktree" | "packed-refs" | "refs") {
        return true;
    }
    first == "worktrees"
        && components.next().is_some()
        && components
            .next()
            .is_some_and(|value| value.as_os_str() == "config.worktree")
        && components.next().is_none()
}

fn git_repository_event_is_relevant(path: &Path, worktree_git: &Path, common_dir: &Path) -> bool {
    if path == worktree_git || path.starts_with(worktree_git) {
        return true;
    }
    let Ok(relative) = path.strip_prefix(common_dir) else {
        return false;
    };
    let Some(first) = relative.components().next() else {
        return false;
    };
    matches!(
        first.as_os_str().to_str(),
        Some("config" | "config.worktree" | "HEAD" | "packed-refs" | "refs" | "worktrees")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;

    #[test]
    fn directory_watcher_reports_changes_and_drop_unregisters_the_handle() {
        let directory = std::env::temp_dir().join(format!(
            "termloop-watch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let watcher = watch_directory(&directory, move || {
            let _ = sender.send(());
        })
        .unwrap();
        fs::write(directory.join("change"), b"changed").unwrap();
        receiver.recv_timeout(Duration::from_secs(3)).unwrap();
        drop(watcher);
        // Backends may split one write into several asynchronously delivered
        // events, including callbacks already queued while the watcher handle
        // is being unregistered. Drain those pre-drop callbacks only after the
        // handle is gone so they cannot be mistaken for an event produced by
        // the write below.
        while receiver.recv_timeout(Duration::from_millis(300)).is_ok() {}
        fs::write(directory.join("after-drop"), b"changed").unwrap();
        assert!(receiver.recv_timeout(Duration::from_millis(300)).is_err());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn shared_common_directory_events_reach_only_the_worktree_they_affect() {
        let common = PathBuf::from("/tmp/repository/.git");
        let linked = WorktreeAdministration::from_gitdir_file(
            "gitdir: /tmp/repository/.git/worktrees/task-a\n",
            Path::new("/tmp/task-a"),
            &common,
        )
        .unwrap();
        assert_eq!(linked, WorktreeAdministration::Linked("task-a".into()));
        let main = WorktreeAdministration::Main;

        let unknown = WorktreeAdministration::Unknown;

        for (path, linked_expected, main_expected, unknown_expected) in [
            ("/tmp/task-a/src/main.rs", true, true, true),
            ("/tmp/repository/src/main.rs", true, true, true),
            (
                "/tmp/repository/.git/worktrees/task-a/index",
                true,
                false,
                true,
            ),
            (
                "/tmp/repository/.git/worktrees/task-a/HEAD",
                true,
                false,
                true,
            ),
            (
                "/tmp/repository/.git/worktrees/task-b/index",
                false,
                false,
                true,
            ),
            ("/tmp/repository/.git/objects/ab/cdef", false, false, false),
            ("/tmp/repository/.git/logs/HEAD", false, false, false),
            ("/tmp/repository/.git/index", false, true, true),
            ("/tmp/repository/.git/HEAD", false, true, true),
            (
                "/tmp/repository/.git/refs/remotes/origin/main",
                true,
                true,
                true,
            ),
            ("/tmp/repository/.git/packed-refs", true, true, true),
            ("/tmp/repository/.git/config", true, true, true),
            ("/tmp/repository/.git/info/exclude", true, true, true),
            ("/tmp/repository/.git", true, true, true),
            ("/tmp/repository/.git/worktrees", true, false, true),
        ] {
            let path = Path::new(path);
            assert_eq!(
                event_affects_worktree(path, &common, &linked),
                linked_expected,
                "linked {path:?}"
            );
            assert_eq!(
                event_affects_worktree(path, &common, &main),
                main_expected,
                "main {path:?}"
            );
            assert_eq!(
                event_affects_worktree(path, &common, &unknown),
                unknown_expected,
                "unknown {path:?}"
            );
        }
    }

    #[test]
    fn worktree_administration_resolves_main_and_linked_checkouts_from_disk() {
        let root = std::env::temp_dir().join(format!(
            "termloop-watch-admin-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let main = root.join("repository");
        let common = main.join(".git");
        let linked = root.join("task");
        fs::create_dir_all(common.join("worktrees/task")).unwrap();
        fs::create_dir_all(&linked).unwrap();
        fs::write(
            linked.join(".git"),
            format!("gitdir: {}\n", common.join("worktrees/task").display()),
        )
        .unwrap();

        assert_eq!(
            WorktreeAdministration::resolve(&main, &common),
            WorktreeAdministration::Main
        );
        assert_eq!(
            WorktreeAdministration::resolve(&linked, &common),
            WorktreeAdministration::Linked("task".into())
        );
        assert_eq!(
            WorktreeAdministration::resolve(&root.join("missing"), &common),
            WorktreeAdministration::Unknown
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unrecognized_gitdir_files_keep_every_common_directory_event() {
        let common = PathBuf::from("/tmp/repository/.git");
        let root = Path::new("/tmp/task");
        for contents in [
            "",
            "not a gitdir file",
            "gitdir: /elsewhere/.git/worktrees/task",
            "gitdir: /tmp/repository/.git/modules/sub",
            "gitdir: /tmp/repository/.git/worktrees",
            "gitdir: /tmp/repository/.git/worktrees/task/extra",
        ] {
            assert_eq!(
                WorktreeAdministration::from_gitdir_file(contents, root, &common),
                None,
                "{contents:?}"
            );
        }
    }

    #[test]
    fn git_repository_events_distinguish_worktree_content_from_git_metadata() {
        let worktree = PathBuf::from("/tmp/worktree");
        let common = PathBuf::from("/tmp/repository/.git");
        assert!(!git_repository_event_is_relevant(
            &worktree.join("src/main.rs"),
            &worktree.join(".git"),
            &common,
        ));
        assert!(git_repository_event_is_relevant(
            &common.join("config"),
            &worktree.join(".git"),
            &common,
        ));
        assert!(git_repository_event_is_relevant(
            &common.join("refs/heads/main"),
            &worktree.join(".git"),
            &common,
        ));
        let main_git = PathBuf::from("/tmp/repository/.git");
        assert!(!branch_commit_event_is_relevant(
            &main_git.join("index"),
            &main_git,
        ));
        assert!(!branch_commit_event_is_relevant(
            &main_git.join("logs/refs/heads/main"),
            &main_git,
        ));
        for relevant in [
            main_git.join("config"),
            main_git.join("packed-refs"),
            main_git.join("refs/heads/main"),
            main_git.join("refs/remotes/origin/main"),
            main_git.join("worktrees/task/config.worktree"),
        ] {
            assert!(branch_commit_event_is_relevant(&relevant, &main_git));
        }
    }
}
