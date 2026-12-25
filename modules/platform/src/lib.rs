#![deny(unsafe_code)]

mod access_crypto;
mod agent_history_fs;
mod context_bank;
#[cfg(test)]
mod dev_profile_identity;
mod diagnostic_log;
mod directory_browser;
mod docker_desktop;
mod env;
mod fs;
mod host_addresses;
mod keep_awake;
mod launch_target;
mod managed_process;
mod path;
mod piped_process;
mod private_command;
mod private_snapshot;
mod process;
mod process_directory;
mod process_tree;
mod resource_usage;
mod runtime;
mod secure_credentials;
mod shared_entries;
// Catalog orchestration keeps CLI execution and filesystem discovery in
// separate submodules behind this single platform-owned surface.
mod skill_manager;
mod staged_attachment;
mod stale_disposal;
mod terminal_input;
mod watch;
mod workspace_files;
mod zoned_clock;

pub use workspace_files::{
    WORKSPACE_SEARCH_QUERY_LIMIT, WORKSPACE_SEARCH_RESULT_LIMIT, WorkspaceContentState,
    WorkspaceDirectory, WorkspaceFileContent, WorkspaceFileEntry, WorkspaceFileKind,
    WorkspaceFileReader, WorkspaceFileSearch, WorkspaceFileWrite, WorkspaceFileWriteState,
    list_workspace_directory, list_workspace_directory_page, read_workspace_file,
    search_workspace_files, validate_workspace_relative_path, workspace_file_version,
    write_workspace_file,
};
pub use zoned_clock::{ZonedClock, time_zone_is_known, zoned_clock};

pub use access_crypto::{
    access_public_key_valid, access_server_fingerprint, generate_access_nonce,
    generate_pairing_code, pairing_code_digest, verify_access_signature,
};
pub use agent_history_fs::{
    BoundedHistoryFile, BoundedHistoryFileSlices, BoundedHistoryFileWindow,
    discover_bounded_history_files, discover_bounded_history_files_cancellable,
    read_bounded_history_file_after, read_bounded_history_file_slices,
    read_bounded_history_file_window,
};
pub use context_bank::{
    ContextBankCatalog, ContextBankCatalogItem, ContextBankError, ContextBankFile,
    ContextBankFileKind, ContextBankSiblingConflict, context_bank_catalog, read_context_bank_file,
    resolve_context_bank_sibling_conflict, write_context_bank_file,
};
pub use diagnostic_log::BoundedPrivateLog;
pub use directory_browser::{
    BrowsedDirectory, BrowsedDirectoryEntry, BrowsedDirectoryKind, browse_directory,
    default_projects_root, user_home_directory,
};
pub use docker_desktop::docker_desktop_settings_file;
pub use env::{
    LaunchEnvironment, gemini_cli_system_defaults_path, gemini_cli_system_defaults_source_present,
};
pub use fs::{
    SweptDirectory, append_private_line, atomic_replace_file_preserving_permissions,
    atomic_replace_private_file, backup_and_atomic_replace_private_file, clear_directory_files,
    create_private_file, ensure_private_directory, interrupted_replace_leftovers,
    link_or_copy_private_file, plain_file_names_if_present, read_bounded_file,
    read_bounded_file_if_present, read_file_tail_if_present, remove_dir_if_empty,
    remove_file_if_present, runtime_directory, state_directory, sweep_directory_files,
    take_bounded_file, write_mounted_file, write_private_file,
};
pub use host_addresses::host_ipv4_addresses;
pub use keep_awake::{
    KeepAwakeError, KeepAwakeHold, KeepAwakeOverride, KeepAwakeRequest, keep_awake_overrides,
    keep_awake_supported, release_stale_keep_awake,
};
pub use launch_target::{LaunchTargetKind, ResolvedLaunchTarget, resolve_launch_target};
pub use managed_process::{
    DaemonInstanceLease, ManagedProcess, ManagedProcessRecovery, ProcessTreeSignal,
    TrackedProcessLease, acquire_daemon_instance_lease, process_start_identity,
    reap_tracked_managed_processes, recover_tracked_managed_process,
    register_existing_tracked_process, signal_process_tree, spawn_managed_process,
    spawn_resolved_tracked_managed_process, spawn_tracked_managed_process,
    spawn_tracked_managed_process_with_environment, wait_for_process_tree_exit,
};
pub use path::{
    FutureDirectoryIdentity, PathComparisonInput, PathEntryState, canonical_directories_overlap,
    canonical_directory_if_exists, canonical_existing_directory, canonical_existing_directory_path,
    canonical_existing_file_within, existing_directory_comparison_input, future_directory_identity,
    host_requires_long_path_opt_in, normalized_absolute_paths_overlap, null_device_path,
    path_entry_state, resolve_existing_directory_within, sibling_directory_path,
    subprocess_path_argument,
};
pub use piped_process::{PipedProcess, spawn_piped};
pub use private_command::{
    PrivateCommandExit, PrivateCommandFailure, PrivateCommandRequest, run_private_command,
};
pub use private_snapshot::{atomic_replace_private_snapshot, remove_atomic_replace_temporaries};
pub use process::{
    Cancellation, CommandOutcome, CommandOutputTail, CommandProbe, CommandRequest,
    CommandTermination, ResolvedExecutable, current_executable, os_string_from_process_bytes,
    path_from_process_bytes, path_owner, probe_command, process_bytes_from_os_str,
    resolve_executable, run_command, run_command_keeping_tail, sibling_executable,
};
pub use process_directory::process_working_directory;
pub use process_tree::{ProcessTreeGuard, SignalDelivery, attach_process_tree_guard};
pub use resource_usage::{
    RunningProcess, available_memory_bytes, boot_identity, directory_disk_usage, free_disk_bytes,
    own_open_file_count, process_environment_value, process_memory_bytes, running_processes,
    total_memory_bytes,
};
pub use runtime::{
    MonotonicDeadline, current_epoch_ms, default_shell, generate_capability_token,
    generate_opaque_id, generate_opaque_runtime_token, generate_runtime_epoch, generate_uuid_v4,
    posix_hook_command, powershell_or_posix_hook_command, reserve_loopback_port, shell_command,
    shell_command_with_setup_marker, terminate_for_unrecoverable_runtime_stall,
    wait_for_daemon_shutdown_signal, with_jitter,
};
pub use secure_credentials::{
    NativeSecureCredentialStore, PersistentSecureCredentialStore, SecureCredentialError,
    SecureCredentialKey, SecureCredentialStore, SecureSecret, read_external_keychain_password,
};
pub use shared_entries::{
    SharedEntryKind, SharedEntryOutcome, copy_shared_file, link_shared_directory, list_entry_names,
    remove_dangling_link, shared_entry_kind, write_shared_file,
};
pub use skill_manager::{
    SkillAgent, SkillAgentState, SkillAvailability, SkillCatalog, SkillCatalogItem,
    SkillCatalogLocation, SkillCatalogScope, SkillDefinition, SkillManager, SkillManagerError,
    SkillOrigin, SkillPackage, SkillPackageFile, SkillScope,
};
pub use staged_attachment::{
    ResolvedStagedImageAttachment, StagedImageAttachment, prune_staged_image_attachments,
    read_staged_image_attachment, write_staged_image_attachment,
};
pub use stale_disposal::{
    StaleDisposalTargetFacts, inspect_stale_disposal_target, remove_stale_disposal_target_exact,
};
pub use terminal_input::{
    GeneratedTerminalInputError, HeadlessTerminalInputFixtureGuard,
    configure_headless_terminal_input_fixture, generated_terminal_paste_submission_sequence,
    host_uses_bracketed_paste_framing, terminal_paste_input, terminal_paste_submission,
    terminal_paste_submission_sequence,
};
pub use watch::{
    DirectoryWatcher, GitRepositoryWatchChange, watch_directories, watch_directory,
    watch_git_repository_directories,
};

/// npm's per-user Unix bin layout matches the repaired launch PATH. Windows
/// shims use a different layout and remain manually installed for now.
pub fn user_cli_install_prefix() -> Option<std::path::PathBuf> {
    if cfg!(unix) {
        user_home_directory().map(|home| home.join(".local"))
    } else {
        None
    }
}

use std::io;

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("a user-local runtime directory could not be resolved")]
    RuntimeDirectoryUnavailable,
    #[error("spawned process ownership could not be recovered")]
    ProcessOwnershipUncertain,
    #[error("launch target was not found on the provided environment PATH")]
    LaunchTargetNotFound,
    #[error("launch target was found but cannot be launched on this platform")]
    LaunchTargetUnusable,
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[cfg(feature = "test-support")]
pub mod test_support {
    use std::path::{Path, PathBuf};

    pub use crate::secure_credentials::test_support::MemorySecureCredentialStore;
    use crate::{PlatformError, ResolvedExecutable};

    /// From here on this process does not wait for the disk after a write.
    /// Only a crash of the whole machine could tell the difference.
    pub fn skip_disk_waits() {
        crate::fs::skip_disk_waits();
    }

    pub fn resolved_executable(path: &Path) -> Result<ResolvedExecutable, PlatformError> {
        crate::process::resolved_executable_from_path(path)
    }

    /// Fails unless the file and its directory are closed to every other OS
    /// user, where the host expresses that in permission bits.
    pub fn assert_private_file(path: &Path) {
        assert!(path.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(path), 0o600);
            assert_eq!(mode(path.parent().unwrap()), 0o700);
        }
    }

    pub fn create_directory_symlink(target: &Path, link: &Path) -> Result<(), PlatformError> {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link)?;
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(target, link)?;
        Ok(())
    }

    /// Whether `signal_process_tree` can deliver graceful (hangup/terminate)
    /// signals on this OS. Windows reports `GracefulUnsupported`, so callers'
    /// grace phases are skipped there; tests use this fact to select the
    /// matching termination expectations without owning OS conditionals.
    pub fn graceful_tree_signals_supported() -> bool {
        cfg!(unix)
    }

    /// Selects a Windows-valid path component on Windows and the richer
    /// filesystem fixture elsewhere, keeping OS branching inside platform.
    pub fn host_path_component<'a>(windows: &'a str, other: &'a str) -> &'a str {
        #[cfg(windows)]
        {
            let _ = other;
            windows
        }
        #[cfg(not(windows))]
        {
            let _ = windows;
            other
        }
    }

    /// Writes a launchable test CLI using the host's native script mechanism.
    /// Callers provide both bodies so OS branching remains owned by platform.
    pub fn write_cli_fixture(
        directory: &Path,
        name: &str,
        _unix_body: &str,
        _windows_body: &str,
    ) -> Result<PathBuf, PlatformError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let path = directory.join(name);
            std::fs::write(&path, _unix_body)?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
            Ok(path)
        }
        #[cfg(windows)]
        {
            let path = directory.join(format!("{name}.cmd"));
            std::fs::write(&path, _windows_body)?;
            Ok(path)
        }
    }

    /// Like `write_cli_fixture`, for a script that needs its arguments byte by
    /// byte. False where the host has no POSIX shell.
    pub fn write_posix_cli_fixture(directory: &Path, name: &str, body: &str) -> bool {
        cfg!(unix) && write_cli_fixture(directory, name, body, "").is_ok()
    }

    /// Runs a fixture script under a real shell that stays alive for PTY tests.
    /// Unix bodies must keep the process alive themselves (for example, read).
    pub fn persistent_shell_fixture(
        directory: &Path,
        name: &str,
        unix_body: &str,
        windows_body: &str,
    ) -> Result<(String, Vec<String>), PlatformError> {
        let script = write_cli_fixture(directory, name, unix_body, windows_body)?;
        let path = script.display().to_string();
        if cfg!(windows) {
            Ok((
                "cmd.exe".into(),
                vec!["/D".into(), "/Q".into(), "/K".into(), path],
            ))
        } else {
            Ok(("/bin/sh".into(), vec![path]))
        }
    }

    /// Creates an executable-looking but unusable CLI where the host has a
    /// POSIX execute-bit model. Windows has no equivalent fixture here.
    pub fn write_unusable_cli_fixture(directory: &Path, name: &str) -> bool {
        #[cfg(unix)]
        {
            std::fs::write(directory.join(name), "#!/bin/sh\nexit 0\n").is_ok()
        }
        #[cfg(windows)]
        {
            let _ = (directory, name);
            false
        }
    }

    pub fn signal_ignoring_process(ready_file: &Path) -> Option<(String, Vec<String>)> {
        #[cfg(unix)]
        {
            Some((
                "/bin/sh".to_owned(),
                vec![
                    "-c".to_owned(),
                    format!(
                        "trap '' HUP TERM; printf ready > '{}'; while :; do sleep 1; done",
                        ready_file.display()
                    ),
                ],
            ))
        }
        #[cfg(not(unix))]
        {
            let _ = ready_file;
            None
        }
    }

    /// A raw, non-echoing PTY process that records every input byte into
    /// `received` and marks `ready` once raw mode is set. Windows has no
    /// equivalent console fixture, so callers skip there.
    pub fn silent_raw_terminal_process() -> Option<(String, Vec<String>)> {
        #[cfg(unix)]
        {
            Some((
                "/bin/sh".to_owned(),
                vec![
                    "-c".to_owned(),
                    "stty raw -echo; touch ready; exec /bin/cat > received".to_owned(),
                ],
            ))
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    /// Returns a long-lived command that accepts terminal input for
    /// cross-platform orchestration tests. Provider-specific behavior is not
    /// part of this fixture; tests use it only to prove PTY identity/lifetime.
    pub fn persistent_terminal_process() -> (String, Vec<String>) {
        #[cfg(unix)]
        {
            ("/bin/cat".to_owned(), vec![])
        }
        #[cfg(windows)]
        {
            ("cmd.exe".to_owned(), vec!["/Q".to_owned(), "/K".to_owned()])
        }
    }
}

#[cfg(test)]
mod tests;
