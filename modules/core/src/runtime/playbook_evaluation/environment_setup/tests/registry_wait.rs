//! Projects whose packages are behind a password.

use termloop_domain::RunEnvironmentSource::{General, Recipe};

use super::agent::{no_agent, ruby};
use super::automation::RUBY;
use super::*;
use crate::package_registries::PACKAGE_REGISTRIES_DIRECTORY;

const HOST: &str = "npm.acme.example";
const PASSWORD: &str = "acme-only-password-917";
const REFUSED: Engine = Engine {
    fails: "pnpm fetch|pnpm install",
    says: "ERR_PNPM_FETCH_401  GET https://npm.acme.example/feed/x: Unauthorized - 401",
    ..ENGINE
};

fn private() -> Vec<(&'static str, &'static str)> {
    let mut files = NODE.to_vec();
    files.push((".npmrc", "@acme:registry=https://npm.acme.example/feed/"));
    files
}

impl Setting {
    fn with_registries() -> Self {
        let mut setting = Self::automatic();
        // Nothing asks a registry in these tests: npm is never tried first.
        setting
            .run
            .runtime
            .configure_package_registries(
                &setting.run.root,
                termloop_providers::package_registry::RegistryClient::new(),
            )
            .unwrap();
        setting.holds(&private());
        setting
    }

    fn change(&mut self, params: Value, replaces: bool) -> Value {
        let runtime = &mut self.run.runtime;
        let change = match runtime.plan_registry_password(params, replaces).unwrap() {
            Ok(give) => tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(give.execute()),
            Err(refused) => refused,
        };
        runtime.registry_password_changed(change).unwrap()
    }

    fn gives(&mut self) -> Value {
        self.change(json!({"host": HOST, "password": PASSWORD}), false)
    }

    fn removes(&mut self) -> Value {
        let runtime = &mut self.run.runtime;
        let planned = runtime
            .plan_registry_password_removal(&json!({"host": HOST}))
            .unwrap();
        let change = match planned {
            Ok(remove) => tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(remove.execute()),
            Err(refused) => refused,
        };
        runtime.registry_password_changed(change).unwrap()
    }

    fn file(&self) -> std::path::PathBuf {
        self.run
            .root
            .join(PACKAGE_REGISTRIES_DIRECTORY)
            .join("passwords.json")
    }
}

#[test]
fn a_project_waits_for_a_password_and_goes_on_by_itself() {
    let mut setting = Setting::with_registries();
    setting.engine(REFUSED);
    assert_eq!(setting.prepares(), [Recipe, General]);
    assert!(!setting.builds_here());
    let shown = setting.automation();
    assert_eq!(shown["state"], "general");
    assert_eq!(shown["waitingFor"], "registryPassword");
    assert_eq!(
        shown["registry"],
        json!({"host": HOST, "kind": "npm", "reason": "missing"})
    );
    assert_eq!(shown["attempts"][0]["failure"], "registryPasswordNeeded");
    assert_eq!(shown["attempts"][0]["detail"], HOST);
    let said = shown["explanation"].as_str().unwrap();
    assert!(
        said.contains("needs a password for npm.acme.example"),
        "{said}"
    );
    let project = setting.run.project.clone();
    let listed = setting.run.runtime.package_registry_status();
    assert_eq!(
        listed,
        json!({"registries": [], "needed": [{"host": HOST, "kind": "npm", "projectIds": [project]}]})
    );
    assert!(setting.does_nothing());

    setting.engine(ENGINE);
    let answer = setting.gives();
    assert_eq!(answer["accepted"], true);
    assert_eq!(answer["status"]["needed"], json!([]));
    assert_eq!(answer["status"]["registries"][0]["state"], "unchecked");
    assert_eq!(
        answer["status"]["registries"][0]["projectIds"],
        json!([project])
    );
    assert_eq!(setting.prepares(), [Recipe]);
    assert!(setting.builds_here());
    let shown = setting.automation();
    assert_eq!(shown["state"], "ready");
    assert!(shown.get("waitingFor").is_none() && shown.get("registry").is_none());

    // The relay is there for the download step alone, and nothing the engine
    // was told holds the password.
    let relays = setting
        .run
        .cli
        .calls_of("run")
        .into_iter()
        .filter(|call| call.iter().any(|part| part.ends_with("-registry")))
        .count();
    assert_eq!(relays, 1);
    let calls = format!("{:?}", setting.run.cli.calls.lock().unwrap());
    let inputs = format!("{:?}", setting.run.cli.inputs.lock().unwrap());
    assert!(!calls.contains(PASSWORD) && !inputs.contains(PASSWORD));
}

#[test]
fn a_password_is_only_in_its_own_private_file() {
    let mut setting = Setting::with_registries();
    assert_eq!(setting.prepares(), [Recipe]);
    let answer = setting.change(
        json!({"host": HOST, "userName": "dana", "password": PASSWORD}),
        false,
    );
    assert_eq!(answer["accepted"], true);
    assert!(
        std::fs::read_to_string(setting.file())
            .unwrap()
            .contains(PASSWORD)
    );
    let shown = [
        answer.to_string(),
        setting.run.runtime.package_registry_status().to_string(),
        setting.status().to_string(),
    ];
    for text in shown {
        assert!(!text.contains(PASSWORD) && !text.contains("dana"), "{text}");
    }
    let mut folders = vec![setting.run.root.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            if entry.file_type().unwrap().is_dir() {
                folders.push(entry.path());
            } else if entry.path() != setting.file()
                && let Ok(content) = std::fs::read(entry.path())
            {
                assert!(!String::from_utf8_lossy(&content).contains(PASSWORD));
            }
        }
    }

    // A new server has it again, and a removed one is gone with its file.
    let runtime = &mut setting.run.runtime;
    runtime
        .configure_package_registries(&setting.run.root, None)
        .unwrap();
    assert_eq!(
        runtime.package_registry_status()["registries"][0]["host"],
        HOST
    );
    assert_eq!(setting.removes()["accepted"], true);
    assert!(!setting.file().exists());
    assert_eq!(setting.removes()["refusal"], "notGiven");
    // Its environment stays.
    assert!(setting.builds_here());
}

#[test]
fn a_change_that_cannot_be_is_refused_in_one_word() {
    let mut setting = Setting::with_registries();
    for (params, refusal) in [
        (
            json!({"host": "https://x/y", "password": "p"}),
            "hostMalformed",
        ),
        (
            json!({"host": HOST, "userName": "a:b", "password": "p"}),
            "userNameMalformed",
        ),
        (
            json!({"host": HOST, "password": "a\nb"}),
            "passwordMalformed",
        ),
    ] {
        assert_eq!(setting.change(params, false)["refusal"], refusal);
    }
    let given = json!({"host": HOST, "password": PASSWORD});
    assert_eq!(setting.change(given.clone(), true)["refusal"], "notGiven");
    assert_eq!(setting.gives()["accepted"], true);
    assert_eq!(setting.gives()["refusal"], "alreadyGiven");
    assert_eq!(setting.change(given, true)["accepted"], true);

    std::fs::write(setting.file(), "{").unwrap();
    let runtime = &mut setting.run.runtime;
    assert!(
        runtime
            .configure_package_registries(&setting.run.root, None)
            .is_err()
    );
    assert_eq!(runtime.package_registry_status()["storedUnreadable"], true);
    assert_eq!(setting.gives()["accepted"], true);
}

#[test]
fn a_repository_that_names_none_waits_for_nobody() {
    let mut setting = Setting::with_registries();
    setting.holds(&NODE);
    setting.engine(REFUSED);
    setting.prepares();
    let shown = setting.automation();
    assert!(shown.get("registry").is_none());
    assert_eq!(shown["attempts"][0]["failure"], "cacheFailed");
}

#[test]
fn a_password_that_expires_later_is_said_and_the_environment_stays() {
    use termloop_providers::package_registry::{RegistryHost, RelayedUse};
    let mut setting = Setting::with_registries();
    assert_eq!(setting.gives()["accepted"], true);
    assert_eq!(setting.prepares(), [Recipe]);
    let project = setting.run.project.clone();
    let host = RegistryHost::parse(HOST).unwrap();
    let registries = setting.run.runtime.package_registries.clone();

    // One that is away for a while says nothing about the password.
    let access = registries.access_of(&project).unwrap();
    access.answered(
        &host,
        RelayedUse {
            unreachable: true,
            ..RelayedUse::default()
        },
    );
    assert_eq!(
        registries.settle(&project, Some(&access), Some("502 Bad Gateway")),
        None
    );
    access.answered(
        &host,
        RelayedUse {
            rejected: true,
            ..RelayedUse::default()
        },
    );
    let need = registries
        .settle(&project, Some(&access), Some("401 Unauthorized"))
        .unwrap();
    assert!(need.is_rejected);

    assert!(setting.builds_here());
    let shown = setting.automation();
    assert_eq!(shown["state"], "ready");
    assert_eq!(shown["waitingFor"], "registryPassword");
    assert_eq!(shown["registry"]["reason"], "rejected");
    let said = shown["explanation"].as_str().unwrap();
    assert!(said.contains("no longer accepts the password"), "{said}");
    let listed = setting.run.runtime.package_registry_status();
    assert_eq!(listed["registries"][0]["state"], "rejected");
    assert_eq!(listed["needed"], json!([]));

    // The answer to an old password says nothing about a new one.
    std::thread::sleep(std::time::Duration::from_millis(5));
    let given = json!({"host": HOST, "password": "acme-newer-password"});
    let answer = setting.change(given, true);
    assert_eq!(answer["status"]["registries"][0]["state"], "unchecked");
    assert!(setting.automation().get("registry").is_none());
    registries.settle(&project, Some(&access), None);
    let listed = setting.run.runtime.package_registry_status();
    assert_eq!(listed["registries"][0]["state"], "unchecked");
}

fn ruby_and_npm() -> Vec<(&'static str, &'static str)> {
    let mut files = RUBY.to_vec();
    files.push(("package.json", "{}"));
    files.push((".npmrc", "@acme:registry=https://npm.acme.example/feed/"));
    files
}

fn needs(host: &str) -> Value {
    json!({"needs": {"host": host}})
}

fn waits(setting: &Setting) -> bool {
    let shown = setting.automation();
    shown["waitingFor"] == "registryPassword" && shown["registry"]["host"] == HOST
}

#[test]
fn a_recipe_that_meets_a_closed_registry_asks_a_person_and_no_agent() {
    let mut setting = Setting::with_registries();
    setting.has_agent(true);
    setting.engine(REFUSED);
    assert_eq!(setting.prepares(), [Recipe, General]);
    assert!(waits(&setting));
    let attempts = setting.automation()["attempts"].clone();
    assert!(
        attempts
            .as_array()
            .unwrap()
            .iter()
            .all(|attempt| attempt["source"] != "agent")
    );

    // With the password the recipe comes first again, and then the agent.
    setting.engine(Engine {
        fails: "pnpm fetch|pnpm install",
        says: "error: something else",
        ..ENGINE
    });
    assert_eq!(setting.gives()["accepted"], true);
    assert_eq!(setting.sets_up_with(no_agent)["failure"], "cacheFailed");
    let mut was_asked = false;
    let set_up = setting.sets_up_with(|_, _| was_asked = true);
    assert!(was_asked && set_up["failure"] == "agentGaveUp", "{set_up}");
    // The image of the usual tools went with the old engine.
    assert_eq!(setting.prepares(), [General]);
    assert!(setting.does_nothing());
}

#[test]
fn a_closed_registry_is_noticed_before_an_agent_is_started() {
    for says in ["401 200", "000 403"] {
        let mut setting = Setting::with_registries();
        setting.has_agent(true);
        setting.holds(&ruby_and_npm());
        setting.engine(Engine {
            fails: "curl -gs",
            says,
            ..ENGINE
        });
        let set_up = setting.sets_up_with(no_agent);
        assert_eq!(set_up["failure"], "registryPasswordNeeded", "{says}");
        assert!(waits(&setting));
        // The usual tools come meanwhile, and nothing is tried twice.
        assert_eq!(setting.prepares(), [General]);
        assert!(waits(&setting) && setting.does_nothing());

        assert_eq!(setting.gives()["accepted"], true);
        let set_up = setting.sets_up_with(|bench, _| {
            bench.submit(ruby("bundle exec rake"));
        });
        assert_eq!(set_up["state"], "succeeded");
    }
}

#[test]
fn an_agent_can_name_only_a_registry_of_the_repositorys() {
    let mut setting = Setting::with_registries();
    setting.has_agent(true);
    setting.holds(&ruby_and_npm());
    let set_up = setting.sets_up_with(|bench, _| {
        for other in ["https://npm.acme.example/x", "login.other.example"] {
            let refused = bench.submit(needs(other));
            assert_eq!(refused["status"], "refused");
            assert!(
                refused["reason"]
                    .as_str()
                    .unwrap()
                    .contains("names this host")
            );
        }
        assert_eq!(bench.submit(needs(HOST))["status"], "noted");
    });
    assert_eq!(set_up["failure"], "registryPasswordNeeded");
    let runtime = &mut setting.run.runtime;
    let runs = runtime.handle("agentRun.list", json!({})).unwrap();
    assert_eq!(runs["entries"][0]["id"], set_up["agentRunId"]);
    assert_eq!(runs["entries"][0]["result"], "waiting");
    assert!(waits(&setting));
    assert_eq!(setting.automation()["registry"]["reason"], "missing");

    // One whose password is there is not asked for again.
    assert_eq!(setting.gives()["accepted"], true);
    setting.sets_up_with(|bench, _| {
        let refused = bench.submit(needs(HOST));
        assert_eq!(refused["status"], "refused");
        assert!(
            refused["reason"]
                .as_str()
                .unwrap()
                .contains("fetchCommands")
        );
    });
    assert!(!waits(&setting));
}

#[test]
fn a_submission_that_meets_a_closed_registry_is_not_the_agents_failure() {
    let mut setting = Setting::with_registries();
    setting.has_agent(true);
    setting.holds(&ruby_and_npm());
    setting.engine(Engine {
        fails: "bundle install",
        says: "401 Unauthorized - GET https://npm.acme.example/feed/x",
        ..ENGINE
    });
    let set_up = setting.sets_up_with(|bench, _| {
        bench.submit(ruby("bundle exec rake"));
    });
    assert_eq!(set_up["failure"], "registryPasswordNeeded");
    assert!(waits(&setting));
}

#[test]
fn what_an_earlier_build_of_the_server_wrote_is_read() {
    let saved = json!({
        "projectId": "project-1",
        "fingerprint": "f",
        "attempts": [{
            "source": "recipe", "step": "cache", "failure": "registryPasswordNeeded",
            "detail": HOST, "output": "401 Unauthorized",
        }],
    });
    let read: termloop_domain::EnvironmentAutomation =
        serde_json::from_value(saved.clone()).unwrap();
    assert!(read.is_valid());
    assert_eq!(serde_json::to_value(read).unwrap(), saved);
}
