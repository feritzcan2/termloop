//! Projects whose packages are behind a password.

use termloop_domain::RunEnvironmentSource::{General, Recipe};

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
