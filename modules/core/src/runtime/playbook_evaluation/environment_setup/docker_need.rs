//! Whether a repository's tests need Docker, by its own files. Only this may
//! give jobs one without a person: what a file or an agent says in words does
//! not count.

use termloop_domain::{AGENT_DOCKER_FILE_MAX_BYTES, AgentDockerNeed, AgentDockerNeedKind as Kind};

use super::files::{Files, is_dotnet_file};

/// Where languages name the packages they use.
const PACKAGE_LISTS: [&str; 17] = [
    "package.json",
    "Directory.Packages.props",
    "Directory.Build.props",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "libs.versions.toml",
    "go.mod",
    "pyproject.toml",
    "requirements.txt",
    "requirements-dev.txt",
    "requirements-test.txt",
    "Pipfile",
    "Cargo.toml",
    "Gemfile",
    "composer.json",
    "mix.exs",
];
const ASPIRE_TESTING: &str = "Aspire.Hosting.Testing";
const ASPIRE_HOSTS: [&str; 2] = ["Aspire.AppHost.Sdk", "Aspire.Hosting.AppHost"];

pub(super) fn is_compose_file(name: &str) -> bool {
    let is_yaml = name.ends_with(".yml") || name.ends_with(".yaml");
    let stem = name.split('.').next().unwrap_or_default();
    is_yaml && matches!(stem, "compose" | "docker-compose")
}

/// Whether a line that is no comment has `word` in it.
fn names(text: Option<&str>, word: &str) -> bool {
    text.unwrap_or_default()
        .lines()
        .map(str::trim_start)
        .filter(|line| {
            !["#", "//", "<!--", "*"]
                .iter()
                .any(|sign| line.starts_with(sign))
        })
        .any(|line| line.contains(word))
}

fn is_in_a_folder_of_tests(path: &str) -> bool {
    let mut folders = path.split('/').collect::<Vec<_>>();
    folders.pop();
    folders.iter().any(|folder| {
        folder
            .to_ascii_lowercase()
            .split(['-', '_', '.'])
            .any(|word| matches!(word, "test" | "tests" | "e2e" | "integration" | "it"))
    })
}

/// The strongest sign, nearest to the root.
pub(super) fn docker_need(files: &Files) -> Option<AgentDockerNeed> {
    let lists = files.named(|name| PACKAGE_LISTS.contains(&name) || is_dotnet_file(name));
    let listed = |words: &[&str]| {
        lists
            .iter()
            .find(|(_, text)| words.iter().any(|word| names(*text, word)))
            .map(|(path, _)| *path)
    };
    let need = |kind, certain| {
        move |file: &str| AgentDockerNeed {
            kind,
            file: file.to_owned(),
            certain,
        }
    };
    listed(&["testcontainers", "Testcontainers"])
        .map(need(Kind::Testcontainers, true))
        .or_else(|| listed(&[ASPIRE_TESTING]).map(need(Kind::Aspire, true)))
        .or_else(|| listed(&ASPIRE_HOSTS).map(need(Kind::Aspire, false)))
        .or_else(|| {
            let found = files.named(is_compose_file);
            found
                .first()
                .map(|(path, _)| need(Kind::Compose, false)(path))
        })
        .or_else(|| {
            files
                .named(|name| name == "Dockerfile")
                .into_iter()
                .find(|(path, _)| is_in_a_folder_of_tests(path))
                .map(|(path, _)| need(Kind::Dockerfile, false)(path))
        })
        .filter(|need| {
            termloop_domain::valid_environment_text(&need.file, AGENT_DOCKER_FILE_MAX_BYTES)
        })
}

#[cfg(test)]
mod tests {
    use super::super::tests::tree;
    use super::*;

    fn found(files: &[(&str, &str)]) -> Option<(Kind, String, bool)> {
        docker_need(&Files::new(tree(files))).map(|need| (need.kind, need.file, need.certain))
    }

    #[test]
    fn packages_that_start_containers_are_a_certain_need() {
        for (file, text) in [
            (
                "package.json",
                r#"{"devDependencies":{"@testcontainers/postgresql":"^11"}}"#,
            ),
            (
                "tests/Payments.Tests/Payments.Tests.csproj",
                r#"<PackageReference Include="Testcontainers.MsSql" />"#,
            ),
            (
                "Directory.Packages.props",
                r#"<PackageVersion Include="Testcontainers" Version="4" />"#,
            ),
            ("pom.xml", "<groupId>org.testcontainers</groupId>"),
            (
                "gradle/libs.versions.toml",
                r#"tc = { module = "org.testcontainers:postgresql" }"#,
            ),
            (
                "go.mod",
                "require github.com/testcontainers/testcontainers-go v0.38.0",
            ),
            ("requirements-dev.txt", "testcontainers[postgres]==4.10"),
            ("crates/api/Cargo.toml", r#"testcontainers = "0.25""#),
        ] {
            assert_eq!(
                found(&[(file, text)]),
                Some((Kind::Testcontainers, file.into(), true)),
                "{file}"
            );
        }
        let host = (
            "src/AppHost/AppHost.csproj",
            r#"<Sdk Name="Aspire.AppHost.Sdk" Version="9" />"#,
        );
        assert_eq!(found(&[host]), Some((Kind::Aspire, host.0.into(), false)));
        let tests = (
            "tests/All/All.csproj",
            r#"<PackageReference Include="Aspire.Hosting.Testing" />"#,
        );
        assert_eq!(
            found(&[host, tests]),
            Some((Kind::Aspire, tests.0.into(), true))
        );
    }

    #[test]
    fn a_compose_file_may_be_a_need_and_words_are_none() {
        for file in [
            "compose.yaml",
            "docker-compose.test.yml",
            "infra/compose.yml",
        ] {
            assert_eq!(
                found(&[("package.json", "{}"), (file, "services:")]),
                Some((Kind::Compose, file.into(), false))
            );
        }
        assert_eq!(
            found(&[("tests/db/Dockerfile", "FROM postgres")]),
            Some((Kind::Dockerfile, "tests/db/Dockerfile".into(), false))
        );
        for files in [
            &[("Dockerfile", "FROM node")][..],
            &[("latest/Dockerfile", "FROM node")],
            &[("go.mod", "// testcontainers would be nice")],
            &[("README.md", "needs testcontainers and compose.yaml")],
            &[("node_modules/x/compose.yaml", "")],
            &[("composer.json", "{}")],
        ] {
            assert_eq!(found(files), None, "{files:?}");
        }
    }
}
