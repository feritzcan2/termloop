//! Git's stable patch id of a diff: the same for the same change wherever its
//! lines ended up. Reads only the diff it is given, no repository object.

use std::path::Path;
use std::time::Duration;

use crate::error::command_failure;
use crate::{GitError, GitOperation, GitRunner};

const PATCH_ID_DEADLINE: Duration = Duration::from_secs(10);

impl GitRunner {
    /// The stable patch id of one unified diff, or `None` when the diff does
    /// not show the whole change: it is empty, or holds a binary file, a mode
    /// change, or a file without a changed line. Two of those could share an
    /// id and still differ.
    pub fn stable_patch_id(&self, cwd: &Path, diff: Vec<u8>) -> Result<Option<String>, GitError> {
        if !shows_whole_change(&diff) {
            return Ok(None);
        }
        let outcome = self.execute_mutation(
            GitOperation::Diff,
            cwd,
            ["patch-id", "--stable"],
            Some(diff),
            PATCH_ID_DEADLINE,
        )?;
        if !outcome.success() {
            return Err(command_failure(
                GitOperation::Diff,
                outcome.termination,
                &outcome.stderr,
            ));
        }
        let text = String::from_utf8_lossy(&outcome.stdout);
        let mut lines = text.lines();
        let id = lines
            .next()
            .and_then(|line| line.split_whitespace().next())
            .filter(|id| id.len() >= 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .map(str::to_owned);
        Ok(id.filter(|_| lines.next().is_none()))
    }
}

/// Lines of a file's content always start with a space, `+`, `-`, or `\`, so
/// a header can not be imitated by content.
fn shows_whole_change(diff: &[u8]) -> bool {
    let mut files = 0_usize;
    let mut has_hunk = true;
    for line in diff.split(|byte| *byte == b'\n') {
        if line.starts_with(b"diff --git ") {
            if !has_hunk {
                return false;
            }
            files += 1;
            has_hunk = false;
        } else if line.starts_with(b"@@ ") {
            has_hunk = true;
        } else if line.starts_with(b"Binary files ")
            || line.starts_with(b"GIT binary patch")
            || line.starts_with(b"old mode ")
        {
            return false;
        }
    }
    files > 0 && has_hunk
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/a.txt b/a.txt\nindex 1..2 100644\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+three\n";

    fn id(diff: &str) -> Option<String> {
        GitRunner::discover()
            .unwrap()
            .stable_patch_id(&std::env::temp_dir(), diff.as_bytes().to_vec())
            .unwrap()
    }

    #[test]
    fn the_id_follows_the_change_and_not_its_place() {
        let base = id(DIFF).unwrap();
        assert_eq!(
            id(&DIFF.replace("@@ -1,2 +1,2 @@", "@@ -41,2 +51,2 @@")),
            Some(base.clone())
        );
        assert_ne!(id(&DIFF.replace("+three", "+four")), Some(base.clone()));
        assert_ne!(id(&DIFF.replace("a.txt", "b.txt")), Some(base));
    }

    #[test]
    fn a_diff_that_hides_something_has_no_id() {
        for hidden in [
            String::new(),
            format!("{DIFF}diff --git a/x.png b/x.png\nBinary files a/x.png and b/x.png differ\n"),
            format!("{DIFF}diff --git a/run b/run\nold mode 100644\nnew mode 100755\n"),
            format!("{DIFF}diff --git a/empty b/empty\nnew file mode 100644\n"),
        ] {
            assert_eq!(id(&hidden), None, "{hidden}");
        }
        // Content that looks like a header is still content.
        assert!(id(&DIFF.replace("+three", "+Binary files a and b differ")).is_some());
    }
}
