//! Files of the checkout an agent action works with: plain text files inside
//! it by their path from its root, and nothing else.

use std::path::{Path, PathBuf};

use termloop_domain::{ChangePathProblem, change_path_problem};

/// What one read returns, and the largest file it looks into.
const READ_MAX_BYTES: usize = 48 * 1024;
const FILE_MAX_BYTES: u64 = 2 * 1024 * 1024;
const WRITE_MAX_BYTES: usize = 512 * 1024;

/// The place of `path`, whose every part so far is a real folder or, at the
/// end, a plain file or nothing.
fn place(root: &Path, path: &str) -> Result<PathBuf, String> {
    if let Some(problem) = change_path_problem(path) {
        return Err(match problem {
            ChangePathProblem::GitInternal => "Git's own files cannot be reached",
            ChangePathProblem::NotNormalized => {
                "The path has to be plain and start at the root of the checkout"
            }
            ChangePathProblem::Ambiguous => "The path has parts it cannot have here",
        }
        .into());
    }
    let mut place = root.to_owned();
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        place.push(part);
        let last = parts.peek().is_none();
        match place.symlink_metadata() {
            Ok(found) if last && found.is_file() => {}
            Ok(found) if !last && found.is_dir() => {}
            Ok(_) => return Err("The path does not lead to a plain file".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("The path could not be looked at".into()),
        }
    }
    Ok(place)
}

fn text(root: &Path, path: &str) -> Result<(PathBuf, String), String> {
    let place = place(root, path)?;
    let size = place
        .symlink_metadata()
        .map_err(|_| "There is no such file")?
        .len();
    if size > FILE_MAX_BYTES {
        return Err("The file is too large".into());
    }
    let bytes = std::fs::read(&place).map_err(|_| "The file could not be read")?;
    String::from_utf8(bytes)
        .map(|text| (place, text))
        .map_err(|_| "The file is not text".into())
}

/// `limit` lines from line `offset` on, counted from one, and whether there
/// is more.
pub(super) fn read(
    root: &Path,
    path: &str,
    offset: usize,
    limit: usize,
) -> Result<(String, bool), String> {
    let (_, text) = text(root, path)?;
    let mut lines = text.split_inclusive('\n').skip(offset.max(1) - 1);
    let mut found = String::new();
    for line in lines.by_ref().take(limit.max(1)) {
        if found.len() + line.len() > READ_MAX_BYTES {
            if found.is_empty() {
                return Err("A line of the file is too long to be read".into());
            }
            return Ok((found, true));
        }
        found.push_str(line);
    }
    Ok((found, lines.next().is_some()))
}

pub(super) fn write(root: &Path, path: &str, content: &str) -> Result<(), String> {
    if content.len() > WRITE_MAX_BYTES {
        return Err("The content is too long".into());
    }
    let place = place(root, path)?;
    let failed = |_| "The file could not be written".to_owned();
    if let Some(folder) = place.parent() {
        std::fs::create_dir_all(folder).map_err(failed)?;
    }
    std::fs::write(place, content).map_err(failed)
}

/// Replaces the one place `old` stands at.
pub(super) fn edit(root: &Path, path: &str, old: &str, new: &str) -> Result<(), String> {
    let (_, text) = text(root, path)?;
    match (old.is_empty(), text.matches(old).take(2).count()) {
        (true, _) => Err("Say which text to replace".into()),
        (_, 0) => Err("The text to replace is not in the file".into()),
        (_, 1) => write(root, path, &text.replacen(old, new, 1)),
        _ => Err("The text to replace is in the file more than once; give more of it".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn folder() -> Folder {
        let root = std::env::temp_dir().join(format!(
            "termloop-repository-files-{}",
            termloop_platform::generate_opaque_id()
        ));
        std::fs::create_dir_all(root.join("checkout/src")).unwrap();
        std::fs::write(root.join("secret.txt"), "secret").unwrap();
        std::fs::write(root.join("checkout/.git"), "gitdir: x").unwrap();
        std::fs::write(root.join("checkout/src/a.txt"), "one\ntwo\ntwo\nthree\n").unwrap();
        Folder(root)
    }

    #[test]
    fn text_files_are_read_written_and_edited() {
        let folder = folder();
        let root = folder.0.join("checkout");
        assert_eq!(
            read(&root, "src/a.txt", 2, 1).unwrap(),
            ("two\n".into(), true)
        );
        assert_eq!(
            read(&root, "src/a.txt", 0, 99).unwrap(),
            ("one\ntwo\ntwo\nthree\n".into(), false)
        );
        edit(&root, "src/a.txt", "three", "3").unwrap();
        assert!(edit(&root, "src/a.txt", "two", "2").is_err());
        assert!(edit(&root, "src/a.txt", "four", "4").is_err());
        assert!(edit(&root, "src/a.txt", "", "4").is_err());
        write(&root, "new/deep/b.txt", "b").unwrap();
        assert_eq!(read(&root, "new/deep/b.txt", 1, 9).unwrap().0, "b");
        assert!(write(&root, "long.txt", &"x".repeat(WRITE_MAX_BYTES + 1)).is_err());
        std::fs::write(root.join("bin"), [0xff, 0xfe]).unwrap();
        assert!(read(&root, "bin", 1, 9).is_err());
        let long = format!("{}\n{}\n", "x".repeat(READ_MAX_BYTES - 10), "y".repeat(20));
        std::fs::write(root.join("long"), long).unwrap();
        assert!(read(&root, "long", 1, 9).unwrap().1);
    }

    #[test]
    fn no_path_leads_out_or_into_git() {
        let folder = folder();
        let root = folder.0.join("checkout");
        use termloop_platform::test_support::create_directory_symlink;
        create_directory_symlink(&folder.0.join("secret.txt"), &root.join("link")).unwrap();
        create_directory_symlink(&folder.0, &root.join("out")).unwrap();
        let absolute = folder.0.join("secret.txt").to_str().unwrap().to_owned();
        for path in [
            "../secret.txt",
            "src/../../secret.txt",
            "./src/a.txt",
            "src//a.txt",
            &absolute,
            "link",
            "out/secret.txt",
            ".git",
            ".GIT",
            ".git/config",
            "src/.git/hooks/x",
            ".git.",
            "git~1/config",
            "",
            "src",
            "src/a.txt/b",
            "src\\..\\..\\secret.txt",
        ] {
            assert!(read(&root, path, 1, 9).is_err(), "{path}");
            assert!(write(&root, path, "x").is_err(), "{path}");
            assert!(edit(&root, path, "secret", "x").is_err(), "{path}");
        }
        assert_eq!(
            std::fs::read_to_string(folder.0.join("secret.txt")).unwrap(),
            "secret"
        );
        assert_eq!(
            std::fs::read_to_string(root.join(".git")).unwrap(),
            "gitdir: x"
        );
    }
}
