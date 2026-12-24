use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use termloop_contract::current::{ErrorCode, METHODS};

use super::super::slack::tests::whole::House;
use super::methods::{SHARED_METHODS, TEAMS_METHODS};
use super::*;

#[test]
fn every_method_is_either_shared_or_only_of_teams() {
    let listed = SHARED_METHODS
        .iter()
        .chain(TEAMS_METHODS)
        .collect::<Vec<_>>();
    let known = METHODS.iter().collect::<HashSet<_>>();
    for method in METHODS {
        assert_eq!(
            listed.iter().filter(|listed| **listed == method).count(),
            1,
            "{method}: put it in exactly one list of product/methods.rs"
        );
    }
    for method in listed {
        assert!(known.contains(method), "{method} is no method any more");
    }
    assert_eq!(answered_methods(DaemonProduct::Desktop), SHARED_METHODS);
    assert_eq!(answered_methods(DaemonProduct::Teams), METHODS);
}

/// Every file of `directory` with its content.
fn files(directory: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut files = entries
        .map(|entry| entry.unwrap().path())
        .map(|path| (path.clone(), std::fs::read(path).unwrap_or_default()))
        .collect::<Vec<_>>();
    files.sort();
    files
}

/// The stored state without what every start of any daemon settles.
fn stored(house: &House) -> Value {
    let state = std::fs::read(house.directory.join("state/state.v1.json")).unwrap();
    let mut state: Value = serde_json::from_slice(&state).unwrap();
    for settled in ["revision", "sessions", "agent_conversation_readiness"] {
        state.as_object_mut().unwrap().remove(settled);
    }
    state
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.local_addr().unwrap().port()
}

/// The dashboard's page as a browser asks for it.
fn front_page(port: u16) -> String {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        stream,
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

async fn assert_only_shared_methods_answer(house: &House) {
    let version = house.call("system.version", json!({})).await;
    assert_eq!(version["serverMode"], "desktop");
    let capabilities = house.call("system.capabilities", json!({})).await;
    assert_eq!(capabilities["methods"], json!(SHARED_METHODS));
    for method in TEAMS_METHODS {
        let answer = house.answer(method, json!({})).await;
        assert_eq!(
            answer["error"]["code"],
            json!(ErrorCode::MethodNotFound),
            "{method}: {answer}"
        );
        assert_eq!(
            answer["error"]["message"],
            "this daemon does not run TermLoop Teams; start it with TERMLOOP_PRODUCT=teams to turn Teams on"
        );
    }
    house.call("system.connectionIdentity", json!({})).await;
    house.call("project.list", json!({})).await;
    let access = house.call("access.status", json!({})).await;
    assert!(access.get("browser_access").is_none(), "{access}");
}

const KEPT: &str = "this state holds TermLoop Teams data";

/// A Teams server is stopped in the middle of its work, started without the
/// setting, and then as it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_desktop_daemon_keeps_a_teams_state_and_runs_none_of_it() {
    let Some(mut house) = House::open().await else {
        return;
    };
    let version = house.call("system.version", json!({})).await;
    assert_eq!(version["serverMode"], "teams");
    let web = house.directory.join("web");
    std::fs::create_dir_all(&web).unwrap();
    std::fs::write(web.join("index.html"), "the dashboard").unwrap();
    let web_root = json!({ "webRoot": web.canonicalize().unwrap() });
    house.call("access.browserSet", web_root).await;
    let port = free_port();
    house.call("access.enable", json!({ "port": port })).await;
    assert!(front_page(port).contains("the dashboard"));
    let first_run = house.directory.join("runs/0/args");
    house.someone_asks();
    house.state_is("working").await;
    for _ in 0..600 {
        if first_run.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(first_run.exists());
    house.kill();
    assert!(!house.last_log().contains(KEPT));

    let state = stored(&house);
    assert_eq!(state["requests"][0]["state"], "working");
    let health = files(&house.directory.join("state/server-health.v1"));
    assert!(!health.is_empty());
    let browser = std::fs::read(house.directory.join("state/access-browser.json")).unwrap();
    let connections = house.slack_connections();

    for product in [None, Some("desktop")] {
        house.product = product;
        house.start().await;
        assert_only_shared_methods_answer(&house).await;
        let page = front_page(port);
        assert!(page.starts_with("HTTP/1.1 404"), "{page}");
        assert!(page.contains("TERMLOOP_PRODUCT=teams"), "{page}");
        // The loops of a Teams server would all have looked by now.
        tokio::time::sleep(Duration::from_secs(2)).await;
        house.kill();
        assert_eq!(house.last_log().matches(KEPT).count(), 1);
        assert_eq!(stored(&house), state);
        assert_eq!(
            files(&house.directory.join("state/server-health.v1")),
            health
        );
        assert_eq!(
            std::fs::read(house.directory.join("state/access-browser.json")).unwrap(),
            browser
        );
        assert_eq!(house.slack_connections(), connections);
        assert!(!house.directory.join("runs/1").exists());
    }

    // Teams goes on where it was: the interrupted turn is taken again.
    house.product = Some("teams");
    house.start().await;
    house.connected().await;
    assert!(front_page(port).contains("the dashboard"));
    house.agent_asks_back(1).await;
    house.state_is("waitingForPerson").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_daemon_is_desktop_unless_told_and_refuses_an_unknown_product() {
    let Some(mut house) = House::empty().await else {
        return;
    };
    house.product = Some("team");
    let said = house.start_is_refused();
    assert!(
        said.contains("TERMLOOP_PRODUCT must be teams or desktop, not 'team'"),
        "{said}"
    );
    assert!(!house.directory.join("state").exists());

    house.product = None;
    house.start().await;
    assert_only_shared_methods_answer(&house).await;
    let port = free_port();
    house.call("access.enable", json!({ "port": port })).await;
    let page = front_page(port);
    assert!(
        page.starts_with("HTTP/1.1 404") && !page.contains("TERMLOOP"),
        "{page}"
    );
    house.kill();
    assert!(!house.last_log().contains(KEPT));
    assert!(!house.directory.join("state/server-health.v1").exists());
    assert_eq!(house.slack_connections(), 0);
}
