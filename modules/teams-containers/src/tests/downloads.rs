use super::git_copy::small_repository_of;
use super::*;

const UNSET: &str = "unset HTTP_PROXY http_proxy HTTPS_PROXY https_proxy FTP_PROXY ftp_proxy \
NO_PROXY no_proxy ALL_PROXY all_proxy JAVA_TOOL_OPTIONS YARN_HTTP_PROXY YARN_HTTPS_PROXY\n";

fn internet() -> ProjectRunEnvironment {
    ProjectRunEnvironment {
        network: RunNetwork::Internet,
        ..environment()
    }
}

/// An engine that cannot limit a run's own network, so that it gets a proxy,
/// and whose command `fails` cannot find a host.
fn engine() -> Arc<FakeCli> {
    FakeCli::new(|call| {
        if call[0] == "version" {
            return exited(0, "29.1.0");
        }
        if call.iter().any(|part| part == "--cap-add=NET_ADMIN") {
            return if call.iter().any(|part| part == "direct") {
                failed("netfilter: Protocol not supported")
            } else {
                exited(0, "closed\n")
            };
        }
        let fails = call
            .last()
            .is_some_and(|command| command.ends_with("fails"));
        let is_measure =
            call[0] == "container" || call.iter().any(|part| part == super::super::disk::MEASURE);
        let said = match (fails, is_measure) {
            (true, _) => "getaddrinfo ENOTFOUND a.example\n",
            (false, true) => "0",
            (false, false) => "",
        };
        exited(i32::from(fails), said)
    })
}

#[test]
fn only_a_command_that_downloads_is_told_of_the_proxy() {
    let folders = Folders::new();
    let cli = engine();
    let container = started(&folders, internet(), cli.clone());
    let ran = |command: &str, user| container.run_command(command, None, user).unwrap().output;
    ran("npm ci", CommandUser::Own);
    ran("apt-get update", CommandUser::Root);
    ran("npm test", CommandUser::OwnWithoutProxy);
    let sent = cli
        .calls_of("exec")
        .into_iter()
        .filter(|call| is_command(call))
        .map(|call| call.last().unwrap().clone())
        .collect::<Vec<_>>();
    assert_eq!(
        sent[sent.len() - 3..],
        [
            "npm ci".to_owned(),
            "apt-get update".to_owned(),
            format!("{UNSET}npm test")
        ]
    );
    // Who forgot to say so learns why it failed; nobody else does.
    assert!(ran("fails", CommandUser::OwnWithoutProxy).contains("downloads set to true"));
    assert!(!ran("fails", CommandUser::Own).contains("TermLoop"));
    assert!(!ran("npm test", CommandUser::OwnWithoutProxy).contains("TermLoop"));

    // Without a proxy there is nothing to say and nothing to take away.
    let folders = Folders::new();
    let cli = engine();
    let closed = started(&folders, environment(), cli.clone());
    let answer = closed.run_command("fails", None, CommandUser::OwnWithoutProxy);
    assert!(!answer.unwrap().output.contains("TermLoop"));
    let last = cli
        .calls_of("exec")
        .into_iter()
        .rfind(|call| is_command(call));
    assert_eq!(last.unwrap().last().unwrap(), "fails");
}

/// A test as libraries for HTTP have them: its own server under a name of the
/// container's, asked by a client that reads the proxy's variables.
const TEST: &str = r#"const http = require("http"), os = require("os");
const { ProxyAgent } = require("proxy-agent");
const server = http.createServer((_, answer) => answer.end("own server"));
server.listen(0, "0.0.0.0", () => {
  const host = Object.values(os.networkInterfaces()).flat().find((one) => !one.internal).address;
  http.get({ host, port: server.address().port, agent: new ProxyAgent() }, (answer) => {
    answer.resume();
    console.log(answer.statusCode, require("./value"));
    process.exit(answer.statusCode === 200 && require("./value") === 1 ? 0 : 1);
  });
});
"#;

#[test]
#[ignore = "needs a Docker engine with node:22-bookworm and the proxy image, and the internet"]
fn a_real_install_and_test_need_no_setting() {
    struct Removed(Arc<RunContainer>);
    impl Drop for Removed {
        fn drop(&mut self) {
            self.0.remove();
        }
    }
    let folders = Folders::new();
    let source = folders.source();
    for (path, content) in [
        ("test.js", TEST),
        ("value.js", "module.exports = 1;\n"),
        (
            "package.json",
            r#"{"dependencies":{"proxy-agent":"6.5.0"}}"#,
        ),
        (".gitignore", "node_modules/\n"),
    ] {
        std::fs::write(source.join(path), content).unwrap();
    }
    let mut request = request(&folders, internet());
    request.environment.image = "node:22-bookworm".into();
    request.environment.workspace_storage = Some(termloop_domain::RunWorkspaceStorage::Disk);
    request.environment.memory_mb = 2_048;
    request.environment.command_timeout_seconds = 240;
    request.environment.total_seconds = 900;
    request.git = Some(small_repository_of(&source));
    request.source = source;
    let started = Removed(real_runtime(&folders).start(&request).unwrap().container);
    let run = |command: &str, user| {
        let ran = started.0.run_command(command, None, user).unwrap();
        (ran.exit_code, ran.output)
    };
    let (own, test) = (CommandUser::Own, CommandUser::OwnWithoutProxy);

    // Packages need no setting, and a test that reads the variables passes
    // whether or not the command was said to download.
    let (code, output) = run("npm install --no-package-lock", test);
    assert_eq!(code, Some(0), "{output}");
    for user in [own, test] {
        assert_eq!(run("node test.js", user), (Some(0), "200 1\n".into()));
    }

    // What the prompt names to compare with keeps the change and what is
    // installed.
    run(
        "echo 'module.exports = 2;' > value.js && git -c user.name=a -c user.email=a@a.example commit -qam b && touch new.js",
        test,
    );
    assert_eq!(run("node test.js", test), (Some(1), "200 2\n".into()));
    let before = r#"cp -a /workspace "$HOME/before" && cd "$HOME/before" && git reset -q --hard "$(git rev-list --max-parents=0 HEAD)" && git clean -fdq && node test.js && test ! -e new.js"#;
    assert_eq!(run(before, test), (Some(0), "200 1\n".into()));
    assert_eq!(run("cat value.js && ls new.js", test).0, Some(0));

    let (code, output) = run("test -z \"$HTTP_PROXY$HTTPS_PROXY$JAVA_TOOL_OPTIONS\"", own);
    assert_eq!(code, Some(0), "{output}");
    // Neither does pip, nor a Yarn whose recipe hands on empty variables.
    let (code, output) = run(
        "python3 -m venv --without-pip /tmp/v 2>&1; curl -sS https://bootstrap.pypa.io/get-pip.py | /tmp/v/bin/python - -q && /tmp/v/bin/pip install -q six && /tmp/v/bin/python -c 'import six; print(six.__name__)'",
        own,
    );
    assert_eq!(
        (code, output.lines().last()),
        (Some(0), Some("six")),
        "{output}"
    );
    let (code, output) = run(
        r#"mkdir /tmp/y && cd /tmp/y && echo '{"packageManager":"yarn@4.5.0","dependencies":{"is-odd":"3.0.1"}}' > package.json && touch yarn.lock && export COREPACK_HOME=/tmp/corepack && YARN_HTTP_PROXY="$HTTP_PROXY" YARN_HTTPS_PROXY="$HTTPS_PROXY" YARN_ENABLE_NETWORK=1 YARN_GLOBAL_FOLDER=/tmp/yarn YARN_ENABLE_IMMUTABLE_INSTALLS=false corepack yarn install"#,
        own,
    );
    assert_eq!(code, Some(0), "{output}");
}
