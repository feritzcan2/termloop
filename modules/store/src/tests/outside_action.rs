use super::*;

const SEND: &str = "mcp__claude_ai_Chat__send_message";
const FIND: &str = "mcp__claude_ai_Chat__find_user";

#[test]
fn allowed_outside_tools_survive_reopen_and_leave_untouched_state_as_it_was() {
    let path = std::env::temp_dir().join(format!(
        "termloop-outside-tools-{}.json",
        termloop_platform::generate_opaque_id()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    // Nothing is allowed until an admin says so, and nothing is written.
    assert!(store.outside_tools().allowed.is_empty());
    assert!(
        !serde_json::to_string(&store.state)
            .unwrap()
            .contains("outside_tools")
    );
    let allowed = vec![SEND.to_owned(), FIND.to_owned()];
    assert_eq!(
        store
            .allow_outside_tools(&authority, allowed.clone(), vec![], 0)
            .unwrap(),
        1
    );
    let committed = store.revision();
    // The same list again commits nothing, a stale one is refused.
    store
        .allow_outside_tools(&authority, allowed.clone(), vec![], 1)
        .unwrap();
    assert_eq!(store.revision(), committed);
    assert!(matches!(
        store.allow_outside_tools(&authority, allowed, vec![], 0),
        Err(StoreError::RevisionConflict)
    ));
    assert!(
        store
            .allow_outside_tools(&authority, vec!["mcp__claude_ai_Chat__*".into()], vec![], 1)
            .is_err()
    );
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.outside_tools(), store.outside_tools());
    assert_eq!(reopened.outside_tools().allowed, [FIND, SEND]);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn whole_services_are_kept_apart_and_older_lists_load_without_them() {
    let path = std::env::temp_dir().join(format!(
        "termloop-outside-services-{}.json",
        termloop_platform::generate_opaque_id()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .allow_outside_tools(&authority, vec![SEND.into()], vec![], 0)
        .unwrap();
    assert!(
        !serde_json::to_string(store.outside_tools())
            .unwrap()
            .contains("Services")
    );
    let older = r#"{"revision":1,"allowed":["mcp__claude_ai_Chat__find_user"]}"#;
    let loaded = serde_json::from_str::<termloop_domain::OutsideToolSettings>(older).unwrap();
    assert_eq!(serde_json::to_string(&loaded).unwrap(), older);
    store
        .allow_outside_tools(&authority, vec![SEND.into()], vec!["New Logs".into()], 1)
        .unwrap();
    assert!(matches!(
        store.allow_outside_tools(&authority, vec![], vec!["mcp__logs__*".into()], 2),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(store.outside_tools().allowed_services, ["New Logs"]);
    assert_eq!(
        Store::open(&path).unwrap().outside_tools(),
        store.outside_tools()
    );
    std::fs::remove_file(path).unwrap();
}
