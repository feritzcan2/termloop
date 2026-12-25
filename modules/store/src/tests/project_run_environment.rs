use super::*;
use termloop_domain::{ProjectRunEnvironment, RunNetwork};

fn environment(project_id: &str) -> ProjectRunEnvironment {
    ProjectRunEnvironment {
        enabled: true,
        image: "node:22".into(),
        network: RunNetwork::Open,
        setup_commands: vec!["npm ci".into()],
        warm_up_network: None,
        ..ProjectRunEnvironment::unconfigured(project_id)
    }
}

#[test]
fn a_run_environment_survives_reopen_and_goes_with_its_project() {
    let path = std::env::temp_dir().join(format!(
        "termloop-run-environment-{}.json",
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
    // State without one is written exactly as before the field existed.
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("project_run_environments")
    );
    let revision = store.revision();
    let saved = store
        .set_project_run_environment(&authority, environment("one"), revision)
        .unwrap();
    assert!(saved > revision);
    // The same content again commits nothing.
    assert_eq!(
        store
            .set_project_run_environment(&authority, environment("one"), saved)
            .unwrap(),
        saved
    );
    let refused = |store: &mut Store, environment, revision| {
        store
            .set_project_run_environment(&authority, environment, revision)
            .unwrap_err()
    };
    assert!(matches!(
        refused(&mut store, environment("two"), revision),
        StoreError::RevisionConflict
    ));
    assert!(matches!(
        refused(&mut store, environment("absent"), saved),
        StoreError::ConstraintViolation
    ));
    let mut invalid = environment("two");
    invalid.image = "--privileged".into();
    assert!(matches!(
        refused(&mut store, invalid, saved),
        StoreError::ConstraintViolation
    ));
    store
        .set_project_run_environment(&authority, environment("two"), saved)
        .unwrap();

    let mut reopened = Store::open(&path).unwrap();
    assert_eq!(
        reopened.project_run_environments(),
        store.project_run_environments()
    );
    reopened
        .delete_project_and_related_records(&authority, "one")
        .unwrap();
    assert_eq!(
        reopened.project_run_environments(),
        [environment("two")].as_slice()
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn an_environment_saved_before_a_setting_existed_reads_and_writes_unchanged() {
    let saved = r#"{"projectId":"one","enabled":true,"image":"node:22","network":"open","memoryMb":4096,"cpus":2,"commandTimeoutSeconds":600,"totalSeconds":1800,"setupCommands":["npm ci"]}"#;
    let read = serde_json::from_str::<ProjectRunEnvironment>(saved).unwrap();
    assert_eq!(read, environment("one"));
    assert!(read.is_valid());
    assert_eq!(serde_json::to_string(&read).unwrap(), saved);
}

#[test]
fn a_run_cache_survives_reopen_and_goes_with_its_commands_or_its_project() {
    use termloop_domain::{ProjectRunCache, RunCacheVolume, RunCacheWarmUp, RunCacheWarmUpOutcome};
    let path = std::env::temp_dir().join(format!(
        "termloop-run-cache-{}.json",
        termloop_platform::generate_opaque_id()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    let cache = |project_id: &str| ProjectRunCache {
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
    };
    let warmed = |project_id: &str| ProjectRunEnvironment {
        warm_up_commands: Some(vec!["npm ci".into()]),
        ..environment(project_id)
    };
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
        let revision = store.revision();
        store
            .set_project_run_environment(&authority, warmed(id), revision)
            .unwrap();
        store
            .record_project_run_cache(&authority, cache(id))
            .unwrap();
    }
    assert!(matches!(
        store.record_project_run_cache(&authority, cache("absent")),
        Err(StoreError::ConstraintViolation)
    ));
    let mut reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.project_run_caches(), store.project_run_caches());
    // Another change of the environment keeps it.
    for (environment, left) in [
        (
            ProjectRunEnvironment {
                cpus: 4,
                ..warmed("one")
            },
            2,
        ),
        (environment("one"), 1),
    ] {
        let revision = reopened.revision();
        reopened
            .set_project_run_environment(&authority, environment, revision)
            .unwrap();
        assert_eq!(reopened.project_run_caches().len(), left);
    }
    reopened
        .delete_project_and_related_records(&authority, "two")
        .unwrap();
    assert!(reopened.project_run_caches().is_empty());
    std::fs::remove_file(path).unwrap();
}

/// What nobody chose, or the server chose itself, is opened once. What an
/// admin decides afterwards stays, also over a restart.
#[test]
fn an_earlier_environment_gets_the_internet_once() {
    let hosts = Some(vec!["registry.npmjs.org".to_owned()]);
    let decoded = |state: &CurrentState| {
        crate::migration::decode_and_migrate_state(&serde_json::to_vec(state).unwrap()).unwrap()
    };
    let holding = |environment: ProjectRunEnvironment| CurrentState {
        projects: vec![ProjectRecord {
            id: "one".into(),
            name: "one".into(),
            folder_path: "/tmp/one".into(),
        }],
        project_run_environments: vec![environment],
        ..CurrentState::default()
    };
    let earlier = |image: &str, network| ProjectRunEnvironment {
        image: image.into(),
        network,
        allowed_hosts: hosts.clone(),
        warm_up_commands: Some(vec!["npm ci".into()]),
        warm_up_network: Some(RunNetwork::AllowList),
        warm_up_allowed_hosts: hosts.clone(),
        ..environment("one")
    };
    let read = |environment| {
        let (state, changed) = decoded(&holding(environment));
        assert!(changed);
        let (again, _) = decoded(&state);
        assert_eq!(
            again.project_run_environments,
            state.project_run_environments
        );
        state.project_run_environments[0].clone()
    };

    let made_here = read(earlier("termloop-env/a:b", RunNetwork::None));
    assert_eq!(made_here.network, RunNetwork::Internet);
    assert_eq!(made_here.warm_up_network, Some(RunNetwork::Internet));
    for network in [RunNetwork::AllowList, RunNetwork::Open] {
        let by_hand = earlier("node:22", network);
        assert_eq!(read(by_hand.clone()), by_hand);
    }

    let closed = holding(ProjectRunEnvironment {
        network: RunNetwork::None,
        ..environment("one")
    });
    let decided = CurrentState {
        runs_know_the_internet: true,
        ..closed
    };
    let (state, _) = decoded(&decided);
    assert_eq!(
        state.project_run_environments,
        decided.project_run_environments
    );
}
