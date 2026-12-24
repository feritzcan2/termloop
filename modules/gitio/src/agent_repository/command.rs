//! Which Git commands an agent may give. Everything is an allowlist: a
//! subcommand, each of its options by its exact name, and arguments that can
//! neither be taken for an option nor lead out of the checkout.

/// Arguments of one command, and the bytes of each.
const ARGUMENTS_MAX: usize = 64;
const ARGUMENT_MAX_BYTES: usize = 4 * 1024;
/// Commits, branches, and paths have no use for more.
const OPERAND_MAX_BYTES: usize = 512;

/// A command that may be run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentGitCommand {
    /// Exactly these arguments, with what TermLoop adds to them.
    Local(Vec<String>),
    /// Reads the followed branches again. TermLoop does it itself.
    Fetch,
}

struct Subcommand {
    name: &'static str,
    /// Options without a value.
    flags: &'static [&'static str],
    /// Options with one, given as `--name=value`, `--name value`, `-nvalue`,
    /// or `-n value`.
    values: &'static [&'static str],
    /// `-<number>` is a limit.
    counts: bool,
    /// What it always gets.
    added: &'static [&'static str],
}

const DIFF_FLAGS: &[&str] = &[
    "--stat",
    "--shortstat",
    "--numstat",
    "--summary",
    "--name-only",
    "--name-status",
    "--patch",
    "-p",
    "--no-patch",
    "-s",
    "--raw",
    "--full-index",
    "--no-renames",
    "--find-renames",
    "-M",
    "--ignore-all-space",
    "-w",
    "--ignore-space-change",
    "-b",
    "--no-color",
    "--word-diff",
    "--function-context",
    "-W",
    "--cached",
    "--staged",
    "--merge-base",
    "--check",
    "--ours",
    "--theirs",
    "--base",
];
const LOG_FLAGS: &[&str] = &[
    "--oneline",
    "--stat",
    "--shortstat",
    "--numstat",
    "--summary",
    "--name-only",
    "--name-status",
    "--patch",
    "-p",
    "--no-patch",
    "-s",
    "--full-index",
    "--no-renames",
    "--find-renames",
    "-M",
    "--ignore-all-space",
    "-w",
    "--no-color",
    "--graph",
    "--decorate",
    "--no-decorate",
    "--abbrev-commit",
    "--no-abbrev-commit",
    "--parents",
    "--all",
    "--merges",
    "--no-merges",
    "--first-parent",
    "--reverse",
    "--follow",
    "--topo-order",
    "--date-order",
    "--cherry",
    "--cherry-pick",
    "--cherry-mark",
    "--left-right",
    "--left-only",
    "--right-only",
    "--ancestry-path",
    "--fixed-strings",
    "-F",
    "--regexp-ignore-case",
    "-i",
    "-m",
    "-c",
    "--cc",
];
const LOG_VALUES: &[&str] = &[
    "-n",
    "--max-count",
    "--skip",
    "--since",
    "--after",
    "--until",
    "--before",
    "--author",
    "--grep",
    "--format",
    "--pretty",
    "--date",
    "--diff-filter",
    "--unified",
    "-U",
    "-S",
    "-G",
];

const SUBCOMMANDS: &[Subcommand] = &[
    Subcommand {
        name: "log",
        flags: LOG_FLAGS,
        values: LOG_VALUES,
        counts: true,
        added: &["--no-ext-diff", "--no-textconv", "--no-show-signature"],
    },
    Subcommand {
        name: "show",
        flags: LOG_FLAGS,
        values: LOG_VALUES,
        counts: true,
        added: &["--no-ext-diff", "--no-textconv", "--no-show-signature"],
    },
    Subcommand {
        name: "diff",
        flags: DIFF_FLAGS,
        values: &["--unified", "-U", "--diff-filter"],
        counts: false,
        added: &["--no-ext-diff", "--no-textconv", "--ignore-submodules=all"],
    },
    Subcommand {
        name: "status",
        flags: &["--short", "-s", "--porcelain", "--branch", "-b", "--long"],
        values: &[],
        counts: false,
        added: &["--ignore-submodules=all"],
    },
    Subcommand {
        name: "branch",
        flags: &[
            "--list",
            "-l",
            "--all",
            "-a",
            "--remotes",
            "-r",
            "--verbose",
            "-v",
            "-vv",
            "--show-current",
            "--no-color",
        ],
        values: &["--contains", "--no-contains", "--merged", "--no-merged"],
        counts: false,
        added: &[],
    },
    Subcommand {
        name: "switch",
        flags: &["--detach", "--quiet", "-q"],
        values: &["-c", "--create"],
        counts: false,
        added: &["--no-guess"],
    },
    Subcommand {
        name: "checkout",
        flags: &["--detach", "--quiet", "-q", "--ours", "--theirs"],
        values: &["-b"],
        counts: false,
        added: &["--no-guess"],
    },
    Subcommand {
        name: "cherry-pick",
        flags: &["--continue", "--abort", "--skip", "--no-edit", "-x"],
        values: &["-m", "--mainline"],
        counts: false,
        added: &[],
    },
    Subcommand {
        name: "add",
        flags: &["--all", "-A", "--update", "-u"],
        values: &[],
        counts: false,
        added: &[],
    },
    Subcommand {
        name: "rm",
        flags: &["--quiet", "-q", "--cached", "-r"],
        values: &[],
        counts: false,
        added: &[],
    },
    Subcommand {
        name: "commit",
        flags: &["--all", "-a", "--quiet", "-q", "--no-edit"],
        values: &["-m", "--message"],
        counts: false,
        added: &["--no-verify", "--no-gpg-sign"],
    },
];

impl AgentGitCommand {
    /// Checks what an agent asks for. `Err` says in plain words what is
    /// refused; it repeats nothing the agent could not have written itself.
    pub fn parse(arguments: &[String], followed: &[String]) -> Result<Self, String> {
        let Some((name, rest)) = arguments.split_first() else {
            return Err("Name a Git subcommand first".into());
        };
        if arguments.len() > ARGUMENTS_MAX
            || arguments
                .iter()
                .any(|argument| argument.len() > ARGUMENT_MAX_BYTES || argument.contains('\0'))
        {
            return Err("The command is too long".into());
        }
        if name == "fetch" {
            return fetch(rest, followed);
        }
        let Some(command) = SUBCOMMANDS.iter().find(|command| command.name == name) else {
            let names = SUBCOMMANDS
                .iter()
                .map(|command| command.name)
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "Only these Git subcommands are possible: fetch, {names}. To push, use push_branch"
            ));
        };
        let mut checked = vec![name.clone()];
        checked.extend(command.added.iter().map(|added| (*added).to_owned()));
        let mut finishes_a_pick = false;
        let mut arguments = rest.iter();
        while let Some(argument) = arguments.next() {
            if argument == "--" {
                checked.push(argument.clone());
                for path in arguments.by_ref() {
                    operand(path)?;
                    checked.push(path.clone());
                }
                break;
            }
            if !argument.starts_with('-') {
                operand(argument)?;
                checked.push(argument.clone());
                continue;
            }
            finishes_a_pick |= matches!(argument.as_str(), "--continue" | "--abort" | "--skip");
            if command.flags.contains(&argument.as_str()) {
                checked.push(argument.clone());
                continue;
            }
            if command.counts
                && argument.len() <= 8
                && argument[1..].bytes().all(|byte| byte.is_ascii_digit())
                && argument.len() > 1
            {
                checked.push(argument.clone());
                continue;
            }
            let (option, value) = command
                .values
                .iter()
                .find_map(|option| {
                    if argument == option {
                        return Some((*option, None));
                    }
                    let rest = argument.strip_prefix(option)?;
                    if option.starts_with("--") {
                        rest.strip_prefix('=').map(|value| (*option, Some(value)))
                    } else {
                        Some((*option, Some(rest)))
                    }
                })
                .ok_or_else(|| refused_option(name, argument))?;
            let value = match value {
                Some(value) => value.to_owned(),
                None => arguments
                    .next()
                    .cloned()
                    .ok_or_else(|| format!("The option {option} of git {name} needs a value"))?,
            };
            option_value(name, option, &value)?;
            // One argument, so the value is never read as another option.
            checked.push(if option.starts_with("--") {
                format!("{option}={value}")
            } else {
                format!("{option}{value}")
            });
        }
        match name.as_str() {
            // The commit says where it came from, so the pull request made of
            // it is recognised as the same change.
            "cherry-pick" if !finishes_a_pick => checked.insert(1, "-x".into()),
            "commit"
                if !checked.iter().any(|argument| {
                    argument.starts_with("-m") || argument.starts_with("--mess")
                }) && !checked.iter().any(|argument| argument == "--no-edit") =>
            {
                return Err("Give the commit a message with -m".into());
            }
            _ => {}
        }
        Ok(Self::Local(checked))
    }
}

fn refused_option(name: &str, option: &str) -> String {
    let option = option
        .split('=')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|character| !character.is_control())
        .take(40)
        .collect::<String>();
    format!("The option {option} of git {name} is not possible here")
}

/// The remote is not the agent's to choose: only its known name, and only
/// branches the Project follows.
fn fetch(arguments: &[String], followed: &[String]) -> Result<AgentGitCommand, String> {
    let mut operands = arguments
        .iter()
        .filter(|argument| !matches!(argument.as_str(), "--prune" | "-p" | "--all" | "--quiet"));
    if operands.next().is_none_or(|remote| remote == "origin")
        && operands.all(|branch| followed.contains(branch))
    {
        return Ok(AgentGitCommand::Fetch);
    }
    Err(format!(
        "Only `git fetch origin` with the followed branches is possible: {}",
        followed.join(", ")
    ))
}

/// A commit, a branch, or a path.
fn operand(value: &str) -> Result<(), String> {
    let refused = |problem: &str| Err(format!("An argument {problem}"));
    if value.is_empty() || value.len() > OPERAND_MAX_BYTES || value.chars().any(char::is_control) {
        return refused("is empty, too long, or has control characters");
    }
    if value.starts_with('-') {
        return refused("starts with a dash");
    }
    // `git diff` compares any two files once one lies outside the checkout.
    let leads_out = value.starts_with(['/', '\\', '~'])
        || value.split(['/', '\\', ':']).any(|part| part == "..")
        || value.as_bytes().get(1) == Some(&b':') && value.as_bytes()[0].is_ascii_alphabetic();
    if leads_out {
        return refused("leads out of the checkout; paths are relative to its root");
    }
    if value.contains("::") {
        return refused("names another remote");
    }
    Ok(())
}

fn option_value(name: &str, option: &str, value: &str) -> Result<(), String> {
    match (name, option) {
        ("cherry-pick", _) if !matches!(value, "1" | "2") => {
            Err("The parent number of a cherry-pick is 1 or 2".into())
        }
        ("switch" | "checkout", _) | ("branch", _) => operand(value),
        // These ask a program about a signature.
        (_, "--format" | "--pretty") if value.contains("%G") => {
            Err("Signatures cannot be shown here".into())
        }
        ("commit", _) if value.trim().is_empty() => Err("The commit message is empty".into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &[&str]) -> Result<AgentGitCommand, String> {
        AgentGitCommand::parse(
            &line
                .iter()
                .map(|part| (*part).to_owned())
                .collect::<Vec<_>>(),
            &["main".into(), "develop".into()],
        )
    }

    #[test]
    fn what_picking_a_change_takes_is_possible() {
        for line in [
            &["log", "--oneline", "-5", "origin/main..origin/develop"][..],
            &["log", "-n", "3", "--format=%H %s", "--", "src/app.txt"],
            &["show", "--stat", "HEAD~1"],
            &["show", "origin/main:src/app.txt"],
            &["diff", "--cached"],
            &["diff", "origin/main", "HEAD", "--", "src"],
            &["status", "--short"],
            &["branch", "--contains", "HEAD"],
            &["switch", "-c", "pick", "origin/main"],
            &["checkout", "-b", "pick", "origin/main"],
            &["cherry-pick", "--abort"],
            &["cherry-pick", "--continue"],
            &["add", "-A"],
            &["add", "--", "src/app.txt"],
            &["rm", "old.txt"],
            &["commit", "-m", "--not an option"],
        ] {
            assert!(parse(line).is_ok(), "{line:?}: {:?}", parse(line));
        }
        assert_eq!(
            parse(&["cherry-pick", "-m", "1", "abc"]),
            Ok(AgentGitCommand::Local(
                ["cherry-pick", "-x", "-m1", "abc"]
                    .map(str::to_owned)
                    .to_vec()
            ))
        );
        assert_eq!(
            parse(&["commit", "--message", "Fix\n\nMore"]),
            Ok(AgentGitCommand::Local(
                [
                    "commit",
                    "--no-verify",
                    "--no-gpg-sign",
                    "--message=Fix\n\nMore"
                ]
                .map(str::to_owned)
                .to_vec()
            ))
        );
        for line in [
            &["fetch"][..],
            &["fetch", "origin"],
            &["fetch", "origin", "main", "develop"],
            &["fetch", "--prune", "origin"],
        ] {
            assert_eq!(parse(line), Ok(AgentGitCommand::Fetch), "{line:?}");
        }
    }

    #[test]
    fn nothing_that_runs_a_program_sets_configuration_or_leads_out_is() {
        for line in [
            &[][..],
            &["-c", "core.sshCommand=touch x", "log"],
            &["-c", "alias.log=!sh", "log"],
            &["--git-dir=/tmp/x", "log"],
            &["-C", "/", "log"],
            &["--exec-path=/tmp", "log"],
            &["--config-env=core.editor=HOME", "commit"],
            &["config", "core.hooksPath", "x"],
            &["push", "origin", "HEAD"],
            &["remote", "add", "x", "y"],
            &["clone", "x"],
            &["submodule", "update"],
            &["worktree", "add", "x"],
            &["bisect", "run", "sh"],
            &["rebase", "--exec", "sh"],
            &["fetch", "--upload-pack=sh"],
            &["fetch", "--upload-pack", "sh", "origin"],
            &["fetch", "ext::sh -c touch% x"],
            &["fetch", "https://example.com/x"],
            &["fetch", "origin", "secret"],
            &["fetch", "origin", "+main:refs/heads/main"],
            &["fetch", "origin", "--upload-pack=sh"],
            &["log", "--output=x"],
            &["log", "--outp=x"],
            &["log", "--ext-diff"],
            &["log", "--textconv"],
            &["log", "--show-signature"],
            &["log", "--format=%G?"],
            &["log", "--pretty", "format:%GK"],
            &["show", "--ext-diff", "HEAD"],
            &["diff", "--no-index", "a", "b"],
            &["diff", "/etc/passwd", "/etc/hosts"],
            &["diff", "--", "../../x", "y"],
            &["diff", "src/../../x", "y"],
            &["diff", "C:/x", "y"],
            &["diff", "-O/etc/passwd"],
            &["show", "ext::sh"],
            &["commit"],
            &["commit", "-F", "/etc/passwd"],
            &["commit", "--file=/etc/passwd"],
            &["commit", "-m", "x", "--amend"],
            &["commit", "-m", " "],
            &["commit", "-e", "-m", "x"],
            &["commit", "-S", "-m", "x"],
            &["add", "--pathspec-from-file=/etc/passwd"],
            &["add", "-p"],
            &["add", "-e"],
            &["cherry-pick", "--strategy=evil", "abc"],
            &["cherry-pick", "-Xours", "abc"],
            &["cherry-pick", "-e", "abc"],
            &["cherry-pick", "-m", "x", "abc"],
            &["cherry-pick", "--gpg-sign=x", "abc"],
            &["checkout", "-b", "--orphan"],
            &["switch", "--create=--force"],
            &["switch", "--recurse-submodules", "main"],
            &["branch", "-D", "main"],
            &["branch", "--set-upstream-to=x"],
            &["branch", "--edit-description"],
        ] {
            assert!(parse(line).is_err(), "{line:?}: {:?}", parse(line));
        }
        assert!(parse(&vec!["log"; ARGUMENTS_MAX + 1]).is_err());
        assert!(parse(&["log", "a\0b"]).is_err());
    }
}
