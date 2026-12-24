//! What of a registry's host the relay asks for: what the tracked branch
//! names, and what the registry itself names from there on the same host.
//! Indexes hold absolute addresses, often of other folders than their own.

use std::collections::{BTreeMap, BTreeSet};

use reqwest::Url;
use serde_json::Value;

use super::{RegistryHost, RegistryKind};

const LEARNED_MAX: usize = 200_000;

/// One feed of a host.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Feed {
    pub(super) kind: RegistryKind,
    /// Decoded. Everything below it is the feed's.
    folder: String,
    /// The file that lists the rest, when the feed is named by one.
    index: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct Reach {
    feeds: BTreeSet<Feed>,
    files: BTreeMap<String, RegistryKind>,
}

/// `path` as a registry reads it. `None` for one that leaves its folder or
/// cannot be read in one way only.
pub(super) fn decoded(path: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let [first, tail @ ..] = rest {
        rest = tail;
        if *first != b'%' {
            bytes.push(*first);
            continue;
        }
        let [high, low, tail @ ..] = rest else {
            return None;
        };
        let digit = |byte: u8| char::from(byte).to_digit(16);
        bytes.push((digit(*high)? * 16 + digit(*low)?) as u8);
        rest = tail;
    }
    let path = String::from_utf8(bytes).ok()?;
    // What still looks encoded could be read once more behind the registry.
    let again = path.to_ascii_lowercase();
    (path.starts_with('/')
        && !path.chars().any(|c| c.is_control() || c == '\\')
        && !["%2e", "%2f", "%5c", "%25"]
            .iter()
            .any(|code| again.contains(code))
        && !path.split('/').any(|part| {
            // Some servers cut parameters off a folder's name.
            matches!(part.split(';').next(), Some("." | ".."))
        }))
    .then_some(path)
}

fn folder_of(path: &str) -> String {
    let end = path.rfind('/').map_or(0, |at| at + 1);
    path[..end].to_owned()
}

impl Reach {
    /// Adds a feed the tracked branch names by this path.
    pub(super) fn names(&mut self, kind: RegistryKind, path: &str) {
        let Some(path) = decoded(path) else { return };
        let is_index = path.rsplit('/').next().is_some_and(|name| {
            name.ends_with(".json") || name.ends_with(".xml") || name.ends_with(".php")
        });
        self.feeds.insert(if is_index {
            Feed {
                kind,
                folder: folder_of(&path),
                index: Some(path),
            }
        } else {
            Feed {
                kind,
                folder: format!("{}/", path.trim_end_matches('/')),
                index: None,
            }
        });
    }

    /// Adds one file, as a lockfile names it.
    pub(super) fn names_file(&mut self, kind: RegistryKind, path: &str) {
        if let Some(path) = decoded(path)
            && self.files.len() < LEARNED_MAX
        {
            self.files.insert(path, kind);
        }
    }

    /// The feed this decoded path belongs to.
    pub(super) fn kind_of(&self, path: &str) -> Option<RegistryKind> {
        let feed = self
            .feeds
            .iter()
            .filter(|feed| {
                path.starts_with(&feed.folder) || path == feed.folder.trim_end_matches('/')
            })
            // The closest one, when one lies in another.
            .max_by_key(|feed| feed.folder.len());
        match feed {
            Some(feed) => Some(feed.kind),
            None => self.files.get(path).copied(),
        }
    }

    fn learn_folder(&mut self, kind: RegistryKind, host: &RegistryHost, base: &Url, said: &str) {
        // A template ends where its first variable is.
        let fixed = said.split(['{', '%']).next().unwrap_or_default();
        let Some(path) = on_host(host, base, fixed) else {
            return;
        };
        let folder = if fixed.len() == said.len() && !path.ends_with('/') {
            format!("{path}/")
        } else {
            folder_of(&path)
        };
        // Nothing that is learned opens the whole host.
        if folder != "/" && self.feeds.len() < 1_000 {
            self.feeds.insert(Feed {
                kind,
                folder,
                index: None,
            });
        }
    }

    /// Reads an answer to `path` for what else the registry names.
    pub(super) fn learn(&mut self, host: &RegistryHost, path: &str, is_html: bool, body: &[u8]) {
        let Some(kind) = self.kind_of(path) else {
            return;
        };
        let Ok(base) = Url::parse(&format!("https://{host}{path}")) else {
            return;
        };
        if is_html {
            let text = String::from_utf8_lossy(body);
            for (_, after) in text
                .match_indices("href=")
                .map(|(at, _)| text.split_at(at + 5))
            {
                let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
                let Some(said) = quote.and_then(|quote| after[1..].split(quote).next()) else {
                    continue;
                };
                if let Some(path) = on_host(host, &base, &said.replace("&amp;", "&")) {
                    self.names_file(kind, &path);
                }
            }
            return;
        }
        let Ok(said) = serde_json::from_slice::<Value>(body) else {
            return;
        };
        let is_index = self
            .feeds
            .iter()
            .any(|feed| feed.index.as_deref() == Some(path));
        if kind == RegistryKind::Nuget && is_index {
            for resource in said["resources"].as_array().into_iter().flatten() {
                if let Some(address) = resource["@id"].as_str() {
                    self.learn_folder(kind, host, &base, address);
                }
            }
            return;
        }
        if kind == RegistryKind::Cargo && path.ends_with("/config.json") {
            if let Some(address) = said["dl"].as_str() {
                self.learn_folder(kind, host, &base, address);
            }
            return;
        }
        if kind == RegistryKind::Composer
            && let Some(address) = said["metadata-url"].as_str()
        {
            self.learn_folder(kind, host, &base, address);
        }
        let mut open = vec![&said];
        while let Some(value) = open.pop() {
            match value {
                Value::Array(values) => open.extend(values),
                Value::Object(fields) => {
                    for (name, value) in fields {
                        match value.as_str() {
                            Some(address)
                                if matches!(
                                    name.as_str(),
                                    "tarball" | "url" | "packageContent"
                                ) =>
                            {
                                if let Some(path) = on_host(host, &base, address) {
                                    self.names_file(kind, &path);
                                }
                            }
                            _ => open.push(value),
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// The path of `said`, when that is on the same host.
fn on_host(host: &RegistryHost, base: &Url, said: &str) -> Option<String> {
    let url = base.join(said).ok()?;
    host.is_origin_of(&url)
        .then(|| decoded(url.path()))
        .flatten()
}
