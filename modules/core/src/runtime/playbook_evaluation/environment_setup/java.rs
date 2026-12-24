//! Java with Maven or Gradle.

use termloop_domain::EnvironmentTool;

use super::files::{Files, element, join};
use super::recipe::{DOCKER_HUB, MissingReason, Note, RUN_CACHE, Recipe, cache_first, inside};
use super::versions::Version;

/// Each builds for the older ones, too. What a build names is what its
/// programs run on; its plugins usually want one of these.
const RELEASES: [u32; 3] = [17, 21, 25];
const DEFAULT: u32 = 21;
const MAVEN: &str = "3.9";
const GRADLE_DEFAULT: [u32; 3] = [8, 14, 3];
const GRADLE_BUILDS: [&str; 2] = ["build.gradle", "build.gradle.kts"];
/// Java programs do not read a proxy from the environment.
const PROXY: &str = "-Dhttp.proxyHost=termloop-proxy -Dhttp.proxyPort=3128 -Dhttps.proxyHost=termloop-proxy -Dhttps.proxyPort=3128";
/// `go-offline` misses what plugins ask for while they work, and cannot look
/// into a Project of several modules: one build without its tests does both.
/// Naming a test that is not there fetches what tests need, and runs none.
const MAVEN_FETCH: &str =
    "package -Dtest=TermLoopNone -DfailIfNoTests=false -Dsurefire.failIfNoSpecifiedTests=false";
const MAVEN_HOSTS: [&str; 1] = ["repo.maven.apache.org"];
/// Gradle's own, Maven Central, and Google's repository for Android.
const GRADLE_HOSTS: [&str; 5] = [
    "repo.maven.apache.org",
    "plugins.gradle.org",
    "plugins-artifacts.gradle.org",
    "dl.google.com",
    "maven.google.com",
];
/// Fetches what compiling and testing needs, of every module.
const GRADLE_FETCH: &str = "allprojects{p->p.tasks.register(\"termloopFetch\"){doLast{p.configurations.findAll{it.canBeResolved&&it.name.endsWith(\"Classpath\")}.each{c->try{c.files}catch(e){}}}}}";
const MAVEN_SETTINGS: &str = r#"mkdir -p "$HOME/.m2" && printf %s "<settings><proxies><proxy><id>a</id><protocol>http</protocol><host>termloop-proxy</host><port>3128</port></proxy><proxy><id>b</id><protocol>https</protocol><host>termloop-proxy</host><port>3128</port></proxy></proxies></settings>" > "$HOME/.m2/settings.xml""#;

pub(super) fn add(files: &Files, recipe: &mut Recipe) {
    let (maven, maven_left_out) = files.folders(&["pom.xml"]);
    let (gradle, gradle_left_out) = files.folders(&[
        "build.gradle",
        "build.gradle.kts",
        "settings.gradle",
        "settings.gradle.kts",
    ]);
    if maven.is_empty() && gradle.is_empty() {
        return;
    }
    if maven_left_out || gradle_left_out {
        recipe.notes.insert(Note::FolderSkipped);
    }
    let said = maven
        .iter()
        .find_map(|folder| {
            let text = files.read(folder, "pom.xml")?;
            let said = ["maven.compiler.release", "java.version", "release"]
                .iter()
                .chain(&["maven.compiler.source"])
                .find_map(|name| element(text, name).filter(|said| !said.starts_with('$')))?;
            Some((said.to_owned(), join(folder, "pom.xml")))
        })
        .or_else(|| {
            gradle.iter().find_map(|folder| {
                GRADLE_BUILDS.iter().find_map(|name| {
                    let said = java_of_gradle(files.read(folder, name)?)?;
                    Some((said, join(folder, name)))
                })
            })
        });
    let (java, found_in) = match said {
        None => (DEFAULT, None),
        Some((said, path)) => {
            let wanted = Version::parse(&said).map(|version| {
                // 1.8 is what 8 was called.
                version.part(usize::from(version.part(0) == 1 && version.len() > 1))
            });
            let Some(java) = wanted.and_then(|wanted| {
                RELEASES
                    .into_iter()
                    .find(|release| wanted > 0 && *release >= wanted)
            }) else {
                let reason = match wanted {
                    Some(_) => MissingReason::VersionUnsupported,
                    None => MissingReason::VersionUnreadable,
                };
                recipe.lacks(reason, "Java", Some(&said), &path);
                return;
            };
            (java, Some(path))
        }
    };
    recipe.copy(
        format!("eclipse-temurin:{java}-jdk"),
        "/opt/java/openjdk",
        DOCKER_HUB,
        220,
    );
    recipe.sets("JAVA_HOME", "/opt/java/openjdk");
    recipe.finds_programs_in("/opt/java/openjdk/bin");
    recipe.answers("java -version", format!("version \"{java}"));
    recipe.tool(EnvironmentTool::Java, java, found_in);
    recipe.memory_mb.push(6_144);
    recipe.compiles = true;
    if !maven.is_empty() {
        add_maven(recipe, &maven, java);
    }
    if !gradle.is_empty() {
        add_gradle(files, recipe, &gradle);
    }
}

fn add_maven(recipe: &mut Recipe, folders: &[String], java: u32) {
    recipe.copy(
        format!("maven:{MAVEN}-eclipse-temurin-{java}"),
        "/usr/share/maven",
        DOCKER_HUB,
        20,
    );
    recipe.finds_programs_in("/usr/share/maven/bin");
    recipe.sets(
        "MAVEN_ARGS",
        format!(
            "-Dmaven.repo.local={RUN_CACHE}/maven -Daether.connector.http.useSystemProperties=true"
        ),
    );
    recipe.answers("mvn --version", format!("Apache Maven {MAVEN}"));
    recipe.tool(EnvironmentTool::Maven, MAVEN, None);
    for folder in folders {
        recipe.fetches(
            "mvn",
            &MAVEN_HOSTS,
            inside(
                folder,
                &format!(
                    "{MAVEN_SETTINGS} && export MAVEN_ARGS=-Dmaven.repo.local=/cache/maven && {{ mvn -B dependency:go-offline || true; }} && mvn -B {MAVEN_FETCH}"
                ),
            ),
        );
        recipe.builds_with(inside(folder, "mvn -B -DskipTests package"));
    }
}

fn add_gradle(files: &Files, recipe: &mut Recipe, folders: &[String]) {
    let wrapper = folders.iter().find_map(|folder| {
        let folder = join(folder, "gradle/wrapper");
        let text = files.read(&folder, "gradle-wrapper.properties")?;
        let (_, archive) = text.rsplit_once("/gradle-")?;
        let said = archive.split('-').next()?.to_owned();
        Some((said, join(&folder, "gradle-wrapper.properties")))
    });
    let (version, found_in) = match wrapper {
        None => (Version::of(&GRADLE_DEFAULT), None),
        Some((said, path)) => {
            let version = Version::parse(&said).filter(|version| version.len() >= 2);
            match version {
                Some(version) if version >= Version::of(&[7, 6]) => (version, Some(path)),
                known => {
                    let reason = match known {
                        Some(_) => MissingReason::VersionUnsupported,
                        None => MissingReason::VersionUnreadable,
                    };
                    recipe.lacks(reason, "Gradle", Some(&said), &path);
                    return;
                }
            }
        }
    };
    recipe.copy(
        format!("gradle:{version}-jdk17"),
        "/opt/gradle",
        DOCKER_HUB,
        350,
    );
    recipe.finds_programs_in("/opt/gradle/bin");
    recipe.sets("GRADLE_USER_HOME", format!("{RUN_CACHE}/gradle"));
    recipe.answers("gradle --version", format!("Gradle {version}"));
    recipe.tool(EnvironmentTool::Gradle, version, found_in);
    for folder in folders {
        recipe.fetches(
            "gradle",
            &GRADLE_HOSTS,
            inside(
                folder,
                &format!(
                    "printf %s '{GRADLE_FETCH}' > \"$HOME/fetch.gradle\" && GRADLE_USER_HOME=/cache/gradle gradle --no-daemon --no-configuration-cache {PROXY} -I \"$HOME/fetch.gradle\" termloopFetch assemble"
                ),
            ),
        );
        recipe.builds_with(inside(
            folder,
            &cache_first("gradle --no-daemon assemble", "--offline"),
        ));
    }
}

fn java_of_gradle(text: &str) -> Option<String> {
    let after = |start: &str| {
        let (_, after) = text.split_once(start)?;
        let digits = after
            .trim_start_matches([' ', '=', '"', '\'', '('])
            .trim_start_matches("JavaVersion.VERSION_")
            .split(|character: char| {
                !(character.is_ascii_digit() || character == '.' || character == '_')
            })
            .next()?
            .replace('_', ".");
        (!digits.is_empty()).then_some(digits)
    };
    after("JavaLanguageVersion.of(")
        .or_else(|| after("sourceCompatibility"))
        .or_else(|| after("jvmToolchain("))
}
