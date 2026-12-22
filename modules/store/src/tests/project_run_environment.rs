use super::*;
use termloop_domain::{ProjectRunEnvironment, RunNetwork};

fn environment(project_id: &str) -> ProjectRunEnvironment {
    ProjectRunEnvironment {
        enabled: true,
        image: "node:22".into(),
        network: RunNetwork::Open,
        setup_commands: vec!["npm ci".into()],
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
