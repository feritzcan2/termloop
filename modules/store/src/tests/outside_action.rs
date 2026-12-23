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
            .allow_outside_tools(&authority, allowed.clone(), 0)
            .unwrap(),
        1
    );
    let committed = store.revision();
    // The same list again commits nothing, a stale one is refused.
    store
        .allow_outside_tools(&authority, allowed.clone(), 1)
        .unwrap();
    assert_eq!(store.revision(), committed);
    assert!(matches!(
        store.allow_outside_tools(&authority, allowed, 0),
        Err(StoreError::RevisionConflict)
    ));
    assert!(
        store
            .allow_outside_tools(&authority, vec!["mcp__claude_ai_Chat__*".into()], 1)
            .is_err()
    );
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.outside_tools(), store.outside_tools());
    assert_eq!(reopened.outside_tools().allowed, [FIND, SEND]);
    std::fs::remove_file(path).unwrap();
}
