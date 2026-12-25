//! Go and .NET.

use std::collections::BTreeSet;

use serde_json::Value;
use termloop_domain::EnvironmentTool;

use super::files::{Files, is_dotnet_project, is_solution, join};
use super::recipe::{DOCKER_HUB, MICROSOFT, MissingReason, Note, RUN_CACHE, Recipe, inside};
use super::versions::Version;

/// Go builds older modules with newer releases, so an older one gets this.
const GO_DEFAULT: [u32; 2] = [1, 24];
const GO_OLDEST: u32 = 21;
const DOTNET_PROJECTS_MAX: usize = 3;
const DOTNET_PINNED: &str = "global.json";
const DOTNET_RUNTIMES: &str = "/usr/share/dotnet/shared/Microsoft.NETCore.App";
/// So many releases without a runtime are named.
const RUNTIMES_NAMED_MAX: usize = 4;

pub(super) fn add_go(files: &Files, recipe: &mut Recipe) {
    let (folders, left_out) = files.folders(&["go.mod"]);
    if folders.is_empty() {
        return;
    }
    if left_out {
        recipe.notes.insert(Note::FolderSkipped);
    }
    let mut newest: Option<(Version, String)> = None;
    for folder in &folders {
        let path = join(folder, "go.mod");
        let Some(said) = files
            .read(folder, "go.mod")
            .and_then(|text| text.lines().find_map(|line| line.strip_prefix("go ")))
        else {
            continue;
        };
        let said = said.split("//").next().unwrap_or_default().trim();
        let Some(version) = Version::parse(said)
            .filter(|version| version.len() >= 2 && version.part(0) == 1 && version.part(1) < 100)
        else {
            recipe.lacks(MissingReason::VersionUnreadable, "Go", Some(said), &path);
            return;
        };
        if newest.as_ref().is_none_or(|(known, _)| version > *known) {
            newest = Some((version, path));
        }
    }
    let (version, found_in) = match newest {
        // The newest release of a line has every fix a module may ask for.
        Some((version, path)) if version.part(1) >= GO_OLDEST => (version.cut(2), Some(path)),
        _ => (Version::of(&GO_DEFAULT), None),
    };
    recipe.copy(
        format!("golang:{version}-bookworm"),
        "/usr/local/go",
        DOCKER_HUB,
        300,
    );
    recipe.sets("GOTOOLCHAIN", "local");
    recipe.sets("GOMODCACHE", format!("{RUN_CACHE}/go"));
    recipe.finds_programs_in("/usr/local/go/bin");
    recipe.answers("go version", format!("go{version}"));
    recipe.tool(EnvironmentTool::Go, version, found_in);
    recipe.memory_mb.push(4_096);
    recipe.compiles = true;
    for folder in &folders {
        recipe.fetches(
            "go",
            &["proxy.golang.org", "sum.golang.org"],
            inside(folder, "GOMODCACHE=/cache/go go mod download"),
        );
        recipe.builds_with(inside(folder, "go build ./..."));
    }
}

pub(super) fn add_dotnet(files: &Files, recipe: &mut Recipe) {
    let solutions = files.named(is_solution);
    let projects = files.named(is_dotnet_project);
    if solutions.is_empty() && projects.is_empty() {
        return;
    }
    let Some((image, version, found_in)) = sdk(files, recipe) else {
        return;
    };
    recipe.copy(
        format!("{MICROSOFT}/dotnet/sdk:{image}"),
        "/usr/share/dotnet",
        MICROSOFT,
        280,
    );
    add_runtimes(files, version.part(0), recipe);
    recipe.sets("DOTNET_ROOT", "/usr/share/dotnet");
    recipe.sets("DOTNET_CLI_TELEMETRY_OPTOUT", "1");
    recipe.sets("DOTNET_NOLOGO", "1");
    recipe.sets("NUGET_PACKAGES", format!("{RUN_CACHE}/nuget"));
    recipe.finds_programs_in("/usr/share/dotnet");
    recipe.answers("dotnet --version", format!("{version}"));
    recipe.tool(EnvironmentTool::Dotnet, version, found_in);
    recipe.memory_mb.push(4_096);
    recipe.compiles = true;
    // One solution is all of it.
    let targets = match solutions.first() {
        Some((solution, _)) => vec![*solution],
        None => projects.iter().map(|(path, _)| *path).collect(),
    };
    if solutions.len() > 1 || targets.len() > DOTNET_PROJECTS_MAX {
        recipe.notes.insert(Note::FolderSkipped);
    }
    // Without a network it cannot ask for known vulnerabilities.
    const AUDIT: &str = "-p:NuGetAudit=false";
    // Said aloud, so that agents build what was restored.
    const DEBUG: &str = "-p:Configuration=Debug";
    for target in targets.into_iter().take(DOTNET_PROJECTS_MAX) {
        let restore = format!("dotnet restore {target} {AUDIT} {DEBUG}");
        recipe.fetches(
            "dotnet",
            &["api.nuget.org"],
            format!("NUGET_PACKAGES=/cache/nuget {restore}"),
        );
        recipe.lays_out(restore);
        recipe.builds_with(format!("dotnet build {target} -c Debug --no-restore"));
    }
}

/// The runtimes the Project's tests need beside the one its SDK brings: a
/// program for an older release does not start on a newer one by itself.
/// Versions of .NET lie side by side in one folder.
fn add_runtimes(files: &Files, sdk: u32, recipe: &mut Recipe) {
    let mut wanted = files
        .named(states_frameworks)
        .into_iter()
        .filter_map(|(_, text)| text)
        .flat_map(frameworks)
        .collect::<BTreeSet<_>>();
    wanted.extend(pinned_runtimes(files));
    wanted.retain(|version| version.part(0) != sdk);
    let mut unknown = vec![];
    let mut named = vec![];
    for version in wanted {
        let Some(line) = line(version.part(0)).filter(|_| version.part(1) == 0) else {
            unknown.push(version.to_string());
            continue;
        };
        // It has the runtime of ASP.NET Core and the one below that.
        recipe.copies_if_there(
            format!("{MICROSOFT}/dotnet/aspnet:{version}-{line}"),
            "/usr/share/dotnet/shared",
            MICROSOFT,
            100,
        );
        named.push(version.to_string());
    }
    // The newest are the likeliest to matter.
    named.extend(unknown.into_iter().rev().take(RUNTIMES_NAMED_MAX));
    if !named.is_empty() {
        // Every agent reads what the commands before its run printed. The
        // image is asked, for one that did not come is missing there, too.
        recipe.lays_out(format!(
            "for release in {}; do ls -d {DOTNET_RUNTIMES}/$release.* >/dev/null 2>&1 || echo \"No runtime is installed here for .NET $release. Tests for it cannot run here; run those for the other target frameworks.\"; done",
            named.join(" ")
        ));
    }
}

fn states_frameworks(name: &str) -> bool {
    is_dotnet_project(name) || name == "Directory.Build.props"
}

/// The releases of .NET that a project file names as its targets, under any
/// condition. What is no plain version, like a variable, is left out.
fn frameworks(text: &str) -> impl Iterator<Item = Version> + '_ {
    text.split("<TargetFramework")
        .skip(1)
        .filter_map(|element| {
            let element = element.strip_prefix('s').unwrap_or(element);
            let (attributes, rest) = element.split_once('>')?;
            (attributes.is_empty() || attributes.starts_with(char::is_whitespace))
                .then(|| rest.split('<').next())?
        })
        .flat_map(|named| named.split(';'))
        .filter_map(|framework| {
            let framework = framework.trim().split('-').next()?;
            let version = framework
                .strip_prefix("netcoreapp")
                .or_else(|| framework.strip_prefix("net"))?;
            // `net48` is not one of these.
            Version::parse(version).filter(|version| version.len() == 2)
        })
}

/// The runtimes that `global.json` asks its own build scripts to install.
fn pinned_runtimes(files: &Files) -> Vec<Version> {
    let pinned = files.read("", DOTNET_PINNED).unwrap_or_default();
    let pinned = serde_json::from_str::<Value>(pinned).unwrap_or_default();
    let Some(runtimes) = pinned["tools"]["runtimes"].as_object() else {
        return vec![];
    };
    runtimes
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|version| Version::parse(version.as_str()?))
        .filter(|version| version.len() == 3)
        .map(|version| version.cut(2))
        .collect()
}

/// The image's tag, the version, and the file that said so.
fn sdk(files: &Files, recipe: &mut Recipe) -> Option<(String, Version, Option<String>)> {
    if let Some(text) = files.read("", DOTNET_PINNED) {
        let pinned = serde_json::from_str::<Value>(text).unwrap_or_default();
        if let Some(said) = pinned["sdk"]["version"].as_str() {
            let version = Version::parse(said).filter(|version| version.len() == 3);
            let Some((version, line)) =
                version.and_then(|version| Some((version.clone(), line(version.part(0))?)))
            else {
                recipe.lacks(
                    MissingReason::VersionUnsupported,
                    ".NET SDK",
                    Some(said),
                    DOTNET_PINNED,
                );
                return None;
            };
            let rolls = matches!(
                pinned["sdk"]["rollForward"].as_str(),
                Some(
                    "feature" | "minor" | "major" | "latestFeature" | "latestMinor" | "latestMajor"
                )
            );
            let version = if rolls { version.cut(2) } else { version };
            return Some((
                format!("{version}-{line}"),
                version,
                Some(DOTNET_PINNED.to_owned()),
            ));
        }
    }
    // A newer SDK builds for older frameworks, too.
    let newest = files
        .named(states_frameworks)
        .into_iter()
        .filter_map(|(path, text)| Some((frameworks(text?).max()?, path)))
        .max_by(|left, right| left.0.cmp(&right.0));
    let Some((version, path)) = newest else {
        let (path, _) = files.named(is_dotnet_project).into_iter().next()?;
        let path = path.to_owned();
        recipe.lacks(MissingReason::VersionUnreadable, ".NET SDK", None, &path);
        return None;
    };
    let path = path.to_owned();
    let Some(line) = line(version.part(0)) else {
        let said = version.to_string();
        recipe.lacks(
            MissingReason::VersionUnsupported,
            ".NET SDK",
            Some(&said),
            &path,
        );
        return None;
    };
    Some((format!("{version}-{line}"), version, Some(path)))
}

/// The system its image has, for the releases there are.
fn line(major: u32) -> Option<&'static str> {
    match major {
        8 | 9 => Some("bookworm-slim"),
        10 => Some("noble"),
        11 => Some("resolute"),
        _ => None,
    }
}
