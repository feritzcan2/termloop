//! Which configuration of a .NET project a command builds. A restore reads the
//! project files for one configuration, and packages or runtimes that only
//! another one names are then missing: it has to be the one that is built.

use termloop_domain::{AgentEnvironmentSetup, RUN_SETUP_COMMAND_MAX_BYTES};

const RESTORE: &str = "dotnet restore";
const NAME_MAX_BYTES: usize = 40;

/// The configuration `command` builds when that is not the one a restore takes
/// by itself.
fn other_than_debug(command: &str) -> Option<&str> {
    let words = command.split_whitespace().collect::<Vec<_>>();
    let start = words.iter().position(|word| *word == "dotnet")?;
    let words = &words[start..];
    let named = words.iter().enumerate().find_map(|(at, word)| {
        if matches!(*word, "-c" | "--configuration") {
            return words.get(at + 1).copied();
        }
        ["-c=", "--configuration=", "-c:", "--configuration:"]
            .iter()
            .chain(&["-p:Configuration=", "/p:Configuration="])
            .chain(&["--property:Configuration=", "-property:Configuration="])
            .find_map(|option| word.strip_prefix(option))
    });
    let publishes = matches!(words.get(1), Some(&"publish" | &"pack"));
    named
        .or(publishes.then_some("Release"))
        .filter(|name| !name.eq_ignore_ascii_case("Debug") && is_plain(name))
}

fn is_plain(name: &str) -> bool {
    (1..=NAME_MAX_BYTES).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

/// `setup` with every restore for the configuration that its own check builds.
/// What names one already stays as it is.
pub(super) fn restoring_what_is_built(setup: &AgentEnvironmentSetup) -> AgentEnvironmentSetup {
    let mut setup = setup.clone();
    let Some(name) = [Some(&setup.check_command), setup.test_command.as_ref()]
        .into_iter()
        .flatten()
        .find_map(|command| other_than_debug(command))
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
}
