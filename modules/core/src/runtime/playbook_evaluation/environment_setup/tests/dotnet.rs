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

#[test]
fn an_agents_release_build_is_restored_for_release_and_told_to_the_next_one() {
    let mut setting = Setting::automatic();
    setting.has_agent(true);
    setting.holds(&super::automation::RUBY);
    setting.sets_up_with(|bench, _| {
        let accepted = bench.submit(json!({
            "script": "set -e\napt-get install -y dotnet",
            "fetchCommands": ["NUGET_PACKAGES=/cache/nuget dotnet restore App.sln"],
            "setupCommands": ["dotnet restore App.sln"],
            "checkCommand": "dotnet build App.sln -c Release --no-restore",
        }));
        assert_eq!(accepted["status"], "accepted");
    });
    let status = setting.status();
    let configuration = &status["configuration"];
    let restore = "dotnet restore -p:Configuration=Release App.sln";
    assert_eq!(configuration["setupCommands"], json!([restore]));
    assert_eq!(
        configuration["warmUpCommands"],
        json!([format!("NUGET_PACKAGES=/cache/nuget {restore}")])
    );
    let claim = setting.run.claim("first");
    let plan = setting.run.plan(&claim);
    let prompt = plan.launch.delivered_prompt().unwrap();
    assert!(
        prompt.contains(
            r#"{"command":"dotnet build App.sln -c Release --no-restore","step":"build"}"#
        )
    );
}
