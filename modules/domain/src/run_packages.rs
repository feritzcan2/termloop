//! Packages a run had to download because the Project's dependency cache does
//! not hold them. A run is not trusted, so it only names them; the server
//! fetches them itself for the cache that every run reads.

use serde::{Deserialize, Serialize};

/// Of one Project, and also of one run.
pub const RUN_PACKAGES_MAX: usize = 500;
const NAME_MAX_BYTES: usize = 200;
const VERSION_MAX_BYTES: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunPackageKind {
    Nuget,
    Npm,
    Pnpm,
    Cargo,
    Go,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunPackage {
    pub kind: RunPackageKind,
    pub name: String,
    pub version: String,
}

impl RunPackage {
    /// Whether both are what its registry allows, and so can stand in an
    /// argument, a path, and a file that names them.
    pub fn is_valid(&self) -> bool {
        let name = self.name.as_str();
        let has_name = match self.kind {
            RunPackageKind::Nuget => is_word(name, b"._-", false),
            RunPackageKind::Cargo => is_word(name, b"_-", true),
            RunPackageKind::Npm | RunPackageKind::Pnpm => match name.strip_prefix('@') {
                Some(scoped) => scoped.split_once('/').is_some_and(|(scope, name)| {
                    is_word(scope, b"._-", false) && is_word(name, b"._-", false)
                }),
                None => is_word(name, b"._-", false),
            },
            // The first part is the host it comes from.
            RunPackageKind::Go => {
                name.split('/')
                    .next()
                    .is_some_and(|host| host.contains('.') && host.bytes().all(|byte| byte != b'_'))
                    && name.split('/').all(|part| is_word(part, b"._~-", false))
            }
        };
        let version = match self.kind {
            RunPackageKind::Go => self.version.strip_prefix('v'),
            _ => Some(self.version.as_str()),
        };
        has_name
            && name.len() <= NAME_MAX_BYTES
            && self.version.len() <= VERSION_MAX_BYTES
            && version.is_some_and(is_version)
    }
}

fn is_word(word: &str, marks: &[u8], starts_with_letter: bool) -> bool {
    word.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || marks.contains(&byte))
        && !word.contains("..")
        && word.bytes().next().is_some_and(|first| {
            first.is_ascii_alphabetic()
                || (!starts_with_letter && (first.is_ascii_digit() || first == b'_'))
        })
}

/// Two or more numbers, then what marks a release before the final one.
fn is_version(version: &str) -> bool {
    let end = version.find(['-', '+']).unwrap_or(version.len());
    let (numbers, rest) = version.split_at(end);
    let parts = numbers.split('.').collect::<Vec<_>>();
    (2..=4).contains(&parts.len())
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        && rest
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-+".contains(&byte))
        && !rest.contains("..")
}

/// What runs of a Project asked for beyond what its repository names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunPackages {
    /// In the cache. Every new one gets them as well.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<RunPackage>,
    /// Not fetched yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wanted: Vec<RunPackage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at_epoch_ms: Option<u64>,
}

impl RunPackages {
    pub fn is_valid(&self) -> bool {
        [&self.kept, &self.wanted].into_iter().all(|packages| {
            packages.len() <= RUN_PACKAGES_MAX && packages.iter().all(RunPackage::is_valid)
        })
    }

    /// Takes what a run named. Whether anything of it is new.
    pub fn want(&mut self, named: Vec<RunPackage>) -> bool {
        let before = self.wanted.len();
        for package in named {
            if self.wanted.len() == RUN_PACKAGES_MAX {
                break;
            }
            if package.is_valid()
                && !self.kept.contains(&package)
                && !self.wanted.contains(&package)
            {
                self.wanted.push(package);
            }
        }
        self.wanted.len() > before
    }

    /// `asked` was tried and `fetched` of it came. What did not come is named
    /// again by the next run that needs it. The oldest go first.
    pub fn have(&mut self, asked: &[RunPackage], fetched: Vec<RunPackage>, now: u64) {
        self.wanted.retain(|package| !asked.contains(package));
        for package in fetched {
            if asked.contains(&package) && !self.kept.contains(&package) {
                self.kept.push(package);
            }
        }
        let over = self.kept.len().saturating_sub(RUN_PACKAGES_MAX);
        self.kept.drain(..over);
        self.fetched_at_epoch_ms = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(kind: RunPackageKind, name: &str, version: &str) -> RunPackage {
        RunPackage {
            kind,
            name: name.into(),
            version: version.into(),
        }
    }

    #[test]
    fn only_what_a_registry_could_have_is_a_package() {
        use RunPackageKind::{Cargo, Go, Npm, Nuget};
        for (kind, name, version) in [
            (Nuget, "newtonsoft.json", "13.0.3"),
            (Nuget, "xunit", "2.9.0-pre.1+build"),
            (Npm, "left-pad", "1.3.0"),
            (Npm, "@types/node", "22.1.0"),
            (Cargo, "serde_json", "1.0.0-alpha.1"),
            (Go, "github.com/BurntSushi/toml", "v1.4.0"),
            (Go, "golang.org/x/net", "v0.0.0-20240101000000-abcdefabcdef"),
        ] {
            assert!(package(kind, name, version).is_valid(), "{name}");
        }
        for (kind, name, version) in [
            (Nuget, "", "1.0.0"),
            (Nuget, "../x", "1.0.0"),
            (Nuget, "a..b", "1.0.0"),
            (Nuget, "x", "1.0.0/../../y"),
            (Nuget, "x\" />", "1.0.0"),
            (Nuget, "x", "*"),
            (Nuget, "x", "1.0.0\n"),
            (Npm, "--registry", "1.0.0"),
            (Npm, "@a", "1.0.0"),
            (Npm, "@a/b/c", "1.0.0"),
            (Npm, "x", "latest"),
            (Npm, "x", "https://example.org/x.tgz"),
            (Cargo, "$(x)", "1.0.0"),
            (Go, "localhost/x", "v1.0.0"),
            (Go, "example.org/x", "1.0.0"),
            (Go, "example.org//x", "v1.0.0"),
            (Go, "example.org/../x", "v1.0.0"),
        ] {
            assert!(!package(kind, name, version).is_valid(), "{name} {version}");
        }
        let long = "x".repeat(NAME_MAX_BYTES + 1);
        assert!(!package(Nuget, &long, "1.0.0").is_valid());
    }

    #[test]
    fn what_is_there_is_not_wanted_again_and_the_lists_are_bounded() {
        let one = |index: usize| package(RunPackageKind::Npm, &format!("x{index}"), "1.0.0");
        let mut packages = RunPackages::default();
        assert!(packages.want(vec![
            one(1),
            one(1),
            one(2),
            package(RunPackageKind::Npm, "-", "1")
        ]));
        assert_eq!(packages.wanted, [one(1), one(2)]);
        let asked = packages.wanted.clone();
        packages.want(vec![one(3)]);
        packages.have(&asked, vec![one(1), one(9)], 7);
        assert_eq!(
            (&packages.kept, &packages.wanted),
            (&vec![one(1)], &vec![one(3)])
        );
        assert!(!packages.want(vec![one(1), one(3)]));
        packages.want((10..2_000).map(one).collect());
        assert_eq!(packages.wanted.len(), RUN_PACKAGES_MAX);
        let asked = packages.wanted.clone();
        packages.have(&asked, asked.clone(), 8);
        assert_eq!(packages.kept.len(), RUN_PACKAGES_MAX);
        assert!(!packages.kept.contains(&one(1)) && packages.is_valid());
    }
}
