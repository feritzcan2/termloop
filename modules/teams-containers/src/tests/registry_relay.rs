use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use termloop_teams_registry::{
    Asked, RegistryCredential, RegistryHost, RelayedRegistry, RelayedUse, StandInAnswer,
    StandInRegistry,
};

use super::super::cache::WarmedCache;
use super::super::registry_relay::RegistryAccess;
use super::*;
use termloop_teams_registry::named::NamedRegistries;

const PASSWORD: &str = "acme-only-password-917";
const NPM_PACKAGE: &[u8] = include_bytes!("fixtures/acme-greeting-1.0.0.tgz");
const NUGET_PACKAGE: &[u8] = include_bytes!("fixtures/acme.greeting.1.0.0.nupkg");

fn access(
    files: &[(&str, &str)],
    client: termloop_teams_registry::RegistryClient,
) -> RegistryAccess {
    let mut tree = termloop_gitio::TreeFiles::default();
    for (path, content) in files {
        tree.files
            .insert((*path).to_owned(), Some(content.as_bytes().to_vec()));
    }
    let named = NamedRegistries::of(&tree);
    let registries = named
        .registries
        .iter()
        .map(|registry| RelayedRegistry {
            host: registry.host.clone(),
            credential: RegistryCredential::new(None, PASSWORD.as_bytes()).unwrap(),
            feeds: registry.feeds.iter().cloned().collect(),
            files: registry.files.iter().cloned().collect(),
        })
        .collect();
    RegistryAccess::new(registries, BTreeMap::new(), named.settings, client)
}

/// Finds a word but not the command that looks for it.
fn pattern(word: &str) -> String {
    format!("[{}]{}", &word[..1], &word[1..])
}

/// The password in every form it is sent in.
fn secrets() -> [String; 2] {
    use base64::Engine as _;
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("token:{PASSWORD}"));
    [PASSWORD.to_owned(), basic]
}

/// Prints the files, environments, and command lines of the container that
/// hold the password.
fn search() -> String {
    let [password, basic] = secrets().map(|secret| pattern(&secret));
    format!(
        "found=$(grep -rslaE '{password}|{basic}' /proc/[0-9]*/environ /proc/[0-9]*/cmdline /cache /workspace /etc /tmp /run /var \"$HOME\"); test -z \"$found\" || {{ echo \"leaked: $found\"; exit 9; }}"
    )
}

/// What the engine tells of a test's containers while they are there.
struct Watched {
    over: Arc<AtomicBool>,
    seen: std::thread::JoinHandle<(String, usize)>,
}

impl Watched {
    fn new(runtime: Arc<ContainerRuntime>, run_id: &str) -> Self {
        let over = Arc::new(AtomicBool::new(false));
        let (is_over, filter) = (over.clone(), format!("label=dev.termloop.run={run_id}"));
        let seen = std::thread::spawn(move || {
            let ask = |arguments: &[&str]| {
                runtime
                    .call(arguments, Duration::from_secs(10))
                    .map(|answer| {
                        String::from_utf8_lossy(&answer.stdout).into_owned()
                            + &String::from_utf8_lossy(&answer.stderr)
                    })
                    .unwrap_or_default()
            };
            let (mut all, mut relays) = (String::new(), 0);
            while !is_over.load(Ordering::Relaxed) {
                for name in
                    ask(&["ps", "--all", "--format", "{{.Names}}", "--filter", &filter]).lines()
                {
                    all += &ask(&["inspect", name]);
                    all += &ask(&["top", name]);
                    if name.ends_with("-registry") {
                        relays += 1;
                        all += &ask(&["logs", name]);
                    }
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            (all, relays)
        });
        Self { over, seen }
    }

    fn assert_clean(self) {
        self.over.store(true, Ordering::Relaxed);
        let (all, relays) = self.seen.join().unwrap();
        assert!(relays > 0, "the relay was never seen");
        for secret in secrets() {
            assert!(!all.contains(&secret));
        }
    }
}

struct Setting {
    folders: Folders,
    engine: Arc<ContainerRuntime>,
    volume: String,
    image: String,
    run_id: String,
}

impl Drop for Setting {
    fn drop(&mut self) {
        assert!(self.engine.remove_cache_volume(&self.volume));
    }
}

impl Setting {
    fn new(kind: &str, image: &str, files: &[(&str, &str)]) -> Self {
        let folders = Folders::new();
        for (path, content) in files {
            std::fs::write(folders.source().join(path), content).unwrap();
        }
        let engine = real_runtime(&folders);
        Self {
            volume: engine.cache_volume_name(),
            folders,
            engine,
            image: image.into(),
            run_id: format!("termloop-test-registry-{kind}"),
        }
    }

    fn request(&self, commands: &[&str], cache: RunCacheMount) -> RunContainerRequest {
        let mut request = request(
            &self.folders,
            ProjectRunEnvironment {
                image: self.image.clone(),
                network: RunNetwork::Internet,
                workspace_storage: Some(termloop_domain::RunWorkspaceStorage::Disk),
                cache_copy: Some(true),
                memory_mb: 2_048,
                cpus: 2,
                command_timeout_seconds: 200,
                total_seconds: 500,
                setup_commands: commands.iter().map(ToString::to_string).collect(),
                ..environment()
            },
        );
        request.run_id.clone_from(&self.run_id);
        request.cache = cache;
        request
    }

    fn fill(&self, access: Option<Arc<RegistryAccess>>, commands: &[&str]) -> WarmedCache {
        let limited = self
            .engine
            .limited(
                &termloop_platform::Cancellation::default(),
                Instant::now() + Duration::from_secs(500),
            )
            .unwrap();
        if let Some(access) = access {
            limited.reach_registries(Some(access));
        }
        limited.warm_up(
            &self.request(commands, RunCacheMount::Fill(self.volume.clone())),
            &[],
        )
    }

    /// The server's own folder holds it nowhere either.
    fn assert_clean(&self) {
        let mut folders = vec![self.folders.0.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                if entry.path().is_dir() {
                    folders.push(entry.path());
                } else if let Ok(content) = std::fs::read(entry.path()) {
                    let content = String::from_utf8_lossy(&content);
                    assert!(secrets().iter().all(|secret| !content.contains(secret)));
                }
            }
        }
    }
}

fn refuses(asked: &Asked, wanted: &str) -> Option<StandInAnswer> {
    (asked.authorization.as_deref() != Some(wanted))
        .then(|| StandInAnswer::new(401, "text/plain", "who are you"))
}

fn commands_of(warmed: &WarmedCache) -> String {
    format!("{:?}", warmed.commands)
}

/// Only the step that fills the cache, and there only to the host and port
/// that are named.
#[test]
fn only_a_warm_up_has_a_relay_and_only_to_what_is_named() {
    let folders = Folders::new();
    let runtime = runtime(&folders, FakeCli::new(|_| exited(0, "")));
    let files = [(".npmrc", "registry=https://npm.acme.example:8443/")];
    let client = termloop_teams_registry::RegistryClient::new().unwrap();
    runtime.reach_registries(Some(Arc::new(access(&files, client))));
    let request_of = |network, cache, makes_image| {
        let mut environment = environment();
        environment.network = network;
        RunContainerRequest {
            cache,
            makes_image,
            tree: KeptTree::None,
            ..request(&folders, environment)
        }
    };
    let fill = || RunCacheMount::Fill("cache".into());
    let read = RunCacheMount::ReadOnly("cache".into());
    for other in [
        request_of(RunNetwork::Internet, read, false),
        request_of(RunNetwork::Internet, RunCacheMount::None, false),
        request_of(RunNetwork::Internet, fill(), true),
        request_of(RunNetwork::None, fill(), false),
    ] {
        assert!(runtime.registries_for(&other).is_none());
        assert_eq!(runtime.registry_routes(&other), "");
        assert!(runtime.registry_hosts(&other).is_empty());
    }
    // In a network of the run's own the name leads to its loopback.
    let filling = request_of(RunNetwork::Internet, fill(), false);
    assert_eq!(
        runtime.registry_hosts(&filling),
        [("npm.acme.example".to_owned(), "127.77.0.1".to_owned())]
    );
    assert!(!runtime.has_numbered_registry(&filling));
    let routes = runtime.registry_routes(&filling);
    let access = routes
        .lines()
        .filter(|line| !line.starts_with("cache_peer"))
        .collect::<Vec<_>>();
    assert_eq!(
        access,
        [
            "acl registry_host4431 dstdomain -n npm.acme.example",
            "acl registry_port4431 port 8443",
            "never_direct allow CONNECT registry_host4431 registry_port4431",
            "http_access allow CONNECT registry_host4431 registry_port4431",
        ]
    );
}

const NPMRC: &str = "@acme:registry=https://npm.acme.example/feed/\n//npm.acme.example/feed/:_authToken=${ACME_NPM_TOKEN}\n";
const LOCK: &str = r#"{"name":"app","version":"1.0.0","lockfileVersion":3,"packages":{"":{"name":"app","version":"1.0.0","dependencies":{"@acme/greeting":"1.0.0"}},"node_modules/@acme/greeting":{"version":"1.0.0","resolved":"https://npm.acme.example/files/greeting-1.0.0.tgz","integrity":"sha512-UH8IYGX1qWKp2oGHPMtI07T3iE+MOZAbDjjf5oL9pJK/qOY6cEFfeg3af/GNgjIEKXYMMtilDpEFpfe46nDTNg=="}}}"#;
const PACKAGE: &str =
    r#"{"name":"app","version":"1.0.0","dependencies":{"@acme/greeting":"1.0.0"}}"#;

#[test]
#[ignore = "needs a Docker engine with node:22-bookworm and the proxy image"]
fn a_real_npm_gets_a_private_package_and_no_password() {
    const HOST: &str = "npm.acme.example";
    let registry = StandInRegistry::start(HOST, |asked, _| {
        if let Some(refused) = refuses(asked, &format!("Bearer {PASSWORD}")) {
            return refused;
        }
        match asked.path.as_str() {
            "/feed/@acme%2fgreeting" => StandInAnswer::new(
                200,
                "application/json",
                r#"{"name":"@acme/greeting","dist-tags":{"latest":"1.0.0"},"versions":{"1.0.0":{"name":"@acme/greeting","version":"1.0.0","dist":{"tarball":"https://npm.acme.example/files/greeting-1.0.0.tgz"}}}}"#,
            ),
            "/files/greeting-1.0.0.tgz" => {
                StandInAnswer::new(200, "application/octet-stream", NPM_PACKAGE)
            }
            _ => StandInAnswer::new(404, "text/plain", "nothing"),
        }
    });
    let files = [
        (".npmrc", NPMRC),
        ("package.json", PACKAGE),
        ("package-lock.json", LOCK),
    ];
    let setting = Setting::new("npm", "node:22-bookworm", &files);
    let install = "npm view @acme/greeting version --cache /cache/npm && npm ci --cache /cache/npm --ignore-scripts --no-audit --no-fund --fetch-retries=0";

    // Without the password nothing reaches it.
    let closed = setting.fill(None, &[install]);
    assert_ne!(
        closed.commands[0].outcome,
        PlaybookEvaluatorSetupOutcome::Exited(0)
    );
    assert!(registry.asked().is_empty());

    let watched = Watched::new(setting.engine.clone(), &setting.run_id);
    let given = Arc::new(access(&files, registry.client(HOST)));
    let warmed = setting.fill(
        Some(given.clone()),
        &[
            install,
            "node -e \"if (require('@acme/greeting') !== 'hello from acme') process.exit(3)\"",
            &search(),
            // Beside its feeds the registry is closed, and so is every other
            // way to it.
            "test \"$(curl -s -o /dev/null -w '%{http_code}' https://npm.acme.example/admin/users)\" = 404",
            "test \"$(curl -s -o /dev/null -w '%{http_code}' -X PUT -d x https://npm.acme.example/feed/@acme%2fgreeting)\" = 405",
            "! curl -s -o /dev/null -m 10 https://npm.acme.example:444/feed/",
            "sleep 1",
        ],
    );
    watched.assert_clean();
    assert!(warmed.failure.is_none(), "{:?}", warmed.failure);
    assert_eq!(warmed.commands.len(), 7);
    for command in &warmed.commands {
        assert_eq!(
            command.outcome,
            PlaybookEvaluatorSetupOutcome::Exited(0),
            "{}",
            commands_of(&warmed)
        );
    }
    let host = RegistryHost::parse(HOST).unwrap();
    assert!(given.uses()[&host].accepted);
    assert!(registry.asked().iter().all(|asked| asked.method == "GET"));
    setting.assert_clean();

    // A run has the package from the shared cache, and no relay.
    let before = registry.asked().len();
    let run = setting
        .engine
        .start(&setting.request(&[], RunCacheMount::ReadOnly(setting.volume.clone())))
        .unwrap()
        .container;
    let answers = [
        search(),
        "npm ci --cache ~/cache/npm --offline --ignore-scripts --no-audit --no-fund".into(),
        "! curl -s -o /dev/null -m 10 https://npm.acme.example/feed/@acme%2fgreeting".into(),
    ]
    .map(|command| run.run_command(&command, None, CommandUser::Own).unwrap());
    assert!(run.remove());
    for answer in answers {
        assert_eq!(answer.exit_code, Some(0), "{}", answer.output);
    }
    assert_eq!(registry.asked().len(), before);
}

#[test]
#[ignore = "needs a Docker engine with the .NET SDK 9.0 and the proxy image"]
fn a_real_nuget_gets_a_private_package_and_no_password() {
    use base64::Engine as _;
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("token:{PASSWORD}"));
    let expired = Arc::new(AtomicBool::new(false));
    let is_expired = expired.clone();
    let registry = StandInRegistry::start("pkgs.acme.example", move |asked, port| {
        if is_expired.load(Ordering::Relaxed) {
            return StandInAnswer::new(401, "text/plain", "expired");
        }
        if let Some(refused) = refuses(asked, &format!("Basic {basic}")) {
            return refused;
        }
        match asked.path.as_str() {
            "/acme/nuget/v3/index.json" => StandInAnswer::new(
                200,
                "application/json",
                format!(
                    r#"{{"version":"3.0.0","resources":[{{"@id":"https://pkgs.acme.example:{port}/elsewhere/flat/","@type":"PackageBaseAddress/3.0.0"}}]}}"#
                ),
            ),
            "/elsewhere/flat/acme.greeting/index.json" => {
                StandInAnswer::new(200, "application/json", r#"{"versions":["1.0.0"]}"#)
            }
            "/elsewhere/flat/acme.greeting/1.0.0/acme.greeting.1.0.0.nupkg" => {
                StandInAnswer::new(200, "application/octet-stream", NUGET_PACKAGE)
            }
            _ => StandInAnswer::new(404, "text/plain", "nothing"),
        }
    });
    // A port of its own, as on a private network.
    let address = format!("pkgs.acme.example:{}", registry.port());
    let configuration = format!(
        r#"<configuration><packageSources><clear /><add key="acme" value="https://{address}/acme/nuget/v3/index.json" /></packageSources></configuration>"#
    );
    let files = [
        ("nuget.config", configuration.as_str()),
        (
            "app.csproj",
            r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net9.0</TargetFramework></PropertyGroup><ItemGroup><PackageReference Include="Acme.Greeting" Version="1.0.0" /></ItemGroup></Project>"#,
        ),
    ];
    let setting = Setting::new("nuget", "mcr.microsoft.com/dotnet/sdk:9.0", &files);
    let restore = "NUGET_PACKAGES=/cache/nuget dotnet restore --disable-parallel";
    let watched = Watched::new(setting.engine.clone(), &setting.run_id);
    let given = Arc::new(access(&files, registry.client("pkgs.acme.example")));
    let warmed = setting.fill(
        Some(given.clone()),
        &[
            restore,
            "grep -q 'hello from acme' /cache/nuget/acme.greeting/1.0.0/content/hello.txt",
            &search(),
        ],
    );
    watched.assert_clean();
    for command in &warmed.commands {
        assert_eq!(
            command.outcome,
            PlaybookEvaluatorSetupOutcome::Exited(0),
            "{}",
            commands_of(&warmed)
        );
    }
    assert_eq!(warmed.commands.len(), 3);
    let host = RegistryHost::parse(&address).unwrap();
    assert!(given.uses()[&host].accepted);
    setting.assert_clean();

    // One that expired is told from a registry that is away.
    expired.store(true, Ordering::Relaxed);
    let given = Arc::new(access(&files, registry.client("pkgs.acme.example")));
    let failed = setting.fill(
        Some(given.clone()),
        &[&restore.replace("/cache/nuget", "/cache/again")],
    );
    assert_ne!(
        failed.commands[0].outcome,
        PlaybookEvaluatorSetupOutcome::Exited(0)
    );
    assert_eq!(
        given.uses()[&host],
        RelayedUse {
            rejected: true,
            ..RelayedUse::default()
        }
    );
}
