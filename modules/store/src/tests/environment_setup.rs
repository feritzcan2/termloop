use termloop_domain::{
    AgentRunActivity, AgentRunActivityEntry, AgentRunActivityKind, AgentRunKind, EnvironmentSetup,
    EnvironmentSetupAgentRun, EnvironmentSetupFailure, EnvironmentSetupState, EnvironmentSetupStep,
    EnvironmentTool, InstalledTool, ProjectRunCache, ProjectRunEnvironment, RunCacheVolume,
    RunCacheWarmUp, RunCacheWarmUpOutcome,
};

use super::*;

fn setup(project_id: &str, state: EnvironmentSetupState) -> EnvironmentSetup {
    EnvironmentSetup {
        project_id: project_id.into(),
        state,
        step: EnvironmentSetupStep::Image,
        started_at_epoch_ms: 5,
        finished_at_epoch_ms: (state != EnvironmentSetupState::Running).then_some(9),
        failure: None,
        output: None,
        tools: vec![InstalledTool {
            name: EnvironmentTool::Node,
            version: "22".into(),
            found_in: Some("package.json".into()),
        }],
        build: None,
        source: None,
        agent_run: None,
    }
}

fn made(project_id: &str) -> (ProjectRunEnvironment, Option<ProjectRunCache>) {
    (
        ProjectRunEnvironment {
            enabled: true,
            image: "termloop-env/one:ab".into(),
            warm_up_commands: Some(vec!["npm ci".into()]),
            ..ProjectRunEnvironment::unconfigured(project_id)
        },
        Some(ProjectRunCache {
            project_id: project_id.into(),
            current: Some(RunCacheVolume {
                volume: "termloop-run-1-cache".into(),
                branch: "main".into(),
                commit: "a".repeat(40),
                warmed_at_epoch_ms: 2,
                size_mb: None,
            }),
            last_warm_up: RunCacheWarmUp {
                branch: "main".into(),
                commit: None,
                started_at_epoch_ms: 1,
                finished_at_epoch_ms: 2,
                outcome: RunCacheWarmUpOutcome::Succeeded,
                commands: vec![],
            },
            packages: None,
            builds: None,
        }),
    )
}

#[test]
fn a_setup_is_recorded_with_what_it_made_or_not_at_all() {
    use EnvironmentSetupState::{Failed, Interrupted, Running, Succeeded};

    let path = std::env::temp_dir().join(format!(
        "termloop-environment-setup-{}.json",
        termloop_platform::generate_opaque_id()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    for id in ["one", "two"] {
        store
            .insert_project(
                &authority,
                ProjectRecord {
                    id: id.into(),
                    name: id.into(),
                    folder_path: format!("/tmp/{id}"),
                },
            )
            .unwrap();
    }
    // A state without one reads as before.
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("step_helps")
    );
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("environment_setups")
    );
    for (record, made) in [
        (setup("absent", Running), None),
        // Only a success turns something on, and only its own Project's.
        (setup("one", Running), Some(made("one"))),
        (setup("one", Succeeded), Some(made("two"))),
        (setup("one", Failed), None),
    ] {
        assert!(matches!(
            store.keep_environment_setup(&authority, record, made),
            Err(StoreError::ConstraintViolation)
        ));
    }
    assert!(store.project_run_environments().is_empty());

    store
        .keep_environment_setup(&authority, setup("one", Running), None)
        .unwrap();
    store
        .keep_environment_setup(&authority, setup("one", Succeeded), Some(made("one")))
        .unwrap();
    store
        .keep_environment_setup(&authority, setup("two", Running), None)
        .unwrap();
    let mut reopened = Store::open(&path).unwrap();
    assert_eq!(
        reopened.environment_setup("one"),
        Some(&setup("one", Succeeded))
    );
    assert_eq!(reopened.project_run_environments(), [made("one").0]);
    assert_eq!(reopened.project_run_caches(), [made("one").1.unwrap()]);

    reopened
        .interrupt_environment_setups_on_restart(&authority, 9)
        .unwrap();
    assert_eq!(
        reopened.environment_setup("one"),
        Some(&setup("one", Succeeded))
    );
    assert_eq!(
        reopened.environment_setup("two"),
        Some(&setup("two", Interrupted))
    );
    let failed = EnvironmentSetup {
        failure: Some(EnvironmentSetupFailure::TimedOut),
        ..setup("two", Failed)
    };
    reopened
        .keep_environment_setup(&authority, failed, None)
        .unwrap();
    reopened
        .delete_project_and_related_records(&authority, "two")
        .unwrap();
    assert_eq!(reopened.environment_setup("two"), None);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn what_was_tried_survives_a_restart() {
    use termloop_domain::{
        EnvironmentAttempt, EnvironmentAutomation, EnvironmentSetupFailure, RunEnvironmentSource,
    };
    let known = EnvironmentAutomation {
        next: Some(RunEnvironmentSource::Agent),
        begun: 1,
        attempts: vec![EnvironmentAttempt {
            source: RunEnvironmentSource::Recipe,
            step: None,
            failure: EnvironmentSetupFailure::NotRecognised,
            detail: Some("Ruby (Gemfile)".into()),
            output: None,
            agent_run_id: None,
        }],
        ..EnvironmentAutomation::new("one")
    };
    let path = std::env::temp_dir().join(format!(
        "termloop-environment-automation-{}.json",
        termloop_platform::generate_opaque_id()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    // Not of a Project there is none of.
    assert!(
        store
            .keep_environment_automation(&authority, known.clone())
            .is_err()
    );
    let project = ProjectRecord {
        id: "one".into(),
        name: "one".into(),
        folder_path: "/tmp/one".into(),
    };
    store.insert_project(&authority, project).unwrap();
    store
        .keep_environment_automation(&authority, known.clone())
        .unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.environment_automation("one"), Some(&known));
    std::fs::remove_file(&path).unwrap();
    let spoiled = EnvironmentAutomation {
        fingerprint: Some("two\nlines".into()),
        ..known
    };
    assert!(!spoiled.is_valid());
}

#[test]
fn the_run_of_a_setups_agent_outlives_the_setup() {
    let authority = issue_core_write_authority_for_composition();
    let path = std::env::temp_dir().join(format!(
        "termloop-setup-run-{}/state.json",
        termloop_platform::generate_opaque_id()
    ));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut store = Store::open(&path).unwrap();
    store.keep_run_history(&authority, true);
    store
        .insert_project(
            &authority,
            ProjectRecord {
                id: "one".into(),
                name: "one".into(),
                folder_path: "/tmp/one".into(),
            },
        )
        .unwrap();
    let with_run = |id: &str, state| EnvironmentSetup {
        agent_run: Some(EnvironmentSetupAgentRun {
            id: id.into(),
            started_at_epoch_ms: 6,
            commands: None,
        }),
        ..setup("one", state)
    };
    let past = |store: &Store| {
        store
            .project_run_history("one")
            .into_iter()
            .flat_map(|history| history.runs())
            .map(|run| run.run().id().to_owned())
            .collect::<Vec<_>>()
    };
    let keep = |store: &mut Store, setup| store.keep_environment_setup(&authority, setup, None);
    keep(
        &mut store,
        with_run("first", EnvironmentSetupState::Running),
    )
    .unwrap();
    // The same run goes on; it is not a past one.
    keep(&mut store, with_run("first", EnvironmentSetupState::Failed)).unwrap_err();
    let failed = EnvironmentSetup {
        failure: Some(EnvironmentSetupFailure::AgentGaveUp),
        ..with_run("first", EnvironmentSetupState::Failed)
    };
    keep(&mut store, failed.clone()).unwrap();
    store.read_run_history("one");
    assert_eq!(past(&store), [""; 0]);
    keep(&mut store, setup("one", EnvironmentSetupState::Running)).unwrap();
    assert_eq!(past(&store), ["first"]);

    keep(
        &mut store,
        with_run("second", EnvironmentSetupState::Running),
    )
    .unwrap();
    let mut said = AgentRunActivityEntry::new(AgentRunActivityKind::Said, 7);
    said.text = Some("It is a workspace.".into());
    let mut activity = AgentRunActivity::default();
    activity.add(said);
    store.keep_agent_run_activity(
        &authority,
        "one",
        (AgentRunKind::Setup, "first"),
        activity.clone(),
    );
    drop(store);

    let mut store = Store::open(&path).unwrap();
    store.keep_run_history(&authority, true);
    store
        .interrupt_environment_setups_on_restart(&authority, 20)
        .unwrap();
    let interrupted = store.environment_setup("one").unwrap();
    assert_eq!(interrupted.state, EnvironmentSetupState::Interrupted);
    assert_eq!(interrupted.agent_run.as_ref().unwrap().id, "second");
    store.read_run_history("one");
    let history = store.project_run_history("one").unwrap();
    assert_eq!(
        history.activity(AgentRunKind::Setup, "first"),
        Some(&activity)
    );
    assert_eq!(past(&store), ["first"]);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}
