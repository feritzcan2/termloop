//! The small repository a run's copy of the commit gets.

use termloop_domain::RunNetwork;
use termloop_gitio::{GitRunner, ObjectId, WorkspaceCommit, test_support};

use super::*;
use crate::changed_files::ChangeSource as _;

/// Commits what is in `source`, and the small repository made from that.
pub(crate) fn small_repository_of(source: &Path) -> PathBuf {
    let runner = GitRunner::discover().unwrap();
    test_support::initialize_repository(&runner, source).unwrap();
    test_support::commit_all(&runner, source, "one").unwrap();
    let head = test_support::git(&runner, source, &["rev-parse", "HEAD"]).unwrap();
    let commit = ObjectId::from_hex(head.trim_ascii().to_vec()).unwrap();
    let place = source.with_extension("git-copy");
    std::fs::create_dir(&place).unwrap();
    runner
        .write_workspace_repository(
            &place,
            &source.join(".git"),
            WorkspaceCommit {
                commit: &commit,
                folder: "",
                branch: "main",
            },
        )
        .unwrap()
}

fn repositories(folders: &Folders, files: &[(&str, &str)]) -> (PathBuf, PathBuf) {
    let source = folders.source();
    for (path, content) in files {
        std::fs::create_dir_all(source.join(path).parent().unwrap()).unwrap();
        std::fs::write(source.join(path), content).unwrap();
    }
    let git = small_repository_of(&source);
    (source, git)
}

fn environment(image: &str) -> ProjectRunEnvironment {
    ProjectRunEnvironment {
        enabled: true,
        image: image.into(),
        memory_mb: 2_048,
        cpus: 2,
        command_timeout_seconds: 300,
        total_seconds: 600,
        ..ProjectRunEnvironment::unconfigured("termloop-test-project")
    }
}

struct Removed(Arc<RunContainer>);

impl Drop for Removed {
    fn drop(&mut self) {
        self.0.remove();
    }
}

impl Removed {
    fn says(&self, command: &str) -> String {
        let ran = self.0.run_command(command, None, CommandUser::Own).unwrap();
        assert_eq!(ran.exit_code, Some(0), "{command}: {}", ran.output);
        ran.output.trim().to_owned()
    }
}

#[test]
fn the_copy_is_mounted_beside_the_checkout_and_never_written_to() {
    let folders = Folders::new();
    let mut request = request(&folders, environment("alpine"));
    let mounts = |request: &RunContainerRequest| {
        arguments::create_arguments(
            ContainerProgram::Docker,
            "server",
            "name",
            request,
            WayOut::Engine,
            false,
        )
        .unwrap()
        .into_iter()
        .filter(|argument| argument.starts_with("type=bind"))
        .collect::<Vec<_>>()
    };
    assert_eq!(mounts(&request).len(), 1);
    request.git = Some("/state/slot-git/repository".into());
    assert_eq!(
        mounts(&request)[1..],
        ["type=bind,source=/state/slot-git/repository,target=/termloop-git,readonly"]
    );
    // One that cannot be written as a mount is left out.
    request.git = Some("/state/a,b".into());
    assert_eq!(mounts(&request).len(), 1);
}

#[test]
#[ignore = "needs a Docker engine with buildpack-deps:bookworm"]
fn a_real_copy_works_with_git_and_says_nothing_to_the_server() {
    let folders = Folders::new();
    let (source, git) = repositories(
        &folders,
        &[
            ("a.txt", "a\n"),
            ("src/b.txt", "b\n"),
            (".gitignore", "out/\n"),
        ],
    );
    let runtime = real_runtime(&folders);
    let request = RunContainerRequest {
        makes_image: false,
        tree: KeptTree::None,
        docker: Default::default(),
        run_id: "termloop-test-git-copy".into(),
        environment: environment("buildpack-deps:bookworm"),
        source,
        git: Some(git),
        cache: RunCacheMount::None,
    };
    let run = Removed(runtime.start(&request).unwrap().container);
    assert_eq!(run.says("git status --porcelain"), "");
    assert_eq!(run.says("git diff-index --quiet HEAD && echo same"), "same");
    assert_eq!(run.says("git branch --show-current"), "main");
    assert_eq!(run.says("git rev-list --all --count; git remote"), "1");
    assert_eq!(
        run.says("cd src && git rev-parse --show-toplevel"),
        "/workspace"
    );
    run.says("echo c >> a.txt && git commit -qam mine && git checkout -qb other");

    let changed = || {
        let changes = run.0.changed_files().unwrap();
        assert_eq!(changes.new_folders().unwrap(), b"");
        String::from_utf8(changes.differences(&[]).unwrap())
            .unwrap()
            .lines()
            .map(|line| line.trim_start().split_once("  ").unwrap().1.to_owned())
            .collect::<Vec<_>>()
    };
    let only_the_file = ["./a.txt", "./a.txt"];
    assert_eq!(changed(), only_the_file);
    // Whatever stands there instead is as little to the server.
    run.says(
        "git config core.fsmonitor 'touch /tmp/ran' && git config core.worktree /source && \
         git config filter.x.clean 'cat /etc/passwd' && echo '* filter=x' > .git/info-attributes && \
         mkdir -p .git/objects/info .git/hooks && echo /source/.git/objects > .git/objects/info/alternates && \
         printf '#!/bin/sh\\ntouch /tmp/ran\\n' > .git/hooks/post-index-change && chmod +x .git/hooks/*",
    );
    assert_eq!(changed(), only_the_file);
    run.says("test ! -e /tmp/ran && rm -rf .git && ln -s /etc .git");
    assert_eq!(changed(), only_the_file);
    run.says("rm .git && echo 'gitdir: /source' > .git");
    assert_eq!(changed(), only_the_file);
    // But only there: Git data in any other place is listed, and refused.
    run.says("rm .git && mkdir src/.git && touch src/.git/config");
    let changes = run.0.changed_files().unwrap();
    assert_eq!(changes.new_folders().unwrap(), b"./src/.git\n");
}

/// The build that failed in a real repository: GitVersion asks Git at every
/// build and gives up without a repository.
#[test]
#[ignore = "needs a Docker engine with the .NET SDK 10.0, and the internet"]
fn a_real_net_project_that_asks_git_for_its_version_builds() {
    const PROJECT: &str = r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><OutputType>Exe</OutputType><TargetFramework>net10.0</TargetFramework></PropertyGroup>
  <ItemGroup><PackageReference Include="GitVersion.MsBuild" Version="5.12.0"><PrivateAssets>all</PrivateAssets></PackageReference></ItemGroup>
</Project>"#;
    const PROGRAM: &str = "System.Console.WriteLine(typeof(Program).Assembly.GetName().Version);";
    let folders = Folders::new();
    let (source, git) = repositories(
        &folders,
        &[
            ("app.csproj", PROJECT),
            ("app.cs", PROGRAM),
            (".gitignore", "bin/\nobj/\n"),
        ],
    );
    let runtime = real_runtime(&folders);
    let mut request = RunContainerRequest {
        makes_image: false,
        tree: KeptTree::None,
        docker: Default::default(),
        run_id: "termloop-test-gitversion".into(),
        environment: ProjectRunEnvironment {
            network: RunNetwork::Open,
            ..environment("mcr.microsoft.com/dotnet/sdk:10.0-noble")
        },
        source,
        git: Some(git),
        cache: RunCacheMount::None,
    };
    {
        let run = Removed(runtime.start(&request).unwrap().container);
        run.says("dotnet build -v q --nologo");
        assert_eq!(run.says("dotnet bin/Debug/net10.0/app.dll"), "0.1.0.0");
    }
    request.git = None;
    let run = Removed(runtime.start(&request).unwrap().container);
    let failed = run
        .0
        .run_command("dotnet build -v q --nologo", None, CommandUser::Own)
        .unwrap();
    assert_eq!(failed.exit_code, Some(1), "{}", failed.output);
}
