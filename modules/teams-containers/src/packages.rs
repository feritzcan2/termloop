//! Packages for the shared cache that runs had to download themselves. What a
//! run holds is not trusted, so nothing of it is taken: it only names packages
//! and versions, and those are fetched anew from the public registries, in a
//! container that never saw a pull request.
//!
//! A private registry is never asked for them. A run could otherwise learn
//! what is in there, or put a public package in the place of a private one.

use std::sync::Arc;
use std::time::Duration;

use termloop_domain::{RUN_PACKAGES_MAX, RunPackage, RunPackageKind as Kind};

use super::{
    CommandUser, ContainerAnswer, ContainerRuntime, RunContainer, RunContainerFailure,
    RunContainerRequest, killed::Bounds,
};

const LIST_TIMEOUT: Duration = Duration::from_secs(30);
const LIST_MAX_BYTES: usize = 256 * 1_024;
/// Copying a cache of 5 GB took a minute.
pub(super) const SEED_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub(super) const SEED_FOLDER: &str = "/cache-before";
/// The cache as it was. A new one goes on from it, as downloading all of it
/// again would take far longer.
pub(super) const SEED: &str = "cp -RP /cache-before/. /cache/";
const FETCHED: &str = "termloop-fetched ";
const FETCH_OUTPUT_MAX_BYTES: usize = 128 * 1_024;

/// Names what the run has in its own folders and the shared cache has not.
/// The places are those in which the shared cache keeps each kind.
const LIST: &str = r#"[ -d /cache ] && cd /cache || exit 0
tab=$(printf '\t')
new() {
  kind=$1 rel=$2; shift 2
  for own in "$HOME/cache/$rel" "$@"; do
    [ -d "$own" ] || continue
    ( cd "$own" && find . -type f -name "$name" | while IFS= read -r file; do
      [ -e "/cache/$rel/$file" ] || printf '%s\t%s\n' "$kind" "${file#./}"
    done )
  done
}
find . -maxdepth 6 -type f -name .nupkg.metadata | sed 's|/[^/]*/[^/]*/[^/]*$||' | sort -u | head -n 4 | while IFS= read -r at; do
  name=.nupkg.metadata new nuget "$at" "${NUGET_PACKAGES:-/none}" "$HOME/.nuget/packages"
done
find . -maxdepth 6 -type d -path '*/registry/cache/index.crates.io-*' | head -n 4 | while IFS= read -r at; do
  name='*.crate' new cargo "$at" "${CARGO_HOME:-$HOME/.cargo}/registry/cache/${at##*/}"
done
find . -maxdepth 5 -type d -path '*/cache/download' | head -n 4 | while IFS= read -r at; do
  name='*.zip' new go "$at" "${GOMODCACHE:-$HOME/go/pkg/mod}/cache/download"
done
find . -maxdepth 6 -type d -path '*/v[0-9]*/index' | head -n 4 | while IFS= read -r at; do
  name='*@*.json' new pnpm "$at"
done
find . -maxdepth 5 -type d -path '*/_cacache/index-v5' | head -n 4 | while IFS= read -r at; do
  for own in "$HOME/cache/$at" "${npm_config_cache:-$HOME/.npm}/_cacache/index-v5"; do
    [ -d "$own" ] || continue
    ( cd "$own" && find . -type f | while IFS= read -r file; do
      [ -e "/cache/$at/$file" ] || grep -ohE 'https://registry\.npmjs\.org/[^" ]+\.tgz' "$file"
    done | sed "s/^/npm$tab/" )
  done
done"#;

/// Ends every script that fetches: all of them at once, and each by itself
/// when one of them stands in the way of the others. It never fails.
const EACH: &str = r#"
if get "$@"; then
  for one; do echo "termloop-fetched $one"; done
else
  for one; do if get "$one" > /dev/null 2>&1; then echo "termloop-fetched $one"; fi; done
fi
exit 0"#;

/// In a folder of its own, so that no file of the repository decides anything.
/// A project that takes any version of a package could be given another one by
/// a fuller cache and gets none. Neither does a name that came from another
/// registry before.
const NUGET: &str = r#"at=$(cd /cache && find . -maxdepth 6 -type f -name .nupkg.metadata | sed 's|/[^/]*/[^/]*/[^/]*$||' | sort -u | head -n 1)
[ -n "$at" ] && command -v dotnet > /dev/null || exit 0
grep -rqE --include='*.*proj' --include='*.props' --include='*.targets' '[Vv]ersion(Override)?(="|>)[^"<]*\*' /workspace && exit 0
work=$(mktemp -d) && cd "$work" || exit 0
echo '<configuration><packageSources><clear/><add key="public" value="https://api.nuget.org/v3/index.json"/></packageSources></configuration>' > nuget.config
framework=net$(dotnet --version | cut -d. -f1).0
get() {
  { echo "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>$framework</TargetFramework></PropertyGroup><ItemGroup>"
    printf '%s\n' "$@" | awk -F@ '{v[$1]=v[$1] (v[$1]?";":"") "[" $2 "]"} END{for(i in v) printf "<PackageDownload Include=\"%s\" Version=\"%s\"/>\n",i,v[i]}'
    echo '</ItemGroup></Project>'; } > get.csproj
  NUGET_PACKAGES="/cache/$at" dotnet restore get.csproj --configfile nuget.config -p:NuGetAudit=false
}
for one; do
  shift
  known=$(find "/cache/$at/${one%@*}" -name .nupkg.metadata -exec grep -L '"source": *"https://api.nuget.org/' {} + 2> /dev/null)
  [ -n "$known" ] || set -- "$@" "$one"
done
[ $# -gt 0 ] || exit 0"#;

/// Whether the repository says which version it takes; without that a fuller
/// cache could change it.
const LOCKED: &str = r#"
locked() { [ -n "$(find /workspace -maxdepth 4 -name node_modules -prune -o -type f -name "$1" -print | head -n 1)" ]; }"#;

/// npm refuses one file as both of its configurations.
const NPM: &str = r#"locked package-lock.json || locked npm-shrinkwrap.json || exit 0
at=$(cd /cache && find . -maxdepth 4 -type d -name _cacache | head -n 1)
[ -n "$at" ] && command -v npm > /dev/null || exit 0
work=$(mktemp -d) && cd "$work" || exit 0
get() { npm cache add "$@" --cache "/cache/${at%/_cacache}" --ignore-scripts --registry https://registry.npmjs.org/ --userconfig /dev/null --globalconfig "$work/none"; }"#;

const PNPM: &str = r#"locked pnpm-lock.yaml || exit 0
at=$(cd /cache && find . -maxdepth 6 -type d -path '*/v[0-9]*/index' | head -n 1)
[ -n "$at" ] && command -v pnpm > /dev/null || exit 0
work=$(mktemp -d) && cd "$work" || exit 0
get() { npm_config_userconfig=/dev/null pnpm store add "$@" --store-dir "/cache/${at%/v*/index}" --registry https://registry.npmjs.org/; }"#;

const CARGO: &str = r#"locked Cargo.lock || exit 0
at=$(cd /cache && find . -maxdepth 6 -type d -path '*/registry/cache/index.crates.io-*' | head -n 1)
[ -n "$at" ] && command -v cargo > /dev/null || exit 0
work=$(mktemp -d) && cd "$work" && mkdir src && : > src/lib.rs || exit 0
get() {
  { printf '[package]\nname = "termloop-packages"\nversion = "0.0.0"\nedition = "2021"\n[dependencies]\n'
    number=0; for one; do number=$((number + 1)); echo "p$number = { package = \"${one%@*}\", version = \"=${one#*@}\", default-features = false }"; done; } > Cargo.toml
  rm -f Cargo.lock; CARGO_HOME="/cache/${at%/registry/cache/*}" cargo fetch
}"#;

const GO: &str = r#"at=$(cd /cache && find . -maxdepth 5 -type d -path '*/cache/download' | head -n 1)
[ -n "$at" ] && command -v go > /dev/null || exit 0
work=$(mktemp -d) && cd "$work" || exit 0
get() { GOMODCACHE="/cache/${at%/cache/download}" GOFLAGS= GOENV=off GOPROXY=https://proxy.golang.org GOPRIVATE= GONOSUMDB= GONOPROXY= GOSUMDB=sum.golang.org go mod download "$@"; }"#;

const KINDS: [(Kind, &str); 5] = [
    (Kind::Nuget, NUGET),
    (Kind::Npm, NPM),
    (Kind::Pnpm, PNPM),
    (Kind::Cargo, CARGO),
    (Kind::Go, GO),
];

/// One line of [`LIST`]: the kind and where the package lies.
fn listed(line: &str) -> Option<RunPackage> {
    let (kind, at) = line.split_once('\t')?;
    let (kind, name, version) = match kind {
        "nuget" => {
            let (name, version) = at.strip_suffix("/.nupkg.metadata")?.split_once('/')?;
            (Kind::Nuget, name.to_owned(), version.to_owned())
        }
        "cargo" => {
            let (name, version) = before_version(at.strip_suffix(".crate")?)?;
            (Kind::Cargo, name.to_owned(), version.to_owned())
        }
        "go" => {
            let (name, version) = at.strip_suffix(".zip")?.split_once("/@v/")?;
            (Kind::Go, unescaped(name)?, unescaped(version)?)
        }
        "npm" => {
            let path = at.strip_prefix("https://registry.npmjs.org/")?;
            let (name, file) = path.strip_suffix(".tgz")?.split_once("/-/")?;
            let short = name.rsplit('/').next()?;
            let version = file.strip_prefix(short)?.strip_prefix('-')?;
            (Kind::Npm, name.replace("%2f", "/"), version.to_owned())
        }
        "pnpm" => {
            // The hash of its content goes before the name.
            let (hash, package) = at.rsplit('/').next()?.split_once('-')?;
            let is_hash = hash.bytes().all(|byte| byte.is_ascii_hexdigit());
            let (name, version) = package.strip_suffix(".json")?.rsplit_once('@')?;
            is_hash.then(|| (Kind::Pnpm, name.replacen('+', "/", 1), version.to_owned()))?
        }
        _ => return None,
    };
    let package = RunPackage {
        kind,
        name,
        version,
    };
    package.is_valid().then_some(package)
}

/// A name can have a dash and digits, but no version like this.
fn before_version(file: &str) -> Option<(&str, &str)> {
    file.match_indices('-')
        .map(|(at, _)| (&file[..at], &file[at + 1..]))
        .find(|(_, version)| {
            let mut parts = version.split('.');
            let is_number = |part: Option<&str>| {
                part.is_some_and(|part| {
                    !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
                })
            };
            is_number(parts.next()) && is_number(parts.next()) && parts.next().is_some()
        })
}

/// Go writes a capital letter as `!` and the small one.
fn unescaped(path: &str) -> Option<String> {
    let mut plain = String::with_capacity(path.len());
    let mut letters = path.chars();
    while let Some(letter) = letters.next() {
        plain.push(match letter {
            '!' => letters.next()?.to_ascii_uppercase(),
            letter => letter,
        });
    }
    Some(plain)
}

/// What fetches those of `kind`. Every name and version is a plain word by
/// then, see [`RunPackage::is_valid`].
fn command(script: &str, packages: &[String]) -> String {
    format!(
        "# Fetches packages that earlier runs needed.\nset -- {}{LOCKED}\n{script}{EACH}",
        packages.join(" ")
    )
}

fn argument(package: &RunPackage) -> String {
    format!("{}@{}", package.name, package.version)
}

impl RunContainer {
    /// The packages this run has and the shared cache has not. Asked once,
    /// when the run is over. It never fails: without an answer there is none.
    pub fn missing_packages(&self) -> Vec<RunPackage> {
        if !self.reads_cache || self.is_over_disk_budget() {
            return vec![];
        }
        let arguments = ["exec", "--", &self.name, "sh", "-c", LIST].map(str::to_owned);
        let answer = self
            .runtime
            .cli
            .call(&arguments, LIST_TIMEOUT, LIST_MAX_BYTES)
            .filter(ContainerAnswer::success);
        let Some(answer) = answer else {
            return vec![];
        };
        let mut packages = String::from_utf8_lossy(&answer.stdout)
            .lines()
            .filter_map(listed)
            .collect::<Vec<_>>();
        packages.sort();
        packages.dedup();
        packages.truncate(RUN_PACKAGES_MAX);
        packages
    }

    /// Fetches `packages` into the cache this container fills, and says which
    /// came.
    pub(super) fn fetch_packages(&self, packages: &[RunPackage]) -> Vec<RunPackage> {
        let mut fetched = vec![];
        for (kind, script) in KINDS {
            let of_kind = packages
                .iter()
                .filter(|package| package.kind == kind && package.is_valid())
                .collect::<Vec<_>>();
            if of_kind.is_empty() || self.is_closed() {
                continue;
            }
            let arguments = of_kind.iter().map(|one| argument(one)).collect::<Vec<_>>();
            let bounds = Bounds {
                timeout: self.command_timeout(),
                output_max_bytes: FETCH_OUTPUT_MAX_BYTES,
                gives_up: false,
            };
            let Ok((_, output, _)) =
                self.execute_as(CommandUser::Own, &command(script, &arguments), bounds)
            else {
                continue;
            };
            let came = output
                .lines()
                .filter_map(|line| line.strip_prefix(FETCHED))
                .collect::<std::collections::HashSet<_>>();
            fetched.extend(
                of_kind
                    .into_iter()
                    .filter(|package| came.contains(argument(package).as_str()))
                    .cloned(),
            );
        }
        fetched
    }
}

/// How adding packages to a cache ended.
pub struct AddedPackages {
    /// What is in the new volume beside what was there. `Err` when that volume
    /// is no cache.
    pub fetched: Result<Vec<RunPackage>, RunContainerFailure>,
    pub size_mb: Option<u32>,
    pub leftover: Option<Arc<RunContainer>>,
}

impl ContainerRuntime {
    /// Fills a new volume with an earlier cache and `packages`. Blocking.
    pub fn add_packages(
        self: &Arc<Self>,
        request: &RunContainerRequest,
        packages: &[RunPackage],
    ) -> AddedPackages {
        let container = match self.create(request) {
            Ok(container) => container,
            Err(failure) => {
                return AddedPackages {
                    fetched: Err(failure),
                    size_mb: None,
                    leftover: None,
                };
            }
        };
        let fetched = container.fetch_packages(packages);
        let (opened, size_mb) = self.open_cache(&container.name);
        let over_budget = container.is_over_disk_budget();
        let is_closed = container.is_closed();
        let removed = container.remove();
        AddedPackages {
            fetched: if over_budget {
                Err(RunContainerFailure::DiskLimit)
            } else if opened && !is_closed && removed {
                Ok(fetched)
            } else {
                Err(RunContainerFailure::CreateFailed)
            },
            size_mb,
            leftover: (!removed).then_some(container),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(line: &str) -> Option<(String, String)> {
        listed(line).map(|package| (package.name, package.version))
    }

    #[test]
    fn a_place_in_a_cache_names_a_package() {
        for (line, name, version) in [
            (
                "nuget\tnewtonsoft.json/13.0.3/.nupkg.metadata",
                "newtonsoft.json",
                "13.0.3",
            ),
            ("cargo\tserde_json-1.0.120.crate", "serde_json", "1.0.120"),
            ("cargo\tmd-5-0.11.0-rc.1.crate", "md-5", "0.11.0-rc.1"),
            (
                "go\tgithub.com/!burnt!sushi/toml/@v/v1.4.0.zip",
                "github.com/BurntSushi/toml",
                "v1.4.0",
            ),
            (
                "npm\thttps://registry.npmjs.org/@types/node/-/node-22.1.0.tgz",
                "@types/node",
                "22.1.0",
            ),
            (
                "pnpm\t0a/3f9c-@types+node@22.1.0.json",
                "@types/node",
                "22.1.0",
            ),
        ] {
            let expected = Some((name.to_owned(), version.to_owned()));
            assert_eq!(named(line), expected, "{line}");
        }
        for line in [
            "",
            "nuget\t../../etc/.nupkg.metadata",
            "nuget\tx/$(id)/.nupkg.metadata",
            "nuget\tx/1.0.0;id/.nupkg.metadata",
            "npm\thttps://example.org/x/-/x-1.0.0.tgz",
            "npm\thttps://registry.npmjs.org/x/-/y-1.0.0.tgz",
            "go\texample.org/x/@v/v1.0.0`id`.zip",
            "other\tx/1.0.0",
        ] {
            assert_eq!(named(line), None, "{line}");
        }
    }

    #[test]
    fn npm_gets_two_configurations_that_differ() {
        let argument = |name: &str| NPM.split(name).nth(1)?.split([' ', ';']).nth(1);
        assert_ne!(argument("--userconfig"), argument("--globalconfig"));
    }

    /// Runs what a container would, with folders of its own for each path.
    fn on_this_computer(root: &std::path::Path, script: &str) -> String {
        let place = |name: &str| root.join(name).to_str().unwrap().to_owned();
        let script = script
            .replace("/workspace", &place("workspace"))
            .replace("\"/cache/", &format!("\"{}/", place("shared")))
            .replace("/cache ]", &format!("{} ]", place("shared")))
            .replace("cd /cache", &format!("cd {}", place("shared")));
        let answer = std::process::Command::new("/bin/sh")
            .args(["-c", &script])
            .env("HOME", place("home"))
            .env("PATH", format!("{}:/usr/bin:/bin", place("bin")))
            .env_remove("CARGO_HOME")
            .env_remove("NUGET_PACKAGES")
            .env_remove("GOMODCACHE")
            .output()
            .unwrap();
        String::from_utf8(answer.stdout).unwrap()
    }

    fn write(root: &std::path::Path, path: &str, text: &str) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn only_what_the_shared_cache_lacks_is_listed() {
        let root = crate::tests::Folders::new();
        let root = root.0.as_path();
        let index = "npm/_cacache/index-v5/aa/bb";
        let key = |name: &str| {
            format!("x\t{{\"key\":\"y:https://registry.npmjs.org/{name}/-/{name}-1.0.0.tgz\"}}")
        };
        for shared in ["shared", "home/cache"] {
            write(root, &format!("{shared}/nuget/a/1.0.0/.nupkg.metadata"), "");
            write(
                root,
                &format!("{shared}/cargo/registry/cache/index.crates.io-1/a-1.0.0.crate"),
                "",
            );
            write(root, &format!("{shared}/{index}/one"), &key("one"));
        }
        write(root, "home/cache/nuget/b/2.0.0/.nupkg.metadata", "");
        write(root, "home/.nuget/packages/c/3.0.0/.nupkg.metadata", "");
        write(
            root,
            "home/.cargo/registry/cache/index.crates.io-1/b-2.0.0.crate",
            "",
        );
        write(root, &format!("home/cache/{index}/two"), &key("two"));
        // The shared cache holds nothing of Go, so nothing of it is kept.
        write(
            root,
            "home/go/pkg/mod/cache/download/x.org/y/@v/v1.0.0.zip",
            "",
        );
        let mut found = on_this_computer(root, LIST)
            .lines()
            .map(|line| argument(&listed(line).unwrap()))
            .collect::<Vec<_>>();
        found.sort();
        assert_eq!(found, ["b@2.0.0", "b@2.0.0", "c@3.0.0", "two@1.0.0"]);
    }

    #[test]
    fn one_that_does_not_come_leaves_the_others() {
        let root = crate::tests::Folders::new();
        let root = root.0.as_path();
        write(root, "workspace/Cargo.lock", "");
        write(
            root,
            "shared/cargo/registry/cache/index.crates.io-1/a-1.0.0.crate",
            "",
        );
        let tool = "#!/bin/sh\necho \"$CARGO_HOME\" > \"$HOME/said\"\n! grep -q gone Cargo.toml\n";
        write(root, "bin/cargo", tool);
        write(root, "home/x", "");
        on_this_computer(root, "chmod +x \"$HOME/../bin/cargo\"");
        let wanted = ["b@2.0.0", "gone@1.0.0", "c@1.0.0"].map(str::to_owned);
        let said = on_this_computer(root, &command(CARGO, &wanted));
        assert_eq!(said, "termloop-fetched b@2.0.0\ntermloop-fetched c@1.0.0\n");
        let folder = std::fs::read_to_string(root.join("home/said")).unwrap();
        assert!(folder.trim().ends_with("shared/./cargo"), "{folder}");
        // Without a lock file a fuller cache could change what is built.
        std::fs::remove_file(root.join("workspace/Cargo.lock")).unwrap();
        assert_eq!(on_this_computer(root, &command(CARGO, &wanted)), "");
    }
}
