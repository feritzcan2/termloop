//! Which configuration of a .NET project a command builds, and for which
//! runtime. A restore reads the project files for one configuration, and
//! packages or runtimes that only another one names are then missing: it has
//! to be the one that is built. And a configuration can name a runtime for
//! another processor, whose output builds here and does not load.

use termloop_domain::{AgentEnvironmentSetup, RUN_SETUP_COMMAND_MAX_BYTES};

const RESTORE: &str = "dotnet restore";
const DEBUG: &str = "Debug";
const NAME_MAX_BYTES: usize = 40;
const CONFIGURATION: [&str; 2] = ["-c", "--configuration"];
const RUNTIME: [&str; 4] = ["-r", "--runtime", "-a", "--arch"];
/// Of those that set a property.
const PROPERTY: [&str; 6] = [
    "-p:",
    "/p:",
    "--property:",
    "-property:",
    "/property:",
    "-p=",
];

/// The steps of a command that are joined with `&&`, each with its words. The
/// blanks between them come back when they are joined.
fn steps(command: &str) -> Vec<Vec<&str>> {
    command
        .split("&&")
        .map(|step| step.split(' ').collect())
        .collect()
}

/// Where the arguments of `dotnet` begin in a step that runs it.
fn after_dotnet(words: &[&str]) -> Option<usize> {
    let at = words.iter().position(|word| *word == "dotnet")?;
    // Only variables stand before a program.
    words[..at]
        .iter()
        .all(|word| word.is_empty() || word.contains('='))
        .then_some(at + 1)
}

/// The value of an option in one word, such as `-c=Release`.
fn joined<'a>(word: &'a str, options: &[&str], property: &str) -> Option<(&'a str, &'a str)> {
    let value = options
        .iter()
        .find_map(|option| word.strip_prefix(option)?.strip_prefix(['=', ':']))
        .or_else(|| {
            PROPERTY.iter().find_map(|option| {
                word.strip_prefix(option)?
                    .strip_prefix(property)?
                    .strip_prefix('=')
            })
        })?;
    Some((&word[..word.len() - value.len()], value))
}

/// The configuration that `command` builds, when it builds .NET.
pub(super) fn built_by(command: &str) -> Option<&str> {
    steps(command).into_iter().find_map(|words| {
        let words = &words[after_dotnet(&words)?..];
        let verb = words.iter().find(|word| !word.is_empty())?;
        let usual = match *verb {
            "build" | "test" | "run" | "msbuild" => DEBUG,
            "publish" | "pack" => "Release",
            _ => return None,
        };
        let named = words.iter().enumerate().find_map(|(at, word)| {
            if CONFIGURATION.contains(word) {
                return words[at + 1..]
                    .iter()
                    .find(|word| !word.is_empty())
                    .copied();
            }
            joined(word, &CONFIGURATION, "Configuration").map(|(_, value)| value)
        });
        Some(named.unwrap_or(usual)).filter(|name| is_plain(name))
    })
}

fn is_plain(name: &str) -> bool {
    (1..=NAME_MAX_BYTES).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn all_of(setup: &mut AgentEnvironmentSetup) -> impl Iterator<Item = &mut String> {
    setup
        .fetch_commands
        .iter_mut()
        .chain(&mut setup.setup_commands)
        .chain([&mut setup.check_command])
        .chain(&mut setup.test_command)
}

/// `setup` with every restore for the configuration that its own check builds.
/// What names one already stays as it is.
pub(super) fn restoring_what_is_built(setup: &AgentEnvironmentSetup) -> AgentEnvironmentSetup {
    let mut setup = setup.clone();
    let Some(name) = [Some(&setup.check_command), setup.test_command.as_ref()]
        .into_iter()
        .flatten()
        .filter_map(|command| built_by(command))
        .find(|name| !name.eq_ignore_ascii_case(DEBUG))
        .map(str::to_owned)
    else {
        return setup;
    };
    for command in setup
        .fetch_commands
        .iter_mut()
        .chain(&mut setup.setup_commands)
    {
        if command.contains("Configuration=") {
            continue;
        }
        let restores = command.replace(RESTORE, &format!("{RESTORE} -p:Configuration={name}"));
        if restores.len() <= RUN_SETUP_COMMAND_MAX_BYTES {
            *command = restores;
        }
    }
    setup
}

/// The same setup in Debug and without the runtimes of `foreign`, which its
/// output is for. `None` when that is no other setup.
pub(super) fn for_this_processor(
    setup: &AgentEnvironmentSetup,
    foreign: &[String],
) -> Option<AgentEnvironmentSetup> {
    if foreign.is_empty() {
        return None;
    }
    let mut other = setup.clone();
    for command in all_of(&mut other) {
        *command = in_debug(command, foreign);
    }
    (other != *setup && other.problem().is_none()).then_some(other)
}

fn in_debug(command: &str, foreign: &[String]) -> String {
    let is_foreign = |value: &str| {
        foreign.iter().any(|runtime| {
            runtime == value
                || runtime
                    .rsplit_once('-')
                    .is_some_and(|(_, processor)| processor == value)
        })
    };
    steps(command)
        .into_iter()
        .map(|words| {
            let Some(start) = after_dotnet(&words) else {
                return words.join(" ");
            };
            let mut kept = words[..start]
                .iter()
                .map(|word| (*word).to_owned())
                .collect::<Vec<_>>();
            let mut names_one = false;
            let mut rest = words[start..].iter();
            while let Some(word) = rest.next() {
                if CONFIGURATION.contains(word) {
                    rest.find(|value| !value.is_empty());
                    names_one = true;
                    kept.extend([(*word).to_owned(), DEBUG.to_owned()]);
                } else if RUNTIME.contains(word) {
                    let value = rest.find(|value| !value.is_empty()).copied();
                    let value = value.unwrap_or_default();
                    if !is_foreign(value) {
                        kept.extend([(*word).to_owned(), value.to_owned()]);
                    }
                } else if let Some((option, _)) = joined(word, &CONFIGURATION, "Configuration") {
                    names_one = true;
                    kept.push(format!("{option}{DEBUG}"));
                } else if joined(word, &RUNTIME, "RuntimeIdentifier")
                    .is_none_or(|(_, value)| !is_foreign(value))
                {
                    kept.push((*word).to_owned());
                }
            }
            let verb = (start..kept.len()).find(|at| !kept[*at].is_empty());
            if let Some(verb) = verb
                && !names_one
                && ["publish", "pack"].contains(&kept[verb].as_str())
            {
                kept.insert(verb + 1, format!("-c {DEBUG}"));
            }
            kept.join(" ")
        })
        .collect::<Vec<_>>()
        .join("&&")
}

/// `command` without its own tests, which found nothing to run. As it is when
/// nothing would be built then.
pub(super) fn without_tests(command: &str) -> String {
    let kept = command
        .split("&&")
        .map(str::trim)
        .filter(|step| !step.contains("dotnet test"))
        .collect::<Vec<_>>();
    if kept.iter().any(|step| step.contains("dotnet ")) {
        kept.join(" && ")
    } else {
        command.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(restore: &str, check: &str) -> AgentEnvironmentSetup {
        AgentEnvironmentSetup {
            fetch_commands: vec![format!("NUGET_PACKAGES=/cache/nuget {restore}")],
            setup_commands: vec![restore.into()],
            check_command: check.into(),
            ..AgentEnvironmentSetup::default()
        }
    }

    #[test]
    fn packages_are_restored_for_what_is_built() {
        for (check, restored) in [
            (
                "dotnet build App.sln -c Release --no-restore",
                "-p:Configuration=Release ",
            ),
            (
                "cd src && dotnet test --configuration=Staging.EU",
                "-p:Configuration=Staging.EU ",
            ),
            ("dotnet build /p:Configuration=CI", "-p:Configuration=CI "),
            ("dotnet publish App", "-p:Configuration=Release "),
            ("dotnet build App.sln --no-restore", ""),
            ("dotnet build -c Debug", ""),
            ("dotnet build -c $(evil)", ""),
            ("npm run build -c Release", ""),
            ("dotnet build && sh -c ./x", ""),
        ] {
            let made = restoring_what_is_built(&setup("dotnet restore App.sln", check));
            let expected = format!("dotnet restore {restored}App.sln");
            assert_eq!(made.setup_commands[0], expected, "{check}");
            assert_eq!(
                made.fetch_commands,
                [format!("NUGET_PACKAGES=/cache/nuget {expected}")]
            );
        }
        let bare = restoring_what_is_built(&setup("dotnet restore", "dotnet build -c Release"));
        assert_eq!(
            bare.setup_commands,
            ["dotnet restore -p:Configuration=Release"]
        );
        let own = setup(
            "dotnet restore -p:Configuration=Debug",
            "dotnet build -c Release",
        );
        assert_eq!(restoring_what_is_built(&own), own);
    }

    #[test]
    fn a_test_of_another_configuration_counts_when_the_build_names_none() {
        let mut setup = setup("dotnet restore", "npm run build");
        setup.test_command = Some("dotnet test -c Release".into());
        let made = restoring_what_is_built(&setup);
        assert!(made.setup_commands[0].ends_with("Configuration=Release"));
    }

    #[test]
    fn debug_takes_the_place_of_what_builds_for_another_processor() {
        let foreign = ["linux-x64".to_owned()];
        for (command, debug) in [
            (
                "dotnet build App.sln -c Release -m:4 && dotnet test T -c Release --no-build",
                "dotnet build App.sln -c Debug -m:4 && dotnet test T -c Debug --no-build",
            ),
            (
                "A=1 dotnet restore -p:Configuration=Release App.sln",
                "A=1 dotnet restore -p:Configuration=Debug App.sln",
            ),
            (
                "dotnet build --configuration=Release -r linux-x64 x",
                "dotnet build --configuration=Debug x",
            ),
            (
                "dotnet test -p:RuntimeIdentifier=linux-x64 --arch x64",
                "dotnet test",
            ),
            ("dotnet build -r linux-arm64", "dotnet build -r linux-arm64"),
            ("dotnet publish App", "dotnet publish -c Debug App"),
            ("tar -c Release", "tar -c Release"),
        ] {
            assert_eq!(in_debug(command, &foreign), debug);
        }
        let release = setup("dotnet restore", "dotnet build -c Release");
        assert_eq!(for_this_processor(&release, &[]), None);
        assert!(for_this_processor(&release, &foreign).is_some());
        // Nothing is left to try.
        let debug = setup("dotnet restore", "dotnet build -c Debug");
        assert_eq!(for_this_processor(&debug, &foreign), None);
    }

    #[test]
    fn a_build_stays_without_the_tests_it_did_not_have() {
        assert_eq!(
            without_tests("dotnet build -c Debug && dotnet test T --no-build"),
            "dotnet build -c Debug"
        );
        assert_eq!(without_tests("cd a && dotnet test"), "cd a && dotnet test");
    }
}
