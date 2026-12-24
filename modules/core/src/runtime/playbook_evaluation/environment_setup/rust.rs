//! Rust, through the project's own installer.

use termloop_domain::EnvironmentTool;

use super::files::{Files, join, quoted_value};
use super::recipe::{DOCKER_HUB, MissingReason, Note, RUN_CACHE, Recipe, inside};
use super::versions::Version;

/// Only its installer is used; it is always this one.
const IMAGE: &str = "rust:1.90-slim-bookworm";
const DEFAULT: [u32; 3] = [1, 90, 0];
/// A minimum older than this says little about what a Project is built with.
const OLDEST_MINIMUM: [u32; 2] = [1, 80];
const COMPONENTS: [&str; 5] = [
    "clippy",
    "rustfmt",
    "rust-src",
    "llvm-tools",
    "rust-analyzer",
];
const TARGETS: [&str; 3] = ["wasm32-unknown-unknown", "wasm32-wasip1", "wasm32-wasip2"];

pub(super) fn add(files: &Files, recipe: &mut Recipe) {
    let (folders, left_out) = files.folders(&["Cargo.toml"]);
    let Some(first) = folders.first() else {
        return;
    };
    if left_out {
        recipe.notes.insert(Note::FolderSkipped);
    }
    let toolchain = files.nearest(first, &["rust-toolchain.toml", "rust-toolchain"]);
    let (version, found_in) = match &toolchain {
        Some((path, text)) => {
            // The older form of the file is the name alone.
            let channel = quoted_value(text, "channel").unwrap_or(text.trim());
            match Version::parse(channel).filter(is_release) {
                Some(version) => (version, Some(path.clone())),
                None if channel == "stable" => (Version::of(&DEFAULT), None),
                None => {
                    recipe.lacks(
                        MissingReason::VersionUnsupported,
                        "Rust",
                        Some(channel),
                        path,
                    );
                    return;
                }
            }
        }
        None => folders
            .iter()
            .find_map(|folder| {
                let text = files.read(folder, "Cargo.toml")?;
                let version = Version::parse(quoted_value(text, "rust-version")?)
                    .filter(is_release)
                    .filter(|version| *version >= Version::of(&OLDEST_MINIMUM))?;
                Some((version, Some(join(folder, "Cargo.toml"))))
            })
            .unwrap_or_else(|| (Version::of(&DEFAULT), None)),
    };
    let toolchain = toolchain.map(|(_, text)| text).unwrap_or_default();
    let mut components = named(toolchain, "components", &COMPONENTS);
    for usual in &COMPONENTS[..2] {
        if !components.contains(usual) {
            components.push(usual);
        }
    }
    let targets = named(toolchain, "targets", &TARGETS);

    recipe.copy(IMAGE.into(), "/usr/local/rustup", DOCKER_HUB, 270);
    recipe.also_copies(IMAGE.into(), "/usr/local/cargo");
    let (components, targets) = (components.join(","), targets.join(","));
    let name = version.to_string();
    let mut command = vec![
        "env",
        "RUSTUP_HOME=/usr/local/rustup",
        "CARGO_HOME=/usr/local/cargo",
        "/usr/local/cargo/bin/rustup",
        "toolchain",
        "install",
        &name,
        "--no-self-update",
        "--profile",
        "minimal",
        "--component",
        &components,
    ];
    if !targets.is_empty() {
        command.extend(["--target", &targets]);
    }
    // It checks each part against the checksum in the release's manifest.
    recipe.install(
        format!("Rust {version}"),
        "static.rust-lang.org",
        250,
        &command,
    );
    recipe.sets("RUSTUP_HOME", "/usr/local/rustup");
    // Over what the repository says, so that nothing is ever fetched in a run
    // for a part that was left out here.
    recipe.sets("RUSTUP_TOOLCHAIN", name);
    recipe.sets("CARGO_HOME", format!("{RUN_CACHE}/cargo"));
    recipe.sets("CARGO_NET_OFFLINE", "true");
    recipe.finds_programs_in("/usr/local/cargo/bin");
    recipe.answers("cargo --version", format!("cargo {version}"));
    recipe.tool(EnvironmentTool::Rust, version, found_in);
    recipe.memory_mb.push(8_192);
    recipe.compiles = true;

    for folder in &folders {
        let is_locked = files.has(folder, "Cargo.lock");
        let lock = files.read(folder, "Cargo.lock").unwrap_or_default();
        if !is_locked {
            recipe.notes.insert(Note::NoLockfile);
        }
        let locked = if is_locked { " --locked" } else { "" };
        let mut hosts = vec!["index.crates.io", "static.crates.io"];
        let names_git = files
            .read(folder, "Cargo.toml")
            .is_some_and(|manifest| manifest.contains("https://github.com/"));
        if lock.contains("\"git+https://github.com/") || !is_locked && names_git {
            hosts.push("github.com");
        }
        recipe.fetches(
            "cargo",
            &hosts,
            inside(
                folder,
                &format!("CARGO_HOME=/cache/cargo CARGO_NET_OFFLINE=false cargo fetch{locked}"),
            ),
        );
        recipe.builds_with(inside(folder, &format!("cargo build{locked} --workspace")));
    }
}

fn is_release(version: &Version) -> bool {
    version.len() >= 2 && version.part(0) == 1 && (56..1_000).contains(&version.part(1))
}

/// Those of `known` that the list `key` names, whatever else it names.
fn named(text: &str, key: &str, known: &[&'static str]) -> Vec<&'static str> {
    let list = text
        .split_once(key)
        .and_then(|(_, after)| after.split_once('['))
        .and_then(|(_, after)| after.split_once(']'))
        .map_or("", |(list, _)| list);
    known
        .iter()
        .copied()
        .filter(|name| list.split(['"', '\'']).any(|word| word == *name))
        .collect()
}
