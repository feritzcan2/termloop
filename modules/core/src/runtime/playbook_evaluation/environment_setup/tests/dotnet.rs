//! The .NET runtimes that a repository's targets need beside its SDK.

use termloop_domain::RunEnvironmentSource as Source;

use super::*;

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
    assert!(recipe.set_up[0].starts_with("dotnet restore"));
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
    assert_eq!(
        recipe.set_up[0],
        "echo 'No runtime is installed here for .NET 2.1, 3.1, 5.0, 6.0 and others. Tests for it \
         cannot run here; run those for the other target frameworks.'"
    );
    assert!(recipe.is_complete());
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
