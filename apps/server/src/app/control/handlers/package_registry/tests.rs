use std::path::{Path, PathBuf};

use serde_json::json;

use crate::app::slack::tests::whole::House;

const PASSWORD: &str = "acme-only-password-917";

/// Every file below `directory` that holds the password.
fn holding(directory: &Path) -> Vec<PathBuf> {
    let mut found = vec![];
    let mut folders = vec![directory.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file()
                && String::from_utf8_lossy(&std::fs::read(entry.path()).unwrap_or_default())
                    .contains(PASSWORD)
            {
                found.push(entry.path());
            }
        }
    }
    found
}

/// A whole daemon: what goes over its line, into its state, and to its log.
#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_keeps_a_password_and_tells_nobody() {
    let Some(mut house) = House::empty().await else {
        return;
    };
    house.start().await;
    let nothing = json!({ "registries": [], "needed": [] });
    assert_eq!(house.call("packageRegistry.list", json!({})).await, nothing);
    let given = json!({ "host": "npm.acme.example", "userName": "dana", "password": PASSWORD });
    let answer = house.call("packageRegistry.give", given.clone()).await;
    assert_eq!(answer["accepted"], true, "{answer}");
    assert_eq!(answer["status"]["registries"][0]["state"], "unchecked");
    assert_eq!(answer["status"]["registries"][0]["projectIds"], json!([]));
    let refused = house.call("packageRegistry.give", given).await;
    assert_eq!(refused["refusal"], "alreadyGiven");
    // An error repeats nothing either.
    let wrong = json!({ "host": 7, "password": PASSWORD });
    let error = house.answer("packageRegistry.give", wrong).await;
    assert!(error.get("error").is_some());
    let projects = house.call("project.list", json!({})).await;
    for text in [&answer, &refused, &error, &projects] {
        let text = text.to_string();
        assert!(!text.contains(PASSWORD) && !text.contains("dana"), "{text}");
    }

    house.kill();
    house.start().await;
    let listed = house.call("packageRegistry.list", json!({})).await;
    assert_eq!(listed["registries"][0]["host"], "npm.acme.example");
    let file = house
        .directory
        .join("state/package-registries/passwords.json");
    assert_eq!(holding(&house.directory), std::slice::from_ref(&file));

    let host = json!({ "host": "npm.acme.example" });
    let removed = house.call("packageRegistry.remove", host).await;
    assert_eq!(removed["status"], nothing);
    assert!(!file.exists() && holding(&house.directory).is_empty());
}
