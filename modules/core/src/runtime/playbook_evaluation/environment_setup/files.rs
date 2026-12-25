//! The files a setup looks at, as the repository has them. All of it is
//! untrusted: only names from the lists here and folders with plain names are
//! read at all, and nothing but what `versions.rs` accepts leaves them.

use std::collections::BTreeMap;

use termloop_gitio::{TreeFileLimits, TreeFiles};

/// The root and two folders below it.
pub(crate) const FILE_LIMITS: TreeFileLimits = TreeFileLimits {
    depth: 2,
    folders: 200,
    files: 150,
    file_bytes: 4 * 1024 * 1024,
};
/// Folders of one language that are not covered by its files at the root.
const FOLDERS_MAX: usize = 3;
const SOURCE_FILE_MAX_BYTES: usize = 1_024 * 1_024;
const NAME_MAX_BYTES: usize = 90;

const WANTED: [&str; 50] = [
    "package.json",
    ".nvmrc",
    ".node-version",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "rust-toolchain",
    "rust-toolchain.toml",
    "Cargo.toml",
    "Cargo.lock",
    ".python-version",
    "pyproject.toml",
    "requirements.txt",
    "uv.lock",
    "poetry.lock",
    "Pipfile",
    "go.mod",
    "global.json",
    "Directory.Build.props",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "settings.gradle",
    "settings.gradle.kts",
    "gradle-wrapper.properties",
    "Gemfile",
    "composer.json",
    "mix.exs",
    "Package.swift",
    "pubspec.yaml",
    "build.sbt",
    "deno.json",
    "deno.jsonc",
    "CMakeLists.txt",
    "stack.yaml",
    "build.zig",
    "Podfile",
    "dune-project",
    "project.clj",
    "rebar.config",
    "Project.toml",
    "shard.yml",
    // Only to see whether tests need Docker.
    "Directory.Packages.props",
    "libs.versions.toml",
    "requirements-dev.txt",
    "requirements-test.txt",
    "Dockerfile",
];
/// Never a part of the Project that has to be built.
const NOT_ENTERED: [&str; 12] = [
    "node_modules",
    "vendor",
    "third_party",
    "target",
    "dist",
    "build",
    "out",
    "bin",
    "obj",
    "testdata",
    "fixtures",
    "examples",
];

pub(crate) fn wants(name: &str) -> bool {
    WANTED.contains(&name)
        || termloop_teams_registry::named::wants(name)
        || super::docker_need::is_compose_file(name)
        || (is_dotnet_file(name) && plain(name))
}

pub(crate) fn enters(name: &str) -> bool {
    termloop_teams_registry::named::enters(name) || (plain(name) && !NOT_ENTERED.contains(&name))
}

/// How much of a repository is the Project's own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SourceSize {
    pub(crate) packages: usize,
    pub(crate) crates: usize,
    pub(crate) modules: usize,
    pub(crate) source_bytes: u64,
    /// Files that are more than a document or a picture.
    pub(crate) working_files: usize,
}

impl SourceSize {
    /// Counts one file, unless it is no part of what is built or too large to
    /// be written by a person.
    pub(crate) fn add(&mut self, path: &str, bytes: usize) {
        let (folder, name) = split(path);
        self.working_files += usize::from(!is_document(folder, name));
        if folder
            .split('/')
            .any(|folder| NOT_ENTERED.contains(&folder))
        {
            return;
        }
        match name {
            "package.json" | "pyproject.toml" => self.packages += 1,
            "Cargo.toml" => self.crates += 1,
            "go.mod" | "pom.xml" | "build.gradle" | "build.gradle.kts" => self.modules += 1,
            _ if is_dotnet_project(name) => self.modules += 1,
            _ => {}
        }
        if bytes <= SOURCE_FILE_MAX_BYTES {
            self.source_bytes += bytes as u64;
        }
    }
}

/// Whether nothing is ever built of this file: a document, a picture, a list of
/// what Git ignores, or the settings of the place that hosts the repository.
fn is_document(folder: &str, name: &str) -> bool {
    const ENDINGS: [&str; 24] = [
        "adoc",
        "asciidoc",
        "bmp",
        "csv",
        "docx",
        "editorconfig",
        "gif",
        "gitattributes",
        "gitignore",
        "gitkeep",
        "ico",
        "jpeg",
        "jpg",
        "markdown",
        "md",
        "odt",
        "org",
        "pdf",
        "png",
        "rst",
        "svg",
        "tsv",
        "txt",
        "webp",
    ];
    const NAMES: [&str; 11] = [
        "AUTHORS",
        "CHANGELOG",
        "CODEOWNERS",
        "CONTRIBUTING",
        "CONTRIBUTORS",
        "COPYING",
        "LICENCE",
        "LICENSE",
        "NOTICE",
        "README",
        "UNLICENSE",
    ];
    let is_known = match name.rsplit_once('.') {
        // One a tool reads its instructions from.
        _ if matches!(name, "CMakeLists.txt" | "requirements.txt") => false,
        Some((_, ending)) => ENDINGS.contains(&ending.to_ascii_lowercase().as_str()),
        None => NAMES.contains(&name),
    };
    is_known
        || folder
            .split('/')
            .next()
            .is_some_and(|top| matches!(top, ".github" | ".gitlab"))
}

/// Whether leaving this folder out is worth saying: only its name is why.
pub(crate) fn is_left_out(name: &str) -> bool {
    !plain(name) && !name.starts_with('.')
}

pub(super) fn is_solution(name: &str) -> bool {
    name.ends_with(".sln") || name.ends_with(".slnx")
}

pub(super) fn is_dotnet_project(name: &str) -> bool {
    name.ends_with(".csproj") || name.ends_with(".fsproj")
}

pub(super) fn is_dotnet_file(name: &str) -> bool {
    is_solution(name) || is_dotnet_project(name)
}

/// It becomes a word of a shell command in a container, so it can be nothing
/// but one: letters, digits, and `._-` after the first.
fn plain(name: &str) -> bool {
    name.len() <= NAME_MAX_BYTES
        && name.starts_with(|first: char| first.is_ascii_alphanumeric() || first == '_')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

pub(crate) struct Files {
    files: BTreeMap<String, Option<String>>,
    pub(super) incomplete: bool,
}

impl Files {
    pub(crate) fn new(found: TreeFiles) -> Self {
        Self {
            incomplete: found.truncated,
            // The caller asked with the filters above; a second look costs
            // nothing.
            files: found
                .files
                .into_iter()
                .filter(|(path, _)| {
                    let (folder, name) = split(path);
                    wants(name) && (folder.is_empty() || folder.split('/').all(enters))
                })
                .map(|(path, content)| {
                    let text = content.and_then(|content| String::from_utf8(content).ok());
                    (path, text)
                })
                .collect(),
        }
    }

    pub(super) fn has(&self, folder: &str, name: &str) -> bool {
        self.files.contains_key(&join(folder, name))
    }

    /// `None` for one that is not there, too large, or no text.
    pub(super) fn read(&self, folder: &str, name: &str) -> Option<&str> {
        self.files.get(&join(folder, name))?.as_deref()
    }

    /// The first of `names` that is in `folder` or else at the root, with
    /// where it is.
    pub(super) fn nearest(&self, folder: &str, names: &[&str]) -> Option<(String, &str)> {
        [folder, ""].into_iter().find_map(|at| {
            names
                .iter()
                .find_map(|name| Some((join(at, name), self.read(at, name)?)))
        })
    }

    /// Where a language with one of these files lives: the root alone when it
    /// has one, else the folders nearest to it. Also whether some were left
    /// out.
    pub(super) fn folders(&self, names: &[&str]) -> (Vec<String>, bool) {
        let mut folders = self
            .files
            .keys()
            .map(|path| split(path))
            .filter(|(_, name)| names.contains(name))
            .map(|(folder, _)| folder.to_owned())
            .collect::<Vec<_>>();
        folders.sort_by_key(|folder| (depth(folder), folder.clone()));
        folders.dedup();
        if folders.first().is_some_and(String::is_empty) {
            folders.truncate(1);
        }
        let left_out = folders.len() > FOLDERS_MAX;
        folders.truncate(FOLDERS_MAX);
        (folders, left_out)
    }

    /// Every file whose name `is` accepts, nearest to the root first.
    pub(super) fn named(&self, is: impl Fn(&str) -> bool) -> Vec<(&str, Option<&str>)> {
        let mut found = self
            .files
            .iter()
            .filter(|(path, _)| is(split(path).1))
            .map(|(path, text)| (path.as_str(), text.as_deref()))
            .collect::<Vec<_>>();
        found.sort_by_key(|(path, _)| depth(path));
        found
    }
}

fn depth(path: &str) -> usize {
    if path.is_empty() {
        0
    } else {
        1 + path.matches('/').count()
    }
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

pub(super) fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    }
}

/// The text between quotes in `key = "text"`, on a line of its own.
pub(super) fn quoted_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let value = line
            .trim_start()
            .strip_prefix(key)?
            .trim_start()
            .strip_prefix('=')?
            .trim_start();
        let quote = value
            .chars()
            .next()
            .filter(|first| "\"'".contains(*first))?;
        value[1..].split(quote).next()
    })
}

/// The text of the first `<name>` element that has one.
pub(super) fn element<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let (_, after) = text.split_once(&format!("<{name}>"))?;
    Some(after.split('<').next()?.trim())
}
