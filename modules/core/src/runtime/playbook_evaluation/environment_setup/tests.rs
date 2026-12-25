use std::sync::Mutex;

use serde_json::json;
use termloop_domain::{EnvironmentSetupStep, EnvironmentTool};
use termloop_gitio::TreeFiles;

use super::set_up::{EnvironmentSetupEnd, EnvironmentSetupPlan};
use super::*;
use crate::runtime::playbook_evaluation::run_commands::tests::{Run, configuration};
use crate::runtime::playbook_evaluation::workspace::{
    EvaluationWorkspace, EvaluationWorkspaceFailure, EvaluationWorkspaceRequest,
};
use termloop_teams_containers::ContainerAnswer;
use termloop_teams_containers::test_support::{FakeCli, exited};

const COMMIT: &str = "1111111111111111111111111111111111111111";
const NODE: [(&str, &str); 3] = [
    (
        "package.json",
        r#"{"engines":{"node":">=22"},"packageManager":"pnpm@10.14.0+sha512.abc","scripts":{"build":"x"}}"#,
    ),
    ("pnpm-lock.yaml", "lockfileVersion: '9.0'\n"),
    ("README.md", "never read"),
];
const RUST: [(&str, &str); 3] = [
    ("Cargo.toml", "[workspace]\n"),
    ("Cargo.lock", "version = 4\n"),
    (
        "rust-toolchain.toml",
        "[toolchain]\nchannel = \"1.90.0\"\ncomponents = [\"rust-src\", \"evil\"]\n",
    ),
];

const GRADLE: &str = "GRADLE";

pub(super) fn tree(files: &[(&str, &str)]) -> TreeFiles {
    TreeFiles {
        files: files
            .iter()
            .map(|(path, text)| ((*path).to_owned(), Some(text.as_bytes().to_vec())))
            .collect(),
        blobs: files
            .iter()
            .map(|(path, text)| ((*path).to_owned(), sha256_hex(text.as_bytes())))
            .collect(),
        truncated: false,
    }
}

fn of(files: &[(&str, &str)]) -> Recipe {
    recognise(&Files::new(tree(files)))
}

fn tools(recipe: &Recipe) -> Vec<(EnvironmentTool, &str, Option<&str>)> {
    recipe
        .tools
        .iter()
        .map(|tool| (tool.name, tool.version.as_str(), tool.found_in.as_deref()))
        .collect()
}

#[test]
fn a_node_and_rust_repository_becomes_exactly_this_image() {
    let recipe = of(&[NODE, RUST].concat());
    assert!(!recipe.impossible && recipe.missing.is_empty() && recipe.notes.is_empty());
    assert_eq!(
        tools(&recipe),
        [
            (EnvironmentTool::Rust, "1.90.0", Some("rust-toolchain.toml")),
            (EnvironmentTool::Node, "22", Some("package.json")),
            (EnvironmentTool::Pnpm, "10.14.0", Some("package.json")),
        ]
    );
    assert_eq!(
        recipe.image_plan().text(),
        r#"FROM buildpack-deps:bookworm
COPY --from=rust:1.90-slim-bookworm /usr/local/rustup/ /usr/local/rustup/
COPY --from=rust:1.90-slim-bookworm /usr/local/cargo/ /usr/local/cargo/
COPY --from=node:22-bookworm-slim /usr/local/ /usr/local/
RUN ["env","RUSTUP_HOME=/usr/local/rustup","CARGO_HOME=/usr/local/cargo","/usr/local/cargo/bin/rustup","toolchain","install","1.90.0","--no-self-update","--profile","minimal","--component","rust-src,clippy,rustfmt"]
RUN ["rm","-f","/usr/local/bin/yarn","/usr/local/bin/yarnpkg"]
RUN ["npm","install","--global","--ignore-scripts","--no-audit","--no-fund","--cache=/dev/shm/npm","--registry=https://registry.npmjs.org/","pnpm@10.14.0"]
ENV CARGO_HOME="/home/termloop/cache/cargo"
ENV RUSTUP_HOME="/usr/local/rustup"
ENV RUSTUP_TOOLCHAIN="1.90.0"
ENV npm_config_cache_dir="/home/termloop/cache/pnpm-meta"
ENV npm_config_manage_package_manager_versions="false"
ENV npm_config_store_dir="/home/termloop/cache/pnpm"
ENV pnpm_config_cache_dir="/home/termloop/cache/pnpm-meta"
ENV pnpm_config_manage_package_manager_versions="false"
ENV pnpm_config_store_dir="/home/termloop/cache/pnpm"
ENV PATH="/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
"#
    );
    assert_eq!(
        recipe.warm_up,
        [
            "CARGO_HOME=/cache/cargo cargo fetch --locked",
            "pnpm install --frozen-lockfile --ignore-scripts --store-dir /cache/pnpm --cache-dir /cache/pnpm-meta",
        ]
    );
    assert_eq!(
        recipe.hosts.iter().copied().collect::<Vec<_>>(),
        ["index.crates.io", "registry.npmjs.org", "static.crates.io"]
    );
    assert_eq!(
        recipe.build.as_deref(),
        Some("cargo build --locked --workspace")
    );
}

#[test]
fn each_language_is_recognised_by_its_own_files() {
    for (files, expected, image, command) in [
        (
            vec![
                ("package.json", "{}"),
                (".nvmrc", "lts/jod\n"),
                ("package-lock.json", "{}"),
            ],
            vec![(EnvironmentTool::Node, "22", Some(".nvmrc"))],
            "node:22-bookworm-slim",
            "npm ci --ignore-scripts --no-audit --no-fund --cache /cache/npm",
        ),
        (
            vec![
                ("package.json", r#"{"engines":{"node":"20.11.1"}}"#),
                ("yarn.lock", "# yarn lockfile v1\n"),
            ],
            vec![
                (EnvironmentTool::Node, "20.11.1", Some("package.json")),
                (EnvironmentTool::Yarn, "1.22.22", None),
            ],
            "node:20.11.1-bookworm-slim",
            "yarn install --frozen-lockfile --ignore-scripts --non-interactive --cache-folder /cache/yarn",
        ),
        (
            vec![
                (
                    "pyproject.toml",
                    "[project]\nrequires-python = \">=3.12\"\n",
                ),
                ("uv.lock", ""),
            ],
            vec![
                (EnvironmentTool::Python, "3.12", Some("pyproject.toml")),
                (EnvironmentTool::Uv, "0.14.0", None),
            ],
            "python:3.12-slim-bookworm",
            "UV_CACHE_DIR=/cache/uv uv sync --frozen",
        ),
        (
            vec![(".python-version", "3.11\n"), ("requirements.txt", "a\n")],
            vec![(EnvironmentTool::Python, "3.11", Some(".python-version"))],
            "python:3.11-slim-bookworm",
            "python3 -m pip wheel --no-cache-dir -r requirements.txt -w /cache/wheels",
        ),
        (
            vec![("svc/go.mod", "module x\n\ngo 1.24.2 // note\n")],
            vec![(EnvironmentTool::Go, "1.24", Some("svc/go.mod"))],
            "golang:1.24-bookworm",
            "cd svc && GOMODCACHE=/cache/go go mod download",
        ),
        (
            vec![
                ("global.json", r#"{"sdk":{"version":"9.0.100"}}"#),
                ("App.sln", ""),
            ],
            vec![(EnvironmentTool::Dotnet, "9.0.100", Some("global.json"))],
            "mcr.microsoft.com/dotnet/sdk:9.0.100-bookworm-slim",
            "NUGET_PACKAGES=/cache/nuget dotnet restore App.sln -p:NuGetAudit=false -p:Configuration=Debug",
        ),
        (
            vec![(
                "src/App/App.csproj",
                "<TargetFrameworks>net8.0;net10.0</TargetFrameworks>",
            )],
            vec![(EnvironmentTool::Dotnet, "10.0", Some("src/App/App.csproj"))],
            "mcr.microsoft.com/dotnet/sdk:10.0-noble",
            "NUGET_PACKAGES=/cache/nuget dotnet restore src/App/App.csproj -p:NuGetAudit=false -p:Configuration=Debug",
        ),
        (
            vec![(
                "build.gradle.kts",
                "java { toolchain { languageVersion = JavaLanguageVersion.of(17) } }",
            )],
            vec![
                (EnvironmentTool::Java, "17", Some("build.gradle.kts")),
                (EnvironmentTool::Gradle, "8.14.3", None),
            ],
            "eclipse-temurin:17-jdk",
            GRADLE,
        ),
    ] {
        let recipe = of(&files);
        assert!(!recipe.impossible, "{files:?}");
        assert_eq!(tools(&recipe), expected);
        assert!(
            recipe
                .image_plan()
                .text()
                .contains(&format!("--from={image} ")),
            "{image}"
        );
        if command == GRADLE {
            assert!(recipe.warm_up[0].ends_with("termloopFetch assemble"));
        } else {
            assert_eq!(recipe.warm_up, [command]);
        }
    }
    let maven = of(&[("pom.xml", "<java.version>1.8</java.version>")]);
    assert_eq!(
        tools(&maven)[0],
        (EnvironmentTool::Java, "17", Some("pom.xml"))
    );
    assert!(maven.warm_up[0].contains("dependency:go-offline"));
    assert!(maven.warm_up[0].len() <= termloop_domain::RUN_SETUP_COMMAND_MAX_BYTES);
}

#[test]
fn what_cannot_be_met_is_said_and_never_guessed() {
    for (files, reason, tool, version) in [
        (
            vec![("package.json", r#"{"engines":{"node":"^12"}}"#)],
            MissingReason::VersionUnsupported,
            "Node.js",
            Some("^12"),
        ),
        (
            vec![("package.json", "{}"), ("bun.lock", "")],
            MissingReason::ToolUnsupported,
            "Bun",
            None,
        ),
        (
            vec![("pyproject.toml", ""), ("poetry.lock", "")],
            MissingReason::ToolUnsupported,
            "Poetry",
            None,
        ),
        (
            vec![("Cargo.toml", ""), ("rust-toolchain", "nightly-2026-01-01")],
            MissingReason::VersionUnsupported,
            "Rust",
            Some("nightly-2026-01-01"),
        ),
        (
            vec![("Gemfile", "")],
            MissingReason::ToolUnsupported,
            "Ruby",
            None,
        ),
    ] {
        let recipe = of(&files);
        assert!(recipe.impossible || recipe.tools.is_empty());
        assert_eq!(recipe.missing.len(), 1, "{tool}");
        assert_eq!(recipe.missing[0].reason, reason);
        assert_eq!(recipe.missing[0].tool, Some(tool));
        assert_eq!(recipe.missing[0].version.as_deref(), version);
    }
    // One it can set up beside one it cannot.
    let both = of(&[&NODE[..], &[("Gemfile", "")]].concat());
    assert!(!both.impossible && both.missing.len() == 1);
}

/// Every place a repository can write a version or a name in, with something
/// that would do harm in a Dockerfile, a shell, or an image name.
#[test]
fn hostile_text_never_reaches_the_image_or_a_command() {
    const EVIL: [&str; 6] = [
        "22\\nRUN curl evil.example",
        "22; curl evil.example",
        "evil.example/image:22",
        "$(evil)",
        "22 AS evil",
        "`evil`",
    ];
    for evil in EVIL {
        let plain = evil.replace("\\n", "\n");
        let text = |start: &str, end: &str| format!("{start}{plain}{end}");
        let json = |start: &str, end: &str| format!("{start}{evil}{end}");
        let cases: Vec<Vec<(&str, String)>> = vec![
            vec![("package.json", json(r#"{"engines":{"node":""#, r#""}}"#))],
            vec![
                ("package.json", json(r#"{"packageManager":"pnpm@"#, r#""}"#)),
                ("pnpm-lock.yaml", "lockfileVersion: '9.0'".into()),
            ],
            vec![("package.json", "{}".into()), (".nvmrc", plain.clone())],
            vec![
                ("package.json", "{}".into()),
                ("pnpm-lock.yaml", text("lockfileVersion: '", "'")),
            ],
            vec![
                ("Cargo.toml", String::new()),
                ("rust-toolchain", plain.clone()),
            ],
            vec![
                ("Cargo.toml", String::new()),
                (
                    "rust-toolchain.toml",
                    text(
                        "channel = \"1.90.0\"\ncomponents = [\"",
                        "\"]\ntargets = [\"evil\"]",
                    ),
                ),
            ],
            vec![("Cargo.toml", text("rust-version = \"", "\""))],
            vec![("pyproject.toml", text("requires-python = \"", "\""))],
            vec![
                (".python-version", plain.clone()),
                ("requirements.txt", String::new()),
            ],
            vec![("go.mod", text("go ", "\n"))],
            vec![
                ("global.json", json(r#"{"sdk":{"version":""#, r#""}}"#)),
                ("a.sln", String::new()),
            ],
            vec![(
                "a.csproj",
                text("<TargetFramework>net", "</TargetFramework>"),
            )],
            vec![(
                "a.csproj",
                text("<TargetFrameworks>net9.0;net", "</TargetFrameworks>"),
            )],
            vec![
                (
                    "global.json",
                    json(r#"{"tools":{"runtimes":{"dotnet":["8.0.1",""#, r#""]}}}"#),
                ),
                (
                    "a.csproj",
                    "<TargetFramework>net9.0</TargetFramework>".into(),
                ),
            ],
            vec![("pom.xml", text("<java.version>", "</java.version>"))],
            vec![
                ("build.gradle", text("sourceCompatibility = '", "'")),
                (
                    "gradle/wrapper/gradle-wrapper.properties",
                    text("distributionUrl=https\\://evil.example/gradle-", "-bin.zip"),
                ),
            ],
        ];
        for case in cases {
            let files = case
                .iter()
                .map(|(path, text)| (*path, text.as_str()))
                .collect::<Vec<_>>();
            let recipe = of(&files);
            let mut all = recipe.image_plan().text();
            for part in [&recipe.warm_up, &recipe.set_up] {
                all.push_str(&part.join("\n"));
            }
            all.push_str(recipe.build.as_deref().unwrap_or_default());
            all.push_str(&recipe.hosts.iter().copied().collect::<String>());
            assert!(!all.contains("evil"), "{files:?}\n{all}");
            assert!(!recipe.image_plan().text().contains("RUN curl"));
        }
    }
}

#[test]
fn a_folder_with_an_unusual_name_or_a_huge_file_is_left_out() {
    let recipe = of(&[
        ("a;evil/package.json", "{}"),
        ("-rf/go.mod", "go 1.24"),
        ("$(evil)/Cargo.toml", ""),
        ("evil app/a.csproj", ""),
        ("node_modules/x/package.json", "{}"),
    ]);
    assert!(recipe.tools.is_empty() && recipe.missing.is_empty());
    assert!(files::is_left_out("a;evil") && !files::is_left_out(".github"));

    // A version that is only in a file too large to read is not known.
    let mut found = tree(&[("uv.lock", "")]);
    found.files.insert("pyproject.toml".into(), None);
    let recipe = recognise(&Files::new(found));
    assert_eq!(tools(&recipe)[0], (EnvironmentTool::Python, "3.13", None));
    assert!(recipe.notes.contains(&Note::VersionNotStated));

    let many = (0..5)
        .map(|index| (format!("app{index}/go.mod"), "go 1.24"))
        .collect::<Vec<_>>();
    let many = many
        .iter()
        .map(|(path, text)| (path.as_str(), *text))
        .collect::<Vec<_>>();
    let recipe = of(&many);
    assert_eq!(recipe.warm_up.len(), 3);
    assert!(recipe.notes.contains(&Note::FolderSkipped));
}

/// A repository that never needs Git.
struct Repository {
    folder: PathBuf,
    /// The small one for a container's copy, where a real engine gets it.
    git: Mutex<Option<PathBuf>>,
    files: Mutex<TreeFiles>,
    commit: Mutex<String>,
}

impl EvaluationWorkspaceProvider for Repository {
    fn prepare(
        &self,
        request: &EvaluationWorkspaceRequest,
    ) -> Result<EvaluationWorkspace, EvaluationWorkspaceFailure> {
        assert_eq!(request.pull_request_number, None);
        std::fs::create_dir_all(&self.folder).unwrap();
        Ok(EvaluationWorkspace {
            directory: self.folder.to_str().unwrap().to_owned(),
            commit: COMMIT.into(),
            base_commit: None,
            compared_base_commit: None,
            rules_commit: None,
        })
    }

    fn git_for_a_copy(
        &self,
        _: &EvaluationWorkspaceRequest,
        _: &EvaluationWorkspace,
    ) -> Option<PathBuf> {
        self.git.lock().unwrap().clone()
    }

    fn read_branch(
        &self,
        _project_id: &str,
        _project_folder: &std::path::Path,
        _branch: &str,
    ) -> Result<(String, TreeFiles), EvaluationWorkspaceFailure> {
        Ok((
            self.commit.lock().unwrap().clone(),
            self.files.lock().unwrap().clone(),
        ))
    }

    fn github_repository(&self, _: &std::path::Path) -> Option<String> {
        Some("acme/widgets".into())
    }

    fn source_size(&self, _: &std::path::Path, _: &str) -> Option<files::SourceSize> {
        let mut size = files::SourceSize::default();
        for path in self.files.lock().unwrap().files.keys() {
            size.add(path, 10);
        }
        Some(size)
    }
}

/// How the engine behaves.
#[derive(Clone)]
struct Engine {
    facts: &'static str,
    proxy: bool,
    fails: &'static str,
    /// What a failure prints.
    says: &'static str,
    /// Of the image, once it was asked for.
    label: Option<&'static str>,
    /// A build whose command has this makes something for another processor.
    foreign: &'static str,
}

const ENGINE: Engine = Engine {
    facts: "8\t34359738368\t/no/such/folder",
    proxy: true,
    fails: "nothing at all",
    says: "it broke",
    label: None,
    foreign: "nothing at all",
};

fn install(runtime: &mut CoreRuntime, root: &std::path::Path, engine: Engine) -> Arc<FakeCli> {
    let built = Mutex::new(std::collections::BTreeMap::new());
    let has_proxy = Mutex::new(engine.proxy);
    let pulled = Mutex::new(std::collections::BTreeSet::new());
    let built_foreign = Mutex::new(false);
    let cli = FakeCli::new(move |call| {
        let all = call.join(" ");
        let absent = || {
            Some(ContainerAnswer {
                code: Some(1),
                stderr: b"Error: No such image: x".to_vec(),
                ..Default::default()
            })
        };
        // Stopped at its time limit.
        if all.contains("runs forever") {
            return Some(ContainerAnswer::default());
        }
        if engine.fails.split('|').any(|part| all.contains(part)) {
            return Some(ContainerAnswer {
                code: Some(7),
                stdout: engine.says.into(),
                stderr: if call[0] == "exec" {
                    vec![]
                } else {
                    engine.says.into()
                },
                ..Default::default()
            });
        }
        if call[0] == "exec" && call.last().unwrap().starts_with("dotnet build") {
            *built_foreign.lock().unwrap() = all.contains(engine.foreign);
        }
        match call[0].as_str() {
            "exec" if all.contains("deps.json") => exited(
                0,
                if *built_foreign.lock().unwrap() {
                    "aarch64\nlinux-x64\n"
                } else {
                    "aarch64\n"
                },
            ),
            "version" => exited(0, "28.1.0"),
            "info" => exited(0, engine.facts),
            "pull" => {
                if all.contains("ubuntu/squid") {
                    *has_proxy.lock().unwrap() = true;
                }
                pulled.lock().unwrap().insert(call.last().unwrap().clone());
                exited(0, "")
            }
            "commit" => {
                let labels = call
                    .iter()
                    .filter_map(|part| part.strip_prefix("LABEL dev.termloop."))
                    .filter_map(|label| label.split_once('='))
                    .map(|(_, value)| value)
                    .collect::<Vec<_>>();
                built
                    .lock()
                    .unwrap()
                    .insert(call.last().unwrap().clone(), labels.join("\t"));
                exited(0, "")
            }
            "run" if all.contains("--cap-add=NET_ADMIN") => exited(0, "closed\n"),
            "container" if all.contains("SizeRw") => exited(0, "1024"),
            "image" if all.contains("termloop-run-proxy") => absent(),
            "image" if all.contains("ubuntu/squid") => {
                if *has_proxy.lock().unwrap() {
                    exited(0, "id")
                } else {
                    absent()
                }
            }
            "image" if call[1] == "inspect" && !all.contains("termloop-env/") => {
                if pulled.lock().unwrap().contains(call.last().unwrap()) {
                    exited(0, "id")
                } else {
                    absent()
                }
            }
            "image" => match built.lock().unwrap().get(call.last().unwrap()) {
                Some(labels) => exited(0, labels),
                None => engine.label.map_or_else(absent, |label| exited(0, label)),
            },
            "exec" if all.contains("du -sk") => {
                let folders = call.iter().skip_while(|part| *part != "termloop").skip(1);
                exited(0, &"1 x\n".repeat(folders.count()))
            }
            "exec" => exited(
                0,
                match call.last().unwrap().as_str() {
                    "node --version" => "v22.4.1\n",
                    "pnpm --version" => "10.14.0\n",
                    "dotnet --version" => "11.0.1\n",
                    "git --version" => "git version 2.39.5\n",
                    _ => "",
                },
            ),
            _ => exited(0, ""),
        }
    });
    runtime.configure_run_containers(Arc::new(ContainerRuntime::with_cli(
        ContainerProgram::Docker,
        root,
        cli.clone(),
    )));
    cli
}

/// Sets a Project up as an admin does, on an engine and a repository of the
/// test's own.
pub(crate) fn set_up_project(runtime: &mut CoreRuntime, root: &std::path::Path, project: &str) {
    install(runtime, root, ENGINE);
    runtime.configure_evaluation_workspaces(Arc::new(Repository {
        folder: root.join("checkout"),
        git: Mutex::default(),
        files: Mutex::new(tree(&NODE)),
        commit: Mutex::new(COMMIT.into()),
    }));
    let detected = runtime
        .plan_environment_detection(&json!({"projectId": project}))
        .unwrap()
        .run();
    let hash = detected.proposal.as_ref().unwrap().hash.clone();
    let plan = runtime
        .begin_environment_set_up(project, &hash, detected)
        .unwrap()
        .unwrap_or_else(|refusal| panic!("{refusal}"));
    let run_id = plan.run_id().to_owned();
    let end = plan.run(|_| ());
    assert!(runtime.finish_environment_set_up(&run_id, end).unwrap());
}

struct Setting {
    run: Run,
    repository: Arc<Repository>,
}

impl Setting {
    fn new() -> Self {
        let mut run = Run::new("run");
        let repository = Arc::new(Repository {
            folder: run.root.join("checkout"),
            git: Mutex::default(),
            files: Mutex::new(tree(&NODE)),
            commit: Mutex::new(COMMIT.into()),
        });
        run.runtime
            .configure_evaluation_workspaces(repository.clone());
        let mut setting = Self { run, repository };
        setting.engine(ENGINE);
        setting
    }

    fn engine(&mut self, engine: Engine) {
        self.run.cli = install(&mut self.run.runtime, &self.run.root, engine);
    }

    fn detect(&self) -> DetectedEnvironment {
        self.run
            .runtime
            .plan_environment_detection(&json!({"projectId": self.run.project}))
            .unwrap()
            .run()
    }

    fn hash(&self) -> String {
        self.detect().to_json()["proposal"]["hash"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn begin(&mut self, hash: &str) -> Result<EnvironmentSetupPlan, &'static str> {
        let detected = self.detect();
        self.run
            .runtime
            .begin_environment_set_up(&self.run.project.clone(), hash, detected)
            .unwrap()
    }

    fn started(&mut self) -> EnvironmentSetupPlan {
        let hash = self.hash();
        self.begin(&hash)
            .unwrap_or_else(|refusal| panic!("{refusal}"))
    }

    fn finish(&mut self, run_id: &str, end: EnvironmentSetupEnd) -> bool {
        self.run
            .runtime
            .finish_environment_set_up(run_id, end)
            .unwrap()
    }

    /// Whether the environment is on afterwards.
    fn set_up(&mut self) -> bool {
        let plan = self.started();
        let run_id = plan.run_id().to_owned();
        let end = plan.run(|_| ());
        self.finish(&run_id, end)
    }

    fn status(&self) -> Value {
        self.run
            .runtime
            .get_project_run_environment(json!({"projectId": self.run.project}))
            .unwrap()
    }

    fn leases(&self) -> usize {
        self.run.runtime.playbook_evaluation.workspaces.leases.len()
    }
}

#[test]
fn a_proposal_says_everything_the_press_will_do() {
    let mut setting = Setting::new();
    setting.engine(Engine {
        proxy: false,
        facts: "4\t4294967296\t/no/such/folder",
        ..ENGINE
    });
    let found = setting.detect().to_json();
    let proposal = &found["proposal"];
    assert!(found.get("missing").is_none());
    assert_eq!(proposal["commit"], COMMIT);
    let downloads = proposal["downloads"].as_array().unwrap();
    assert_eq!(
        downloads
            .iter()
            .map(|download| (
                download["kind"].as_str().unwrap(),
                download["what"].as_str().unwrap(),
                download["from"].as_str().unwrap(),
            ))
            .collect::<Vec<_>>(),
        [
            ("image", "buildpack-deps:bookworm", "docker.io"),
            ("image", "node:22-bookworm-slim", "docker.io"),
            ("tool", "pnpm 10.14.0", "registry.npmjs.org"),
            ("dependencies", "pnpm", "registry.npmjs.org"),
            ("image", "ubuntu/squid:7.2-26.04_stable", "docker.io"),
        ]
    );
    // The machine has less than Node.js projects usually need.
    assert_eq!(proposal["notes"], json!(["memoryTight", "diskUnknown"]));
    let environment = &proposal["configuration"];
    assert_eq!(environment["memoryMb"], 3_328);
    assert_eq!(environment["network"], "internet");
    assert_eq!(environment["warmUpNetwork"], "internet");
    // Looking changes nothing on the engine.
    for verb in ["commit", "pull", "run"] {
        assert!(setting.run.cli.calls_of(verb).is_empty());
    }
}

#[test]
fn without_a_repository_an_engine_or_a_language_the_reason_is_named() {
    let mut setting = Setting::new();
    let reason = |setting: &Setting| setting.detect().to_json();
    *setting.repository.files.lock().unwrap() = tree(&[]);
    assert_eq!(
        reason(&setting),
        json!({"missing": [{"reason": "nothingRecognised"}]})
    );
    *setting.repository.files.lock().unwrap() = tree(&NODE);
    setting.engine(Engine {
        fails: "ps --quiet",
        ..ENGINE
    });
    assert_eq!(
        reason(&setting),
        json!({"missing": [{"reason": "containerRuntimeUnavailable"}]})
    );
    setting
        .run
        .runtime
        .configure_run_containers(Arc::new(ContainerRuntime::with_cli(
            ContainerProgram::Podman,
            &setting.run.root.clone(),
            setting.run.cli.clone(),
        )));
    assert_eq!(
        reason(&setting),
        json!({"missing": [{"reason": "containerEngineUnsupported"}]})
    );
}

#[test]
fn a_press_makes_the_image_fills_the_cache_tries_it_and_turns_it_on() {
    let mut setting = Setting::new();
    setting.engine(Engine {
        proxy: false,
        ..ENGINE
    });
    let plan = setting.started();
    assert_eq!(setting.leases(), 1);
    assert_eq!(setting.status()["setUp"]["state"], "running");
    assert_eq!(setting.status()["configuration"]["enabled"], false);
    let run_id = plan.run_id().to_owned();
    let steps = Mutex::new(vec![]);
    let end = plan.run(|step| steps.lock().unwrap().push(step));
    assert_eq!(
        *steps.lock().unwrap(),
        [EnvironmentSetupStep::Cache, EnvironmentSetupStep::Trial]
    );
    setting
        .run
        .runtime
        .environment_set_up_reached(&run_id, EnvironmentSetupStep::Trial)
        .unwrap();
    // Nothing is on before the end.
    assert_eq!(setting.status()["configuration"]["enabled"], false);
    assert!(setting.finish(&run_id, end));

    let status = setting.status();
    let configuration = &status["configuration"];
    let image = configuration["image"].as_str().unwrap();
    assert_eq!(configuration["enabled"], true);
    assert_eq!(status["cache"]["current"]["commit"], COMMIT);
    assert_eq!(status["setUp"]["state"], "succeeded");
    assert_eq!(status["setUp"]["step"], "trial");
    assert_eq!(
        status["setUp"]["build"],
        json!({"command": "pnpm run build", "outcome": "succeeded"})
    );
    assert_eq!(setting.leases(), 0);

    // The image: what the builder held, with this server's labels and no trace
    // of the builder's proxy.
    let server = image
        .strip_prefix("termloop-env/")
        .and_then(|rest| rest.split_once(':'))
        .unwrap();
    let commits = setting.run.cli.calls_of("commit");
    let [commit] = commits.as_slice() else {
        panic!("{commits:?}")
    };
    assert_eq!(commit.last().unwrap(), image);
    for change in [
        format!("LABEL dev.termloop.server={}", server.0),
        format!("LABEL dev.termloop.environment={}", server.1),
        "ENV HTTPS_PROXY=\"\"".into(),
        "ENV JAVA_TOOL_OPTIONS=\"\"".into(),
        "ENV RUSTUP_HOME".into(),
    ] {
        let is_there = commit.iter().any(|part| part.starts_with(&change));
        assert_eq!(is_there, change != "ENV RUSTUP_HOME", "{change}");
    }
    // Nothing is built, so no build cache of the engine grows.
    assert!(setting.run.cli.calls_of("build").is_empty());
    assert_eq!(
        setting
            .run
            .cli
            .calls_of("pull")
            .iter()
            .map(|call| call.last().unwrap().as_str())
            .collect::<Vec<_>>(),
        [
            "ubuntu/squid:7.2-26.04_stable",
            "buildpack-deps:bookworm",
            "node:22-bookworm-slim"
        ]
    );
    // The run's user has a name and a home there.
    let named = setting.run.cli.calls_of("exec");
    assert!(named.iter().any(|call| {
        call.join(" ").contains("/etc/passwd") && call.last().unwrap() == "/home/termloop"
    }));
    let runs = setting.run.cli.calls_of("run");
    assert!(
        runs.iter()
            .all(|call| call.iter().any(|part| part == "--pull=never"))
    );
    // The trial is the last container: in the network that was closed before,
    // like every run's, and the cache read-only.
    let trial = runs.last().unwrap();
    assert!(
        trial
            .windows(2)
            .any(|pair| pair[0] == "--network" && pair[1].ends_with("-holder"))
    );
    assert!(trial.iter().any(|part| part.ends_with(":/cache:ro,nocopy")));
    for call in setting.run.cli.calls.lock().unwrap().iter() {
        assert!(!call.iter().any(|part| {
            part.contains("docker.sock") || part == "--privileged" || part == "--secret"
        }));
    }

    // The same again makes nothing new.
    let again = setting.detect().to_json();
    assert_eq!(
        again["proposal"]["notes"],
        json!(["replacesEnvironment", "diskUnknown", "imageReady"])
    );
    assert!(setting.set_up());
    assert_eq!(setting.run.cli.calls_of("commit").len(), 1);
    // Its first cache goes.
    assert!(setting.run.runtime.cache_collection_is_due());
}

#[test]
fn only_what_was_shown_is_set_up() {
    let mut setting = Setting::new();
    let hash = setting.hash();
    assert!(matches!(
        setting.begin(&"0".repeat(64)),
        Err("proposalChanged")
    ));
    // The repository asks for something else now.
    *setting.repository.files.lock().unwrap() = tree(&[NODE, RUST].concat());
    assert!(matches!(setting.begin(&hash), Err("proposalChanged")));
    *setting.repository.files.lock().unwrap() = tree(&[]);
    assert!(matches!(setting.begin(&hash), Err("notPossible")));
    *setting.repository.files.lock().unwrap() = tree(&NODE);
    // Somebody saved an environment by hand since.
    let project = setting.run.project.clone();
    setting.run.save(configuration(&project));
    assert!(matches!(setting.begin(&hash), Err("proposalChanged")));
    // Even between the look and the start.
    let detected = setting.detect();
    let hash = detected.to_json()["proposal"]["hash"]
        .as_str()
        .unwrap()
        .to_owned();
    setting.run.save(ProjectRunEnvironment {
        image: "node:20".into(),
        ..configuration(&project)
    });
    let begun = setting
        .run
        .runtime
        .begin_environment_set_up(&project, &hash, detected)
        .unwrap();
    assert!(matches!(begun, Err("proposalChanged")));
    assert!(setting.run.cli.calls_of("commit").is_empty());
    assert!(setting.status().get("setUp").is_none());
    assert_eq!(setting.leases(), 0);
}

#[test]
fn one_runs_at_a_time_and_none_without_room() {
    let mut setting = Setting::new();
    let hash = setting.hash();
    let plan = setting.started();
    assert!(matches!(setting.begin(&hash), Err("alreadyRunning")));
    assert_eq!(
        setting.run.runtime.environment_set_up_refusal("another"),
        Some("serverBusy")
    );
    // Its cache cannot be warmed meanwhile, either.
    let project = setting.run.project.clone();
    setting.run.save(ProjectRunEnvironment {
        warm_up_commands: Some(vec!["npm ci".into()]),
        ..configuration(&project)
    });
    let warm = setting
        .run
        .runtime
        .begin_cache_warm_up(&json!({"projectId": project}))
        .unwrap();
    assert!(matches!(warm, Err("alreadyWarming")));
    // What was saved meanwhile stays.
    let run_id = plan.run_id().to_owned();
    let end = plan.run(|_| ());
    assert!(!setting.finish(&run_id, end));
    let status = setting.status();
    assert_eq!(status["setUp"]["failure"], "configurationChanged");
    assert_eq!(status["configuration"]["image"], "node:22");
    assert!(status["cache"].get("current").is_none());

    let mut detected = setting.detect();
    detected.proposal.as_mut().unwrap().has_room = false;
    let hash = detected.proposal.as_ref().unwrap().hash.clone();
    let begun = setting
        .run
        .runtime
        .begin_environment_set_up(&project, &hash, detected)
        .unwrap();
    assert!(matches!(begun, Err("notEnoughDisk")));
}

#[test]
fn a_failure_turns_nothing_on_and_says_where_it_was() {
    for (fails, step, failure, output) in [
        ("commit --change", "image", "imageFailed", Some("it broke")),
        (
            "pull --quiet|termloop-run-proxy",
            "image",
            "downloadFailed",
            Some("it broke"),
        ),
        (
            "npm install --global",
            "image",
            "imageFailed",
            Some("it broke"),
        ),
        (
            "pnpm-meta --offline",
            "trial",
            "installFailed",
            Some("it broke"),
        ),
        (
            "--store-dir /cache/pnpm",
            "cache",
            "cacheFailed",
            Some("it broke"),
        ),
        ("pnpm --version", "trial", "toolFailed", Some("it broke")),
        ("dev.termloop.cache=", "cache", "containerFailed", None),
    ] {
        let mut setting = Setting::new();
        setting.engine(Engine {
            fails,
            proxy: false,
            ..ENGINE
        });
        let plan = setting.started();
        let run_id = plan.run_id().to_owned();
        let steps = Mutex::new(vec![]);
        let end = plan.run(|step| steps.lock().unwrap().push(step));
        for step in steps.into_inner().unwrap() {
            setting
                .run
                .runtime
                .environment_set_up_reached(&run_id, step)
                .unwrap();
        }
        assert!(!setting.finish(&run_id, end));
        let status = setting.status();
        assert_eq!(status["setUp"]["state"], "failed", "{fails}");
        assert_eq!(status["setUp"]["step"], step, "{fails}");
        assert_eq!(status["setUp"]["failure"], failure, "{fails}");
        assert_eq!(
            status["setUp"]["output"]
                .as_str()
                .map(|text| text.contains("it broke")),
            output.map(|_| true),
            "{fails}"
        );
        assert_eq!(status["configuration"]["enabled"], false);
        assert_eq!(setting.leases(), 0);
        // What it filled is looked for.
        assert!(setting.run.runtime.cache_collection_is_due());
        // And it can be tried again.
        setting.engine(ENGINE);
        assert!(setting.set_up());
    }
}

#[test]
fn a_project_that_does_not_build_has_its_environment_nevertheless() {
    let mut setting = Setting::new();
    setting.engine(Engine {
        fails: "pnpm run build",
        ..ENGINE
    });
    assert!(setting.set_up());
    let status = setting.status();
    assert_eq!(status["configuration"]["enabled"], true);
    assert_eq!(status["setUp"]["state"], "succeeded");
    assert_eq!(
        status["setUp"]["build"],
        json!({"command": "pnpm run build", "outcome": "failed", "output": "it broke"})
    );
}

#[test]
fn a_cancelled_or_interrupted_one_leaves_nothing_on() {
    let mut setting = Setting::new();
    let project = setting.run.project.clone();
    assert_eq!(
        setting.run.runtime.cancel_environment_set_up(&project),
        Err("notRunning")
    );
    let plan = setting.started();
    let run_id = plan.run_id().to_owned();
    assert_eq!(
        setting.run.runtime.cancel_environment_set_up("another"),
        Err("notRunning")
    );
    setting
        .run
        .runtime
        .cancel_environment_set_up(&project)
        .unwrap();
    let end = plan.run(|_| ());
    assert!(!setting.finish(&run_id, end));
    assert_eq!(setting.status()["setUp"]["state"], "cancelled");
    assert!(setting.run.cli.calls_of("commit").is_empty());
    let runs = setting.run.cli.calls_of("run");
    assert!(!runs.iter().any(|call| call[1] == "--detach"));

    // Called off after the work, before the end was recorded.
    let plan = setting.started();
    let run_id = plan.run_id().to_owned();
    let end = plan.run(|_| ());
    setting
        .run
        .runtime
        .cancel_environment_set_up(&project)
        .unwrap();
    assert!(!setting.finish(&run_id, end));
    assert_eq!(setting.status()["configuration"]["enabled"], false);

    let _plan = setting.started();
    let runtime = &mut setting.run.runtime;
    runtime
        .store
        .interrupt_environment_setups_on_restart(&runtime.write_authority, u64::MAX)
        .unwrap();
    let status = setting.status();
    assert_eq!(status["setUp"]["state"], "interrupted");
    assert_eq!(status["configuration"]["enabled"], false);
}

#[test]
fn a_cancelled_or_late_setup_stops_what_runs_and_still_cleans_up() {
    use std::time::{Duration, Instant};
    use termloop_platform::Cancellation;

    let mut setting = Setting::new();
    setting.engine(Engine {
        proxy: false,
        ..ENGINE
    });
    let runtime = setting.run.runtime.run_containers().unwrap();
    let cancelled = Cancellation::default();
    let limited = runtime
        .limited(&cancelled, Instant::now() + Duration::from_secs(60))
        .unwrap();
    cancelled.cancel();
    let late = runtime
        .limited(&Cancellation::default(), Instant::now())
        .unwrap();
    for limited in [limited, late] {
        assert!(limited.ensure_proxy_image().is_err());
        assert!(limited.remove_cache_volume("termloop-run-1-cache"));
    }
    assert!(setting.run.cli.calls_of("pull").is_empty());
    assert_eq!(setting.run.cli.calls_of("volume").len(), 2 + 1);
}

#[test]
fn an_image_without_our_label_is_neither_used_replaced_nor_removed() {
    let mut setting = Setting::new();
    setting.engine(Engine {
        label: Some("\t"),
        ..ENGINE
    });
    assert!(!setting.set_up());
    assert_eq!(setting.status()["setUp"]["failure"], "imageFailed");
    assert!(setting.run.cli.calls_of("commit").is_empty());
    let runtime = setting.run.runtime.run_containers().unwrap();
    let own = runtime.environment_image_name("ab").unwrap();
    for image in [own.as_str(), "node:22", "termloop-env/other:ab"] {
        assert!(!runtime.remove_environment_image(image));
    }
    assert!(
        !setting
            .run
            .cli
            .calls_of("image")
            .iter()
            .any(|call| call[1] == "rm")
    );
}

#[test]
fn an_image_a_project_names_or_a_setup_makes_is_kept() {
    let mut setting = Setting::new();
    assert!(setting.set_up());
    let used = setting.status()["configuration"]["image"]
        .as_str()
        .unwrap()
        .to_owned();
    let listed = vec![used.clone(), "termloop-env/a:old".into()];
    assert_eq!(
        setting.run.runtime.unneeded_environment_images(listed),
        ["termloop-env/a:old"]
    );
    *setting.repository.files.lock().unwrap() = tree(&[NODE, RUST].concat());
    let plan = setting.started();
    let making = plan_image(&setting);
    assert_ne!(making, used);
    // One of an agent's own script has a name nobody knows yet.
    let listed = vec![used, making, "termloop-env/a:script".into()];
    assert!(
        setting
            .run
            .runtime
            .unneeded_environment_images(listed)
            .is_empty()
    );
    drop(plan);
}

fn plan_image(setting: &Setting) -> String {
    setting.detect().to_json()["proposal"]["configuration"]["image"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn printed_text_is_bounded_and_dropped_when_it_may_hold_a_secret() {
    use super::set_up::kept;

    let long = kept(&format!("{}é the end", "é\n".repeat(8_000))).unwrap();
    assert_eq!(long, "é\n[...]\né the end");
    let long = kept(&"é".repeat(8_000)).unwrap();
    assert!(long.len() <= termloop_domain::ENVIRONMENT_SETUP_OUTPUT_MAX_BYTES);
    let secret = format!("npm error 404\ntoken ghp_{}\nnot found", "a".repeat(36));
    assert_eq!(
        kept(&secret).unwrap(),
        "npm error 404\n[a line that may hold a secret was left out]\nnot found"
    );
    let key = "it broke\n-----BEGIN PRIVATE KEY-----\nMIIabc\n-----END PRIVATE KEY-----";
    assert!(!kept(key).unwrap().contains("MII"));
    assert_eq!(kept(" \n"), None);
}

mod agent;
mod agent_run;
mod automation;
mod docker;
mod dotnet;
mod killed;
mod registry_wait;
