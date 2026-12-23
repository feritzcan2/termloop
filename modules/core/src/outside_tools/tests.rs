use super::*;

const INIT: &str = r#"{"type":"system","subtype":"init","session_id":"s","tools":["ToolSearch","mcp__claude_ai_Chat__send_message","mcp__claude_ai_Chat__find_user","mcp__claude_ai_Chat__a__b","mcp__claude_ai_Chat_Archive__read","mcp__claude_ai_Notes__authenticate","mcp__tracker__issue_read","mcp__termloop_next__ask_to"],"mcp_servers":[{"name":"claude.ai Chat","status":"connected"},{"name":"claude.ai Chat (Archive)","status":"connected"},{"name":"claude.ai Notes","status":"needs-auth"},{"name":"tracker","status":"connected"},{"name":"odd","status":"new-word"},{"name":"termloop_next","status":"connected"}],"skills":[]}"#;

#[test]
fn the_first_line_becomes_services_with_their_own_tools() {
    let reading = OutsideToolReading::of_first_line(INIT.as_bytes()).unwrap();
    assert_eq!(
        reading.services(),
        json!([
            {
                "name": "claude.ai Chat",
                "status": "connected",
                "tools": [
                    "mcp__claude_ai_Chat__find_user",
                    "mcp__claude_ai_Chat__send_message",
                ],
                "unusableToolCount": 1,
            },
            {
                "name": "claude.ai Chat (Archive)",
                "status": "connected",
                "tools": ["mcp__claude_ai_Chat_Archive__read"],
            },
            {"name": "claude.ai Notes", "status": "needsSignIn", "tools": []},
            {"name": "tracker", "status": "connected", "tools": ["mcp__tracker__issue_read"]},
            {"name": "odd", "status": "unknown", "tools": []},
        ])
    );
    for other in [
        "",
        "not json",
        r#"{"type":"assistant","message":{}}"#,
        r#"{"type":"system","subtype":"hook_started","tools":[],"mcp_servers":[]}"#,
    ] {
        assert_eq!(OutsideToolReading::of_first_line(other.as_bytes()), None);
    }
}

fn reading_of(script: &str, timeout: Duration) -> (std::path::PathBuf, PrivateCommandRequest) {
    let directory = std::env::temp_dir().join(format!(
        "termloop-outside-tools-{}",
        termloop_platform::generate_opaque_id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let request = PrivateCommandRequest {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: directory.clone(),
        environment: termloop_platform::LaunchEnvironment::os_baseline(),
        timeout,
        output_limit: READING_OUTPUT_MAX_BYTES,
        record_path: directory.join("reading.process"),
    };
    (directory, request)
}

#[test]
fn the_agent_is_stopped_at_its_first_line_before_it_answers() {
    if !std::path::Path::new("/bin/sh").is_file() {
        return;
    }
    // It closes its input first: a real one waits for that.
    let (directory, request) = reading_of(
        &format!("cat >/dev/null; echo '{INIT}'; sleep 2; touch answered"),
        Duration::from_secs(20),
    );
    assert_eq!(read_first_line(request).unwrap().services.len(), 5);
    std::thread::sleep(Duration::from_millis(2_500));
    assert!(!directory.join("answered").exists());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn an_agent_that_says_nothing_or_something_else_is_a_typed_failure() {
    if !std::path::Path::new("/bin/sh").is_file() {
        return;
    }
    let (directory, request) = reading_of("sleep 30", Duration::from_millis(300));
    assert_eq!(
        read_first_line(request),
        Err(OutsideToolReadingFailure::TimedOut)
    );
    std::fs::remove_dir_all(directory).unwrap();
    // One that is gone at once may already fail as it starts.
    let (directory, request) = reading_of("echo 'Not logged in'; sleep 1", Duration::from_secs(20));
    assert_eq!(
        read_first_line(request),
        Err(OutsideToolReadingFailure::Unreadable)
    );
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_connection_that_only_reads_never_gets_what_an_agent_is_told() {
    let action = json!({
        "kind": "agent", "name": "Tell Dana", "instructions": "secret plan",
        "tools": ["mcp__claude_ai_Chat__send_message"],
    });
    let playbook = json!({"playbook": {
        "milestones": [{"instructions": "kept", "onYesActions": [action, {"kind": "comment", "text": "Hi"}]}],
        "savedPipelines": [{"milestones": [{"onNoActions": [action]}]}],
    }});
    let shown = without_outside_instructions("playbook.get", playbook.clone());
    assert!(!shown.to_string().contains("secret plan"));
    assert_eq!(shown["playbook"]["milestones"][0]["instructions"], "kept");
    assert_eq!(
        shown["playbook"]["milestones"][0]["onYesActions"][0]["name"],
        "Tell Dana"
    );
    let jobs = json!({"jobs": [
        {"kind": "act", "instructions": "secret plan", "tools": ["mcp__a__b"]},
        {"kind": "do", "instructions": "Write tests."},
    ]});
    let shown = without_outside_instructions("playbookJob.list", jobs);
    assert!(shown["jobs"][0].get("instructions").is_none());
    assert_eq!(shown["jobs"][1]["instructions"], "Write tests.");
    let assistant = json!({"assistant": {"proposal": {
        "attention": [{"kind": "outsideAction", "instructions": "secret plan", "tools": ["mcp__a__b"]}],
        "content": {"workflow": {"steps": [{"onYesActions": [action]}]}},
    }}});
    let shown = without_outside_instructions("workflowAssistant.get", assistant);
    assert!(!shown.to_string().contains("secret plan"));
}
