//! Environments the server prepares with nobody asking.

use termloop_domain::RunEnvironmentSource;

use super::*;
use crate::runtime::playbook_evaluation::environment_setup::automation::AutomaticStep;

/// After every pause there is.
const LATER: u64 = u64::MAX / 2;
const NEWER: &str = "2222222222222222222222222222222222222222";
pub(super) const RUBY: [(&str, &str); 2] = [("Gemfile", ""), ("app.rb", "")];

impl Setting {
    pub(super) fn automatic() -> Self {
        let mut setting = Self::new();
        setting.has_agent(false);
        setting.run.runtime.prepare_environments_automatically();
        setting
    }

    /// Whether an agent is there that needs no shell on the server.
    pub(super) fn has_agent(&mut self, has: bool) {
        self.run.runtime.observation_transport =
            has.then(|| crate::test_agent_observation_transport(self.run.root.clone()));
    }

    pub(super) fn holds(&self, files: &[(&str, &str)]) {
        *self.repository.files.lock().unwrap() = tree(files);
    }

    pub(super) fn look(&mut self) -> AutomaticStep {
        let runtime = &mut self.run.runtime;
        let Some((project, look)) = runtime.due_environment_look(LATER) else {
            return AutomaticStep::Nothing;
        };
        runtime
            .begin_automatic_set_up(&project, look.run())
            .unwrap()
    }

    pub(super) fn does_nothing(&mut self) -> bool {
        matches!(self.look(), AutomaticStep::Nothing)
    }

    /// As the server's loop: the ways it tried, until it does nothing more.
    pub(super) fn prepares(&mut self) -> Vec<RunEnvironmentSource> {
        let mut tried = vec![];
        while let AutomaticStep::SetUp(plan) = self.look() {
            let run_id = plan.run_id().to_owned();
            let end = plan.run(|_| ());
            self.finish(&run_id, end);
            let record = self.run.runtime.store.environment_setup(&self.run.project);
            tried.push(record.unwrap().source.unwrap());
        }
        tried
    }

    pub(super) fn automation(&self) -> Value {
        self.status()["automation"].clone()
    }

    pub(super) fn builds_here(&self) -> bool {
        let runtime = &self.run.runtime;
        assert!(runtime.environment_for_changes(&self.run.project).is_ok());
        runtime.enabled_run_environment(&self.run.project).is_ok()
    }
}

#[test]
fn a_new_project_is_prepared_once_and_kept_up_to_date() {
    use RunEnvironmentSource::Recipe;

    let mut setting = Setting::automatic();
    assert_eq!(setting.automation()["state"], "queued");
    assert_eq!(setting.prepares(), [Recipe]);
    let status = setting.automation();
    assert_eq!(status["state"], "ready");
    assert_eq!(status["level"], "recipe");
    assert!(setting.builds_here());
    // The client's own configuration says nothing of it.
    assert!(setting.status()["configuration"].get("source").is_none());
    assert!(setting.does_nothing());

    // Another lockfile only fills the cache again, and once.
    let mut files = NODE;
    files[1].1 = "lockfileVersion: '9.0'\nother: 1\n";
    setting.holds(&files);
    assert!(matches!(setting.look(), AutomaticStep::WarmUp));
    assert!(setting.does_nothing());

    // Another version makes a new one while the old one is in use.
    let old = setting.status()["configuration"]["image"].clone();
    files[0].1 =
        r#"{"engines":{"node":"24"},"packageManager":"pnpm@10.14.0","scripts":{"build":"x"}}"#;
    setting.holds(&files);
    let AutomaticStep::SetUp(plan) = setting.look() else {
        panic!("nothing began");
    };
    assert!(setting.builds_here());
    assert_eq!(setting.status()["configuration"]["image"], old);
    // A run that began in the old one goes on in it.
    let before = setting
        .run
        .runtime
        .environment_for_changes(&setting.run.project);
    let run_id = plan.run_id().to_owned();
    let end = plan.run(|_| ());
    // The trial answers with Node.js 22, so the new one does not come.
    assert!(!setting.finish(&run_id, end));
    let status = setting.automation();
    assert_eq!(status["state"], "ready");
    assert_eq!(setting.status()["configuration"]["image"], old);
    assert_eq!(setting.prepares(), []);
    let explanation = setting.automation()["explanation"].clone();
    assert!(
        explanation
            .as_str()
            .unwrap()
            .contains("before the repository changed")
    );

    files[0].1 = r#"{"engines":{"node":"22"},"packageManager":"pnpm@10.14.0"}"#;
    setting.holds(&files);
    assert_eq!(setting.prepares(), [Recipe]);
    let after = setting
        .run
        .runtime
        .environment_for_changes(&setting.run.project);
    assert!(after.unwrap().lets_go_on(&before.unwrap()));
}

#[test]
fn what_no_recipe_covers_still_gives_agents_a_place_to_write() {
    let mut setting = Setting::automatic();
    // One known language beside it is no success for the whole.
    setting.holds(&[&RUBY[..], &NODE[..]].concat());
    assert_eq!(setting.prepares(), [RunEnvironmentSource::General]);
    let status = setting.automation();
    assert_eq!(status["state"], "general");
    let explanation = status["explanation"].as_str().unwrap();
    assert!(
        explanation.contains("no recipe for Ruby (Gemfile)"),
        "{explanation}"
    );
    assert!(!setting.builds_here());
    // The same repository is not tried again, nor a newer commit at once.
    assert!(setting.does_nothing());
    *setting.repository.commit.lock().unwrap() = NEWER.into();
    assert!(setting.does_nothing());
    // Until an admin says so, or what it needs changes.
    let project = json!({"projectId": setting.run.project});
    assert_eq!(
        setting.run.runtime.retry_environment(&project).unwrap(),
        json!({"accepted": true})
    );
    // It has the usual tools already, and nothing better is found.
    assert_eq!(setting.prepares(), []);
    assert_eq!(setting.automation()["state"], "general");
    setting.holds(&NODE);
    assert_eq!(setting.prepares(), [RunEnvironmentSource::Recipe]);
    assert!(setting.builds_here());
}

#[test]
fn a_project_that_does_not_build_keeps_its_tools_but_is_not_called_ready() {
    let mut setting = Setting::automatic();
    setting.engine(Engine {
        fails: "pnpm run build",
        ..ENGINE
    });
    assert_eq!(
        setting.prepares(),
        [RunEnvironmentSource::Recipe, RunEnvironmentSource::General]
    );
    let status = setting.automation();
    assert_eq!(status["state"], "general");
    assert_eq!(status["attempts"][0]["failure"], "buildFailed");
    assert!(
        status["attempts"][0]["output"]
            .as_str()
            .unwrap()
            .contains("it broke")
    );
    let setup = setting.status()["configuration"]["setupCommands"].clone();
    assert_eq!(setup.as_array().unwrap().len(), 1);
    assert!(!setting.builds_here());
}

#[test]
fn it_waits_for_docker_and_begins_once_it_answers() {
    let mut setting = Setting::automatic();
    setting.engine(Engine {
        fails: "ps --quiet",
        ..ENGINE
    });
    for _ in 0..3 {
        assert!(setting.does_nothing());
    }
    let status = setting.automation();
    assert_eq!(status["state"], "waiting");
    assert_eq!(status["waitingFor"], "docker");
    assert_eq!(status["attempts"], json!([]));
    setting.engine(ENGINE);
    assert_eq!(setting.prepares(), [RunEnvironmentSource::Recipe]);

    // A registry that does not answer is waited for, too.
    let mut setting = Setting::automatic();
    setting.engine(Engine {
        fails: "pull --quiet",
        ..ENGINE
    });
    let AutomaticStep::SetUp(plan) = setting.look() else {
        panic!("nothing began");
    };
    let run_id = plan.run_id().to_owned();
    let end = plan.run(|_| ());
    setting.finish(&run_id, end);
    assert_eq!(setting.automation()["waitingFor"], "download");
    setting.engine(ENGINE);
    assert_eq!(setting.prepares(), [RunEnvironmentSource::Recipe]);
}

#[test]
fn a_server_that_stops_in_the_middle_goes_on_but_not_for_ever() {
    let mut setting = Setting::automatic();
    for _ in 0..3 {
        assert!(matches!(setting.look(), AutomaticStep::SetUp(_)));
        // What a restart leaves: the records, and nothing that runs.
        let pool = &mut setting.run.runtime.playbook_evaluation.workspaces;
        pool.set_up = None;
        pool.leases.clear();
    }
    assert_eq!(setting.prepares(), [RunEnvironmentSource::General]);
    assert_eq!(
        setting.automation()["attempts"][0]["failure"],
        "interrupted"
    );
}

#[test]
fn documents_need_nothing_and_that_is_no_failure() {
    let mut setting = Setting::automatic();
    setting.holds(&[("README.md", ""), ("docs/a.png", ""), ("LICENSE", "")]);
    assert_eq!(setting.prepares(), [RunEnvironmentSource::NothingToBuild]);
    let status = setting.automation();
    assert_eq!(status["state"], "nothingToBuild");
    assert_eq!(status["attempts"], json!([]));
    assert!(setting.does_nothing());
}

#[test]
fn what_a_person_decided_is_left_alone() {
    let mut setting = Setting::automatic();
    let project = setting.run.project.clone();
    setting.run.save(configuration(&project));
    assert!(setting.does_nothing());
    assert_eq!(setting.automation()["state"], "manual");
    let retried = setting
        .run
        .runtime
        .retry_environment(&json!({"projectId": project}));
    assert_eq!(retried.unwrap()["refusal"], "notManaged");

    // One of the server's that a person changes is that person's.
    let mut setting = Setting::automatic();
    let project = setting.run.project.clone();
    setting.prepares();
    let made = setting
        .run
        .runtime
        .saved_run_environment(&project)
        .unwrap()
        .clone();
    setting.run.save(ProjectRunEnvironment {
        fixer_attempts_max: Some(1),
        ..made.clone()
    });
    assert_eq!(setting.automation()["state"], "ready");
    setting.run.save(ProjectRunEnvironment {
        setup_commands: vec!["true".into()],
        ..made.clone()
    });
    assert_eq!(setting.automation()["state"], "manual");
    setting.run.save(ProjectRunEnvironment {
        enabled: false,
        ..made
    });
    assert!(setting.does_nothing());
    assert_eq!(setting.automation()["state"], "off");
}

#[test]
fn one_that_is_called_off_is_not_begun_again() {
    let mut setting = Setting::automatic();
    let project = setting.run.project.clone();
    let AutomaticStep::SetUp(plan) = setting.look() else {
        panic!("nothing began");
    };
    let run_id = plan.run_id().to_owned();
    setting
        .run
        .runtime
        .cancel_environment_set_up(&project)
        .unwrap();
    let end = plan.run(|_| ());
    setting.finish(&run_id, end);
    assert_eq!(setting.prepares(), [RunEnvironmentSource::General]);
    assert!(setting.does_nothing());
}

#[test]
fn an_admin_gives_an_environment_back_to_the_server() {
    use RunEnvironmentSource::{General, Recipe};

    let mut setting = Setting::automatic();
    let project = setting.run.project.clone();
    let ask = |setting: &mut Setting, params: Value| {
        setting.run.runtime.retry_environment(&params).unwrap()
    };
    let plain = json!({"projectId": project});
    let take_over = json!({"projectId": project, "takeOver": true});
    assert!(setting.automation().get("canTakeOver").is_none());
    setting.run.save(configuration(&project));
    assert_eq!(setting.automation()["canTakeOver"], true);
    assert_eq!(ask(&mut setting, plain.clone())["refusal"], "notManaged");
    assert!(setting.does_nothing());

    // The person's one stays until there is a better one.
    setting.engine(Engine {
        fails: "npm install --global",
        ..ENGINE
    });
    assert_eq!(ask(&mut setting, take_over.clone())["accepted"], true);
    assert_eq!(setting.prepares(), [Recipe]);
    let status = setting.automation();
    assert_eq!(status["state"], "manual");
    assert!(
        status["explanation"]
            .as_str()
            .unwrap()
            .ends_with("stays in use.")
    );
    assert_eq!(setting.status()["configuration"]["image"], "node:22");
    setting.engine(ENGINE);
    assert_eq!(ask(&mut setting, plain.clone())["accepted"], true);
    assert_eq!(setting.prepares(), [Recipe]);
    assert_eq!(setting.automation()["state"], "ready");

    // One that is off turns on, also with the usual tools only.
    let off = ProjectRunEnvironment {
        enabled: false,
        ..configuration(&project)
    };
    setting.run.save(off);
    assert_eq!(setting.automation()["state"], "off");
    assert_eq!(setting.automation()["canTakeOver"], true);
    setting.holds(&RUBY);
    assert_eq!(ask(&mut setting, take_over.clone())["accepted"], true);
    assert_eq!(setting.prepares(), [General]);
    assert_eq!(setting.status()["configuration"]["enabled"], true);

    // A person who decides again has it again.
    setting.run.save(configuration(&project));
    ask(&mut setting, take_over);
    let mut other = configuration(&project);
    other.image = "node:24".into();
    setting.run.save(other);
    assert_eq!(setting.automation()["canTakeOver"], true);
    assert!(setting.does_nothing());
}

#[test]
fn rules_for_changes_never_make_an_environment_a_persons() {
    let mut setting = Setting::automatic();
    let project = setting.run.project.clone();
    // What a client does: it sends back all it was shown.
    let decide = |setting: &mut Setting, attempts: u32| {
        let shown = setting.status()["configuration"].clone();
        let mut shown: ProjectRunEnvironment = serde_json::from_value(shown).unwrap();
        shown.fixer_attempts_max = Some(attempts);
        shown.protected_paths = Some(vec!["deploy/**".into()]);
        setting.run.save(shown);
    };
    decide(&mut setting, 0);
    assert_eq!(setting.automation()["state"], "queued");
    // Also while one is made, which then keeps what was decided.
    let AutomaticStep::SetUp(plan) = setting.look() else {
        panic!("nothing began");
    };
    let run_id = plan.run_id().to_owned();
    decide(&mut setting, 1);
    let end = plan.run(|_| ());
    assert!(setting.finish(&run_id, end));
    let saved = |setting: &Setting| {
        let saved = setting.run.runtime.saved_run_environment(&project).unwrap();
        (saved.fixer_attempts_max, saved.protected_paths.clone())
    };
    let paths = Some(vec!["deploy/**".to_owned()]);
    assert_eq!(saved(&setting), (Some(1), paths.clone()));
    // And with other limits than those it was made with.
    let limits = termloop_domain::SharedRunLimits {
        memory_mb: 1_024,
        ..setting.run.runtime.run_limits()
    };
    setting
        .run
        .runtime
        .store
        .set_shared_run_limits(&setting.run.runtime.write_authority, limits)
        .unwrap();
    decide(&mut setting, 2);
    assert_eq!(saved(&setting), (Some(2), paths));
    assert_eq!(setting.automation()["state"], "ready");
    assert!(setting.does_nothing());
}
