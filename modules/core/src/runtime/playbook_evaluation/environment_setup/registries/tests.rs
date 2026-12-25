use super::*;

fn of(files: &[(&str, &str)]) -> NamedRegistries {
    let mut tree = TreeFiles::default();
    for (path, content) in files {
        tree.files
            .insert((*path).to_owned(), Some(content.as_bytes().to_vec()));
    }
    NamedRegistries::of(&tree)
}

/// Host, kind, and feeds of each.
fn named(files: &[(&str, &str)]) -> Vec<(String, RegistryKind, Vec<String>)> {
    of(files)
        .registries
        .iter()
        .map(|registry| {
            (
                registry.host.to_string(),
                registry.kind,
                registry
                    .feeds
                    .iter()
                    .map(|(_, path)| path.clone())
                    .collect(),
            )
        })
        .collect()
}

#[test]
fn each_kind_is_recognised_by_its_own_files() {
    use RegistryKind::*;
    for (path, content, kind, feed) in [
        (
            "src/NuGet.Config",
            r#"<configuration><packageSources><add key="nuget.org" value="https://api.nuget.org/v3/index.json" /><add key="acme" value="https://pkgs.acme.example/acme/v3/index.json" /></packageSources></configuration>"#,
            Nuget,
            "/acme/v3/index.json",
        ),
        (
            ".npmrc",
            "registry=https://registry.npmjs.org/\n@acme:registry=https://pkgs.acme.example/npm/",
            Npm,
            "/npm/",
        ),
        (
            ".yarnrc.yml",
            "npmScopes:\n  acme:\n    npmRegistryServer: \"https://pkgs.acme.example/npm\"",
            Npm,
            "/npm",
        ),
        (
            "pom.xml",
            "<project><url>https://www.acme.example</url><repositories><repository><id>a</id><url>https://pkgs.acme.example/maven</url></repository></repositories></project>",
            Maven,
            "/maven",
        ),
        (
            "build.gradle.kts",
            "repositories { mavenCentral()\n maven(\"https://pkgs.acme.example/maven\") }",
            Maven,
            "/maven",
        ),
        (
            "requirements.txt",
            "--extra-index-url https://dana@pkgs.acme.example/simple/\nflask==3.0",
            Pip,
            "/simple/",
        ),
        (
            "pyproject.toml",
            "[[tool.uv.index]]\nname = \"acme\"\nurl = \"https://pkgs.acme.example/simple\"",
            Pip,
            "/simple",
        ),
        (
            "composer.json",
            r#"{"repositories":[{"type":"composer","url":"https://pkgs.acme.example/php"}]}"#,
            Composer,
            "/php",
        ),
        (
            "Gemfile",
            "source \"https://rubygems.org\"\nsource 'https://pkgs.acme.example/gems' do\nend",
            Rubygems,
            "/gems",
        ),
        (
            ".cargo/config.toml",
            "[registries.acme-crates]\nindex = \"sparse+https://pkgs.acme.example/index/\"",
            Cargo,
            "/index/",
        ),
        (
            "go.mod",
            "module acme.example/app\nrequire pkgs.acme.example/tools/greeting v1.0.0\nrequire github.com/octo/x v1.0.0",
            Go,
            "/tools/greeting",
        ),
    ] {
        assert_eq!(
            named(&[(path, content)]),
            [("pkgs.acme.example".into(), kind, vec![feed.into()])],
            "{path}"
        );
    }
}

#[test]
fn a_public_registry_counts_only_with_a_password_of_the_repositorys_own() {
    assert!(named(&[(".npmrc", "registry=https://registry.npmjs.org/")]).is_empty());
    let private = of(&[(
        ".npmrc",
        "//registry.npmjs.org/:_authToken=${NPM_TOKEN}\nx=${LD_PRELOAD_KEY}\ny=${PATH}",
    )]);
    assert_eq!(private.registries[0].host.to_string(), "registry.npmjs.org");
    assert_eq!(private.settings.len(), 1);
    assert_eq!(private.settings["NPM_TOKEN"], PLACEHOLDER);
}

#[test]
fn hostile_files_name_nothing_unusual() {
    for (path, content) in [
        (".npmrc", "registry=http://pkgs.acme.example/"),
        (".npmrc", "registry=https://$(id).example/"),
        ("Gemfile", "source 'https://github.com/octo'"),
        (
            ".cargo/config.toml",
            "[registries.x;id]\nindex = \"sparse+https://\"",
        ),
        ("composer.json", "{"),
    ] {
        assert!(named(&[(path, content)]).is_empty(), "{path}: {content}");
    }
    let many = (0..200)
        .map(|number| format!("@a{number}:registry=https://r{number}.acme.example/\n"))
        .collect::<String>();
    assert_eq!(of(&[(".npmrc", &many)]).registries.len(), REGISTRIES_MAX);
}

#[test]
fn a_refusal_names_its_registry() {
    let two = of(&[
        (".npmrc", "@acme:registry=https://npm.acme.example/"),
        (
            "nuget.config",
            r#"<packageSources><add key="a" value="https://pkgs.acme.example/v3/index.json" /></packageSources>"#,
        ),
        ("go.mod", "require go.acme.example/x v1.0.0"),
    ]);
    let refused = |output: &str| {
        two.refused_by(output, |_| true)
            .map(|registry| registry.host.to_string())
    };
    for (output, host) in [
        (
            "error NU1301: Unable to load the service index for source https://pkgs.acme.example/v3/index.json.\nerror NU1301: Response status code does not indicate success: 401 (Unauthorized).",
            "pkgs.acme.example",
        ),
        (
            "npm error code E401\nnpm error 401 Unauthorized - GET https://npm.acme.example/@acme%2fgreeting",
            "npm.acme.example",
        ),
        (
            "ERR_PNPM_FETCH_403  GET https://npm.acme.example/x: Forbidden - 403",
            "npm.acme.example",
        ),
        (
            "go: go.acme.example/x@v1.0.0: reading https://go.acme.example/x?go-get=1: 401 Unauthorized",
            "go.acme.example",
        ),
    ] {
        assert_eq!(refused(output).as_deref(), Some(host), "{output}");
    }
    for output in [
        "npm error network ETIMEDOUT https://npm.acme.example/x",
        "https://npm.acme.example/x-1.401.0.tgz: checksum differs",
        "error: expected 403 items",
        "https://npm.acme.example/x 404 Not Found",
    ] {
        assert_eq!(refused(output), None, "{output}");
    }
    // Nobody is named: only one can be meant when there is one.
    let one = of(&[(".npmrc", "@acme:registry=https://npm.acme.example/")]);
    assert!(one.refused_by("npm error code E401", |_| true).is_some());
    assert!(one.refused_by("npm error code E401", |_| false).is_none());
}

#[test]
fn an_answer_some_lines_from_its_address_is_understood() {
    let host = "pkgs.acme.example";
    let npmrc = format!("@acme:registry=https://{host}/feed/");
    let one = of(&[("package.json", "{}"), (".npmrc", &npmrc)]);
    let refused = |output: &str| one.refused_by(output, |_| true).is_some();
    for output in [
        "error NU1301: Unable to load the service index for source https://HOST/index.json.\n\
         error NU1301:   Response status code does not indicate success: 401 (Unauthorized).",
        "npm error code E401\nnpm error 401 Unauthorized - GET https://HOST/@acme%2fui",
        "Could not transfer artifact from acme (https://HOST:8443/x): status code: 403, reason phrase: Forbidden (403)",
        "ERROR: HTTP error 401 while getting https://HOST/simple/core/",
        "failed to query https://HOST/index/config.json\n  got 401",
        "Authentication required by \"https://HOST/\" (Gem::...)",
        "curl: (56) CONNECT tunnel failed, response 403 for https://HOST/repository",
    ] {
        assert!(refused(&output.replace("HOST", host)), "{output}");
        // It names somebody else, whom the repository does not.
        assert!(
            !refused(&output.replace("HOST", "x.other.example")),
            "{output}"
        );
        assert!(!refused(
            &output.replace("HOST", &format!("{host}.other.example"))
        ));
    }
    for other in [
        "npm error 403 Forbidden - GET https://registry.npmjs.org/left-pad\nfetch https://HOST/ok",
        "added 401 packages\nfetch https://HOST/ took 14013 ms",
        "error 401 at http://termloop-proxy:3128",
    ] {
        assert!(!refused(&other.replace("HOST", host)), "{other}");
    }
}
