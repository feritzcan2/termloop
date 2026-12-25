//! The .NET runtimes that a repository's targets need beside its SDK.

use termloop_domain::RunEnvironmentSource as Source;

use super::*;
use crate::runtime::playbook_evaluation::environment_setup::automation::AutomaticStep;

#[test]
fn a_net_project_gets_every_runtime_its_targets_name() {
    let images = |recipe: &Recipe| {
        let plan = recipe.image_plan();
        plan.copies
            .into_iter()
            .map(|(image, folder)| {
                let image = image.trim_start_matches("mcr.microsoft.com/dotnet/");
                format!("{image} {}", folder.trim_start_matches("/usr/share/dotnet"))
            })
            .collect::<Vec<_>>()
    };
    let library = "<TargetFrameworks Condition=\"'$(OS)' == 'Windows_NT'\">net471;net462</TargetFrameworks>\
        <TargetFrameworks>$(TargetFrameworks);net10.0;net9.0;net8.0;netstandard2.0</TargetFrameworks>\
        <TargetFrameworkVersion>v4.8</TargetFrameworkVersion>";
    let recipe = of(&[
        (
            "global.json",
            r#"{"sdk":{"version":"11.0.100","rollForward":"latestFeature"}}"#,
        ),
        ("Lib.sln", ""),
        ("src/Lib/Lib.csproj", library),
        (
            "test/Lib.Tests/Lib.Tests.csproj",
            "<TargetFramework>net9.0</TargetFramework>",
        ),
    ]);
    assert_eq!(
        images(&recipe),
        [
            "sdk:11.0-resolute ",
            "aspnet:8.0-bookworm-slim /shared",
            "aspnet:9.0-bookworm-slim /shared",
            "aspnet:10.0-noble /shared",
        ]
    );
    assert!(recipe.set_up[0].starts_with("for release in 8.0 9.0 10.0; do "));
    assert!(recipe.set_up[1].starts_with("dotnet restore"));
    assert!(recipe.is_complete());

    // One it has no runtime for is no reason to do nothing: the agent hears it.
    let recipe = of(&[
        (
            "global.json",
            r#"{"tools":{"runtimes":{"dotnet":["8.0.11","$(evil)","9.0.0; evil"]}}}"#,
        ),
        (
            "App.csproj",
            "<TargetFrameworks>netcoreapp3.1;net5.0;net6.0;net7.0;netcoreapp2.1;net10.0-windows</TargetFrameworks>",
        ),
    ]);
    assert_eq!(
        images(&recipe),
        ["sdk:10.0-noble ", "aspnet:8.0-bookworm-slim /shared"]
    );
    assert!(recipe.set_up[0].starts_with("for release in 8.0 7.0 6.0 5.0 3.1; do "));
    let only_the_sdk = of(&[("App.csproj", "<TargetFramework>net10.0</TargetFramework>")]);
    assert_eq!(only_the_sdk.set_up.len(), 1);
    assert!(recipe.is_complete());
}

#[test]
fn a_runtime_that_does_not_come_is_left_out_and_the_rest_is_set_up() {
    let targets = "<TargetFrameworks>net8.0;net9.0;net11.0</TargetFrameworks>";
    for says in ["manifest unknown", "connection reset"] {
        let mut setting = Setting::automatic();
        setting.holds(&[("App.csproj", targets)]);
        setting.engine(Engine {
            fails: "pull --quiet -- mcr.microsoft.com/dotnet/aspnet:8.0",
            says,
            ..ENGINE
        });
        assert_eq!(setting.prepares(), [Source::Recipe], "{says}");
        assert_eq!(setting.automation()["state"], "ready");
        let copied = setting.run.cli.calls_of("run");
        let copies = |image: &str| {
            let mut parts = copied.iter().flatten();
            parts.any(|part| part.starts_with(image))
        };
        assert!(copies("mcr.microsoft.com/dotnet/aspnet:9.0"));
        assert!(!copies("mcr.microsoft.com/dotnet/aspnet:8.0"));
        // A run asks the image which ones it has.
        let commands = &setting.status()["configuration"]["setupCommands"];
        assert!(commands[0].as_str().unwrap().contains("in 8.0 9.0; do"));
    }

    // Without its SDK there is nothing.
    let mut setting = Setting::automatic();
    setting.holds(&[("App.csproj", targets)]);
    setting.engine(Engine {
        fails: "pull --quiet -- mcr.microsoft.com/dotnet/sdk",
        says: "connection reset",
        ..ENGINE
    });
    let AutomaticStep::SetUp(plan) = setting.look() else {
        panic!("nothing began");
    };
    let run_id = plan.run_id().to_owned();
    let end = plan.run(|_| ());
    setting.finish(&run_id, end);
    assert_eq!(setting.automation()["waitingFor"], "download");
}

/// `cargo test -p termloop-core --lib a_real_engine_runs_every_target --
/// --ignored --nocapture`
#[test]
#[ignore = "needs a Docker engine and the internet, and pulls images of .NET"]
fn a_real_engine_runs_every_target_of_a_net_project() {
    // The build starts what it made, each time on its own runtime.
    const PROJECT: &str = r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><OutputType>Exe</OutputType><TargetFrameworks>net8.0;net9.0;net10.0;net11.0</TargetFrameworks></PropertyGroup>
  <Target Name="Starts" AfterTargets="Build" Condition="'$(TargetFramework)' != ''"><Exec Command="dotnet &quot;$(TargetPath)&quot; $(TargetFramework)" /></Target>
</Project>"#;
    const PROGRAM: &str = r#"var runs = $"net{System.Environment.Version.ToString(2)}";
System.Console.WriteLine($"{args[0]} on {runs}");
return args[0] == runs ? 0 : 1;"#;
    let mut setting = Setting::automatic();
    let _leaves = setting.on_this_engine(&[("App.csproj", PROJECT), ("Program.cs", PROGRAM)]);
    let tried = setting.prepares();
    println!("{}", setting.status());
    assert_eq!(tried, [Source::Recipe]);
    assert_eq!(setting.automation()["state"], "ready");
}

const RELEASE: &str =
    "dotnet build App.sln -c Release --no-restore && dotnet test Unit -c Release --no-build";

impl Setting {
    /// Its agent hands in a build in Release, on an engine like `engine`.
    fn builds_in_release(engine: Engine) -> Self {
        let mut setting = Self::automatic();
        setting.has_agent(true);
        setting.holds(&super::automation::RUBY);
        setting.engine(engine);
        setting.sets_up_with(|bench, _| {
            let accepted = bench.submit(json!({
                "script": "set -e\napt-get install -y dotnet",
                "fetchCommands": ["NUGET_PACKAGES=/cache/nuget dotnet restore App.sln"],
                "setupCommands": ["dotnet restore App.sln"],
                "checkCommand": RELEASE,
            }));
            assert_eq!(accepted["status"], "accepted");
        });
        setting
    }

    fn builds(&self) -> Vec<String> {
        let ran = self.run.cli.calls_of("exec");
        ran.iter()
            .map(|call| call.last().unwrap().clone())
            .filter(|command| command.starts_with("dotnet build"))
            .collect()
    }

    fn told_to_the_next_one(&mut self) -> String {
        let claim = self.run.claim("first");
        let plan = self.run.plan(&claim);
        plan.launch.delivered_prompt().unwrap().to_owned()
    }

    /// The volumes that were filled, and those of them that are gone.
    fn caches(&self) -> (Vec<String>, Vec<String>) {
        let calls = self.run.cli.calls_of("volume");
        let of = |verb: &str| {
            calls
                .iter()
                .filter(|call| call[1] == verb && call.last().unwrap().ends_with("-cache"))
                .map(|call| call.last().unwrap().clone())
                .collect::<Vec<_>>()
        };
        (of("create"), of("rm"))
    }
}

#[test]
fn an_agents_release_build_is_restored_for_release_and_told_to_the_next_one() {
    let mut setting = Setting::builds_in_release(ENGINE);
    let status = setting.status();
    let configuration = &status["configuration"];
    let restore = "dotnet restore -p:Configuration=Release App.sln";
    assert_eq!(configuration["setupCommands"], json!([restore]));
    assert_eq!(
        configuration["warmUpCommands"],
        json!([format!("NUGET_PACKAGES=/cache/nuget {restore}")])
    );
    // It is for this processor, so nothing else is tried.
    assert_eq!(setting.builds(), [RELEASE]);
    let told = setting.told_to_the_next_one();
    assert!(told.contains(&format!(r#"{{"command":"{RELEASE}","step":"build"}}"#)));
    assert!(told.contains("Keep their configuration"));
}

#[test]
fn a_build_for_another_processor_gives_way_to_debug() {
    let mut setting = Setting::builds_in_release(ARM);
    let debug = RELEASE.replace("Release", "Debug");
    assert_eq!(setting.builds(), [RELEASE, &debug]);
    assert_eq!(
        setting.status()["configuration"]["setupCommands"],
        json!(["dotnet restore -p:Configuration=Debug App.sln"])
    );
    // The cache is the second one's, and the first is not left behind.
    let (made, gone) = setting.caches();
    let store = &setting.run.runtime.store;
    let current = store.project_run_caches()[0].current.as_ref().unwrap();
    assert_eq!(made.len(), 2);
    assert_eq!((&current.volume, &gone), (&made[1], &vec![made[0].clone()]));
    let told = setting.told_to_the_next_one();
    assert!(told.contains(&debug) && !told.contains(RELEASE));
    assert!(told.contains("Keep their configuration"));
}

#[test]
fn where_debug_does_no_better_the_first_stays_and_agents_are_told() {
    for (foreign, fails) in [
        ("dotnet build", "nothing at all"),
        ("-c Release", "-c Debug"),
    ] {
        let mut setting = Setting::builds_in_release(Engine {
            foreign,
            fails,
            ..ENGINE
        });
        assert_eq!(setting.builds().len(), 2);
        assert_eq!(setting.automation()["state"], "ready");
        let (made, gone) = setting.caches();
        assert_eq!(gone, [made[1].clone()], "{foreign}");
        let told = setting.told_to_the_next_one();
        assert!(told.contains(RELEASE));
        assert!(
            told.contains("Building in `Release` makes parts of this repository for `linux-x64`")
        );
        assert!(!told.contains("Keep their configuration"));
    }
}

/// Release is for another processor there.
const ARM: Engine = Engine {
    foreign: "-c Release",
    ..ENGINE
};

impl Setting {
    /// As a server left it that did not look at what a build makes, and whose
    /// recipes were others.
    fn is_from_before(&mut self, check: &str) {
        let runtime = &mut self.run.runtime;
        let mut old = runtime.automation_of(&self.run.project);
        old.proved = None;
        old.fingerprint = Some("another".into());
        old.agent_setup.as_mut().unwrap().check_command = check.into();
        runtime.keep_automation(old).unwrap();
    }
}

#[test]
fn a_setup_from_before_is_repeated_without_a_person_or_an_agent() {
    let mut setting = Setting::builds_in_release(ARM);
    setting.is_from_before(RELEASE);
    let before = setting.status()["configuration"].clone();
    let AutomaticStep::SetUp(plan) = setting.look() else {
        panic!("nothing began");
    };
    // The present one is used until the new one worked.
    assert_eq!(setting.status()["configuration"], before);
    assert_eq!(setting.automation()["state"], "ready");
    let run_id = plan.run_id().to_owned();
    let cancel = plan.cancellation();
    let end = plan.run(|step| {
        if step == EnvironmentSetupStep::Agent {
            cancel.cancel();
        }
    });
    assert!(setting.finish(&run_id, end), "an agent was asked");
    let debug = RELEASE.replace("Release", "Debug");
    assert_eq!(setting.builds(), [RELEASE, &debug, RELEASE, &debug]);
    assert_eq!(setting.automation()["level"], "agent");
    let automation = setting.run.runtime.automation_of(&setting.run.project);
    assert_eq!(automation.proved.unwrap().build, debug);
    assert_eq!(automation.agent_setup.unwrap().check_command, debug);
    assert!(setting.does_nothing());
}

#[test]
fn a_setup_that_names_the_old_proxy_is_worked_out_anew_and_only_that_one() {
    let mut setting = Setting::builds_in_release(ARM);
    assert!(setting.does_nothing());
    let runtime = &mut setting.run.runtime;
    let mut old = runtime.automation_of(&setting.run.project);
    old.agent_setup.as_mut().unwrap().fetch_commands =
        vec!["tool fetch --proxy http://termloop-proxy:3128".into()];
    runtime.keep_automation(old).unwrap();
    setting.has_agent(false);
    let before = setting.status()["configuration"].clone();
    // Without an agent nothing better can be found, and the present one stays.
    assert_eq!(setting.prepares(), []);
    assert_eq!(setting.status()["configuration"], before);
    let automation = setting.run.runtime.automation_of(&setting.run.project);
    assert_eq!(automation.agent_setup, None);
    // One that comes is asked.
    setting.has_agent(true);
    assert!(matches!(setting.look(), AutomaticStep::SetUp(_)));
}

#[test]
fn a_renewal_that_fails_keeps_the_present_one_and_is_not_begun_at_every_look() {
    let mut setting = Setting::builds_in_release(ARM);
    setting.has_agent(false);
    setting.is_from_before("dotnet build App.sln && runs forever");
    let before = setting.status()["configuration"].clone();
    assert_eq!(setting.prepares(), [Source::Agent]);
    assert_eq!(setting.status()["setUp"]["state"], "failed");
    assert!(setting.does_nothing());
    assert_eq!(setting.status()["configuration"], before);
}

const PROJECT: &str = r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>
  <PropertyGroup Condition="'$(Configuration)' == 'Release'">
    <RuntimeIdentifier>linux-x64</RuntimeIdentifier><SelfContained>false</SelfContained>
  </PropertyGroup>
</Project>
"#;
const PLAIN: &str = r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>
</Project>
"#;

/// `cargo test -p termloop-core --lib a_real_engine_leaves -- --ignored
/// --nocapture`
#[test]
#[ignore = "needs a Docker engine on arm64 and the internet, and pulls the .NET SDK"]
fn a_real_engine_leaves_a_configuration_for_another_processor() {
    let solution =
        "<Solution><Project Path=\"A/A.csproj\" /><Project Path=\"B/B.csproj\" /></Solution>\n";
    let mut setting = Setting::automatic();
    setting.has_agent(true);
    let _leaves = setting.on_this_engine(&[
        // No recipe knows it, so an agent is asked.
        ("Gemfile", ""),
        ("App.slnx", solution),
        ("A/A.csproj", PROJECT),
        ("A/A.cs", "public class A { }\n"),
        ("B/B.csproj", PLAIN),
        ("B/B.cs", "public class B { }\n"),
    ]);
    let ended = setting.sets_up_with(|bench, _| {
        let accepted = bench.submit(json!({
            "script": "set -e\ncurl -fsSL https://dot.net/v1/dotnet-install.sh | bash -s -- --channel 10.0 --install-dir /opt/dotnet\nln -s /opt/dotnet/dotnet /usr/local/bin/dotnet",
            "fetchCommands": ["NUGET_PACKAGES=/cache/nuget dotnet restore App.slnx"],
            "setupCommands": ["dotnet restore App.slnx"],
            "checkCommand": "dotnet build App.slnx -c Release --no-restore",
        }));
        println!("{accepted}");
    });
    println!("{ended}");
    assert_eq!(ended["state"], "succeeded");
    let project = setting.run.project.clone();
    let proved = setting.run.runtime.automation_of(&project).proved.unwrap();
    println!("{proved:?}");
    assert_eq!(proved.configuration.as_deref(), Some("Debug"));
    assert!(proved.foreign_runtimes.is_empty());
}
