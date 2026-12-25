//! Reading what a run changed out of its container. The scripts are fixed;
//! whatever varies reaches them as an argument. Their answers come from a
//! container that ran untrusted code, so callers check every byte of them.

use std::time::Duration;

use super::{RunCommandRefusal, RunContainer, lock};

/// One answer that lists changes. A dependency folder nobody ignores is what
/// usually exceeds it.
pub(crate) const CHANGE_LISTING_MAX_BYTES: usize = 4 * 1_024 * 1_024;
const LISTING_TIMEOUT: Duration = Duration::from_secs(2 * 60);
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// The topmost folders the commit does not have.
const NEW_FOLDERS: &str = r#"cd /workspace && LC_ALL=C exec find . -path ./.git -prune -o -type d ! -exec sh -c '[ -d "/source/$1" ] && [ ! -L "/source/$1" ]' sh {} \; -print -prune"#;

/// Every file, symlink and special file that is not the same on both sides,
/// as `<kind> <sha256>  ./<path>`: kind `f` or, with an execute bit, `x`;
/// `l` for a symlink with its target's digest; `o` for anything else. What
/// only the commit has starts the line; what only the workspace has follows
/// a tab. The workspace's own `.git` is the run's to play with: nobody ever
/// reads it, whatever it is. One in any other place is listed. The arguments are folders of the workspace to leave out.
const DIFFERENCES: &str = r#"set -eu
export LC_ALL=C
work=$(mktemp -d /tmp/termloop-changes.XXXXXX)
trap 'rm -rf "$work"' EXIT
list() {
  cd "$1"
  shift
  find . "$@" -type f -perm -100 -exec sha256sum {} + > "$work/x"
  find . "$@" -type f ! -perm -100 -exec sha256sum {} + > "$work/f"
  find . "$@" -type l -exec sh -c 'for link; do digest=$(readlink "$link" | sha256sum) || exit 1; printf "%s  %s\n" "${digest%% *}" "$link"; done' sh {} + > "$work/l"
  find . "$@" ! -type f ! -type d ! -type l -print > "$work/o"
  for kind in x f l; do sed "s/^/$kind /" "$work/$kind"; done > "$work/all"
  sed 's/^/o -  /' "$work/o" >> "$work/all"
  sort "$work/all"
}
(list /source -path ./.git -prune -o) > "$work/before"
first=1
for folder; do
  if [ "$first" = 1 ]; then set --; first=0; fi
  set -- "$@" -o -path "$folder"
done
(list /workspace "(" -path ./.git "$@" ")" -prune -o) > "$work/after"
comm -3 "$work/before" "$work/after""#;

/// The sizes of the argument files, one per line.
const SIZES: &str = r#"cd /workspace || exit 1
for file; do
  [ -f "$file" ] && [ ! -L "$file" ] || exit 1
  wc -c < "$file" || exit 1
done"#;

/// At most `$2` bytes of the file `$1`.
const READ: &str = r#"cd /workspace && [ -f "$1" ] && [ ! -L "$1" ] && exec head -c "$2" "$1""#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChangeReadFailure {
    /// The answer was longer than its limit.
    TooLong,
    /// The container is gone, a tool is missing, or a file is unreadable.
    Failed,
}

/// Where a run's changes are read from.
pub(crate) trait ChangeSource {
    fn new_folders(&self) -> Result<Vec<u8>, ChangeReadFailure>;
    /// `left_out` are folders as [`Self::new_folders`] wrote them, without
    /// any character that means something in a file name pattern.
    fn differences(&self, left_out: &[String]) -> Result<Vec<u8>, ChangeReadFailure>;
    /// The sizes of `files`, each given as `./<path>`, one per line.
    fn sizes(&self, files: &[String]) -> Result<Vec<u8>, ChangeReadFailure>;
    /// One file's content, or a failure when it is longer than `max_bytes`.
    fn read(&self, file: &str, max_bytes: usize) -> Result<Vec<u8>, ChangeReadFailure>;
}

/// The container while its changes are read. Every process an earlier
/// command left behind was killed, and no other command starts.
pub(crate) struct ChangedFiles<'a> {
    container: &'a RunContainer,
}

impl RunContainer {
    /// Stops whatever still runs in the container and keeps it still.
    pub(crate) fn changed_files(&self) -> Result<ChangedFiles<'_>, RunCommandRefusal> {
        {
            let mut state = lock(&self.state);
            if state.closed {
                return Err(state.refusal());
            }
            if state.busy {
                return Err(RunCommandRefusal::Busy);
            }
            state.busy = true;
            state.changes_read = true;
        }
        let held = ChangedFiles { container: self };
        self.kill_commands();
        if self.is_closed() {
            return Err(self.refusal());
        }
        Ok(held)
    }

    /// Whether a submission read its changes, which it may still push.
    pub(crate) fn changes_were_read(&self) -> bool {
        lock(&self.state).changes_read
    }
}

impl Drop for ChangedFiles<'_> {
    fn drop(&mut self) {
        lock(&self.container.state).busy = false;
    }
}

impl ChangeSource for ChangedFiles<'_> {
    fn new_folders(&self) -> Result<Vec<u8>, ChangeReadFailure> {
        self.script(NEW_FOLDERS, &[], LISTING_TIMEOUT, CHANGE_LISTING_MAX_BYTES)
    }

    fn differences(&self, left_out: &[String]) -> Result<Vec<u8>, ChangeReadFailure> {
        self.script(
            DIFFERENCES,
            left_out,
            LISTING_TIMEOUT,
            CHANGE_LISTING_MAX_BYTES,
        )
    }

    fn sizes(&self, files: &[String]) -> Result<Vec<u8>, ChangeReadFailure> {
        self.script(SIZES, files, READ_TIMEOUT, files.len() * 24)
    }

    fn read(&self, file: &str, max_bytes: usize) -> Result<Vec<u8>, ChangeReadFailure> {
        self.script(
            READ,
            &[file.to_owned(), (max_bytes + 1).to_string()],
            READ_TIMEOUT,
            max_bytes,
        )
    }
}

impl ChangedFiles<'_> {
    fn script(
        &self,
        script: &str,
        values: &[String],
        timeout: Duration,
        max_bytes: usize,
    ) -> Result<Vec<u8>, ChangeReadFailure> {
        let mut arguments = [
            "exec",
            "--workdir",
            "/",
            "--",
            &self.container.name,
            "sh",
            "-c",
            script,
            "termloop",
        ]
        .map(str::to_owned)
        .to_vec();
        arguments.extend_from_slice(values);
        let answer = self
            .container
            .runtime
            .cli
            // The program keeps the start and the end of an answer; one that
            // fits is both of them together.
            .call(&arguments, timeout, max_bytes + 1)
            .ok_or(ChangeReadFailure::Failed)?;
        if answer.code.is_none() {
            self.container.kill_commands();
        }
        let mut output = answer.stdout;
        output.extend_from_slice(&answer.stdout_tail.bytes);
        if answer.stdout_tail.dropped > 0 || output.len() > max_bytes {
            return Err(ChangeReadFailure::TooLong);
        }
        if answer.code != Some(0) {
            return Err(ChangeReadFailure::Failed);
        }
        Ok(output)
    }
}
