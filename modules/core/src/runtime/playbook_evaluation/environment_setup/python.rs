//! Python with pip or uv.

use termloop_domain::EnvironmentTool;

use super::files::{Files, join, quoted_value};
use super::recipe::{DOCKER_HUB, MissingReason, Note, RUN_CACHE, Recipe, inside};
use super::versions::{Choice, Version, choose};

/// The one taken when a range allows it comes first.
const RELEASES: [u32; 6] = [13, 12, 11, 10, 9, 14];
/// What a lockfile was written with is not in it.
const UV: &str = "0.8.22";
const ENVIRONMENT: &str = "/home/termloop/venv";
const HOSTS: [&str; 2] = ["pypi.org", "files.pythonhosted.org"];

pub(super) fn add(files: &Files, recipe: &mut Recipe) {
    let (folders, _) = files.folders(&[
        "pyproject.toml",
        "requirements.txt",
        "uv.lock",
        "poetry.lock",
        "Pipfile",
    ]);
    let Some(folder) = folders.first() else {
        return;
    };
    // They share one environment, so only one can have it.
    if folders.len() > 1 {
        recipe.notes.insert(Note::FolderSkipped);
    }
    // Each needs dozens of packages of its own that nothing here pins.
    for (file, tool) in [("poetry.lock", "Poetry"), ("Pipfile", "Pipenv")] {
        if files.has(folder, file) {
            recipe.lacks(
                MissingReason::ToolUnsupported,
                tool,
                None,
                &join(folder, file),
            );
            return;
        }
    }
    let Some((python, found_in)) = version(files, recipe, folder) else {
        return;
    };
    recipe.copy(
        format!("python:{python}-slim-bookworm"),
        "/usr/local",
        DOCKER_HUB,
        45,
    );
    recipe.runs(&["ldconfig"]);
    recipe.answers("python3 --version", format!("Python {python}"));
    recipe.tool(EnvironmentTool::Python, python, found_in);
    recipe.memory_mb.push(2_048);
    recipe.finds_programs_in("/home/termloop/venv/bin");
    recipe.sets("PIP_DISABLE_PIP_VERSION_CHECK", "1");
    if files.has(folder, "uv.lock") {
        let package = format!("uv=={UV}");
        // It checks the package against the index's own checksum, and builds
        // nothing.
        recipe.install(
            format!("uv {UV}"),
            HOSTS[0],
            20,
            &[
                "python3",
                "-m",
                "pip",
                "install",
                "--no-cache-dir",
                "--no-deps",
                "--only-binary=:all:",
                "--index-url=https://pypi.org/simple",
                &package,
            ],
        );
        recipe.answers("uv --version", format!("uv {UV}"));
        recipe.tool(EnvironmentTool::Uv, UV, None);
        recipe.sets("UV_CACHE_DIR", format!("{RUN_CACHE}/uv"));
        recipe.sets("UV_PROJECT_ENVIRONMENT", ENVIRONMENT);
        recipe.sets("UV_PYTHON_DOWNLOADS", "never");
        recipe.sets("UV_LINK_MODE", "copy");
        recipe.fetches(
            "uv",
            &HOSTS,
            inside(folder, "UV_CACHE_DIR=/cache/uv uv sync --frozen"),
        );
        recipe.lays_out(inside(folder, "uv sync --frozen --offline"));
    } else if files.has(folder, "requirements.txt") {
        recipe.fetches(
            "pip",
            &HOSTS,
            inside(
                folder,
                "python3 -m pip wheel --no-cache-dir -r requirements.txt -w /cache/wheels",
            ),
        );
        recipe.lays_out(inside(
            folder,
            &format!(
                "python3 -m venv {ENVIRONMENT} && {ENVIRONMENT}/bin/pip install --no-index --find-links {RUN_CACHE}/wheels -r requirements.txt"
            ),
        ));
    } else {
        recipe.notes.insert(Note::NoLockfile);
    }
}

fn version(files: &Files, recipe: &mut Recipe, folder: &str) -> Option<(Version, Option<String>)> {
    let known = RELEASES.map(|minor| Version::of(&[3, minor]));
    let said = files
        .nearest(folder, &[".python-version"])
        .map(|(path, text)| (path, text.lines().next().unwrap_or_default().trim()))
        .or_else(|| {
            let text = files.read(folder, "pyproject.toml")?;
            Some((
                join(folder, "pyproject.toml"),
                quoted_value(text, "requires-python")?,
            ))
        });
    let Some((path, range)) = said else {
        return Some((known[0].clone(), None));
    };
    let reason = match choose(range, &known) {
        Choice::Version(version) => return Some((version, Some(path))),
        Choice::Unsupported => MissingReason::VersionUnsupported,
        Choice::Unreadable => MissingReason::VersionUnreadable,
    };
    recipe.lacks(reason, "Python", Some(range), &path);
    None
}
