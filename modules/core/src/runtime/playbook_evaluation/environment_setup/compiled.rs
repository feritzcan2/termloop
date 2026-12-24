//! Go and .NET.

use serde_json::Value;
use termloop_domain::EnvironmentTool;

use super::files::{Files, element, is_dotnet_project, is_solution, join};
use super::recipe::{DOCKER_HUB, MICROSOFT, MissingReason, Note, RUN_CACHE, Recipe, inside};
use super::versions::Version;

/// Go builds older modules with newer releases, so an older one gets this.
const GO_DEFAULT: [u32; 2] = [1, 24];
const GO_OLDEST: u32 = 21;
const DOTNET_PROJECTS_MAX: usize = 3;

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
    for target in targets.into_iter().take(DOTNET_PROJECTS_MAX) {
        recipe.fetches(
            "dotnet",
            &["api.nuget.org"],
            format!("NUGET_PACKAGES=/cache/nuget dotnet restore {target} {AUDIT}"),
        );
        recipe.lays_out(format!("dotnet restore {target} {AUDIT}"));
        recipe.builds_with(format!("dotnet build {target} --no-restore"));
    }
}

/// The image's tag, the version, and the file that said so.
fn sdk(files: &Files, recipe: &mut Recipe) -> Option<(String, Version, Option<String>)> {
    const PINNED: &str = "global.json";
    if let Some(text) = files.read("", PINNED) {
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
                    PINNED,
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
                Some(PINNED.to_owned()),
            ));
        }
    }
    // A newer SDK builds for older frameworks, too.
    let newest = files
        .named(|name| is_dotnet_project(name) || name == "Directory.Build.props")
        .into_iter()
        .filter_map(|(path, text)| {
            let text = text?;
            let said =
                element(text, "TargetFramework").or_else(|| element(text, "TargetFrameworks"))?;
            let version = said
                .split(';')
                .filter_map(|framework| {
                    let version = framework.trim().strip_prefix("net")?;
                    Version::parse(version.split('-').next()?)
                        .filter(|version| version.len() == 2 && version.part(0) >= 5)
                })
                .max()?;
            Some((version, path))
        })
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
