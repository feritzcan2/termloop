//! What the machine, this process, and other processes use right now, read
//! with system calls or from `/proc` and never by starting a program. A host
//! that does not say answers `None`, which is not the same as zero.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// One running process of this machine that this user may look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningProcess {
    pub process_id: u32,
    pub parent_id: u32,
    /// Together with the id and [`boot_identity`], names exactly this process:
    /// a later one with the same id has another. Only for comparing.
    pub started: u64,
    /// The short name of its program, never its arguments.
    pub name: String,
}

/// Every running process this user may look at, except ended ones nobody
/// waited for.
pub fn running_processes() -> Option<Vec<RunningProcess>> {
    host::running_processes()
}

/// One variable of the environment a process of this user was started with, for
/// telling whose it is once its parent is gone. `None` also when the system
/// keeps it to itself, as macOS does for its own programs.
pub fn process_environment_value(process_id: u32, name: &str) -> Option<String> {
    let environment = host::process_environment(process_id)?;
    environment
        .split(|byte| *byte == 0)
        .find_map(|entry| entry.strip_prefix(name.as_bytes())?.strip_prefix(b"="))
        .and_then(|value| String::from_utf8(value.to_vec()).ok())
}

/// What a process keeps in memory: on macOS its footprint, as Activity Monitor
/// shows it; on Linux its resident memory.
pub fn process_memory_bytes(process_id: u32) -> Option<u64> {
    host::process_memory_bytes(process_id)
}

/// Files, sockets and pipes this very process has open.
pub fn own_open_file_count() -> Option<u64> {
    host::own_open_file_count()
}

/// Memory programs could still get without the machine running short. What the
/// system uses only as a cache counts as free.
pub fn available_memory_bytes() -> Option<u64> {
    host::available_memory_bytes()
}

/// All memory the machine has.
pub fn total_memory_bytes() -> Option<u64> {
    host::total_memory_bytes()
}

/// Space this user may still fill on the disk that holds `path`.
pub fn free_disk_bytes(path: &Path) -> Option<u64> {
    host::free_disk_bytes(path)
}

/// Differs after a restart of the machine where [`RunningProcess::started`]
/// counts from there; empty where it does not.
pub fn boot_identity() -> String {
    host::boot_identity()
}

/// The disk space of everything below `directory`, and what each of `parts` has
/// of it: folders below it with the same spelling, `None` for one not found.
/// Links are not followed, a file with several names counts once, and other
/// disks mounted below it do not count. `None` when it is more than
/// `entries_max` or not done before `deadline`: half a size would look like a
/// small one.
pub fn directory_disk_usage(
    directory: &Path,
    parts: &[PathBuf],
    entries_max: usize,
    deadline: Instant,
) -> Option<(u64, Vec<Option<u64>>)> {
    let root = host::disk_entry(&directory.symlink_metadata().ok()?)?;
    // Each folder with the parts it is in.
    let mut waiting = vec![(directory.to_owned(), Vec::<usize>::new())];
    let mut part_bytes = vec![None; parts.len()];
    let mut linked = HashSet::new();
    let mut entries = 0_usize;
    let mut bytes = root.bytes;
    while let Some((folder, within)) = waiting.pop() {
        // One that went away meanwhile, or that is closed to this user.
        let Ok(listed) = std::fs::read_dir(folder) else {
            continue;
        };
        for entry in listed.flatten() {
            entries += 1;
            if entries > entries_max || (entries.is_multiple_of(256) && Instant::now() >= deadline)
            {
                return None;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let found = host::disk_entry(&metadata)?;
            if found.device != root.device {
                continue;
            }
            let mut count = |part: usize| {
                let bytes = part_bytes[part].get_or_insert(0_u64);
                *bytes = bytes.saturating_add(found.bytes);
            };
            if metadata.is_dir() {
                let path = entry.path();
                let mut counted = within.clone();
                for part in (0..parts.len()).filter(|part| parts[*part] == path) {
                    count(part);
                    counted.push(part);
                }
                waiting.push((path, counted));
            } else if found.names > 1 && !linked.insert(found.file) {
                continue;
            }
            bytes = bytes.saturating_add(found.bytes);
            within.iter().copied().for_each(&mut count);
        }
    }
    Some((bytes, part_bytes))
}

struct DiskEntry {
    device: u64,
    file: u64,
    names: u64,
    bytes: u64,
}

#[cfg(unix)]
fn unix_disk_entry(metadata: &std::fs::Metadata) -> DiskEntry {
    use std::os::unix::fs::MetadataExt;
    DiskEntry {
        device: metadata.dev(),
        file: metadata.ino(),
        names: metadata.nlink(),
        bytes: metadata.blocks().saturating_mul(512),
    }
}

#[cfg(target_os = "macos")]
mod host {
    use super::{DiskEntry, RunningProcess};
    use std::ffi::{CStr, CString};
    use std::mem::{MaybeUninit, size_of};
    use std::path::Path;

    pub(super) fn disk_entry(metadata: &std::fs::Metadata) -> Option<DiskEntry> {
        Some(super::unix_disk_entry(metadata))
    }

    pub(super) fn running_processes() -> Option<Vec<RunningProcess>> {
        // SAFETY: a null buffer only asks for the number of processes.
        #[allow(unsafe_code)]
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        // Room for those started between the two calls.
        let mut ids = vec![0_i32; usize::try_from(count).ok().filter(|count| *count > 0)? + 64];
        // SAFETY: the buffer is as large as the kernel is told, in bytes.
        #[allow(unsafe_code)]
        let filled = unsafe {
            libc::proc_listallpids(
                ids.as_mut_ptr().cast(),
                i32::try_from(ids.len() * size_of::<i32>()).ok()?,
            )
        };
        ids.truncate(usize::try_from(filled).ok().filter(|filled| *filled > 0)?);
        Some(ids.into_iter().filter_map(running_process).collect())
    }

    fn running_process(process_id: i32) -> Option<RunningProcess> {
        let info: libc::proc_bsdinfo = process_info(process_id, libc::PROC_PIDTBSDINFO)?;
        if info.pbi_status == libc::SZOMB {
            return None;
        }
        let name = info
            .pbi_comm
            .iter()
            .take_while(|byte| **byte != 0)
            .map(|byte| *byte as u8)
            .collect::<Vec<_>>();
        Some(RunningProcess {
            process_id: info.pbi_pid,
            parent_id: info.pbi_ppid,
            started: info
                .pbi_start_tvsec
                .saturating_mul(1_000_000)
                .saturating_add(info.pbi_start_tvusec),
            name: String::from_utf8_lossy(&name).into_owned(),
        })
    }

    /// `T` must be the plain C structure `flavor` fills.
    fn process_info<T: Copy>(process_id: i32, flavor: libc::c_int) -> Option<T> {
        let size = i32::try_from(size_of::<T>()).ok()?;
        let mut info = MaybeUninit::<T>::uninit();
        // SAFETY: the buffer has exactly the size the kernel is told.
        #[allow(unsafe_code)]
        let written =
            unsafe { libc::proc_pidinfo(process_id, flavor, 0, info.as_mut_ptr().cast(), size) };
        if written != size {
            return None;
        }
        // SAFETY: the call above filled the whole structure.
        #[allow(unsafe_code)]
        Some(unsafe { info.assume_init() })
    }

    /// Its arguments come first and are skipped.
    pub(super) fn process_environment(process_id: u32) -> Option<Vec<u8>> {
        let mut name = [
            libc::CTL_KERN,
            libc::KERN_PROCARGS2,
            i32::try_from(process_id).ok()?,
        ];
        let mut read = |buffer: *mut libc::c_void, size: &mut usize| {
            // SAFETY: the name has three parts, the buffer is null or `size`
            // bytes of writable storage, and nothing is written to the system.
            #[allow(unsafe_code)]
            let result = unsafe {
                libc::sysctl(name.as_mut_ptr(), 3, buffer, size, std::ptr::null_mut(), 0)
            };
            (result == 0).then_some(())
        };
        let mut size = 0;
        read(std::ptr::null_mut(), &mut size)?;
        let mut facts = vec![0_u8; size];
        read(facts.as_mut_ptr().cast(), &mut size)?;
        facts.truncate(size);
        super::environment_of_arguments(&facts).map(<[u8]>::to_vec)
    }

    pub(super) fn process_memory_bytes(process_id: u32) -> Option<u64> {
        let process_id = i32::try_from(process_id).ok()?;
        let mut usage = MaybeUninit::<libc::rusage_info_v0>::uninit();
        // SAFETY: the buffer is the structure of the version asked for.
        #[allow(unsafe_code)]
        let result = unsafe {
            libc::proc_pid_rusage(process_id, libc::RUSAGE_INFO_V0, usage.as_mut_ptr().cast())
        };
        if result != 0 {
            return None;
        }
        // SAFETY: a successful call filled the whole structure.
        #[allow(unsafe_code)]
        Some(unsafe { usage.assume_init() }.ri_phys_footprint)
    }

    pub(super) fn own_open_file_count() -> Option<u64> {
        let process_id = i32::try_from(std::process::id()).ok()?;
        // SAFETY: a null buffer only asks for the size of the table, which
        // also counts places that are free.
        #[allow(unsafe_code)]
        let size = unsafe {
            libc::proc_pidinfo(
                process_id,
                libc::PROC_PIDLISTFDS,
                0,
                std::ptr::null_mut(),
                0,
            )
        };
        let places = usize::try_from(size).ok().filter(|size| *size > 0)?
            / size_of::<libc::proc_fdinfo>()
            + 64;
        let mut table = Vec::<libc::proc_fdinfo>::with_capacity(places);
        // SAFETY: the kernel is told the size of the reserved space, and none
        // of it is read here.
        #[allow(unsafe_code)]
        let filled = unsafe {
            libc::proc_pidinfo(
                process_id,
                libc::PROC_PIDLISTFDS,
                0,
                table.as_mut_ptr().cast(),
                i32::try_from(places * size_of::<libc::proc_fdinfo>()).ok()?,
            )
        };
        u64::try_from(filled)
            .ok()
            .filter(|filled| *filled > 0)
            .map(|filled| filled / size_of::<libc::proc_fdinfo>() as u64)
    }

    /// The share the system itself calls free, as `memory_pressure` prints
    /// it, in whole percent.
    pub(super) fn available_memory_bytes() -> Option<u64> {
        let percent = u64::try_from(system_value::<i32>(c"kern.memorystatus_level")?).ok()?;
        let installed = system_value::<u64>(c"hw.memsize")?;
        (percent <= 100).then(|| installed / 100 * percent)
    }

    pub(super) fn total_memory_bytes() -> Option<u64> {
        system_value::<u64>(c"hw.memsize")
    }

    /// `T` must be the plain number the system keeps under `name`.
    fn system_value<T: Copy + Default>(name: &CStr) -> Option<T> {
        let mut value = T::default();
        let mut size = size_of::<T>();
        // SAFETY: the name ends in a zero byte, the value is `size` bytes of
        // writable storage, and nothing is written to the system.
        #[allow(unsafe_code)]
        let result = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                std::ptr::from_mut(&mut value).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        (result == 0 && size == size_of::<T>()).then_some(value)
    }

    pub(super) fn free_disk_bytes(path: &Path) -> Option<u64> {
        use std::os::unix::ffi::OsStrExt;
        let path = CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut facts = MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: the path ends in a zero byte and the structure is writable.
        #[allow(unsafe_code)]
        let result = unsafe { libc::statfs(path.as_ptr(), facts.as_mut_ptr()) };
        if result != 0 {
            return None;
        }
        // SAFETY: a successful call filled the whole structure.
        #[allow(unsafe_code)]
        let facts = unsafe { facts.assume_init() };
        Some(facts.f_bavail.saturating_mul(u64::from(facts.f_bsize)))
    }

    /// A start is a moment of the calendar here.
    pub(super) fn boot_identity() -> String {
        String::new()
    }
}

#[cfg(target_os = "linux")]
mod host {
    use super::{DiskEntry, RunningProcess};
    use std::ffi::CString;
    use std::fs;
    use std::mem::MaybeUninit;
    use std::path::Path;

    pub(super) fn disk_entry(metadata: &fs::Metadata) -> Option<DiskEntry> {
        Some(super::unix_disk_entry(metadata))
    }

    pub(super) fn running_processes() -> Option<Vec<RunningProcess>> {
        Some(
            fs::read_dir("/proc")
                .ok()?
                .flatten()
                .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
                .filter_map(running_process)
                .collect(),
        )
    }

    fn running_process(process_id: u32) -> Option<RunningProcess> {
        let stat = fs::read(format!("/proc/{process_id}/stat")).ok()?;
        super::process_of_stat(process_id, &String::from_utf8_lossy(&stat))
    }

    pub(super) fn process_environment(process_id: u32) -> Option<Vec<u8>> {
        fs::read(format!("/proc/{process_id}/environ")).ok()
    }

    pub(super) fn process_memory_bytes(process_id: u32) -> Option<u64> {
        let facts = fs::read_to_string(format!("/proc/{process_id}/statm")).ok()?;
        let pages = facts.split_whitespace().nth(1)?.parse::<u64>().ok()?;
        // SAFETY: this only reads a constant of the system.
        #[allow(unsafe_code)]
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        Some(pages.saturating_mul(u64::try_from(page).ok()?))
    }

    pub(super) fn own_open_file_count() -> Option<u64> {
        // The one that reads the folder is open too.
        let open = fs::read_dir("/proc/self/fd").ok()?.count() as u64;
        Some(open.saturating_sub(1))
    }

    pub(super) fn available_memory_bytes() -> Option<u64> {
        super::value_of_meminfo(&fs::read_to_string("/proc/meminfo").ok()?, "MemAvailable:")
    }

    pub(super) fn total_memory_bytes() -> Option<u64> {
        super::value_of_meminfo(&fs::read_to_string("/proc/meminfo").ok()?, "MemTotal:")
    }

    pub(super) fn free_disk_bytes(path: &Path) -> Option<u64> {
        use std::os::unix::ffi::OsStrExt;
        let path = CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut facts = MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: the path ends in a zero byte and the structure is writable.
        #[allow(unsafe_code)]
        let result = unsafe { libc::statvfs(path.as_ptr(), facts.as_mut_ptr()) };
        if result != 0 {
            return None;
        }
        // SAFETY: a successful call filled the whole structure.
        #[allow(unsafe_code)]
        let facts = unsafe { facts.assume_init() };
        // Both are 64 bits wide on some targets only.
        #[allow(clippy::useless_conversion)]
        Some(u64::from(facts.f_bavail).saturating_mul(u64::from(facts.f_frsize)))
    }

    pub(super) fn boot_identity() -> String {
        fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .map(|id| id.trim().to_owned())
            .unwrap_or_default()
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod host {
    use super::{DiskEntry, RunningProcess};
    use std::path::Path;

    pub(super) fn disk_entry(_metadata: &std::fs::Metadata) -> Option<DiskEntry> {
        None
    }
    pub(super) fn running_processes() -> Option<Vec<RunningProcess>> {
        None
    }
    pub(super) fn process_environment(_process_id: u32) -> Option<Vec<u8>> {
        None
    }
    pub(super) fn process_memory_bytes(_process_id: u32) -> Option<u64> {
        None
    }
    pub(super) fn own_open_file_count() -> Option<u64> {
        None
    }
    pub(super) fn available_memory_bytes() -> Option<u64> {
        None
    }
    pub(super) fn total_memory_bytes() -> Option<u64> {
        None
    }
    pub(super) fn free_disk_bytes(_path: &Path) -> Option<u64> {
        None
    }
    pub(super) fn boot_identity() -> String {
        String::new()
    }
}

/// What macOS keeps of a start: the number of arguments, the program's path
/// and its padding, the arguments, and then the environment.
#[cfg(any(target_os = "macos", test))]
fn environment_of_arguments(facts: &[u8]) -> Option<&[u8]> {
    let (count, facts) = facts.split_first_chunk::<4>()?;
    let count = usize::try_from(i32::from_ne_bytes(*count)).ok()?;
    let path = facts.iter().position(|byte| *byte == 0)?;
    let padding = facts[path..].iter().position(|byte| *byte != 0)?;
    let mut rest = &facts[path + padding..];
    for _ in 0..count {
        let end = rest.iter().position(|byte| *byte == 0)?;
        rest = &rest[end + 1..];
    }
    Some(rest)
}

/// `/proc/<id>/stat`: the name may itself hold spaces and brackets.
#[cfg(any(target_os = "linux", test))]
fn process_of_stat(process_id: u32, stat: &str) -> Option<RunningProcess> {
    let (before, after) = stat.rsplit_once(')')?;
    let (_, name) = before.split_once('(')?;
    let fields = after.split_whitespace().collect::<Vec<_>>();
    if matches!(*fields.first()?, "Z" | "X") {
        return None;
    }
    Some(RunningProcess {
        process_id,
        parent_id: fields.get(1)?.parse().ok()?,
        started: fields.get(19)?.parse().ok()?,
        name: name.to_owned(),
    })
}

#[cfg(any(target_os = "linux", test))]
fn value_of_meminfo(meminfo: &str, name: &str) -> Option<u64> {
    let line = meminfo.lines().find_map(|line| line.strip_prefix(name))?;
    let kilobytes = line.split_whitespace().next()?.parse::<u64>().ok()?;
    Some(kilobytes.saturating_mul(1_024))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn reads_what_linux_says() {
        let stat = "42 (a (b) c) S 7 42 42 0 -1 4194304 1 2 3 4 5 6 7 8 20 0 1 0 98765 1000 25 1";
        assert_eq!(
            process_of_stat(42, stat),
            Some(RunningProcess {
                process_id: 42,
                parent_id: 7,
                started: 98_765,
                name: "a (b) c".into(),
            })
        );
        assert_eq!(process_of_stat(42, &stat.replace(" S ", " Z ")), None);
        assert_eq!(process_of_stat(42, "nothing"), None);
        assert_eq!(
            value_of_meminfo("MemTotal: 8 kB\nMemAvailable:   2 kB\n", "MemAvailable:"),
            Some(2_048)
        );
        assert_eq!(value_of_meminfo("MemTotal: 8 kB\n", "MemAvailable:"), None);
    }

    #[test]
    fn finds_the_environment_behind_the_arguments() {
        let facts = |count: i32, rest: &[u8]| [&count.to_ne_bytes(), rest].concat();
        let known = facts(2, b"/bin/x\0\0\0\0x\0A=argument\0A=1\0B=2\0");
        assert_eq!(environment_of_arguments(&known), Some(&b"A=1\0B=2\0"[..]));
        assert_eq!(environment_of_arguments(&facts(1, b"/bin/x\0\0")), None);
        assert_eq!(environment_of_arguments(b"x"), None);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn reads_one_variable_of_a_process() {
        let own = std::process::id();
        assert_eq!(
            process_environment_value(own, "CARGO_MANIFEST_DIR").as_deref(),
            Some(env!("CARGO_MANIFEST_DIR"))
        );
        assert_eq!(process_environment_value(own, "CARGO_MANIFEST"), None);
        assert_eq!(process_environment_value(u32::MAX, "PATH"), None);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn sees_its_own_process_and_files() {
        let own = std::process::id();
        let find = || {
            running_processes()
                .unwrap()
                .into_iter()
                .find(|process| process.process_id == own)
                .unwrap()
        };
        let process = find();
        assert_ne!(process.parent_id, 0);
        assert!(!process.name.is_empty());
        assert_eq!(process.started, find().started);
        assert!(process_memory_bytes(own).unwrap() > 100_000);
        assert_eq!(process_memory_bytes(u32::MAX), None);

        // Others may open files in this process meanwhile, so many at once.
        let before = own_open_file_count().unwrap();
        let files = (0..200)
            .map(|_| std::fs::File::open(std::env::current_exe().unwrap()).unwrap())
            .collect::<Vec<_>>();
        assert!(own_open_file_count().unwrap() >= before + 100);
        drop(files);

        assert!(available_memory_bytes().unwrap() > 1_024 * 1_024);
        assert!(total_memory_bytes().unwrap() >= available_memory_bytes().unwrap());
        assert!(free_disk_bytes(&std::env::temp_dir()).unwrap() > 0);
        assert_eq!(free_disk_bytes(Path::new("/no/such/folder")), None);
    }

    #[cfg(unix)]
    #[test]
    fn measures_a_directory_without_following_links_and_within_its_bounds() {
        let root =
            std::env::temp_dir().join(format!("termloop-usage-{}", crate::generate_uuid_v4()));
        let outside = root.join("outside");
        let inside = root.join("inside");
        std::fs::create_dir_all(inside.join("deep")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("large"), vec![1; 4_000_000]).unwrap();
        std::fs::write(inside.join("deep/file"), vec![1; 1_000_000]).unwrap();
        let later = || Instant::now() + Duration::from_secs(60);
        let measured = directory_disk_usage(&inside, &[], 100, later()).unwrap().0;
        assert!((1_000_000..1_200_000).contains(&measured), "{measured}");

        std::os::unix::fs::symlink(&outside, inside.join("link")).unwrap();
        std::fs::hard_link(inside.join("deep/file"), inside.join("again")).unwrap();
        let linked = directory_disk_usage(&inside, &[], 100, later()).unwrap().0;
        assert!(linked < measured + 100_000, "{linked}");

        assert_eq!(directory_disk_usage(&inside, &[], 2, later()), None);
        assert_eq!(
            directory_disk_usage(&root.join("none"), &[], 100, later()),
            None
        );

        let parts = [
            inside.join("deep"),
            outside.clone(),
            root.join("none"),
            outside,
        ];
        let (whole, sizes) = directory_disk_usage(&root, &parts, 100, later()).unwrap();
        let large = sizes[1].unwrap();
        assert!((4_000_000..4_200_000).contains(&large), "{large}");
        assert_eq!(sizes[3], sizes[1]);
        assert_eq!(sizes[2], None);
        assert!(sizes[0].unwrap() < 1_200_000);
        assert!(whole > 5_000_000);
        std::fs::remove_dir_all(root).unwrap();
    }
}
