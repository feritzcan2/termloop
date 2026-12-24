//! What making an environment may reach: a closed list. Each of these is
//! where a language, a build tool, or a Linux distribution hands out its own
//! releases, or the registry its packages are published in. What reaches them
//! holds the repository's tracked branch and no credential for any of them.
//!
//! Neither a repository nor an agent adds to it. An admin can allow one
//! Project more.

pub(crate) const BUILT_IN: [&str; 43] = [
    // The packages of Debian and Ubuntu, on which every image is based.
    "deb.debian.org",
    "security.debian.org",
    "archive.ubuntu.com",
    "security.ubuntu.com",
    "ports.ubuntu.com",
    // JavaScript: the npm and Yarn registries, Node.js, Bun's and Deno's own.
    "registry.npmjs.org",
    "registry.yarnpkg.com",
    "repo.yarnpkg.com",
    "nodejs.org",
    "jsr.io",
    "npm.jsr.io",
    "dl.deno.land",
    // Python: its package index, the files of it, and Python's own releases.
    "pypi.org",
    "files.pythonhosted.org",
    "www.python.org",
    // Rust: the crates' index and files, and the toolchains.
    "index.crates.io",
    "static.crates.io",
    "static.rust-lang.org",
    // Go: modules, their checksums, and Go itself.
    "proxy.golang.org",
    "sum.golang.org",
    "go.dev",
    // Google's: Go's releases, the Android tools, and Android's packages.
    "dl.google.com",
    "maven.google.com",
    // .NET: its packages, and Microsoft's builds of the SDK.
    "api.nuget.org",
    "builds.dotnet.microsoft.com",
    // Java: Maven Central, Gradle with its plugins, and the directory of Java
    // releases that Gradle's own toolchain plugin asks, with Eclipse's.
    "repo.maven.apache.org",
    "repo1.maven.org",
    "services.gradle.org",
    "plugins.gradle.org",
    "plugins-artifacts.gradle.org",
    "api.foojay.io",
    "api.adoptium.net",
    // Ruby, PHP, and Elixir with Erlang: packages and releases.
    "rubygems.org",
    "index.rubygems.org",
    "cache.ruby-lang.org",
    "getcomposer.org",
    "repo.packagist.org",
    "www.php.net",
    "repo.hex.pm",
    "builds.hex.pm",
    // GitHub, where most of the others keep the files of their releases.
    "github.com",
    "codeload.github.com",
    "release-assets.githubusercontent.com",
];

#[cfg(test)]
mod tests {
    use super::BUILT_IN;

    #[test]
    fn the_list_is_plain_distinct_and_leaves_room_for_an_admin() {
        let distinct = BUILT_IN.iter().collect::<std::collections::BTreeSet<_>>();
        assert_eq!(distinct.len(), BUILT_IN.len());
        assert!(
            BUILT_IN
                .iter()
                .all(|host| termloop_domain::valid_allowed_host(host))
        );
        assert!(BUILT_IN.len() + 7 <= termloop_domain::RUN_ALLOWED_HOSTS_MAX);
    }
}
