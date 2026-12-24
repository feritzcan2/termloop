//! Environments the server prepares with nobody asking.

use termloop_domain::RunEnvironmentSource;

use super::*;
use crate::runtime::playbook_evaluation::environment_setup::automation::AutomaticStep;

/// After every pause there is.
const LATER: u64 = u64::MAX / 2;
const NEWER: &str = "2222222222222222222222222222222222222222";
const RUBY: [(&str, &str); 2] = [("Gemfile", ""), ("app.rb", "")];

impl Setting {
    pub(super) fn automatic() -> Self {
        let mut setting = Self::new();
        setting.run.runtime.prepare_environments_automatically();
        setting
    }

    pub(super) fn holds(&self, files: &[(&str, &str)]) {
        *self.repository.files.lock().unwrap() = tree(files);
    }

    fn look(&mut self) -> AutomaticStep {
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
