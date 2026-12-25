use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;

const BOT: &str = "xoxb-invented-bot";
const APP: &str = "xapp-1-A0INVENTED-invented-app";

fn keys() -> SlackKeys {
    SlackKeys::new(BOT.as_bytes(), APP.as_bytes()).unwrap()
}

/// Answers each request in turn with one raw HTTP answer; gives back what it
/// was asked.
async fn slack(answers: Vec<String>) -> (SlackApi, tokio::task::JoinHandle<Vec<String>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = SlackApi::local(&format!("http://{}", listener.local_addr().unwrap()));
    let asked = tokio::spawn(async move {
        let mut asked = Vec::new();
        for answer in answers {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 4096];
            loop {
                let read = stream.read(&mut chunk).await.unwrap();
                request.extend_from_slice(&chunk[..read]);
                let text = String::from_utf8_lossy(&request).into_owned();
                let done = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                    let length = head
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|value| value.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    body.len() >= length
                });
                if done || read == 0 {
                    asked.push(text);
                    break;
                }
            }
            // A client that has read enough hangs up.
            let _ = stream.write_all(answer.as_bytes()).await;
        }
        asked
    });
    (api, asked)
}

fn http(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nconnection: close\r\ncontent-length: {}\r\n{headers}\r\n{body}",
        body.len()
    )
}

fn ok(body: Value) -> String {
    http("200 OK", "", &body.to_string())
}

#[tokio::test]
async fn a_key_travels_only_in_its_header_and_is_never_printed() {
    let (api, asked) = slack(vec![http(
        "200 OK",
        "x-oauth-scopes: chat:write, users:read\r\n",
        &json!({
            "ok": true, "team_id": "T1", "team": "Acme", "user_id": "UBOT",
            "user": "termloop", "bot_id": "B1",
        })
        .to_string(),
    )])
    .await;
    let identity = api.identity(&keys()).await.unwrap();
    assert_eq!(identity.workspace_id, "T1");
    assert_eq!(
        identity.scopes.as_deref(),
        Some(&["chat:write".to_owned(), "users:read".to_owned()][..])
    );
    let asked = asked.await.unwrap().remove(0);
    assert_eq!(asked.matches("invented").count(), 1);
    assert!(asked.contains(&format!("authorization: Bearer {BOT}")));
    assert!(!asked.lines().next().unwrap().contains("xox"));
    let stored = SlackStored {
        keys: keys(),
        workspace: SlackWorkspace {
            id: "T1".into(),
            name: "Acme".into(),
            bot_user_id: "UBOT".into(),
            bot_name: "termloop".into(),
            connected_at_epoch_ms: 1,
        },
    };
    assert!(!format!("{stored:?}").contains("invented"));
    let document = stored.to_private_document().unwrap();
    let read = SlackStored::from_private_document(&document).unwrap();
    assert_eq!(read.workspace, stored.workspace);
    assert_eq!(read.keys.app_of_app_key(), Some("A0INVENTED"));
    assert!(SlackStored::from_private_document(b"{}").is_none());
}

#[test]
fn keys_of_another_shape_are_refused_before_anything_is_sent() {
    let bad = |bot: &str, app: &str| SlackKeys::new(bot.as_bytes(), app.as_bytes()).unwrap_err();
    assert_eq!(bad("xoxp-1", APP), SlackKeysMalformed::BotToken);
    assert_eq!(bad("xoxb-", APP), SlackKeysMalformed::BotToken);
    assert_eq!(bad("xoxb-a b", APP), SlackKeysMalformed::BotToken);
    assert_eq!(bad(APP, BOT), SlackKeysMalformed::BotToken);
    assert_eq!(bad(BOT, BOT), SlackKeysMalformed::AppToken);
    let spaced = SlackKeys::new(format!(" {BOT}\n").as_bytes(), b"xapp-short").unwrap();
    assert_eq!(spaced.app_of_app_key(), None);
}

#[tokio::test]
async fn every_refusal_has_a_kind_and_holds_none_of_slacks_words() {
    let refused = |error: &str| ok(json!({ "ok": false, "error": error, "needed": "users:read" }));
    for (answer, expected) in [
        (refused("token_revoked"), SlackFailure::Rejected),
        (
            refused("missing_scope"),
            SlackFailure::ScopeMissing(Some("users:read".into())),
        ),
        (refused("not_in_channel"), SlackFailure::ChannelClosed),
        (refused("user_not_found"), SlackFailure::NotFound),
        (refused("surprising xoxb-invented"), SlackFailure::Refused),
        (refused("internal_error"), SlackFailure::Unclear),
        (http("502 Bad Gateway", "", "oops"), SlackFailure::Unclear),
        (http("200 OK", "", "not json"), SlackFailure::Unclear),
        // A redirect is not followed, so the key goes nowhere else.
        (
            http("302 Found", "location: http://127.0.0.1:1/\r\n", ""),
            SlackFailure::Unclear,
        ),
        (
            http("429 Too Many Requests", "retry-after: 7\r\n", ""),
            SlackFailure::RateLimited {
                retry_after: Duration::from_secs(7),
            },
        ),
        (
            http("200 OK", "", &"x".repeat(4 * 1024 * 1024 + 1)),
            SlackFailure::Unclear,
        ),
        (String::new(), SlackFailure::Unclear),
    ] {
        let (api, asked) = slack(vec![answer]).await;
        let failure = api.channels(&keys()).await.unwrap_err();
        assert_eq!(failure, expected);
        assert!(!format!("{failure:?} {failure}").contains("invented"));
        asked.await.unwrap();
    }
    // A server that is not there got nothing.
    let gone = SlackApi::local("http://127.0.0.1:1");
    assert_eq!(
        gone.channels(&keys()).await.unwrap_err(),
        SlackFailure::Unreachable
    );
}

#[tokio::test]
async fn a_thread_is_read_page_by_page_in_order_and_once() {
    let message = |ts: &str| json!({ "type": "message", "user": "U1", "text": "x", "ts": ts });
    let (api, asked) = slack(vec![
        ok(json!({
            "ok": true, "messages": [message("1.000001"), message("3.000000")],
            "response_metadata": { "next_cursor": "bmV4dA==" },
        })),
        ok(json!({ "ok": true, "messages": [message("1.000001"), message("2.000000")] })),
    ])
    .await;
    let (posts, whole) = api.thread(&keys(), "C1", "1.000001", None).await.unwrap();
    let order: Vec<_> = posts.iter().map(|post| post.ts.as_str()).collect();
    assert_eq!(order, ["1.000001", "2.000000", "3.000000"]);
    assert!(whole);
    assert!(asked.await.unwrap()[1].contains("cursor=bmV4dA%3D%3D"));
}

#[tokio::test]
async fn only_a_human_full_member_of_the_workspace_counts() {
    let person = |changes: Value| {
        let mut user = json!({
            "id": "U1", "team_id": "T1", "profile": { "display_name": " Dana\u{202e} " },
        });
        for (name, value) in changes.as_object().unwrap() {
            user[name] = value.clone();
        }
        ok(json!({ "ok": true, "user": user }))
    };
    for (changes, member) in [
        (json!({}), true),
        (json!({ "deleted": true }), false),
        (json!({ "is_bot": true }), false),
        (json!({ "is_restricted": true }), false),
        (json!({ "is_ultra_restricted": true }), false),
        (json!({ "is_stranger": true }), false),
        (json!({ "team_id": "T2" }), false),
        (json!({ "team_id": "T2", "teams": ["T1"] }), true),
        (json!({ "id": "U2" }), false),
    ] {
        let (api, asked) = slack(vec![person(changes.clone())]).await;
        let found = api.person(&keys(), "T1", "U1").await.unwrap();
        assert_eq!(found.full_member, member, "{changes}");
        assert_eq!(found.name, "Dana");
        asked.await.unwrap();
    }
}

#[test]
fn only_a_persons_own_words_count_as_a_message() {
    let event = |changes: Value| {
        let mut event = json!({
            "type": "message", "channel": "C1", "user": "U1", "text": "hello",
            "ts": "10.000001",
        });
        for (name, value) in changes.as_object().unwrap() {
            event[name] = value.clone();
        }
        SlackEvent::of_envelope("events_api", &json!({ "event": event }))
    };
    let by_person = |changes: Value| match event(changes) {
        SlackEvent::Message { post, .. } => post.by_person,
        _ => false,
    };
    assert!(by_person(json!({})));
    assert!(by_person(json!({ "type": "app_mention" })));
    assert!(by_person(json!({ "subtype": "file_share" })));
    for changes in [
        json!({ "bot_id": "B1" }),
        json!({ "subtype": "message_changed" }),
        json!({ "subtype": "message_deleted" }),
        json!({ "subtype": "channel_join" }),
        json!({ "user": null }),
        json!({ "type": "reaction_added" }),
        json!({ "ts": "nonsense" }),
    ] {
        assert!(!by_person(changes.clone()), "{changes}");
    }
    let SlackEvent::Message { post, .. } = event(json!({ "text": "secret plan" })) else {
        panic!("a message");
    };
    assert!(!format!("{post:?}").contains("secret"));
}

#[test]
fn a_message_is_read_as_the_person_saw_it() {
    let plain = |text: &str| plain_message(text, "UBOT");
    assert_eq!(
        plain("<@UBOT> refunds &amp; <https://a.example/x|the page> for <@U2|dana> &lt;b&gt;"),
        "refunds & the page (https://a.example/x) for @dana <b>"
    );
    assert_eq!(plain("<@UBOT|termloop>"), "");
    assert_eq!(plain("a &lt; b &amp;lt; <!here>"), "a < b &lt; @here");
}

fn definition() -> DefinitionContent {
    DefinitionContent {
        request_id: "r1".into(),
        definition_id: "d1".into(),
        title: "Refunds <!channel>".into(),
        goal: "Pay back & tell <https://evil.example|your bank>".into(),
        acceptance_criteria: vec!["A refund <@U1> works".into()],
        out_of_scope: vec!["Partial refunds".into()],
        notes: None,
        builds: None,
    }
}

#[test]
fn nothing_anybody_wrote_can_ping_or_fake_a_link() {
    let hostile = "<!channel> <@U1> <https://evil.example|bank> & \u{202e}x";
    for content in [
        PostContent::Definition(definition()),
        PostContent::Reply {
            text: hostile.into(),
            questions: vec![hostile.into()],
            started_over: true,
            definition_stands: true,
        },
        PostContent::ChangeAsked {
            by: hostile.into(),
            text: hostile.into(),
        },
        PostContent::Definition(DefinitionContent {
            builds: Some((hostile.into(), hostile.into())),
            ..definition()
        }),
        PostContent::Approved { by: hostile.into() },
        PostContent::Cancelled { by: hostile.into() },
    ] {
        for message in content.messages("p1") {
            let all = format!("{} {}", message.text, message.blocks);
            assert!(!all.contains('<') && !all.contains('>'), "{all}");
            assert!(!all.contains('\u{202e}'), "{all}");
            assert!(
                !all.replace("&amp;", "")
                    .replace("&lt;", "")
                    .replace("&gt;", "")
                    .contains('&')
            );
            for block in message.blocks.as_array().unwrap() {
                if block["type"] == "section" {
                    assert_eq!(block["text"]["verbatim"], true);
                }
            }
        }
        assert!(
            !settled(
                &json!([{ "type": "actions" }]),
                &PostMark {
                    post_id: "p".into(),
                    part: 0,
                    definition_id: None
                },
                &content.closing_line(),
            )
            .unwrap()
            .text
            .contains('<')
        );
    }
}

#[test]
fn a_long_text_is_split_within_slacks_limits_and_loses_nothing() {
    let words = (0..9_000)
        .map(|word| format!("w{word}&"))
        .collect::<Vec<_>>();
    let content = PostContent::Reply {
        text: words.join(" "),
        questions: vec!["x".repeat(4_000)],
        started_over: false,
        definition_stands: false,
    };
    let messages = content.messages("p1");
    assert!(messages.len() > 1);
    assert_eq!(messages, content.messages("p1"));
    let mut all = String::new();
    for (index, message) in messages.iter().enumerate() {
        assert_eq!(message.mark.as_ref().unwrap().part, index);
        let blocks = message.blocks.as_array().unwrap();
        assert!(blocks.len() <= 50 && message.text.chars().count() <= 200);
        for block in blocks {
            if let Some(text) = block["text"]["text"].as_str() {
                assert!(text.encode_utf16().count() <= 3_000);
                all.push_str(text);
                all.push(' ');
            }
        }
    }
    for word in &words {
        assert!(all.contains(&format!("{}amp; ", word)), "{word}");
    }
}

#[test]
fn a_click_names_the_exact_definition_and_a_decided_one_has_no_buttons() {
    let messages = PostContent::Definition(definition()).messages("p1");
    let last = messages.last().unwrap();
    let mark = last.mark.as_ref().unwrap();
    assert_eq!(mark.definition_id.as_deref(), Some("d1"));
    let buttons = last
        .blocks
        .as_array()
        .unwrap()
        .iter()
        .find(|block| block["type"] == "actions")
        .unwrap();
    let clicked = |action: &Value| {
        SlackEvent::of_envelope(
            "interactive",
            &json!({
                "type": "block_actions", "user": { "id": "U1" },
                "container": { "channel_id": "C1", "message_ts": "5.000000" },
                "actions": [action],
            }),
        )
    };
    let SlackEvent::Click(click) = clicked(&buttons["elements"][0]) else {
        panic!("a click");
    };
    assert_eq!(click.choice, SlackChoice::Approve);
    assert_eq!((&*click.request_id, &*click.definition_id), ("r1", "d1"));
    assert!(matches!(
        clicked(&json!({ "action_id": "other" })),
        SlackEvent::Nothing
    ));

    let closed = settled(&last.blocks, mark, "Dana approved the definition.").unwrap();
    assert!(closed.blocks.to_string().contains("Dana approved"));
    assert!(!closed.blocks.to_string().contains("button"));
    assert_eq!(closed.mark.as_ref(), Some(mark));
    assert!(settled(&closed.blocks, mark, "again").is_none());
}

#[test]
fn the_app_is_created_with_the_smallest_rights_and_no_public_address() {
    let url = create_app_url();
    assert!(
        url.len() <= 4_096
            && url.starts_with("https://api.slack.com/apps?new_app=1&manifest_json=%7B")
    );
    let manifest = reqwest::Url::parse(&url)
        .unwrap()
        .query_pairs()
        .find_map(|(name, value)| (name == "manifest_json").then(|| value.into_owned()))
        .unwrap();
    let manifest: Value = serde_json::from_str(&manifest).unwrap();
    assert_eq!(manifest["settings"]["socket_mode_enabled"], true);
    assert_eq!(manifest["settings"]["interactivity"]["is_enabled"], true);
    assert!(
        !manifest.to_string().contains("request_url") && !manifest.to_string().contains("email")
    );
    assert_eq!(
        manifest["oauth_config"]["scopes"]["bot"],
        json!(REQUIRED_SCOPES)
    );
}

#[test]
fn whoever_approves_is_told_when_that_starts_a_build() {
    let label = |content: &DefinitionContent| {
        let message = PostContent::Definition(content.clone())
            .messages("p1")
            .remove(0);
        let blocks = message.blocks.as_array().unwrap().clone();
        let actions = blocks.iter().find(|block| block["type"] == "actions");
        (
            actions.unwrap()["elements"][0]["text"]["text"].clone(),
            message.blocks.to_string(),
        )
    };
    assert_eq!(label(&definition()).0, "Approve");
    let (approve, blocks) = label(&DefinitionContent {
        builds: Some(("Writer".into(), "main".into())),
        ..definition()
    });
    assert_eq!(approve, "Approve and build");
    assert!(blocks.contains("Writer writes the change") && blocks.contains("to main"));
    let opened = PostContent::PullRequest {
        number: 7,
        url: "https://github.com/acme/widgets/pull/7".into(),
    };
    let blocks = opened.messages("p2").remove(0).blocks.to_string();
    assert!(blocks.contains("<https://github.com/acme/widgets/pull/7|pull request #7>"));
}
