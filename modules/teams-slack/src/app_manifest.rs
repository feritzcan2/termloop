//! Slack's "create an app" page with everything TermLoop needs filled in.

use serde_json::json;

use super::percent::encode_path_segment;

/// What the bot needs, and nothing else: mentions; the channels, their members
/// and messages; to join a public one an admin links; to answer; and who is a
/// full member.
pub const REQUIRED_SCOPES: [&str; 8] = [
    "app_mentions:read",
    "channels:history",
    "channels:join",
    "channels:read",
    "chat:write",
    "groups:history",
    "groups:read",
    "users:read",
];

pub fn create_app_url() -> String {
    let manifest = json!({
        "display_information": {
            "name": "TermLoop",
            "description": "Turns ideas from a channel into clear definitions of work.",
        },
        "features": {
            "bot_user": { "display_name": "TermLoop", "always_online": true },
        },
        "oauth_config": { "scopes": { "bot": REQUIRED_SCOPES } },
        "settings": {
            "event_subscriptions": {
                "bot_events": ["app_mention", "message.channels", "message.groups"],
            },
            "interactivity": { "is_enabled": true },
            "org_deploy_enabled": false,
            "socket_mode_enabled": true,
            "token_rotation_enabled": false,
        },
    });
    format!(
        "https://api.slack.com/apps?new_app=1&manifest_json={}",
        encode_path_segment(&manifest.to_string())
    )
}
