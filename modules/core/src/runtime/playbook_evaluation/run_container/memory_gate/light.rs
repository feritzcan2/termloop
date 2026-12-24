//! Commands that only read a few files, which agents run most and never twice
//! the same way.

const LIGHT: &[&str] = &[
    "[", "basename", "cat", "cd", "cut", "diff", "dirname", "echo", "false", "file", "find",
    "grep", "head", "ls", "nl", "printf", "pwd", "rg", "sed", "stat", "tail", "test", "tr", "true",
    "uniq", "wc", "which",
];
/// Words of the shell that stand before a command.
const BEFORE: &[&str] = &["!", "do", "elif", "else", "if", "then", "until", "while"];
/// Words that stand where a command would, and are none.
const ALONE: &[&str] = &["case", "done", "esac", "fi", "for"];
/// These start other programs. What comes after is not looked at.
const STARTS_OTHERS: &[&str] = &["-exec", "-execdir", "-ok", "-okdir", "--pre"];

/// Whether every program in it is known to be light. What is not understood
/// is not: a quoted `;` splits a text, and its rest is no known program.
pub(super) fn only_reads(command: &str) -> bool {
    only_runs_these(command, &[])
}

/// The same with `others` counted as light.
pub(crate) fn only_runs_these(command: &str, others: &[&str]) -> bool {
    let mut found = false;
    let is_light = command
        .split([';', '|', '&', '\n', '(', ')', '`', '{', '}'])
        .all(|part| {
            let mut words = part.split_whitespace();
            let Some(program) = words.find(|word| !BEFORE.contains(word)) else {
                return true;
            };
            // What is left of `2>&1` and `2>/dev/null` after the split.
            if ALONE.contains(&program) || program.bytes().all(|byte| byte.is_ascii_digit()) {
                return true;
            }
            found = true;
            (LIGHT.contains(&program) || others.contains(&program))
                && !words.any(|word| STARTS_OTHERS.contains(&word))
        });
    is_light && found
}

#[cfg(test)]
mod tests {
    use super::only_reads;

    #[test]
    fn only_commands_that_read_are_light() {
        for light in [
            "ls -a . src; cat package.json *.md 2>&1 | head -50",
            "for f in $(find src -name '*.js'); do echo \"== $f\"; head -60 $f; done",
            "if [ -f a ]; then cat a; else echo no; fi",
            "cd src && grep -rn main .",
        ] {
            assert!(only_reads(light), "{light}");
        }
        for heavy in [
            "",
            "done",
            "make",
            "ls && npm test",
            "find . -name '*.c' -exec cc {} +",
            "CI=1 ls",
            "cat list | xargs cc",
            "node -e \"a;b\"",
            "echo $(make)",
            "sh build.sh",
        ] {
            assert!(!only_reads(heavy), "{heavy}");
        }
    }
}
