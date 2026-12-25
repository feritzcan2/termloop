//! What only an engine can say of kept builds and of the work the server does
//! by itself. Each test takes everything away that it made, also when it
//! fails: `cargo test -p termloop-teams-containers --lib kept_tree::real_engine
//! -- --ignored --nocapture --test-threads=1`.

use std::path::Path;
use std::time::Instant;

use termloop_domain::{RunNetwork, RunPackage, RunPackageKind as Kind};

use super::tests::write;
use super::*;
use crate::CommandUser;
use crate::cache::RunCacheMount;
use crate::images::{EngineKind, EngineMachine};
use crate::packages::AddedPackages;
use crate::tests::{Folders, RealEngine, environment, request};

const GCC: &str = "buildpack-deps:bookworm";
const NET: &str = "mcr.microsoft.com/dotnet/sdk:10.0-noble";

struct Removed(Arc<RunContainer>);

impl Drop for Removed {
    fn drop(&mut self) {
        assert!(self.0.remove() || std::thread::panicking());
    }
}

impl Removed {
    fn says(&self, command: &str) -> String {
        let ran = self.0.run_command(command, None, CommandUser::Own).unwrap();
        assert_eq!(ran.exit_code, Some(0), "{command}: {}", ran.output);
        ran.output.trim().to_owned()
    }
}

fn asked(folders: &Folders, image: &str, memory_mb: u32) -> RunContainerRequest {
    let mut request = request(folders, environment());
    request.environment.image = image.into();
    request.environment.memory_mb = memory_mb;
    request.environment.cpus = 2;
    request.environment.disk_mb = Some(2_048);
    request.environment.command_timeout_seconds = 240;
    request.environment.total_seconds = 900;
    request.environment.workspace_storage = Some(RunWorkspaceStorage::Disk);
    request
}

/// The same as the server's own build of a branch.
fn building(request: &RunContainerRequest, volume: &str, build: &str) -> RunContainerRequest {
    let mut building = request.clone();
    building.run_id = "kept-build".into();
    building.tree = KeptTree::Fill(volume.into());
    building.environment.setup_commands = vec![build.into()];
    building
}

/// Commits the sources as they are and gives the request that commit. Docker
/// Desktop does not see at once that a folder was made anew, so each has a
/// name of its own.
fn commit(root: &Path, request: &mut RunContainerRequest) {
    let made = crate::tests::git_copy::small_repository_of(&root.join("source"));
    let place = root.join(termloop_platform::generate_opaque_id());
    std::fs::rename(made.parent().unwrap(), &place).unwrap();
    request.git = Some(place.join(made.file_name().unwrap()));
    std::fs::remove_dir_all(root.join("source/.git")).unwrap();
}

/// Without an answer no build is ever kept.
#[test]
#[ignore = "needs a Docker engine with the proxy image"]
fn a_real_engine_says_how_much_disk_is_free() {
    let folders = Folders::new();
    let engine = RealEngine::new(&folders);
    let free = engine.free_disk_in_engine_mb();
    assert!(free.is_some_and(|free| free > 0), "{free:?}");
}

/// Builds a made-up program with `make`, keeps that, and begins runs from it.
#[test]
#[ignore = "needs a Docker engine with buildpack-deps:bookworm"]
fn a_real_engine_lets_runs_begin_from_a_kept_build() {
    let folders = Folders::new();
    let engine = RealEngine::new(&folders);
    let root = &folders.0;
    write(
        root,
        "source/Makefile",
        "all: bin/a bin/b\nbin/%: %.c\n\tmkdir -p bin\n\tcc -o $@ $<\n\techo $< >> bin/made\n",
    );
    write(root, "source/.gitignore", "bin/\n");
    write(root, "source/a.c", "int main(void) { return 0; }\n");
    write(root, "source/b.c", "int main(void) { return 0; }\n");
    let mut request = asked(&folders, GCC, 1_024);
    commit(root, &mut request);
    let volume = engine.tree_volume_name();
    let built = engine.build_tree(&building(&request, &volume, "make"));
    assert!(built.kept_mb.is_some(), "{:?}", built.commands);
    assert_eq!(engine.kept_volumes(), Some(vec![volume.clone()]));

    request.tree = KeptTree::ReadOnly {
        volume: volume.clone(),
        build: "make".into(),
    };
    let mut says = |text: &str, command: &str| {
        write(root, "source/b.c", text);
        commit(root, &mut request);
        let run = Removed(engine.start(&request).unwrap().container);
        let ran = run.says(command);
        let has_tree = run.0.has_kept_tree();
        // The engine keeps the tree while a run is on it.
        assert!(!has_tree || !engine.remove_cache_volume(&volume));
        (has_tree, ran)
    };
    let made = "sort bin/made | uniq -c | tr -s ' \\n' ' '; ls -a | grep -c termloop";
    // The kept build made each once; only what differs is made again.
    let (has_tree, said) = says(
        "int main(void) { return 1; }\n",
        &format!("{made}; bin/b; echo $?"),
    );
    assert_eq!((has_tree, said.as_str()), (true, "1 a.c 2 b.c 0\n1"));
    // Nothing of that run is in the tree.
    let (has_tree, said) = says(
        "int main(void) { return 0; }\n",
        &format!("{made}; git status --porcelain"),
    );
    assert_eq!((has_tree, said.as_str()), (true, "1 a.c 1 b.c 0"));
    // Sources that do not build begin from nothing.
    let (has_tree, said) = says("no\n", "ls bin 2> /dev/null | wc -l");
    assert_eq!((has_tree, said.as_str()), (false, "0"));
}

/// What a compiler wrote and the hash of every program, over a kept build and
/// without one.
#[test]
#[ignore = "needs a Docker engine with the .NET SDK 10.0"]
fn a_real_net_solution_compiles_only_what_differs_and_equals_a_clean_build() {
    const BUILD: &str = "dotnet build App.slnx -m:2 -nodeReuse:false --nologo -v q";
    const PROJECTS: [&str; 5] = ["Base", "Left", "Right", "Alone", "App"];
    let folders = Folders::new();
    let engine = RealEngine::new(&folders);
    let root = &folders.0;
    let project = |name: &str, kind: &str, on: &[&str]| {
        let on = on
            .iter()
            .map(|on| format!("<ProjectReference Include=\"../{on}/{on}.csproj\"/>"))
            .collect::<String>();
        write(
            root,
            &format!("source/{name}/{name}.csproj"),
            &format!(
                "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework>{kind}</PropertyGroup><ItemGroup>{on}</ItemGroup></Project>"
            ),
        );
    };
    let class = |name: &str, says: &str| {
        write(
            root,
            &format!("source/{name}/It.cs"),
            &format!(
                "namespace {name}; public static class It {{ public static string Says() => {says}; }}\n"
            ),
        );
    };
    project("Base", "", &[]);
    project("Left", "", &["Base"]);
    project("Right", "", &["Base"]);
    project("Alone", "", &[]);
    project(
        "App",
        "<OutputType>Exe</OutputType>",
        &["Left", "Right", "Alone"],
    );
    class("Base", "\"base\"");
    class("Left", "Base.It.Says() + \" left\"");
    class("Right", "Base.It.Says() + \" right\"");
    class("Alone", "\"alone\"");
    write(
        root,
        "source/App/Program.cs",
        "System.Console.WriteLine($\"{Left.It.Says()}, {Right.It.Says()}, {Alone.It.Says()}\");\n",
    );
    write(root, "source/.gitignore", "bin/\nobj/\n");
    write(
        root,
        "source/App.slnx",
        &format!(
            "<Solution>{}</Solution>\n",
            PROJECTS
                .map(|name| format!("<Project Path=\"{name}/{name}.csproj\"/>"))
                .concat()
        ),
    );
    let mut request = asked(&folders, NET, 3_072);
    commit(root, &mut request);
    let volume = engine.tree_volume_name();
    let began = Instant::now();
    let built = engine.build_tree(&building(&request, &volume, BUILD));
    println!("kept {:?} MB in {:?}", built.kept_mb, began.elapsed());
    assert!(built.kept_mb.is_some(), "{:?}", built.commands);

    // A pull request: another commit with one changed library.
    class("Left", "Base.It.Says() + \" LEFT\"");
    commit(root, &mut request);
    let programs =
        "find . -path '*/bin/*' -type f ! -name '*.cache' -exec sha256sum {} + | sort -k 2";
    let compiled = "for one in Base Left Right Alone App; do test $one/obj/Debug/net10.0/$one.dll -nt /tmp/began && echo $one; done; true";
    // The time goes before the setup of the run, whose build is what counts.
    request.environment.setup_commands = vec!["touch /tmp/began && sleep 1".into()];
    request.tree = KeptTree::ReadOnly {
        volume,
        build: BUILD.into(),
    };
    let began = Instant::now();
    let (over_tree, over) = {
        let run = Removed(engine.start(&request).unwrap().container);
        println!("over the kept build in {:?}", began.elapsed());
        assert!(run.0.has_kept_tree());
        assert_eq!(
            run.says("dotnet App/bin/Debug/net10.0/App.dll"),
            "base LEFT, base right, alone"
        );
        (run.says(programs), run.says(compiled))
    };
    request.tree = KeptTree::None;
    let began = Instant::now();
    let run = Removed(engine.start(&request).unwrap().container);
    let started = began.elapsed();
    run.says(BUILD);
    println!("clean in {:?}, start {started:?}", began.elapsed());
    // By itself it has the commit in the version of every assembly.
    assert_eq!(run.says("env | grep -c SourceRevision; true"), "0");
    run.says(&format!(
        "git clean -fdxq && IncludeSourceRevisionInInformationalVersion=false {BUILD}"
    ));
    assert_eq!(run.says(compiled), PROJECTS.join("\n"));
    println!("compiled over the kept build: {over:?}");
    assert_eq!(over_tree, run.says(programs));
    assert_eq!(over, "Left");
}

/// A run beside the server's own build waits for nothing, and when there is
/// no memory for both the build ends. Each has a network of its own that
/// another container holds, and the run keeps its one.
#[test]
#[ignore = "needs a Docker engine with buildpack-deps:bookworm and the proxy image, and the internet"]
fn a_real_background_build_gives_way_to_a_run() {
    // Takes 100 MB each time, and holds them.
    let grows = |times: u32, then: u32| {
        format!(
            "echo x > grew && perl -e 'for (1..{times}) {{ $x .= q(a) x 100_000_000; select undef, undef, undef, 0.4 }} sleep {then}; print length $x'"
        )
    };
    let folders = Folders::new();
    let engine = RealEngine::new(&folders);
    write(&folders.0, "source/a", "a\n");
    let mut request = asked(&folders, GCC, 1_400);
    request.environment.network = RunNetwork::Internet;
    // Taken for smaller than it is, as a test must not fill the real one.
    let note_size = || {
        engine.gate.note_machine(Some(EngineMachine {
            kind: EngineKind::Unknown,
            cpus: 4,
            memory_mb: 2_048,
            free_disk_mb: None,
        }));
    };
    note_size();
    let volume = engine.tree_volume_name();
    let background = building(&request, &volume, &grows(9, 120));
    std::thread::scope(|scope| {
        let build = scope.spawn(|| engine.build_tree(&background));
        // It is at its height before the run comes.
        std::thread::sleep(Duration::from_secs(12));
        assert!(!build.is_finished());
        request.run_id = "check-1".into();
        let run = Removed(engine.start(&request).unwrap().container);
        note_size();
        // What the kernel ends first, should it have to choose.
        println!(
            "the run: {}",
            run.says("cat /proc/self/oom_score_adj /proc/self/oom_score")
        );
        let light = Instant::now();
        run.says("true");
        let waited = light.elapsed();
        println!("a light command took {waited:?} beside the build");
        assert!(waited < Duration::from_secs(5));
        assert!(!build.is_finished());
        let ran = run
            .0
            .run_command(&grows(10, 2), None, CommandUser::Own)
            .unwrap();
        println!("{ran:?}");
        assert_eq!(
            (ran.exit_code, ran.output.as_str()),
            (Some(0), "1000000000")
        );
        let built = build.join().unwrap();
        println!("the build: {:?}, {:?}", built.failure, built.commands);
        assert!(built.gave_way && built.kept_mb.is_none());
        assert!(run.0.is_running());
        run.says("curl -sS -m 20 -o /dev/null https://registry.npmjs.org/");
        assert_ne!(
            engine.measured("check-1").unwrap().killed_for_memory,
            Some(true)
        );
    });
}

/// A cache, a run that downloads one more package into its own copy, the new
/// cache with that, and a run that takes it from there without a network.
/// `$at` is the cache in each of the commands.
fn a_missing_package_comes_into_a_new_cache(
    image: &str,
    files: &[(&str, &str)],
    fill: &str,
    more: &str,
    offline: &str,
    expected: (Kind, &str, &str),
) {
    let folders = Folders::new();
    let engine = RealEngine::new(&folders);
    for (path, text) in files {
        write(&folders.0, &format!("source/{path}"), text);
    }
    let with = |cache: RunCacheMount, network: RunNetwork, commands: &[String]| {
        let mut request = asked(&folders, image, 2_048);
        request.cache = cache;
        request.environment.network = network;
        request.environment.cache_copy = Some(true);
        request.environment.setup_commands = commands.to_vec();
        request
    };
    let first = engine.cache_volume_name();
    let warmed = engine.warm_up(
        &with(
            RunCacheMount::Fill(first.clone()),
            RunNetwork::Internet,
            &[format!("at=/cache; {fill}")],
        ),
        &[],
    );
    assert!(warmed.failure.is_none() && warmed.size_mb.is_some());
    let filled = &warmed.commands[0];
    assert_eq!(
        filled.outcome,
        PlaybookEvaluatorSetupOutcome::Exited(0),
        "{}",
        filled.output
    );

    let starts = |cache: &str, network| {
        let request = with(RunCacheMount::ReadOnly(cache.into()), network, &[]);
        Removed(engine.start(&request).unwrap().container)
    };
    let state = "cd /cache && find . -type f -exec sha256sum {} + | sort | sha256sum";
    let (missing, before) = {
        let run = starts(&first, RunNetwork::Internet);
        assert_eq!(run.0.missing_packages(), []);
        run.says(&format!("at=$HOME/cache; {more}"));
        (run.0.missing_packages(), run.says(state))
    };
    println!("missing: {missing:?}");
    let (kind, name, version) = expected;
    let wanted = RunPackage {
        kind,
        name: name.into(),
        version: version.into(),
    };
    assert_eq!(missing, std::slice::from_ref(&wanted));

    // One that nobody has does not keep the other from coming.
    let gone = RunPackage {
        version: version.replace(char::is_numeric, "9") + "9",
        ..wanted.clone()
    };
    let second = engine.cache_volume_name();
    let began = Instant::now();
    let AddedPackages {
        fetched, size_mb, ..
    } = engine.add_packages(
        &with(
            RunCacheMount::Refill {
                volume: second.clone(),
                from: first.clone(),
            },
            RunNetwork::Internet,
            &[],
        ),
        &[gone, wanted.clone()],
    );
    println!(
        "fetched {fetched:?} in {:?}, {:?} MB before and {size_mb:?} MB now",
        began.elapsed(),
        warmed.size_mb
    );
    assert_eq!(fetched.unwrap(), [wanted]);

    let run = starts(&second, RunNetwork::None);
    run.says(&format!("at=$HOME/cache; {offline}"));
    assert_eq!(run.0.missing_packages(), []);
    drop(run);
    // The cache that runs still use is as it was, and has it not.
    let run = starts(&first, RunNetwork::None);
    assert_eq!(run.says(state), before);
    let ran = run.0.run_command(
        &format!("at=$HOME/cache; {offline}"),
        None,
        CommandUser::Own,
    );
    assert_ne!(ran.unwrap().exit_code, Some(0));
}

#[test]
#[ignore = "needs a Docker engine with the .NET SDK 10.0 and the proxy image, and the internet"]
fn a_real_net_run_shares_the_package_it_lacked() {
    let project = |packages: &str| {
        format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup><ItemGroup><PackageReference Include=\"Newtonsoft.Json\" Version=\"13.0.3\"/>{packages}</ItemGroup></Project>"
        )
    };
    let more = format!(
        "echo '{}' > It.csproj && NUGET_PACKAGES=$at/nuget dotnet build -v q --nologo -p:NuGetAudit=false",
        project("<PackageReference Include=\"Humanizer.Core\" Version=\"2.14.1\"/>")
    );
    a_missing_package_comes_into_a_new_cache(
        NET,
        &[("It.csproj", &project("")), (".gitignore", "bin/\nobj/\n")],
        "NUGET_PACKAGES=$at/nuget dotnet restore -p:NuGetAudit=false",
        &more,
        &more,
        (Kind::Nuget, "humanizer.core", "2.14.1"),
    );
}

const PACKAGE: &str = r#"{"name":"it","version":"1.0.0","dependencies":{"ms":"2.1.3"}}"#;

#[test]
#[ignore = "needs a Docker engine with node:22-bookworm and the proxy image, and the internet"]
fn a_real_npm_run_shares_the_package_it_lacked() {
    let lock = r#"{"name":"it","version":"1.0.0","lockfileVersion":3,"packages":{"":{"name":"it","version":"1.0.0","dependencies":{"ms":"2.1.3"}},"node_modules/ms":{"version":"2.1.3","resolved":"https://registry.npmjs.org/ms/-/ms-2.1.3.tgz"}}}"#;
    let install =
        "npm install @types/ms@2.1.0 --cache $at/npm --ignore-scripts --no-audit --no-fund";
    a_missing_package_comes_into_a_new_cache(
        "node:22-bookworm",
        &[("package.json", PACKAGE), ("package-lock.json", lock)],
        "npm ci --cache $at/npm --ignore-scripts --no-audit --no-fund",
        install,
        &format!("{install} --offline"),
        (Kind::Npm, "@types/ms", "2.1.0"),
    );
}

#[test]
#[ignore = "needs a Docker engine with the proxy image and one with pnpm in TERMLOOP_TEST_PNPM_IMAGE, and the internet"]
fn a_real_pnpm_run_shares_the_package_it_lacked() {
    // As a pull request that adds a package comes with its lock file.
    let locked = |with: bool| {
        let (wanted, package, snapshot) = if with {
            (
                "      '@types/ms': {specifier: 2.1.0, version: 2.1.0}\n",
                "  '@types/ms@2.1.0': {resolution: {integrity: sha512-GsCCIZDE/p3i96vtEqx+7dBUGXrc7zeSK3wwPHIaRThS+9OhWIXRqzs4d6k1SVU8g91DrNRWxWUGhp5KXQb2VA==}}\n",
                "  '@types/ms@2.1.0': {}\n",
            )
        } else {
            ("", "", "")
        };
        format!(
            "lockfileVersion: '9.0'\nsettings: {{autoInstallPeers: true, excludeLinksFromLockfile: false}}\nimporters:\n  .:\n    dependencies:\n{wanted}      ms: {{specifier: 2.1.3, version: 2.1.3}}\npackages:\n{package}  ms@2.1.3: {{resolution: {{integrity: sha512-6FlzubTLZG3J2a/NVCAleEhjzq5oxgHyaCU9yYXvcLsvoVaHJq/s5xXI6/XXP6tz7R9xAOtHnSO/tXtF3WRTlA==}}}}\nsnapshots:\n{snapshot}  ms@2.1.3: {{}}\n"
        )
    };
    let install = "pnpm install --frozen-lockfile --store-dir $at/pnpm --ignore-scripts";
    let package = PACKAGE.replace(r#""ms""#, r#""@types/ms":"2.1.0","ms""#);
    let more = format!(
        "echo '{package}' > package.json && cat > pnpm-lock.yaml <<'END'\n{}END\n{install}",
        locked(true)
    );
    a_missing_package_comes_into_a_new_cache(
        &std::env::var("TERMLOOP_TEST_PNPM_IMAGE").unwrap(),
        &[
            ("package.json", PACKAGE),
            ("pnpm-lock.yaml", &locked(false)),
        ],
        install,
        &more,
        &format!("{more} --offline"),
        (Kind::Pnpm, "@types/ms", "2.1.0"),
    );
}

#[test]
#[ignore = "needs a Docker engine with rust:1.90-slim-bookworm and the proxy image, and the internet"]
fn a_real_cargo_run_shares_the_package_it_lacked() {
    let more = "echo 'cfg-if = \"=1.0.0\"' >> Cargo.toml && CARGO_HOME=$at/cargo cargo build";
    a_missing_package_comes_into_a_new_cache(
        "rust:1.90-slim-bookworm",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"it\"\nversion = \"0.0.0\"\nedition = \"2021\"\n[dependencies]\nitoa = \"=1.0.11\"\n",
            ),
            ("Cargo.lock", "version = 4\n"),
            ("src/lib.rs", ""),
        ],
        "CARGO_HOME=$at/cargo cargo fetch",
        more,
        &format!("{more} --offline"),
        (Kind::Cargo, "cfg-if", "1.0.0"),
    );
}

#[test]
#[ignore = "needs a Docker engine with golang:1.25-bookworm and the proxy image, and the internet"]
fn a_real_go_run_shares_the_package_it_lacked() {
    let more = "export GOMODCACHE=$at/go; echo 'import _ \"github.com/BurntSushi/toml\"' >> it.go && go mod edit -require=github.com/BurntSushi/toml@v1.4.0 && go build -mod=mod ./...";
    a_missing_package_comes_into_a_new_cache(
        "golang:1.25-bookworm",
        &[
            (
                "go.mod",
                "module example.org/it\n\ngo 1.25\n\nrequire github.com/pkg/errors v0.9.1\n",
            ),
            ("it.go", "package it\n"),
        ],
        "GOMODCACHE=$at/go go mod download",
        more,
        &format!("export GOPROXY=off GOSUMDB=off; {more}"),
        (Kind::Go, "github.com/BurntSushi/toml", "v1.4.0"),
    );
}
