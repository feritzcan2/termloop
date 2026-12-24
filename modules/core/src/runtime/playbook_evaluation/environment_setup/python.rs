//! Python with pip or uv.

use termloop_domain::EnvironmentTool;

use super::files::{Files, join, quoted_value};
use super::recipe::{DOCKER_HUB, MissingReason, Note, RUN_CACHE, Recipe, cache_first, inside};
use super::versions::{Choice, Version, choose, oldest};

/// The one taken when a range allows it comes first.
const RELEASES: [u32; 7] = [13, 12, 11, 10, 9, 14, 15];
/// What a lockfile was written with is not in it.
const UV: [u32; 3] = [0, 14, 0];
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
    // It would ask Git for its version, and a run has no Git data.
    recipe.sets("SETUPTOOLS_SCM_PRETEND_VERSION", "0.0.1");
    let is_locked = files.has(folder, "uv.lock");
    if is_locked || !files.has(folder, "requirements.txt") {
        let Some((uv, uv_found_in)) = uv_version(files, recipe, folder) else {
            return;
        };
        let package = format!("uv=={uv}");
        // It checks the package against the index's own checksum, and builds
        // nothing.
        recipe.install(
            format!("uv {uv}"),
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
        recipe.answers("uv --version", format!("uv {uv}"));
        recipe.tool(EnvironmentTool::Uv, uv, uv_found_in);
        recipe.sets("UV_CACHE_DIR", format!("{RUN_CACHE}/uv"));
        recipe.sets("UV_PROJECT_ENVIRONMENT", ENVIRONMENT);
        recipe.sets("UV_PYTHON_DOWNLOADS", "never");
        recipe.sets("UV_LINK_MODE", "copy");
        if is_locked {
            recipe.fetches(
                "uv",
                &HOSTS,
                inside(folder, "UV_CACHE_DIR=/cache/uv uv sync --frozen"),
            );
            recipe.lays_out(inside(
                folder,
                &cache_first("uv sync --frozen", "--offline"),
            ));
            return;
        }
        recipe.notes.insert(Note::NoLockfile);
        recipe.sets("VIRTUAL_ENV", ENVIRONMENT);
        let install = format!("uv venv {ENVIRONMENT} && uv pip install");
        recipe.fetches(
            "uv",
            &HOSTS,
            inside(
                folder,
                &format!("export UV_CACHE_DIR=/cache/uv && {install} -e ."),
            ),
        );
        recipe.lays_out(inside(
            folder,
            &format!(
                "uv venv {ENVIRONMENT} && {}",
                cache_first("uv pip install -e .", "--offline")
            ),
        ));
    } else {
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
                "python3 -m venv {ENVIRONMENT} && {{ {ENVIRONMENT}/bin/pip install --no-index --find-links {RUN_CACHE}/wheels -r requirements.txt || {ENVIRONMENT}/bin/pip install --find-links {RUN_CACHE}/wheels -r requirements.txt; }}"
            ),
        ));
    }
}

/// The one this server knows, unless the Project asks for another.
fn uv_version(
    files: &Files,
    recipe: &mut Recipe,
    folder: &str,
) -> Option<(Version, Option<String>)> {
    let known = Version::of(&UV);
    let said = files
        .read(folder, "pyproject.toml")
        .and_then(|text| quoted_value(text, "required-version"));
    let Some(range) = said else {
        return Some((known, None));
    };
    let path = join(folder, "pyproject.toml");
    match choose(range, std::slice::from_ref(&known)) {
        Choice::Version(version) if version.len() == 3 => return Some((version, Some(path))),
        Choice::Unsupported => {
            if let Some(oldest) = oldest(range) {
                return Some((oldest, Some(path)));
            }
        }
        _ => {}
    }
    recipe.lacks(MissingReason::VersionUnreadable, "uv", Some(range), &path);
    None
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
