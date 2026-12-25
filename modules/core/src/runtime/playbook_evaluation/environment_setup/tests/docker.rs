//! When setups and jobs get a Docker of their own.

use termloop_domain::RunEnvironmentSource as Source;

use super::agent::ruby;
use super::automation::RUBY;
use super::*;
use crate::runtime::playbook_evaluation::environment_setup::automation::AutomaticStep;
use crate::runtime::playbook_evaluation::pull_request_facts::tests::{FakeFacts, facts};
use crate::runtime::playbook_evaluation::run_container::own_docker::OWN_DOCKER_IMAGE;

const COMPOSE: (&str, &str) = ("compose.yaml", "services:\n");
const CONTAINERS: (&str, &str) = (
    "package.json",
    r#"{"packageManager":"pnpm@10.14.0","scripts":{"build":"tsc"},"devDependencies":{"testcontainers":"^11"}}"#,
);

impl Setting {
    fn is_private(&mut self, is_private: Option<bool>) {
        self.run.runtime.playbook_evaluation.workspaces.facts_source = Some(Arc::new(FakeFacts {
            facts: Mutex::new(Ok(facts(""))),
            own_login: false,
            is_private,
            asked: Mutex::default(),
        }));
    }

    fn docker(&self) -> Value {
        self.status()["agentDocker"].clone()
    }

    fn sets_docker(&mut self, on: bool) -> Value {
        let params = json!({"projectId": self.run.project, "on": on});
        let (answer, engine) = self.run.runtime.set_agent_docker(&params).unwrap();
        assert_eq!(engine.is_some(), on);
        answer["agentDocker"].clone()
    }

    /// The containers of the engine that were started beside another.
    fn dockers(&self) -> usize {
        let runs = self.run.cli.calls_of("run");
        let is_docker = |call: &&Vec<String>| {
            call.iter().any(|part| part == OWN_DOCKER_IMAGE) && call.contains(&"--detach".into())
        };
        runs.iter().filter(is_docker).count()
    }

    fn downloads(&self) -> usize {
        let pulls = self.run.cli.calls_of("pull");
        let is_it = |call: &&Vec<String>| call.last().unwrap() == OWN_DOCKER_IMAGE;
        pulls.iter().filter(is_it).count()
    }
}

fn with(
    files: &[(&'static str, &'static str)],
    more: (&'static str, &'static str),
) -> Vec<(&'static str, &'static str)> {
    let kept = files.iter().filter(|(name, _)| *name != more.0);
    kept.copied().chain([more]).collect()
}

#[test]
fn a_recipe_with_tests_that_start_containers_turns_it_on_by_itself() {
    let mut setting = Setting::automatic();
    setting.is_private(Some(true));
    setting.holds(&with(&NODE, CONTAINERS));
    assert_eq!(setting.docker()["on"], false);
    assert_eq!(setting.prepares(), [Source::Recipe]);
    let docker = setting.docker();
    assert_eq!(
        (&docker["on"], &docker["decidedBy"]),
        (&json!(true), &json!("server"))
    );
    assert_eq!(
        docker["need"],
        json!({"kind": "testcontainers", "file": "package.json"})
    );
    // Only the trial had one, neither the builder nor the download.
    assert_eq!((setting.dockers(), setting.downloads()), (1, 1));
    assert!(
        setting
            .run
            .runtime
            .gives_docker_to_jobs(&setting.run.project)
    );
    assert!(setting.does_nothing());

    // A person's word stays, whatever the server finds later.
    assert_eq!(setting.sets_docker(false)["decidedBy"], "person");
    setting
        .run
        .runtime
        .retry_environment(&json!({"projectId": setting.run.project}))
        .unwrap();
    assert_eq!(setting.prepares(), [Source::Recipe]);
    assert_eq!(setting.docker()["on"], false);
    assert_eq!(setting.dockers(), 1);
}

#[test]
fn a_project_that_is_ready_is_prepared_once_more_for_it() {
    let mut setting = Setting::automatic();
    setting.is_private(Some(true));
    assert_eq!(setting.prepares(), [Source::Recipe]);
    assert_eq!(setting.dockers(), 0);
    assert!(setting.docker().get("need").is_none());
    // As one that was prepared before the server knew of this.
    setting.holds(&with(&NODE, CONTAINERS));
    let AutomaticStep::SetUp(plan) = setting.look() else {
        panic!("{}", setting.docker());
    };
    assert!(setting.builds_here(), "the old one is in use meanwhile");
    let run_id = plan.run_id().to_owned();
    let end = plan.run(|_| ());
    setting.finish(&run_id, end);
    assert_eq!(setting.docker()["on"], true);
    assert!(setting.does_nothing());
    // Its reason went away.
    setting.holds(&NODE);
    setting.prepares();
    assert_eq!(setting.docker()["on"], false);
}

#[test]
fn a_repository_that_may_be_public_waits_for_an_admin() {
    for is_private in [Some(false), None] {
        let mut setting = Setting::automatic();
        setting.is_private(is_private);
        setting.holds(&with(&NODE, CONTAINERS));
        assert_eq!(setting.prepares(), [Source::Recipe]);
        let docker = setting.docker();
        assert_eq!(
            (&docker["on"], &docker["asks"]),
            (&json!(false), &json!(true))
        );
        assert_eq!((setting.dockers(), setting.downloads()), (0, 0));

        let docker = setting.sets_docker(true);
        assert_eq!(
            (&docker["on"], &docker["decidedBy"]),
            (&json!(true), &json!("person"))
        );
        assert!(docker.get("asks").is_none());
        // The check is tried again, now with one.
        assert_eq!(setting.prepares(), [Source::Recipe]);
        assert_eq!(setting.dockers(), 1);
        assert_eq!(setting.docker()["on"], true);
        assert!(setting.does_nothing());
    }
}

#[test]
fn a_recipe_that_works_does_without_what_is_only_possible() {
    let mut setting = Setting::automatic();
    setting.is_private(Some(true));
    setting.holds(&with(&NODE, COMPOSE));
    assert_eq!(setting.prepares(), [Source::Recipe]);
    let docker = setting.docker();
    assert_eq!(
        (&docker["on"], &docker["need"]["kind"]),
        (&json!(false), &json!("compose"))
    );
    assert!(docker.get("asks").is_none());
    assert_eq!((setting.dockers(), setting.downloads()), (0, 0));
}

#[test]
fn an_agent_gets_one_at_once_when_the_server_found_a_reason() {
    let mut setting = Setting::automatic();
    setting.is_private(Some(true));
    setting.has_agent(true);
    setting.holds(&with(&RUBY, COMPOSE));
    setting.sets_up_with(|bench, planned| {
        let prompt = planned.launch.delivered_prompt().unwrap();
        assert!(prompt.contains("- Docker: none yet."), "{prompt}");
        let granted = bench.submit(json!({"needsDocker": true}));
        assert_eq!(granted, json!({"status": "granted", "submissionsLeft": 6}));
        // Asking again changes nothing.
        assert_eq!(
            bench.submit(json!({"needsDocker": true}))["status"],
            "granted"
        );
        let accepted = bench.submit(ruby("bundle exec rake test"));
        assert_eq!(accepted["status"], "accepted");
    });
    // The agent's and the one of the repeat.
    assert_eq!(setting.dockers(), 2);
    assert_eq!(setting.docker()["on"], true);
}

#[test]
fn an_agents_word_alone_gives_nothing() {
    for (files, is_private) in [(RUBY.to_vec(), true), (with(&RUBY, COMPOSE), false)] {
        let mut setting = Setting::automatic();
        setting.is_private(Some(is_private));
        setting.has_agent(true);
        setting.holds(&files);
        setting.sets_up_with(|bench, _| {
            let refused = bench.submit(json!({"needsDocker": true}));
            assert_eq!(refused["status"], "refused");
            assert_eq!(refused["submissionsLeft"], 6);
            assert_eq!(bench.submit(ruby("bundle exec rake"))["status"], "accepted");
        });
        assert_eq!((setting.dockers(), setting.downloads()), (0, 0));
        assert_eq!(setting.docker()["on"], false);
    }
}

#[test]
fn an_agent_looks_again_once_when_a_reason_is_new() {
    let mut setting = Setting::automatic();
    setting.is_private(Some(true));
    setting.has_agent(true);
    setting.holds(&RUBY);
    setting.sets_up_with(|bench, _| {
        assert_eq!(bench.submit(ruby("bundle exec rake"))["status"], "accepted");
    });
    setting.holds(&with(&RUBY, COMPOSE));
    setting.sets_up_with(|bench, _| {
        assert_eq!(bench.submit(ruby("bundle exec rake"))["status"], "accepted");
    });
    assert_eq!(setting.docker()["on"], false);
    assert!(setting.does_nothing());
    // Another file that says the same asks no agent again.
    setting.holds(&with(&with(&RUBY, COMPOSE), ("compose.test.yaml", "")));
    assert!(setting.does_nothing());
}

#[test]
fn one_that_does_not_start_is_said_and_stops_nothing() {
    let mut setting = Setting::automatic();
    setting.is_private(Some(true));
    setting.holds(&with(&NODE, CONTAINERS));
    setting.engine(Engine {
        fails: "--device=/dev/net/tun",
        ..ENGINE
    });
    assert_eq!(setting.prepares(), [Source::Recipe]);
    assert_eq!(setting.automation()["state"], "ready");
    let docker = setting.docker();
    assert_eq!(docker["on"], false);
    assert!(
        docker["explanation"]
            .as_str()
            .unwrap()
            .contains("could not start")
    );
    assert!(setting.does_nothing());
}
