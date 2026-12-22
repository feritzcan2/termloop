//! What a Team agent's own change to a pull request may touch. The paths
//! come out of a container that ran unreviewed code, so every rule here
//! refuses what it does not recognize instead of repairing it.

pub const CHANGE_PATH_MAX_BYTES: usize = 512;
pub const PROTECTED_PATHS_MAX: usize = 100;
pub const PROTECTED_PATH_PATTERN_MAX_BYTES: usize = 200;

/// Protected in every Project until an admin sets another list: what CI and
/// agents execute or obey, and what changes how Git reads the repository.
pub const PROTECTED_PATHS_DEFAULT: [&str; 16] = [
    ".github/**",
    ".gitlab-ci.yml",
    ".gitlab/**",
    "azure-pipelines*.yml",
    ".azure-pipelines/**",
    "Jenkinsfile*",
    ".circleci/**",
    "bitbucket-pipelines.yml",
    ".gitmodules",
    ".gitattributes",
    ".claude/**",
    ".codex/**",
    "CLAUDE.md",
    "AGENTS.md",
    "**/CLAUDE.md",
    "**/AGENTS.md",
];

/// Why a path can never be part of a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangePathProblem {
    /// Absolute, empty, too long, or with an empty, `.` or `..` part.
    NotNormalized,
    /// In or at a `.git`, or a name some system takes for one.
    GitInternal,
    /// Characters or endings that read differently on another system.
    Ambiguous,
}

/// `None` for a plain relative path with `/` separators.
pub fn change_path_problem(path: &str) -> Option<ChangePathProblem> {
    if path.is_empty() || path.len() > CHANGE_PATH_MAX_BYTES || path.starts_with('/') {
        return Some(ChangePathProblem::NotNormalized);
    }
    // Looked at first and with every separator, so nothing hides behind one.
    if path.split(['/', '\\']).any(names_git_directory) {
        return Some(ChangePathProblem::GitInternal);
    }
    path.split('/').find_map(|part| {
        if matches!(part, "" | "." | "..") {
            return Some(ChangePathProblem::NotNormalized);
        }
        (part.ends_with(['.', ' '])
            || part.starts_with(' ')
            || short_name(part)
            || part
                .chars()
                .any(|character| matches!(character, '\\' | ':') || is_invisible(character)))
        .then_some(ChangePathProblem::Ambiguous)
    })
}

/// `.git` in any case, with what file systems drop from a name removed.
fn names_git_directory(part: &str) -> bool {
    let visible = part
        .chars()
        .filter(|character| !is_invisible(*character))
        .collect::<String>();
    let name = visible.split(':').next().unwrap_or_default();
    let name = fold_case(name.trim_matches(' ').trim_end_matches(['.', ' ']));
    name == ".git" || name == "git~1"
}

/// An 8.3 short name, which reaches a file under its long name on Windows.
fn short_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default();
    stem.rsplit_once('~').is_some_and(|(_, number)| {
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    })
}

/// Control and formatting characters: some file systems ignore them, and
/// none of them can be seen in a review.
fn is_invisible(character: char) -> bool {
    character.is_control()
        || matches!(character,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202f}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
            | '\u{ffa0}' | '\u{fff0}'..='\u{ffff}' | '\u{e0000}'..='\u{e0fff}')
}

/// Equal for two names a case-insensitive file system takes for the same.
pub fn fold_case(value: &str) -> String {
    value.to_uppercase().to_lowercase()
}

/// A pattern of the protected-path list: `/` separates parts, `*` and `?`
/// stand for characters of one part, and a whole `**` part for any number of
/// parts. Relative to the repository's root.
pub fn valid_protected_path_pattern(pattern: &str) -> bool {
    !pattern.is_empty()
        && pattern.len() <= PROTECTED_PATH_PATTERN_MAX_BYTES
        && pattern.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && (part == "**" || !part.contains("**"))
                && !part
                    .chars()
                    .any(|character| character == '\\' || is_invisible(character))
        })
}

/// Whether `path` falls under one of `patterns`, whatever its case. A
/// pattern that names a folder's content also covers the folder's own name.
pub fn is_protected_path<P: AsRef<str>>(patterns: &[P], path: &str) -> bool {
    let path = fold_case(path);
    let path = path.split('/').collect::<Vec<_>>();
    patterns.iter().any(|pattern| {
        let pattern = fold_case(pattern.as_ref());
        let pattern = pattern.split('/').collect::<Vec<_>>();
        matches_sequence(
            &pattern,
            &path,
            |part| *part == "**",
            |part, name| {
                matches_sequence(
                    &part.chars().collect::<Vec<_>>(),
                    &name.chars().collect::<Vec<_>>(),
                    |character| *character == '*',
                    |wanted, character| *wanted == '?' || wanted == character,
                )
            },
        )
    })
}

/// Matches with items that stand for any number of values, in time bound by
/// the two lengths' product.
fn matches_sequence<P, V>(
    pattern: &[P],
    values: &[V],
    any: impl Fn(&P) -> bool,
    one: impl Fn(&P, &V) -> bool,
) -> bool {
    let mut reachable = vec![false; values.len() + 1];
    reachable[0] = true;
    for item in pattern {
        if any(item) {
            let mut seen = false;
            for state in &mut reachable {
                seen |= *state;
                *state = seen;
            }
        } else {
            for index in (0..values.len()).rev() {
                reachable[index + 1] = reachable[index] && one(item, &values[index]);
            }
            reachable[0] = false;
        }
    }
    reachable[values.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_relative_paths_are_taken() {
        for path in [
            "a",
            "src/app.rs",
            ".gitignore",
            "a/.gitkeep",
            "docs/Größe.md",
            "a b/c d.txt",
            "a~b",
            "x.git",
            ".github",
        ] {
            assert_eq!(change_path_problem(path), None, "{path:?}");
        }
        for path in [
            "",
            "/etc/passwd",
            "../x",
            "a/../../x",
            "a/..",
            "./a",
            "a/./b",
            "a//b",
            "a/",
            "..",
        ] {
            assert_eq!(
                change_path_problem(path),
                Some(ChangePathProblem::NotNormalized),
                "{path:?}"
            );
        }
        assert!(change_path_problem(&"a".repeat(CHANGE_PATH_MAX_BYTES + 1)).is_some());
        for path in [
            ".git",
            ".git/config",
            ".GIT/hooks/x",
            "a/.Git",
            "a/b/.git/objects/x",
            "a\\.git\\config",
            ".git\\config",
            ".git./x",
            ".git /x",
            ".git::$INDEX_ALLOCATION/x",
            "git~1/x",
            "GIT~1",
            ".g\u{200c}it/config",
            ".gıt/config",
        ] {
            assert_eq!(
                change_path_problem(path),
                Some(ChangePathProblem::GitInternal),
                "{path:?}"
            );
        }
        for path in [
            "a\\b",
            "C:/x",
            "a:stream",
            "a.",
            "a ",
            "a./b",
            " a",
            "a\nb",
            "a\u{0}b",
            "a\u{202e}b",
            "GITHUB~1/x",
            "CLAUDE~1.MD",
        ] {
            assert_eq!(
                change_path_problem(path),
                Some(ChangePathProblem::Ambiguous),
                "{path:?}"
            );
        }
    }

    #[test]
    fn the_default_list_covers_ci_and_agent_files_in_any_case() {
        for path in [
            ".github/workflows/ci.yml",
            ".GitHub/CODEOWNERS",
            ".github",
            ".gitlab-ci.yml",
            ".GITLAB/x",
            "azure-pipelines.yml",
            "Azure-Pipelines-release.YML",
            ".azure-pipelines/a/b.yml",
            "Jenkinsfile",
            "jenkinsfile.release",
            ".circleci/config.yml",
            "bitbucket-pipelines.yml",
            ".gitmodules",
            ".gitattributes",
            ".claude/settings.json",
            ".codex/config.toml",
            "CLAUDE.md",
            "claude.MD",
            "modules/core/AGENTS.md",
            "modules/core/AGENTſ.md",
        ] {
            assert!(
                is_protected_path(&PROTECTED_PATHS_DEFAULT, path),
                "{path:?}"
            );
        }
        for path in [
            "src/main.rs",
            "github/x",
            "docs/.github-notes",
            "x/Jenkinsfile",
            "azure-pipelines/x.yml",
            "MYCLAUDE.md",
            "a/CLAUDE.md/x",
        ] {
            assert!(
                !is_protected_path(&PROTECTED_PATHS_DEFAULT, path),
                "{path:?}"
            );
        }
        assert!(
            PROTECTED_PATHS_DEFAULT
                .iter()
                .all(|pattern| valid_protected_path_pattern(pattern))
        );
    }

    #[test]
    fn patterns_match_parts_and_stay_cheap() {
        assert!(is_protected_path(&["a/**/z.txt"], "a/z.txt"));
        assert!(is_protected_path(&["a/**/z.txt"], "a/b/c/z.txt"));
        assert!(!is_protected_path(&["a/*/z.txt"], "a/b/c/z.txt"));
        assert!(is_protected_path(&["a/?.txt"], "A/B.TXT"));
        assert!(!is_protected_path(&["*.lock"], "a/b.lock"));
        assert!(is_protected_path(&["**/*.lock"], "b.lock"));
        let slow = vec!["**/*a*a*a*a*a*a*a*a*b"; 50];
        assert!(!is_protected_path(&slow, &"a/".repeat(200)));
        for pattern in ["", "/a", "a//b", "../a", "a/**b", "a\\b", "a\nb"] {
            assert!(!valid_protected_path_pattern(pattern), "{pattern:?}");
        }
    }
}
