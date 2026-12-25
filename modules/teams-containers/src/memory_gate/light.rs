//! Commands that only read a few files, which agents run most and never twice
//! the same way.

const LIGHT: &[&str] = &[
    "[", "basename", "cat", "cd", "cmp", "column", "comm", "cut", "date", "df", "diff", "dirname",
    "du", "echo", "egrep", "false", "fgrep", "file", "find", "free", "grep", "head", "hostname",
    "id", "jq", "locale", "ls", "mkdir", "nl", "nproc", "printenv", "printf", "ps", "pwd",
    "readlink", "realpath", "rg", "sed", "sleep", "sort", "stat", "tac", "tail", "test", "touch",
    "tr", "tree", "true", "type", "uname", "uniq", "wc", "which", "whoami",
];
/// Prints the environment, or starts what is named after it.
const ENVIRONMENT: &str = "env";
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
pub fn only_runs_these(command: &str, others: &[&str]) -> bool {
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
            if program == ENVIRONMENT {
                return words.next().is_none();
            }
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
            "env | cut -d= -f1 | sort | tr '\\n' ' '; which docker; ls -a $HOME 2>&1 | head",
            "uname -m; free -m; ps aux | grep dotnet",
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
            "env CI=1 make",
            "cat list | xargs cc",
            "node -e \"a;b\"",
            "echo $(make)",
            "sh build.sh",
        ] {
            assert!(!only_reads(heavy), "{heavy}");
        }
    }
}
