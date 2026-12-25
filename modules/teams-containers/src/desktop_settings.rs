//! The one value of Docker Desktop's settings the server changes. Everything
//! else in the file stays as it is, letter by letter, and none of it is ever
//! logged, kept, or shown.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Map, Value, json};

const MAX_BYTES: usize = 1024 * 1024;
const MEMORY: &str = "MemoryMiB";
const VERSION: &str = "SettingsVersion";
/// macOS asks a person before it lets a program read another one's files, and
/// the read waits for as long as nobody answers.
const PERMISSION_WAIT: Duration = Duration::from_secs(5);

/// A file that is as expected.
pub struct Settings {
    text: String,
    /// `None` when it is left to Docker's default.
    pub memory_mb: Option<u32>,
}

/// Free where Docker Desktop on this computer keeps the disk of its machine.
/// `None` also while the computer waits for a person to allow the look.
pub(super) fn free_desktop_disk_mb() -> Option<u64> {
    static LOOKS: AtomicBool = AtomicBool::new(false);
    within(PERMISSION_WAIT, &LOOKS, || {
        let folder = disk_folder(&termloop_platform::docker_desktop_settings_file()?)?;
        termloop_platform::free_disk_bytes(&folder).map(|bytes| bytes >> 20)
    })
}

/// What `look` finds, if it does in time. One that is late goes on by itself,
/// and until it ends no other one begins.
fn within<T: Send + 'static>(
    limit: Duration,
    looks: &'static AtomicBool,
    look: impl FnOnce() -> Option<T> + Send + 'static,
) -> Option<T> {
    if looks.swap(true, Ordering::AcqRel) {
        return None;
    }
    let (found, finds) = mpsc::channel();
    std::thread::spawn(move || {
        let answer = look();
        looks.store(false, Ordering::Release);
        let _ = found.send(answer);
    });
    finds.recv_timeout(limit).ok().flatten()
}

/// Where Docker Desktop keeps the disk of its machine: the folder its settings
/// name, else beside them.
pub(crate) fn disk_folder(path: &Path) -> Option<std::path::PathBuf> {
    read(path)?;
    let text = String::from_utf8(termloop_platform::read_bounded_file(path, MAX_BYTES).ok()?);
    let fields = fields(&text.ok()?)?;
    let named = ["DataFolder", "dataFolder"]
        .iter()
        .find_map(|key| fields.get(*key)?.as_str());
    match named {
        Some(folder) => Some(folder.into()).filter(|folder: &std::path::PathBuf| folder.is_dir()),
        None => path.parent().map(Path::to_owned),
    }
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|found| found.file_type().is_symlink())
}

pub fn read(path: &Path) -> Option<Settings> {
    if is_link(path) || path.parent().is_none_or(is_link) || !path.is_file() {
        return None;
    }
    let bytes = termloop_platform::read_bounded_file(path, MAX_BYTES).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let fields = fields(&text)?;
    fields.get(VERSION)?.as_u64()?;
    let memory_mb = match fields.get(MEMORY) {
        None => None,
        Some(mb) => Some(u32::try_from(mb.as_u64()?).ok().filter(|mb| *mb > 0)?),
    };
    Some(Settings { text, memory_mb })
}

/// Sets the value in the file as it is now. `None` leaves it to Docker again.
pub fn write(path: &Path, memory_mb: Option<u32>) -> bool {
    let Some(settings) = read(path) else {
        return false;
    };
    settings.memory_mb == memory_mb
        || with_memory(&settings.text, memory_mb).is_some_and(|text| {
            termloop_platform::atomic_replace_file_preserving_permissions(path, text.as_bytes())
                .is_ok()
        })
}

fn fields(text: &str) -> Option<Map<String, Value>> {
    serde_json::from_str(text).ok()
}

/// `text` with this one value changed, or `None` when anything else would
/// change with it.
fn with_memory(text: &str, memory_mb: Option<u32>) -> Option<String> {
    let mut wanted = fields(text)?;
    match memory_mb {
        Some(mb) => wanted.insert(MEMORY.into(), json!(mb)),
        None => wanted.remove(MEMORY),
    };
    let key = format!("\"{MEMORY}\"");
    let edited = match (text.find(&key), memory_mb) {
        (None, None) => text.to_owned(),
        (None, Some(mb)) => {
            // Never its only field: the version is there.
            let (before, after) = text.split_once('{')?;
            format!("{before}{{\n  {key}: {mb},{after}")
        }
        (Some(start), memory_mb) => {
            let (before, after) = text.split_at(start);
            let value = after[key.len()..]
                .trim_start()
                .strip_prefix(':')?
                .trim_start();
            let rest = value.trim_start_matches(|character: char| character.is_ascii_digit());
            match memory_mb {
                Some(mb) => format!("{before}{key}: {mb}{rest}"),
                None => match rest.trim_start().strip_prefix(',') {
                    Some(rest) => format!("{before}{}", rest.trim_start()),
                    None => format!("{}{rest}", before.trim_end().strip_suffix(',')?),
                },
            }
        }
    };
    (fields(&edited)? == wanted).then_some(edited)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_nobody_allows_holds_nothing_up() {
        static LOOKS: AtomicBool = AtomicBool::new(false);
        let soon = Duration::from_millis(50);
        let long = Duration::from_secs(10);
        assert_eq!(within(long, &LOOKS, || Some(1)), Some(1));
        let (allow, allowed) = mpsc::channel::<()>();
        let waits = move || allowed.recv().ok().map(|()| 2);
        assert_eq!(within(soon, &LOOKS, waits), None);
        // The first one still waits, so this one does not begin.
        assert_eq!(within(long, &LOOKS, || Some(3)), None);
        allow.send(()).unwrap();
        while LOOKS.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        assert_eq!(within(long, &LOOKS, || Some(4)), Some(4));
    }

    #[test]
    fn only_the_one_value_changes() {
        let text = "{\n  \"SettingsVersion\": 43,\n  \"MemoryMiB\": 8092,\n  \"Big\": 1.10,\n  \"Proxy\": {\"a\": [1]}\n}\n";
        let edited = with_memory(text, Some(9_728)).unwrap();
        assert_eq!(edited, text.replace("8092", "9728"));
        let without = with_memory(text, None).unwrap();
        assert_eq!(without, text.replace("\"MemoryMiB\": 8092,\n  ", ""));
        let added = with_memory(&without, Some(9_728)).unwrap();
        assert!(added.contains("\"Big\": 1.10,"));
        assert_eq!(fields(&added), fields(&edited));
        assert_eq!(
            fields(&with_memory(&added, None).unwrap()),
            fields(&without)
        );
        let last = "{\"SettingsVersion\":43,\"MemoryMiB\":8092}";
        assert_eq!(with_memory(last, None).unwrap(), "{\"SettingsVersion\":43}");
    }

    #[test]
    fn a_value_that_cannot_be_told_apart_is_left_alone() {
        for odd in [
            "{\"SettingsVersion\":43,\"Other\":{\"MemoryMiB\":1},\"MemoryMiB\":8092}",
            "{\"SettingsVersion\":43,\"Name\":\"MemoryMiB\"}",
        ] {
            assert_eq!(with_memory(odd, Some(9_728)), None);
        }
    }
}
