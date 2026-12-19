use super::*;

fn state_directory(label: &str) -> std::path::PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "termloop-store-recovery-{label}-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn state_bytes(revision: u64, project_name: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "schema_version": CURRENT_SCHEMA_VERSION,
        "revision": revision,
        "projects": [{"id": project_name, "name": project_name, "folder_path": "/tmp/demo"}],
        "sessions": []
    }))
    .unwrap()
}

/// An interrupted Windows replace can leave the current name empty while the
/// previous file sits in a `~RF*.TMP` backup and the new one in the store's own
/// replacement. Opening must adopt the newest of them, not start empty.
#[test]
fn missing_state_recovers_the_newest_interrupted_replace_leftover() {
    let directory = state_directory("newest");
    let path = directory.join("state.v1.json");
    std::fs::write(
        directory.join("state.v1.json~RF44e0232.TMP"),
        state_bytes(1557, "older"),
    )
    .unwrap();
    std::fs::write(
        directory.join("state.v1.tmp-25868"),
        state_bytes(1558, "newer"),
    )
    .unwrap();
    std::fs::write(directory.join("state.v1.tmp-4242"), b"{\"schema_version\":").unwrap();
    std::fs::write(
        directory.join("unrelated.json"),
        state_bytes(9999, "unrelated"),
    )
    .unwrap();

    let store = Store::open(&path).unwrap();

    assert_eq!(store.revision(), 1558);
    assert_eq!(store.projects()[0].name, "newer");
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(persisted["revision"], 1558);
    assert!(directory.join("state.v1.tmp-25868").exists());
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn missing_state_without_usable_leftovers_starts_empty() {
    let directory = state_directory("empty");
    let path = directory.join("state.v1.json");
    std::fs::write(directory.join("state.v1.tmp-7"), b"not json").unwrap();

    let store = Store::open(&path).unwrap();

    assert_eq!(store.revision(), 0);
    assert!(store.projects().is_empty());
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(directory);
}
