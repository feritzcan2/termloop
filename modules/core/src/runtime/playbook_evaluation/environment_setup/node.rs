//! Node.js with npm, pnpm, or Yarn.

use serde_json::Value;
use termloop_domain::EnvironmentTool;

use super::files::{Files, join};
use super::recipe::{DOCKER_HUB, MissingReason, Note, RUN_CACHE, Recipe, inside};
use super::versions::{Choice, Version, choose};

/// The one taken when a range allows it comes first.
const RELEASES: [u32; 9] = [22, 24, 20, 18, 26, 25, 23, 21, 19];
const NAMED_RELEASES: [(&str, &str); 4] = [
    ("lts/hydrogen", "18"),
    ("lts/iron", "20"),
    ("lts/jod", "22"),
    ("lts/krypton", "24"),
];
const NPM_REGISTRY: &str = "registry.npmjs.org";
const YARN_REGISTRY: &str = "registry.yarnpkg.com";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Manager {
    Npm,
    Pnpm,
    Yarn,
}

pub(super) fn add(files: &Files, recipe: &mut Recipe) {
    let (folders, left_out) = files.folders(&["package.json"]);
    if folders.is_empty() {
        return;
    }
    if left_out {
        recipe.notes.insert(Note::FolderSkipped);
    }
    let manifests = folders
        .iter()
        .map(|folder| {
            let manifest = files
                .read(folder, "package.json")
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .unwrap_or_default();
            (folder.as_str(), manifest)
        })
        .collect::<Vec<_>>();
    let Some((node, found_in)) = node_version(files, recipe, &manifests) else {
        return;
    };
    recipe.copy(
        format!("node:{node}-bookworm-slim"),
        "/usr/local",
        DOCKER_HUB,
        80,
    );
    // It leads to a folder that is not copied.
    recipe.runs(&["rm", "-f", "/usr/local/bin/yarn", "/usr/local/bin/yarnpkg"]);
    recipe.answers("node --version", format!("v{node}"));
    recipe.tool(EnvironmentTool::Node, node, found_in);
    recipe.memory_mb.push(4_096);
    let mut installed = Vec::new();
    for (folder, manifest) in &manifests {
        add_folder(files, recipe, folder, manifest, &mut installed);
    }
}

fn node_version(
    files: &Files,
    recipe: &mut Recipe,
    manifests: &[(&str, Value)],
) -> Option<(Version, Option<String>)> {
    let known = RELEASES.map(|major| Version::of(&[major]));
    for (folder, manifest) in manifests {
        let said = files
            .nearest(folder, &[".nvmrc", ".node-version"])
            .map(|(path, text)| (path, text.trim().to_owned()))
            .or_else(|| {
                let range = manifest["engines"]["node"].as_str()?;
                Some((join(folder, "package.json"), range.to_owned()))
            });
        let Some((path, text)) = said else {
            continue;
        };
        if matches!(text.as_str(), "lts/*" | "node" | "stable") {
            continue;
        }
        let range = NAMED_RELEASES
            .iter()
            .find(|(name, _)| text.eq_ignore_ascii_case(name))
            .map_or(text.as_str(), |(_, release)| release);
        return match choose(range, &known) {
            Choice::Version(version) => {
                // Images are named by release line or by exact version.
                let exact = version.len() == 3;
                Some((version.cut(if exact { 3 } else { 1 }), Some(path)))
            }
            Choice::Unsupported => {
                recipe.lacks(
                    MissingReason::VersionUnsupported,
                    "Node.js",
                    Some(range),
                    &path,
                );
                None
            }
            Choice::Unreadable => {
                recipe.lacks(
                    MissingReason::VersionUnreadable,
                    "Node.js",
                    Some(range),
                    &path,
                );
                None
            }
        };
    }
    Some((known[0].clone(), None))
}

fn add_folder(
    files: &Files,
    recipe: &mut Recipe,
    folder: &str,
    manifest: &Value,
    installed: &mut Vec<Manager>,
) {
    let manifest_path = join(folder, "package.json");
    let has = |name: &str| files.has(folder, name);
    let stated = manifest["packageManager"]
        .as_str()
        .and_then(|text| text.split_once('@'));
    if has("bun.lock") || has("bun.lockb") || stated.is_some_and(|(name, _)| name == "bun") {
        recipe.lacks(MissingReason::ToolUnsupported, "Bun", None, &manifest_path);
        return;
    }
    let stated = stated.and_then(|(name, version)| {
        let manager = match name {
            "npm" => Manager::Npm,
            "pnpm" => Manager::Pnpm,
            "yarn" => Manager::Yarn,
            _ => return None,
        };
        Some((manager, version.split('+').next().unwrap_or_default()))
    });
    let locked = if has("pnpm-lock.yaml") {
        Some((Manager::Pnpm, "pnpm-lock.yaml"))
    } else if has("yarn.lock") {
        Some((Manager::Yarn, "yarn.lock"))
    } else if has("package-lock.json") {
        Some((Manager::Npm, "package-lock.json"))
    } else if has("npm-shrinkwrap.json") {
        Some((Manager::Npm, "npm-shrinkwrap.json"))
    } else {
        None
    };
    let Some((manager, lockfile)) = locked else {
        recipe.notes.insert(Note::NoLockfile);
        if let Some((manager, version)) = stated {
            install(
                recipe,
                manager,
                Some(version),
                None,
                &manifest_path,
                installed,
            );
        }
        return;
    };
    let lock = files.read(folder, lockfile).unwrap_or_default();
    let lock_path = join(folder, lockfile);
    let version = stated
        .filter(|(stated, _)| *stated == manager)
        .map(|(_, version)| version);
    let found_in = if version.is_some() {
        &manifest_path
    } else {
        &lock_path
    };
    let Some(major) = install(recipe, manager, version, Some(lock), found_in, installed) else {
        return;
    };
    let mut hosts = vec![NPM_REGISTRY];
    if manager == Manager::Yarn {
        hosts.push(YARN_REGISTRY);
    }
    if lock.contains("https://codeload.github.com/") {
        hosts.push("codeload.github.com");
    }
    let (tool, fetch, lay_out, run) = match manager {
        Manager::Npm => (
            "npm",
            "npm ci --ignore-scripts --no-audit --no-fund --cache /cache/npm".to_owned(),
            "npm ci --ignore-scripts --no-audit --no-fund --offline".to_owned(),
            "npm run build",
        ),
        Manager::Pnpm => (
            "pnpm",
            "pnpm install --frozen-lockfile --ignore-scripts --store-dir /cache/pnpm".to_owned(),
            format!(
                "pnpm install --frozen-lockfile --ignore-scripts --offline --store-dir {RUN_CACHE}/pnpm"
            ),
            "pnpm run build",
        ),
        Manager::Yarn if major == 1 => (
            "yarn",
            "yarn install --frozen-lockfile --ignore-scripts --non-interactive --cache-folder /cache/yarn"
                .to_owned(),
            "yarn install --frozen-lockfile --ignore-scripts --non-interactive --offline"
                .to_owned(),
            "yarn run build",
        ),
        // It knows its proxy by names of its own.
        Manager::Yarn => (
            "yarn",
            r#"YARN_HTTP_PROXY="$HTTP_PROXY" YARN_HTTPS_PROXY="$HTTPS_PROXY" YARN_ENABLE_NETWORK=1 YARN_GLOBAL_FOLDER=/cache/yarn yarn install --immutable"#
                .to_owned(),
            "yarn install --immutable".to_owned(),
            "yarn run build",
        ),
    };
    recipe.fetches(tool, &hosts, inside(folder, &fetch));
    recipe.lays_out(inside(folder, &lay_out));
    if manager == Manager::Npm {
        recipe.sets("npm_config_cache", format!("{RUN_CACHE}/npm"));
    }
    if manifest["scripts"]["build"].is_string() {
        recipe.builds_with(inside(folder, run));
    }
}

/// Its major version, once it is part of the image. One of each is enough:
/// the first folder says which.
fn install(
    recipe: &mut Recipe,
    manager: Manager,
    stated: Option<&str>,
    lock: Option<&str>,
    found_in: &str,
    installed: &mut Vec<Manager>,
) -> Option<u32> {
    let (tool, name, default) = match manager {
        // It comes with Node.js.
        Manager::Npm => return Some(0),
        Manager::Pnpm => (EnvironmentTool::Pnpm, "pnpm", lock.map(pnpm_of_lock)),
        Manager::Yarn => (EnvironmentTool::Yarn, "yarn", lock.map(yarn_of_lock)),
    };
    let version = match (stated, default.flatten()) {
        (Some(stated), _) => match Version::parse(stated).filter(|version| version.len() == 3) {
            Some(version) => version,
            None => {
                recipe.lacks(
                    MissingReason::VersionUnreadable,
                    name,
                    Some(stated),
                    found_in,
                );
                return None;
            }
        },
        (None, Some(version)) => version,
        (None, None) => {
            recipe.lacks(MissingReason::VersionUnreadable, name, None, found_in);
            return None;
        }
    };
    let major = version.part(0);
    if installed.contains(&manager) {
        return Some(major);
    }
    installed.push(manager);
    let package = match manager {
        Manager::Yarn if major > 1 => format!("@yarnpkg/cli-dist@{version}"),
        _ => format!("{name}@{version}"),
    };
    // It checks the package against the registry's own checksum.
    recipe.install(
        format!("{name} {version}"),
        NPM_REGISTRY,
        5,
        &[
            "npm",
            "install",
            "--global",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            "--cache=/dev/shm/npm",
            "--registry=https://registry.npmjs.org/",
            &package,
        ],
    );
    match manager {
        Manager::Npm => {}
        Manager::Pnpm => {
            recipe.answers("pnpm --version", version.to_string());
            recipe.sets("npm_config_store_dir", format!("{RUN_CACHE}/pnpm"));
            // It would download the release another folder names.
            recipe.sets("npm_config_manage_package_manager_versions", "false");
        }
        Manager::Yarn => {
            recipe.answers("yarn --version", version.to_string());
            if major == 1 {
                recipe.sets("YARN_CACHE_FOLDER", format!("{RUN_CACHE}/yarn"));
            } else {
                recipe.sets("YARN_GLOBAL_FOLDER", format!("{RUN_CACHE}/yarn"));
                recipe.sets("YARN_ENABLE_GLOBAL_CACHE", "1");
                recipe.sets("YARN_ENABLE_NETWORK", "0");
                recipe.sets("YARN_ENABLE_SCRIPTS", "0");
                recipe.sets("YARN_ENABLE_TELEMETRY", "0");
            }
        }
    }
    // Of a lockfile only its format is known, not which release wrote it.
    recipe.tool(tool, version, stated.map(|_| found_in.to_owned()));
    Some(major)
}

/// The last release that writes this format.
fn pnpm_of_lock(lock: &str) -> Option<Version> {
    let format = lock
        .lines()
        .take(5)
        .find_map(|line| line.strip_prefix("lockfileVersion:"))?
        .trim()
        .trim_matches(['\'', '"']);
    Some(match format {
        "9.0" => Version::of(&[10, 14, 0]),
        "6.0" | "6.1" => Version::of(&[8, 15, 9]),
        "5.4" => Version::of(&[7, 33, 7]),
        _ => return None,
    })
}

/// Later formats belong to releases that a repository names itself.
fn yarn_of_lock(lock: &str) -> Option<Version> {
    lock.lines()
        .take(5)
        .any(|line| line.trim() == "# yarn lockfile v1")
        .then(|| Version::of(&[1, 22, 22]))
}
