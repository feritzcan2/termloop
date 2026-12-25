use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::PlatformError;

/// Returns when what was written survives a power loss.
fn reach_disk(file: &fs::File) -> io::Result<()> {
    if disk_waits_are_skipped() {
        return Ok(());
    }
    file.sync_all()
}

#[cfg(feature = "test-support")]
static SKIP_DISK_WAITS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// For the tests of a crate that writes a lot and only reads it back.
#[cfg(feature = "test-support")]
pub(crate) fn skip_disk_waits() {
    SKIP_DISK_WAITS.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn disk_waits_are_skipped() -> bool {
    #[cfg(feature = "test-support")]
    return SKIP_DISK_WAITS.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "test-support"))]
    false
}

pub fn runtime_directory() -> Result<PathBuf, PlatformError> {
    selected_directory(
        std::env::var_os("TERMLOOP_RUNTIME_DIR").map(PathBuf::from),
        runtime_base_directory(),
        compiled_development_profile(),
        "runtime",
    )
    .ok_or(PlatformError::RuntimeDirectoryUnavailable)
}

fn runtime_base_directory() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|path| path.join("AppData/Local"))
        });
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|path| path.join("Library/Application Support"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            // Match Node's `process.getuid()` so every shipped client discovers
            // the same fallback path even when the shell did not export `UID`.
            #[allow(unsafe_code)]
            let uid = unsafe { libc::geteuid() };
            Some(std::env::temp_dir().join(format!("termloop-next-{uid}")))
        });

    base
}

pub fn state_directory() -> Result<PathBuf, PlatformError> {
    selected_directory(
        std::env::var_os("TERMLOOP_STATE_DIR").map(PathBuf::from),
        state_base_directory(),
        compiled_development_profile(),
        "state",
    )
    .ok_or(PlatformError::RuntimeDirectoryUnavailable)
}

fn state_base_directory() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|path| path.join("AppData/Local"))
        });
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|path| path.join("Library/Application Support"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .map(|path| path.join(".local/state"))
        });

    base
}

fn selected_directory(
    explicit: Option<PathBuf>,
    base: Option<PathBuf>,
    development_profile: Option<&str>,
    profile_leaf: &str,
) -> Option<PathBuf> {
    explicit.or_else(|| {
        base.map(|path| match development_profile {
            Some(profile) => path
                .join("termloop-next/profiles")
                .join(profile)
                .join(profile_leaf),
            None => path.join("termloop-next"),
        })
    })
}

#[cfg(debug_assertions)]
fn compiled_development_profile() -> Option<&'static str> {
    option_env!("TERMLOOP_COMPILED_DEV_PROFILE")
}

#[cfg(not(debug_assertions))]
fn compiled_development_profile() -> Option<&'static str> {
    None
}

/// Ensures a single private directory beneath an already prepared parent.
/// Existing symlinks and non-directories are rejected rather than followed.
pub fn ensure_private_directory(path: &Path) -> Result<(), PlatformError> {
    #[cfg(unix)]
    let mut builder = fs::DirBuilder::new();
    #[cfg(windows)]
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "private directory must not be a link",
        )
        .into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "private directory must not be a reparse point",
            )
            .into());
        }
        harden_private_directory(path)?;
    }
    Ok(())
}

pub fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), PlatformError> {
    let parent = path
        .parent()
        .ok_or(PlatformError::RuntimeDirectoryUnavailable)?;
    fs::create_dir_all(parent)?;

    #[cfg(unix)]
    {
        use std::fs::{OpenOptions, Permissions};
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        fs::set_permissions(parent, Permissions::from_mode(0o700))?;
        let mut options = OpenOptions::new();
        options.create(true).truncate(true).write(true).mode(0o600);
        let mut file = options.open(path)?;
        io::Write::write_all(&mut file, bytes)?;
        reach_disk(&file)?;
    }

    #[cfg(windows)]
    {
        // Private semantics on Windows are enforced explicitly: the parent
        // directory and the file both receive a protected DACL granting full
        // control to only the current process user SID, mirroring unix
        // 0700/0600. A failed ACL application fails the write.
        harden_private_directory(parent)?;
        let file_result = fs::write(path, bytes).map_err(PlatformError::from);
        let hardened = file_result.and_then(|()| harden_private_file(path));
        if let Err(error) = hardened {
            let _ = fs::remove_file(path);
            return Err(error);
        }
    }

    Ok(())
}

/// Adds one line to a private file, which is created when it is missing. A
/// line an interrupted write left half done stays a line of its own. With
/// `durable` the line has reached the disk when this returns.
pub fn append_private_line(path: &Path, line: &[u8], durable: bool) -> Result<(), PlatformError> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let created = !path.exists();
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true).read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(windows)]
    if created {
        harden_private_file(path)?;
    }
    let mut bytes = Vec::with_capacity(line.len() + 2);
    if !created && file.metadata()?.len() > 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0u8];
        file.read_exact(&mut last)?;
        if last != *b"\n" {
            bytes.push(b'\n');
        }
    }
    bytes.extend_from_slice(line);
    bytes.push(b'\n');
    file.write_all(&bytes)?;
    if durable && !disk_waits_are_skipped() {
        file.sync_data()?;
    }
    Ok(())
}

/// Writes a file without secrets into a private directory, readable for
/// whoever is given it there: a container it is mounted into may run as
/// another user.
pub fn write_mounted_file(path: &Path, bytes: &[u8]) -> Result<(), PlatformError> {
    write_private_file(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o644))?;
    }
    Ok(())
}

/// Makes `source` also reachable at the new path `target`, preferring a hard
/// link so both names share one file. Falls back to a private copy across
/// devices. Never replaces an existing entry (reported as `false`), and never
/// follows a symlink at either end. Missing directories below `target_root`
/// are created private.
pub fn link_or_copy_private_file(
    source: &Path,
    target_root: &Path,
    relative: &Path,
) -> Result<bool, PlatformError> {
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "relative path escapes its root",
        )
        .into());
    }
    let metadata = fs::symlink_metadata(source)?;
    if !metadata.is_file() {
        return Err(
            io::Error::new(io::ErrorKind::InvalidInput, "source must be a regular file").into(),
        );
    }
    let target = target_root.join(relative);
    // Existing directories keep the provider's own permissions; only the ones
    // this call creates are private.
    let mut directory = target_root.to_path_buf();
    let prepare = |directory: &Path| match fs::symlink_metadata(directory) {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(PlatformError::from(io::Error::new(
            io::ErrorKind::InvalidInput,
            "target directory must not be a link",
        ))),
        Err(_) => ensure_private_directory(directory),
    };
    prepare(&directory)?;
    for component in relative.parent().into_iter().flat_map(Path::components) {
        directory.push(component);
        prepare(&directory)?;
    }
    if fs::symlink_metadata(&target).is_ok() {
        return Ok(false);
    }
    match fs::hard_link(source, &target) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(_) => {
            let bytes = fs::read(source)?;
            create_private_file(&target, &bytes).map(|()| true)
        }
    }
}

/// Creates one new private file without replacing an existing entry. This is
/// the backup primitive for callers that must preserve the exact pre-mutation
/// bytes before an atomic replacement.
pub fn create_private_file(path: &Path, bytes: &[u8]) -> Result<(), PlatformError> {
    let parent = path
        .parent()
        .ok_or(PlatformError::RuntimeDirectoryUnavailable)?;
    if !parent.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "parent directory is absent").into());
    }

    #[cfg(unix)]
    {
        use std::fs::OpenOptions;
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = OpenOptions::new();
        options.create_new(true).write(true).mode(0o600);
        let mut file = options.open(path)?;
        io::Write::write_all(&mut file, bytes)?;
        reach_disk(&file)?;
    }

    #[cfg(windows)]
    {
        use std::fs::OpenOptions;
        let result = (|| -> Result<(), PlatformError> {
            let mut file = OpenOptions::new().create_new(true).write(true).open(path)?;
            io::Write::write_all(&mut file, bytes)?;
            reach_disk(&file)?;
            harden_private_file(path)
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(path);
            return Err(error);
        }
    }

    Ok(())
}

/// Applies the Windows private-file DACL: protected (no inherited ACEs), full
/// control for only the current process user SID. This is the single Windows
/// counterpart of unix mode 0600 for every platform private-write path.
#[cfg(windows)]
pub(crate) fn harden_private_file(path: &Path) -> Result<(), PlatformError> {
    apply_current_user_only_dacl(path, false)
}

/// Directory counterpart of [`harden_private_file`], mirroring unix mode 0700.
/// New children inherit the same current-user-only access.
#[cfg(windows)]
pub(crate) fn harden_private_directory(path: &Path) -> Result<(), PlatformError> {
    apply_current_user_only_dacl(path, true)
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn apply_current_user_only_dacl(path: &Path, container: bool) -> Result<(), PlatformError> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::TOKEN_QUERY;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: GetCurrentProcess returns the process pseudo-handle, and `token`
    // is writable storage for the opened handle. Success transfers ownership of
    // a real token handle that is closed exactly once below on every path.
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let result = apply_current_user_only_dacl_with_token(token, path, container);
    // SAFETY: `token` is the live handle opened above and is closed exactly once.
    unsafe { CloseHandle(token) };
    result
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn apply_current_user_only_dacl_with_token(
    token: windows_sys::Win32::Foundation::HANDLE,
    path: &Path,
    container: bool,
) -> Result<(), PlatformError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, GENERIC_ALL, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        EXPLICIT_ACCESS_W, NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, SET_ACCESS, SetEntriesInAclW,
        SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
    };
    use windows_sys::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, GetTokenInformation, NO_INHERITANCE,
        PROTECTED_DACL_SECURITY_INFORMATION, SUB_CONTAINERS_AND_OBJECTS_INHERIT, TOKEN_USER,
        TokenUser,
    };

    let mut required: u32 = 0;
    // SAFETY: a size probe with a null buffer and zero length; the API only
    // writes the required byte count into `required`, which is writable.
    unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut required) };
    if required == 0 {
        return Err(io::Error::last_os_error().into());
    }
    // u64 storage guarantees alignment for the TOKEN_USER header.
    let mut buffer = vec![0u64; (required as usize).div_ceil(std::mem::size_of::<u64>())];
    // SAFETY: `buffer` provides at least `required` writable bytes with
    // pointer alignment; success initializes a TOKEN_USER structure (and its
    // trailing SID) inside that buffer.
    let fetched = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            required,
            &mut required,
        )
    };
    if fetched == 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: the successful call above initialized a TOKEN_USER at the start
    // of `buffer`, which is aligned and outlives every use of `user_sid`.
    let token_user = unsafe { &*(buffer.as_ptr() as *const TOKEN_USER) };
    let user_sid = token_user.User.Sid;
    if user_sid.is_null() {
        return Err(io::Error::other("process token reported a null user SID").into());
    }

    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: GENERIC_ALL,
        grfAccessMode: SET_ACCESS,
        grfInheritance: if container {
            SUB_CONTAINERS_AND_OBJECTS_INHERIT
        } else {
            NO_INHERITANCE
        },
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_USER,
            ptstrName: user_sid.cast(),
        },
    };
    let mut acl: *mut ACL = std::ptr::null_mut();
    // SAFETY: exactly one fully initialized entry is passed, the referenced SID
    // lives inside `buffer` for the whole call, and on success `acl` receives a
    // LocalAlloc allocation freed exactly once below.
    let built = unsafe { SetEntriesInAclW(1, &entry, std::ptr::null(), &mut acl) };
    if built != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(built as i32).into());
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` is an owned null-terminated UTF-16 path and `acl` is the
    // valid ACL built above; owner, group, and SACL pointers are null and are
    // not consulted for a DACL-only, protected security operation.
    let applied = unsafe {
        SetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            acl,
            std::ptr::null(),
        )
    };
    // SAFETY: `acl` was allocated by SetEntriesInAclW and is freed exactly once.
    unsafe { LocalFree(acl.cast()) };
    if applied != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(applied as i32).into());
    }
    Ok(())
}

/// Reads one small metadata file without lossy text conversion. Callers own
/// the format; the platform boundary owns the filesystem and size cap.
pub fn read_bounded_file(path: &Path, limit: usize) -> Result<Vec<u8>, PlatformError> {
    let metadata = fs::metadata(path)?;
    if metadata.len() > limit as u64 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "file exceeds read bound").into());
    }
    let bytes = fs::read(path)?;
    if bytes.len() > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "file exceeds read bound").into());
    }
    Ok(bytes)
}

/// Reads the final `limit` bytes of one append-only file. An unbounded read is
/// not an option for a growing provider-authored log, and a leading truncated
/// record is a format concern the caller owns. `None` is the absent fact.
pub fn read_file_tail_if_present(
    path: &Path,
    limit: usize,
) -> Result<Option<Vec<u8>>, PlatformError> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let length = file.metadata()?.len();
    if length > limit as u64 {
        file.seek(SeekFrom::Start(length - limit as u64))?;
    }
    let mut bytes = Vec::new();
    file.take(limit as u64).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

/// Reads one small metadata file that may legitimately not exist yet. `None`
/// is the absent fact, not an error; the caller owns what absence means.
pub fn read_bounded_file_if_present(
    path: &Path,
    limit: usize,
) -> Result<Option<Vec<u8>>, PlatformError> {
    if !path.try_exists()? {
        return Ok(None);
    }
    match read_bounded_file(path, limit) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(PlatformError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Names the plain files directly inside one directory, at most `limit` of
/// them. Non-following and non-recursive: a symlink, nested directory, or any
/// other entry kind is skipped, and a symlinked directory is refused. More
/// than `limit` entries is an error rather than a silently partial answer.
/// `None` is the absent fact.
pub fn plain_file_names_if_present(
    path: &Path,
    limit: usize,
) -> Result<Option<Vec<std::ffi::OsString>>, PlatformError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "listing target is not a plain directory",
        )
        .into());
    }
    let mut names = Vec::new();
    for (observed, entry) in fs::read_dir(path)?.enumerate() {
        if observed >= limit {
            return Err(
                io::Error::new(io::ErrorKind::InvalidData, "listing entry limit exceeded").into(),
            );
        }
        let entry = entry?;
        if entry.file_type()?.is_file() {
            names.push(entry.file_name());
        }
    }
    Ok(Some(names))
}

/// Removes one file, reporting whether it was there. Absence is success: a
/// caller discarding an already-gone file has the outcome it asked for.
pub fn remove_file_if_present(path: &Path) -> Result<bool, PlatformError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Removes one directory only when it is already empty, reporting whether it
/// was removed. Absence and remaining content are both quiet non-removal:
/// callers prune scaffolding directories and treat anything left inside as a
/// reason to keep the directory, not an error.
pub fn remove_dir_if_empty(path: &Path) -> Result<bool, PlatformError> {
    match fs::remove_dir(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// What one bounded directory sweep did. `retained_entries` counts what the
/// sweep refused to touch, which is also why the directory itself can stay.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SweptDirectory {
    pub removed_files: usize,
    pub failures: usize,
    pub retained_entries: usize,
    pub directory_removed: bool,
}

/// One sweep's entry bound. A staging directory holds a handful of files, so a
/// count anywhere near this means the path is not the directory the caller
/// thinks it is.
const SWEEP_ENTRY_LIMIT: usize = 4_096;

/// Removes the plain files directly inside one directory, then the directory
/// itself once nothing is left in it. An absent directory is success with
/// nothing done.
///
/// Non-following and non-recursive on purpose: a symlink, a nested directory,
/// or any other entry kind is counted and left alone, and anything left keeps
/// the directory. Which exact directory may be swept is the caller's policy
/// question; this primitive only refuses to walk anywhere else.
pub fn sweep_directory_files(path: &Path) -> Result<SweptDirectory, PlatformError> {
    let mut swept = clear_directory_files(path)?;
    if swept.retained_entries == 0 && swept.failures == 0 {
        swept.directory_removed = remove_dir_if_empty(path)?;
    }
    Ok(swept)
}

/// [`sweep_directory_files`] for a directory that has to stay: it removes the
/// plain files directly inside and never the directory itself.
pub fn clear_directory_files(path: &Path) -> Result<SweptDirectory, PlatformError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(SweptDirectory::default());
        }
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "sweep target is not a plain directory",
        )
        .into());
    }
    let mut swept = SweptDirectory::default();
    let mut observed = 0usize;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        observed = observed.checked_add(1).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "sweep traversal overflow")
        })?;
        if observed > SWEEP_ENTRY_LIMIT {
            return Err(
                io::Error::new(io::ErrorKind::InvalidData, "sweep entry limit exceeded").into(),
            );
        }
        let entry_path = entry.path();
        let entry_metadata = fs::symlink_metadata(&entry_path)?;
        if entry_metadata.file_type().is_symlink() || !entry_metadata.is_file() {
            swept.retained_entries = swept.retained_entries.saturating_add(1);
            continue;
        }
        match fs::remove_file(&entry_path) {
            Ok(()) => swept.removed_files = swept.removed_files.saturating_add(1),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => swept.failures = swept.failures.saturating_add(1),
        }
    }
    Ok(swept)
}

/// Reads and removes one bounded ephemeral metadata file. The runtime directory
/// has a single daemon owner, so callers can use this as a consume-once handoff
/// without introducing a watcher or polling loop.
pub fn take_bounded_file(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, PlatformError> {
    if !path.try_exists()? {
        return Ok(None);
    }
    let result = read_bounded_file(path, limit);
    let removal = fs::remove_file(path);
    match result {
        Ok(bytes) => {
            removal?;
            Ok(Some(bytes))
        }
        Err(error) => {
            let _ = removal;
            Err(error)
        }
    }
}

pub fn atomic_replace_private_file(path: &Path, bytes: &[u8]) -> Result<(), PlatformError> {
    let parent = path
        .parent()
        .ok_or(PlatformError::RuntimeDirectoryUnavailable)?;
    fs::create_dir_all(parent)?;
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));

    #[cfg(unix)]
    {
        use std::fs::OpenOptions;
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = OpenOptions::new();
        options.create(true).truncate(true).write(true).mode(0o600);
        let mut file = options.open(&temp)?;
        io::Write::write_all(&mut file, bytes)?;
        reach_disk(&file)?;
    }

    #[cfg(windows)]
    {
        // The replacement target carries the explicit current-user-only DACL
        // before it becomes visible under the destination name; a failed ACL
        // application fails the replace.
        let written = fs::write(&temp, bytes)
            .map_err(PlatformError::from)
            .and_then(|()| harden_private_file(&temp));
        if let Err(error) = written {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        fs::rename(&temp, path)?;
    }

    #[cfg(target_os = "windows")]
    {
        if path.exists() {
            if let Err(error) = replace_file_through_transient_holds(path, &temp) {
                remove_replacement_unless_sole_copy(path, &temp);
                return Err(error.into());
            }
        } else {
            fs::rename(&temp, path)?;
        }
        // ReplaceFileW preserves the destination's previous security, so the
        // protected DACL is re-applied to the final name; failure fails the
        // replace rather than leaving a permissive private file.
        harden_private_file(path)?;
    }

    Ok(())
}

/// Atomically replaces one existing ordinary user file while preserving the
/// destination's permissions. This is for Project-owned source/configuration
/// files; private TermLoop state must continue to use
/// [`atomic_replace_private_file`]. Symlinks must be resolved and bounded by
/// the caller before invoking this primitive.
pub fn atomic_replace_file_preserving_permissions(
    path: &Path,
    bytes: &[u8],
) -> Result<(), PlatformError> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "replacement target is not a regular file",
        )
        .into());
    }
    let parent = path
        .parent()
        .ok_or(PlatformError::RuntimeDirectoryUnavailable)?;
    let mut temp_name = path
        .file_name()
        .ok_or(PlatformError::RuntimeDirectoryUnavailable)?
        .to_os_string();
    temp_name.push(format!(".termloop-tmp-{}", crate::generate_opaque_id()));
    let temp = parent.join(temp_name);

    #[cfg(unix)]
    {
        use std::fs::OpenOptions;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut options = OpenOptions::new();
        options
            .create_new(true)
            .write(true)
            .mode(metadata.permissions().mode());
        let mut file = options.open(&temp)?;
        if let Err(error) = io::Write::write_all(&mut file, bytes)
            .and_then(|()| file.set_permissions(metadata.permissions()))
            .and_then(|()| reach_disk(&file))
        {
            let _ = fs::remove_file(&temp);
            return Err(error.into());
        }
    }

    #[cfg(windows)]
    {
        use std::fs::OpenOptions;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)?;
        if let Err(error) = io::Write::write_all(&mut file, bytes).and_then(|()| reach_disk(&file))
        {
            let _ = fs::remove_file(&temp);
            return Err(error.into());
        }
    }

    #[cfg(not(target_os = "windows"))]
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error.into());
    }

    #[cfg(target_os = "windows")]
    if let Err(error) = replace_file_through_transient_holds(path, &temp) {
        remove_replacement_unless_sole_copy(path, &temp);
        return Err(error.into());
    }

    Ok(())
}

/// Delays between `ReplaceFileW` attempts, about 1.3 seconds in total.
#[cfg(windows)]
const TRANSIENT_HOLD_RETRY_DELAYS_MS: [u64; 7] = [10, 20, 40, 80, 160, 320, 640];

/// Replaces `destination` with `replacement`, retrying while another process
/// such as an antivirus scanner or the search indexer briefly holds the
/// destination open. Those refusals leave both files under their original
/// names, so a retry is safe. When `ReplaceFileW` has already moved the
/// destination aside but cannot move the replacement in, the destination name
/// is empty and the replacement is the only current copy, so it is renamed
/// into place instead. Every other failure returns immediately.
#[cfg(windows)]
fn replace_file_through_transient_holds(destination: &Path, replacement: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_UNABLE_TO_MOVE_REPLACEMENT,
        ERROR_UNABLE_TO_MOVE_REPLACEMENT_2, ERROR_UNABLE_TO_REMOVE_REPLACED,
    };
    use windows_sys::Win32::Storage::FileSystem::{REPLACEFILE_WRITE_THROUGH, ReplaceFileW};

    let destination_path = destination;
    let replacement_path = replacement;
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let replacement: Vec<u16> = replacement
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut delays = TRANSIENT_HOLD_RETRY_DELAYS_MS.iter();
    loop {
        // SAFETY: Both owned buffers are null-terminated UTF-16 paths and live
        // for the duration of ReplaceFileW. Optional pointer arguments are null.
        #[allow(unsafe_code)]
        let replaced = unsafe {
            ReplaceFileW(
                destination.as_ptr(),
                replacement.as_ptr(),
                std::ptr::null(),
                REPLACEFILE_WRITE_THROUGH,
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if replaced != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if matches!(
            error.raw_os_error().map(|code| code as u32),
            Some(ERROR_UNABLE_TO_MOVE_REPLACEMENT | ERROR_UNABLE_TO_MOVE_REPLACEMENT_2)
        ) && !destination_path.exists()
        {
            return move_replacement_into_place(destination_path, replacement_path);
        }
        let transient = matches!(
            error.raw_os_error().map(|code| code as u32),
            Some(ERROR_UNABLE_TO_REMOVE_REPLACED | ERROR_SHARING_VIOLATION | ERROR_ACCESS_DENIED)
        );
        match delays.next() {
            Some(delay) if transient => {
                std::thread::sleep(std::time::Duration::from_millis(*delay))
            }
            _ => return Err(error),
        }
    }
}

/// Finishes a `ReplaceFileW` that moved the destination aside but not the
/// replacement in, retrying while the replacement is briefly held open.
#[cfg(windows)]
fn move_replacement_into_place(destination: &Path, replacement: &Path) -> io::Result<()> {
    let mut delays = TRANSIENT_HOLD_RETRY_DELAYS_MS.iter();
    loop {
        match fs::rename(replacement, destination) {
            Ok(()) => return Ok(()),
            Err(error) => match delays.next() {
                Some(delay) => std::thread::sleep(std::time::Duration::from_millis(*delay)),
                None => return Err(error),
            },
        }
    }
}

/// Discards a failed replacement unless the destination is gone, in which case
/// the replacement holds the only current bytes and is kept for recovery by
/// [`interrupted_replace_leftovers`].
#[cfg(windows)]
fn remove_replacement_unless_sole_copy(destination: &Path, replacement: &Path) {
    if destination.exists() {
        let _ = fs::remove_file(replacement);
    }
}

/// Lists the sibling files an interrupted [`atomic_replace_private_file`] of
/// `path` can leave behind: its own `<stem>.tmp-<pid>` replacement and the
/// `<name>~RF<hex>.TMP` copy `ReplaceFileW` moves the previous file to. Callers
/// consult these only when `path` itself is missing, and must validate each
/// candidate's contents, since a replacement can also be partially written.
pub fn interrupted_replace_leftovers(path: &Path) -> io::Result<Vec<PathBuf>> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(Vec::new());
    };
    let name = name.to_string_lossy().into_owned();
    let temp_prefix = path
        .with_extension("tmp-")
        .file_name()
        .map(|prefix| prefix.to_string_lossy().into_owned())
        .unwrap_or_default();
    let backup_prefix = format!("{name}~RF");
    let entries = match fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut leftovers = Vec::new();
    for entry in entries {
        let entry = entry?;
        let entry_name = entry.file_name().to_string_lossy().into_owned();
        let own_temp = entry_name
            .strip_prefix(&temp_prefix)
            .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|byte| byte.is_ascii_digit()));
        let replace_backup = entry_name
            .strip_prefix(&backup_prefix)
            .and_then(|rest| rest.strip_suffix(".TMP"))
            .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
        if (own_temp || replace_backup) && entry.file_type()?.is_file() {
            leftovers.push(entry.path());
        }
    }
    leftovers.sort();
    Ok(leftovers)
}

/// Creates an exclusive private sibling backup and atomically replaces the
/// source only while its complete bytes still equal the caller's observation.
/// The returned backup is intentionally retained after success.
pub fn backup_and_atomic_replace_private_file(
    path: &Path,
    expected_original: &[u8],
    replacement: &[u8],
) -> Result<PathBuf, PlatformError> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "replacement target is not a regular file",
        )
        .into());
    }
    if read_bounded_file(path, expected_original.len())? != expected_original {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "replacement target changed after inspection",
        )
        .into());
    }

    let parent = path
        .parent()
        .ok_or(PlatformError::RuntimeDirectoryUnavailable)?;
    let mut backup_name = path
        .file_name()
        .ok_or(PlatformError::RuntimeDirectoryUnavailable)?
        .to_os_string();
    backup_name.push(format!(".termloop-backup-{}", crate::generate_opaque_id()));
    let backup = parent.join(backup_name);
    create_private_file(&backup, expected_original)?;

    // Close the backup before the final compare. A provider writer that moved
    // after the first observation is refused rather than silently omitted from
    // either the backup or the replacement.
    if read_bounded_file(path, expected_original.len())? != expected_original {
        let _ = fs::remove_file(&backup);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "replacement target changed while creating its backup",
        )
        .into());
    }
    // Keep the complete backup when replacement fails: it is the only
    // artifact the caller can use to recover from an ambiguous host error.
    atomic_replace_private_file(path, replacement)?;
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::selected_directory;
    use std::path::PathBuf;

    #[test]
    fn writes_wait_for_the_disk_unless_a_test_says_otherwise() {
        assert!(!super::disk_waits_are_skipped());
    }

    #[cfg(unix)]
    #[test]
    fn a_mounted_file_is_readable_for_others_in_a_private_directory() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!(
            "termloop-mounted-file-{}",
            crate::generate_opaque_id()
        ));
        let path = directory.join("proxy.conf");
        super::write_mounted_file(&path, b"first").unwrap();
        super::write_mounted_file(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        let mode = |path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o644);
        assert_eq!(mode(&directory), 0o700);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn an_added_line_stands_alone_after_an_interrupted_one() {
        let directory = std::env::temp_dir().join(format!(
            "termloop-append-line-{}",
            crate::generate_opaque_id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("lines");
        super::append_private_line(&path, b"one", true).unwrap();
        super::append_private_line(&path, b"two", false).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"one\ntwo\n");
        std::fs::write(&path, b"one\ntw").unwrap();
        super::append_private_line(&path, b"three", true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"one\ntw\nthree\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let fresh = directory.join("fresh");
            super::append_private_line(&fresh, b"x", false).unwrap();
            let mode = std::fs::metadata(&fresh).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn backup_and_replace_retains_exact_original_bytes() {
        let root = std::env::temp_dir().join(format!(
            "termloop-backup-replace-{}-{}",
            std::process::id(),
            crate::current_epoch_ms()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("rollout.jsonl");
        let original = b"original\nbytes\n";
        let replacement = b"repaired\nbytes\n";
        std::fs::write(&path, original).unwrap();

        let backup =
            super::backup_and_atomic_replace_private_file(&path, original, replacement).unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), replacement);
        assert_eq!(std::fs::read(&backup).unwrap(), original);
        assert_eq!(backup.parent(), path.parent());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn plain_file_listing_is_bounded_and_skips_other_entry_kinds() {
        let root = std::env::temp_dir().join(format!(
            "termloop-plain-files-{}-{}",
            std::process::id(),
            crate::current_epoch_ms()
        ));
        assert!(
            super::plain_file_names_if_present(&root, 8)
                .unwrap()
                .is_none()
        );
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(root.join("a.json"), b"{}").unwrap();
        std::fs::write(root.join("b.key"), b"k").unwrap();

        let mut names = super::plain_file_names_if_present(&root, 8)
            .unwrap()
            .unwrap();
        names.sort();
        assert_eq!(names, ["a.json", "b.key"]);
        assert!(super::plain_file_names_if_present(&root, 2).is_err());
        assert!(super::plain_file_names_if_present(&root.join("a.json"), 8).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_empty_dir_removal_reports_removed_and_keeps_occupied_or_absent_dirs() {
        let root = std::env::temp_dir().join(format!(
            "termloop-remove-dir-{}-{}",
            std::process::id(),
            crate::current_epoch_ms()
        ));
        let empty = root.join("empty");
        let occupied = root.join("occupied");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::create_dir_all(&occupied).unwrap();
        std::fs::write(occupied.join("keep.json"), b"{}").unwrap();

        assert!(super::remove_dir_if_empty(&empty).unwrap());
        assert!(!empty.exists());
        assert!(!super::remove_dir_if_empty(&empty).unwrap());
        assert!(!super::remove_dir_if_empty(&occupied).unwrap());
        assert!(occupied.join("keep.json").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_sweep_takes_the_plain_files_and_stops_at_anything_else() {
        let root = std::env::temp_dir().join(format!(
            "termloop-sweep-{}-{}",
            std::process::id(),
            crate::current_epoch_ms()
        ));
        let staged = root.join("staged");
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(staged.join("playbook.json"), b"{}").unwrap();
        std::fs::write(staged.join("stray.txt"), b"anything").unwrap();

        // Clearing takes the files alone.
        let kept = root.join("kept");
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join("run.conf"), b"").unwrap();
        let cleared = super::clear_directory_files(&kept).unwrap();
        assert_eq!(cleared.removed_files, 1);
        assert!(!cleared.directory_removed);
        assert_eq!(std::fs::read_dir(&kept).unwrap().count(), 0);

        // Every plain file goes, including one the staging flow never wrote,
        // and the emptied directory goes with them.
        let swept = super::sweep_directory_files(&staged).unwrap();
        assert_eq!(swept.removed_files, 2);
        assert_eq!(swept.retained_entries, 0);
        assert!(swept.directory_removed);
        assert!(!staged.exists());

        // An absent directory is success with nothing done.
        assert_eq!(
            super::sweep_directory_files(&staged).unwrap(),
            super::SweptDirectory::default()
        );

        // A nested directory is never walked, and what it holds keeps its
        // parent.
        std::fs::create_dir_all(staged.join("nested")).unwrap();
        std::fs::write(staged.join("nested").join("keep.json"), b"{}").unwrap();
        std::fs::write(staged.join("go.json"), b"{}").unwrap();
        let swept = super::sweep_directory_files(&staged).unwrap();
        assert_eq!(swept.removed_files, 1);
        assert_eq!(swept.retained_entries, 1);
        assert!(!swept.directory_removed);
        assert!(staged.join("nested").join("keep.json").exists());

        // A file target is refused rather than treated as a directory.
        let file = root.join("plain.json");
        std::fs::write(&file, b"{}").unwrap();
        assert!(super::sweep_directory_files(&file).is_err());
        assert!(file.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn backup_and_replace_refuses_a_stale_observation() {
        let root = std::env::temp_dir().join(format!(
            "termloop-backup-stale-{}-{}",
            std::process::id(),
            crate::current_epoch_ms()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("rollout.jsonl");
        std::fs::write(&path, b"newer").unwrap();

        assert!(
            super::backup_and_atomic_replace_private_file(&path, b"older", b"replacement").is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"newer");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_tail_read_returns_the_final_bytes_of_a_growing_file() {
        let root = std::env::temp_dir().join(format!(
            "termloop-tail-{}-{}",
            std::process::id(),
            crate::current_epoch_ms()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("transcript.jsonl");

        assert_eq!(super::read_file_tail_if_present(&path, 16).unwrap(), None);

        std::fs::write(&path, b"first\nsecond\nthird\n").unwrap();
        assert_eq!(
            super::read_file_tail_if_present(&path, 1024).unwrap(),
            Some(b"first\nsecond\nthird\n".to_vec())
        );
        // Above the bound the read starts mid-record; the caller drops that
        // leading partial line rather than the platform guessing a format.
        assert_eq!(
            super::read_file_tail_if_present(&path, 12).unwrap(),
            Some(b"econd\nthird\n".to_vec())
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn private_writes_apply_a_protected_current_user_only_dacl() {
        let root = std::env::temp_dir().join(format!(
            "termloop-private-acl-{}-{}",
            std::process::id(),
            crate::current_epoch_ms()
        ));
        let path = root.join("private/record.json");
        super::write_private_file(&path, br#"{"version":1}"#).unwrap();
        assert_protected_single_ace_dacl(&path);
        assert_protected_single_ace_dacl(path.parent().unwrap());

        super::atomic_replace_private_file(&path, br#"{"version":2}"#).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), br#"{"version":2}"#);
        assert_protected_single_ace_dacl(&path);

        let log_path = root.join("private/diagnostic.log");
        let log = crate::BoundedPrivateLog::open(&log_path, 4096).unwrap();
        log.append_line("fixture").unwrap();
        assert_protected_single_ace_dacl(&log_path);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn interrupted_replace_leftovers_lists_only_the_targets_own_siblings() {
        let root = std::env::temp_dir().join(format!(
            "termloop-replace-leftovers-{}-{}",
            std::process::id(),
            crate::current_epoch_ms()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("state.v1.json");
        for name in [
            "state.v1.tmp-25868",
            "state.v1.json~RF44e0232.TMP",
            "state.v1.tmp-",
            "state.v1.tmp-12ab",
            "state.v1.json~RFzz.TMP",
            "other.v1.tmp-1",
            "terminal-grids.json~RF1.TMP",
        ] {
            std::fs::write(root.join(name), b"{}").unwrap();
        }

        let leftovers = super::interrupted_replace_leftovers(&path).unwrap();

        assert_eq!(
            leftovers,
            vec![
                root.join("state.v1.json~RF44e0232.TMP"),
                root.join("state.v1.tmp-25868"),
            ]
        );
        assert!(
            super::interrupted_replace_leftovers(&root.join("missing/state.v1.json"))
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn atomic_replace_waits_out_a_reader_that_briefly_blocks_deletion() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

        let root = std::env::temp_dir().join(format!(
            "termloop-replace-hold-{}-{}",
            std::process::id(),
            crate::current_epoch_ms()
        ));
        let path = root.join("state.json");
        super::atomic_replace_private_file(&path, b"first").unwrap();
        // Like an antivirus scan, this handle refuses FILE_SHARE_DELETE.
        let holder = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&path)
            .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            drop(holder);
        });

        super::atomic_replace_private_file(&path, b"second").unwrap();
        release.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert_protected_single_ace_dacl(&path);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[allow(unsafe_code)]
    fn assert_protected_single_ace_dacl(path: &std::path::Path) {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
        use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
        use windows_sys::Win32::Security::{
            ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, PSECURITY_DESCRIPTOR,
            SE_DACL_PROTECTED, SECURITY_DESCRIPTOR_CONTROL,
        };

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `wide` is an owned null-terminated UTF-16 path and both out
        // pointers are writable; success hands over one LocalAlloc descriptor
        // that is freed exactly once below.
        let status = unsafe {
            GetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut dacl,
                std::ptr::null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(status, ERROR_SUCCESS);
        assert!(!dacl.is_null());
        let mut control: SECURITY_DESCRIPTOR_CONTROL = 0;
        let mut revision: u32 = 0;
        // SAFETY: `descriptor` is the valid descriptor returned above and both
        // out parameters are writable.
        let control_read =
            unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) };
        // SAFETY: `dacl` points into the live descriptor allocation above.
        let ace_count = unsafe { (*dacl).AceCount };
        // SAFETY: `descriptor` was allocated by GetNamedSecurityInfoW and is
        // freed exactly once.
        unsafe { LocalFree(descriptor) };
        assert_ne!(control_read, 0);
        assert_ne!(
            control & SE_DACL_PROTECTED,
            0,
            "DACL must be protected against inherited ACEs"
        );
        // Windows may split a container's effective and inheritable grant
        // into two ACEs. Files remain a single ACE; directories may use either
        // representation while still carrying only our one explicit trustee.
        let expected = if path.is_dir() { 1..=2 } else { 1..=1 };
        assert!(
            expected.contains(&ace_count),
            "unexpected private DACL ACE count {ace_count} for {path:?}"
        );
    }

    #[test]
    fn explicit_directory_wins_over_compiled_profile() {
        assert_eq!(
            selected_directory(
                Some(PathBuf::from("/explicit")),
                Some(PathBuf::from("/base")),
                Some("feature-abcd"),
                "state",
            ),
            Some(PathBuf::from("/explicit"))
        );
    }

    #[test]
    fn linked_profile_and_primary_defaults_are_distinct() {
        assert_eq!(
            selected_directory(
                None,
                Some(PathBuf::from("/base")),
                Some("feature-abcd"),
                "runtime",
            ),
            Some(PathBuf::from(
                "/base/termloop-next/profiles/feature-abcd/runtime"
            ))
        );
        assert_eq!(
            selected_directory(None, Some(PathBuf::from("/base")), None, "runtime"),
            Some(PathBuf::from("/base/termloop-next"))
        );
    }
}
