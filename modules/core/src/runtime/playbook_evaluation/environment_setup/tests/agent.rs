//! What no recipe covers, worked out by a stand-in for the setup agent.

use termloop_domain::RunEnvironmentSource as Source;
use termloop_platform::Cancellation;

use super::automation::RUBY;
use super::*;
use crate::runtime::playbook_evaluation::environment_setup::agent::{SeenWorkbench, Workbench};
use crate::runtime::playbook_evaluation::environment_setup::automation::AutomaticStep;
use crate::session_launch::{AgentMcpRole, PlannedEvaluator, planned_evaluator};
use termloop_teams_containers::{ContainerProgram, ContainerRuntime};

pub(super) fn ruby(check: &str) -> Value {
    json!({
        "script": "set -e\napt-get install -y ruby-full",
        "environment": [{"name": "BUNDLE_PATH", "value": "/home/termloop/cache/bundle"}],
        "paths": ["/opt/ruby/bin"],
        "fetchCommands": ["BUNDLE_PATH=/cache/bundle bundle install"],
        "setupCommands": ["bundle check"],
        "checkCommand": check,
    })
}

/// Commits what is in `source`, and the small repository made from that.
fn small_repository_of(source: &std::path::Path) -> PathBuf {
    let runner = termloop_gitio::GitRunner::discover().unwrap();
    termloop_gitio::test_support::initialize_repository(&runner, source).unwrap();
    termloop_gitio::test_support::commit_all(&runner, source, "one").unwrap();
    let head = termloop_gitio::test_support::git(&runner, source, &["rev-parse", "HEAD"]).unwrap();
    let commit = termloop_gitio::ObjectId::from_hex(head.trim_ascii().to_vec()).unwrap();
    let place = source.with_extension("git-copy");
    std::fs::create_dir(&place).unwrap();
    runner
        .write_workspace_repository(
            &place,
            &source.join(".git"),
            termloop_gitio::WorkspaceCommit {
                commit: &commit,
                folder: "",
                branch: "main",
            },
        )
        .unwrap()
}

struct CalledOff(Cancellation);

impl Drop for CalledOff {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.cancel();
        }
    }
}

/// Everything a real engine's own label is on goes with this.
pub(super) struct Leaves(std::sync::Arc<ContainerRuntime>);

impl Drop for Leaves {
    fn drop(&mut self) {
        for volume in self.0.cache_volumes().unwrap_or_default() {
            self.0.remove_cache_volume(&volume);
        }
        for image in self.0.environment_images().unwrap_or_default() {
            self.0.remove_environment_image(&image);
        }
    }
}

impl Setting {
    /// Prepares a repository of these files with this machine's own engine.
    pub(super) fn on_this_engine(&mut self, files: &[(&str, &str)]) -> Leaves {
        self.holds(files);
        let folder = &self.repository.folder;
        std::fs::create_dir_all(folder).unwrap();
        for (name, text) in files {
            let file = folder.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        *self.repository.git.lock().unwrap() = Some(small_repository_of(folder));
        let engine = std::sync::Arc::new(ContainerRuntime::new(
            ContainerProgram::Docker,
            &self.run.root,
        ));
        engine.note_machine(engine.machine());
        self.run.runtime.configure_run_containers(engine.clone());
        Leaves(engine)
    }

    /// Does the setup that is due, with `agent` at its workbench once one is
    /// asked. It leaves when `agent` returns.
    pub(super) fn sets_up_with(
        &mut self,
        mut agent: impl FnMut(&Workbench, &PlannedEvaluator),
    ) -> Value {
        self.sets_up_seen(|_, bench, planned| agent(bench, planned))
    }

    /// The same, with what people can see meanwhile.
    pub(super) fn sets_up_seen(
        &mut self,
        mut agent: impl FnMut(&mut CoreRuntime, &SeenWorkbench, &PlannedEvaluator),
    ) -> Value {
        let AutomaticStep::SetUp(plan) = self.look() else {
            panic!("nothing began: {}", self.automation());
        };
        let run_id = plan.run_id().to_owned();
        let called_off = CalledOff(plan.cancellation());
        let token = format!("token-of-{run_id}");
        let (tell, told) = std::sync::mpsc::channel();
        let end = std::thread::scope(|scope| {
            let worker = scope.spawn(move || plan.run(|step| tell.send(step).unwrap()));
            // A failed check must not leave the setup waiting.
            let _called_off = called_off;
            for step in told {
                let runtime = &mut self.run.runtime;
                runtime.environment_set_up_reached(&run_id, step).unwrap();
                if step != EnvironmentSetupStep::Agent {
                    continue;
                }
                let plan = runtime.plan_environment_setup_agent(&run_id).unwrap();
                let planned = planned_evaluator(&plan.unwrap());
                assert!(
                    runtime
                        .plan_environment_setup_agent(&run_id)
                        .unwrap()
                        .is_none()
                );
                let role = AgentMcpRole::EnvironmentSetup {
                    run_id: run_id.clone(),
                };
                self.run.register_as(&planned.session_id, role, &token);
                let runtime = &mut self.run.runtime;
                assert!(
                    !runtime
                        .obsolete_playbook_evaluator_sessions()
                        .unwrap()
                        .contains(&planned.session_id)
                );
                let bench = runtime.environment_workbench_of(&token).unwrap();
                agent(runtime, &bench, &planned);
                runtime.note_environment_setup_exit(&planned.session_id, 1);
            }
            worker.join().unwrap()
        });
        self.finish(&run_id, end);
        assert!(self.run.runtime.environment_workbench_of(&token).is_err());
        assert_eq!(self.leases(), 0);
        self.status()["setUp"].clone()
    }
}

pub(super) fn no_agent(_: &Workbench, _: &PlannedEvaluator) {
    panic!("an agent was asked");
}

#[test]
fn what_an_agent_found_out_counts_once_the_server_repeated_it() {
    let mut setting = Setting::automatic();
    setting.has_agent(true);
    setting.holds(&RUBY);
    setting.engine(Engine {
        fails: "rake wrong",
        ..ENGINE
    });
    let set_up = setting.sets_up_with(|bench, planned| {
        assert!(planned.headless);
        let prompt = planned.launch.delivered_prompt().unwrap();
        assert!(prompt.contains(r#"{"failure":"notRecognised","detail":"Ruby (Gemfile)"}"#));
        let answer = bench.run_command("gem --version", None, false).unwrap();
        assert_eq!(answer.commands_left, 299);

        // What can prove nothing is not even tried.
        for (check, why) in [
            ("echo done", "build or test"),
            ("ruby --version", "build or test"),
            ("bundle exec rake test || true", "hide a failure"),
            ("bundle exec rake test | tail -5", "hide a failure"),
        ] {
            let refused = bench.submit(ruby(check));
            assert_eq!(refused["status"], "refused", "{check}");
            assert_eq!(refused["submissionsLeft"], 6);
            assert!(refused["reason"].as_str().unwrap().contains(why), "{check}");
        }
        let mut secret = ruby("bundle exec rake");
        secret["script"] = "export T=ghp_0123456789abcdef0123".into();
        assert!(
            bench.submit(secret)["reason"]
                .as_str()
                .unwrap()
                .contains("a token")
        );

        let refused = bench.submit(ruby("bundle exec rake wrong"));
        assert_eq!(refused["status"], "refused");
        assert_eq!(refused["submissionsLeft"], 5);
        assert!(refused["output"].as_str().unwrap().contains("it broke"));
        // Tests that fail are refused. Those still running after a while are
        // stopped and have shown enough; a build that does not end has not.
        let tested = |check: &str, test: &str| {
            let mut setup = ruby(check);
            setup["testCommand"] = test.into();
            setup["knownFailures"] = "tls_test: needs the real internet".into();
            bench.submit(setup)
        };
        let refused = tested("bundle exec rake build", "true");
        assert!(
            refused["reason"]
                .as_str()
                .unwrap()
                .starts_with("testCommand: ")
        );
        let refused = tested("bundle exec rake build", "bundle exec rake wrong");
        assert_eq!(refused["submissionsLeft"], 4);
        assert!(refused["output"].as_str().unwrap().contains("rake wrong"));
        let refused = bench.submit(ruby("rake runs forever"));
        assert_eq!(refused["submissionsLeft"], 3);
        assert_eq!(refused["status"], "refused");
        let accepted = tested("bundle exec rake test", "rake runs forever");
        assert_eq!(
            accepted,
            json!({"status": "accepted", "submissionsLeft": 2})
        );
        // Nothing more is taken.
        assert_eq!(
            bench.submit(ruby("bundle exec rake x"))["status"],
            "refused"
        );
        assert!(bench.run_command("ls", None, false).is_err());
    });
    assert_eq!(set_up["state"], "succeeded");
    assert_eq!(set_up["build"]["command"], "bundle exec rake test");
    assert_eq!(setting.automation()["state"], "ready");
    assert_eq!(setting.automation()["level"], "agent");
    assert!(setting.builds_here());
    let status = setting.status();
    assert_eq!(
        status["configuration"]["setupCommands"],
        json!(["bundle check"])
    );
    assert_eq!(status["cache"]["current"]["commit"], COMMIT);

    // The script ran as root of a container that saw the tracked branch only
    // as a copy; the trial was a run like any other.
    let cli = setting.run.cli.clone();
    let runs = cli.calls_of("run");
    let builders = runs
        .iter()
        .filter(|call| call.windows(2).any(|pair| pair == ["--user", "0:0"]))
        .collect::<Vec<_>>();
    assert!(!builders.is_empty());
    for call in &runs {
        assert!(!call.iter().any(|part| {
            part.contains("docker.sock")
                || part == "--privileged"
                || (part.contains("source=") && part.contains("checkout"))
                    && call.contains(&"0:0".to_owned())
        }));
    }
    let script = |call: &Vec<String>| call.last().unwrap().contains("apt-get install -y ruby");
    assert_eq!(
        cli.calls_of("exec").into_iter().filter(script).count(),
        1,
        "the image is the same in both submissions"
    );
    assert!(setting.does_nothing());

    // A lost image comes back without an agent.
    setting.engine(ENGINE);
    let set_up = setting.sets_up_with(no_agent);
    assert_eq!(set_up["state"], "succeeded");
    assert_eq!(setting.automation()["level"], "agent");
    // The same when the repository needs something else and it still works.
    setting.holds(&[&RUBY[..], &[("mix.exs", "")]].concat());
    assert_eq!(setting.sets_up_with(no_agent)["state"], "succeeded");

    // Whoever works there later knows what failed before.
    let claim = setting.run.claim("first");
    let plan = setting.run.plan(&claim);
    let prompt = plan.launch.delivered_prompt().unwrap();
    assert!(prompt.contains(r#""tls_test: needs the real internet""#));
    // And what worked, which is what the next one should run.
    assert!(prompt.contains(r#"{"command":"bundle exec rake test","step":"build"}"#));
    assert!(prompt.contains(r#"{"command":"rake runs forever","step":"test"}"#));
}

#[test]
fn an_agent_that_finds_nothing_leaves_the_usual_tools() {
    let mut setting = Setting::automatic();
    setting.has_agent(true);
    setting.holds(&RUBY);
    setting.engine(Engine {
        fails: "rake wrong",
        ..ENGINE
    });
    let set_up = setting.sets_up_with(|bench, _| {
        for left in (0..6).rev() {
            let refused = bench.submit(ruby("bundle exec rake wrong"));
            assert_eq!(refused["submissionsLeft"], left);
        }
        assert_eq!(bench.submit(ruby("rake"))["status"], "refused");
    });
    assert_eq!(set_up["failure"], "agentGaveUp");
    assert_eq!(set_up["step"], "agent");
    assert_eq!(setting.prepares(), [Source::General]);
    let status = setting.automation();
    assert_eq!(status["state"], "general");
    let last = &status["attempts"][1];
    assert_eq!(last["failure"], "agentGaveUp");
    assert!(last["output"].as_str().unwrap().contains("it broke"));
    // Not again for the same repository.
    assert!(setting.does_nothing());

    // One that just ends is no different.
    let mut setting = Setting::automatic();
    setting.has_agent(true);
    setting.holds(&RUBY);
    let set_up = setting.sets_up_with(|_, _| {});
    assert_eq!(set_up["failure"], "agentGaveUp");
}

#[test]
fn an_agent_that_appears_later_is_asked_then() {
    let mut setting = Setting::automatic();
    setting.has_agent(false);
    setting.holds(&RUBY);
    assert_eq!(setting.prepares(), [Source::General]);
    assert!(setting.does_nothing());
    setting.has_agent(true);
    let set_up = setting.sets_up_with(|bench, _| {
        bench.submit(ruby("bundle exec rake"));
    });
    assert_eq!(set_up["state"], "succeeded");
    assert_eq!(setting.automation()["level"], "agent");
}

#[test]
fn one_that_is_called_off_lets_its_agent_go() {
    let mut setting = Setting::automatic();
    setting.has_agent(true);
    setting.holds(&RUBY);
    let AutomaticStep::SetUp(plan) = setting.look() else {
        panic!("nothing began");
    };
    let cancelled = plan.cancellation();
    let run_id = plan.run_id().to_owned();
    let end = plan.run(|step| {
        assert_eq!(step, EnvironmentSetupStep::Agent);
        cancelled.cancel();
    });
    setting.finish(&run_id, end);
    assert_eq!(setting.status()["setUp"]["state"], "cancelled");
    assert_eq!(setting.prepares(), [Source::General]);
    let gone = setting.run.cli.calls_of("rm");
    assert!(!gone.is_empty());
}

/// `cargo test -p termloop-core --lib a_real_engine_repeats -- --ignored
/// --nocapture`
#[test]
#[ignore = "needs a Docker engine and the internet, and pulls buildpack-deps:bookworm"]
fn a_real_engine_repeats_what_an_agent_found_out() {
    const FILES: [(&str, &str); 2] = [
        ("Gemfile", "source 'https://rubygems.org'\ngem 'rake'\n"),
        ("Rakefile", "task(:test) { puts 'tests ran' }\n"),
    ];
    let mut setting = Setting::automatic();
    setting.has_agent(true);
    let _leaves = setting.on_this_engine(&FILES);

    let submission = |script: &str| {
        json!({
            "script": script,
            "environment": [{"name": "GEM_HOME", "value": "/home/termloop/gems"}],
            "fetchCommands": ["mkdir -p /cache/gems && cd /cache/gems && gem fetch rake -v 13.2.1"],
            "setupCommands": ["gem install --local ~/cache/gems/rake-13.2.1.gem"],
            "checkCommand": "~/gems/bin/rake test",
            "testCommand": "git describe --always && ~/gems/bin/rake test",
        })
    };
    let set_up = setting.sets_up_with(|bench, _| {
        let run = |command: &str| {
            let answer = bench.run_command(command, None, false).unwrap();
            println!("{command}: {:?}", answer.exit_code);
            (answer.exit_code, answer.output)
        };
        let (code, seen) = run("id -u && ls && touch /only-in-the-builder");
        assert_eq!(code, Some(0), "{seen}");
        assert!(seen.starts_with('0') && seen.contains("Rakefile"), "{seen}");
        let install = "apt-get update && apt-get install -y --no-install-recommends ruby";
        let (code, seen) = run(install);
        assert_eq!(code, Some(0), "{seen}");

        // It works where the agent tried it, and not in a clean container.
        let refused = bench.submit(submission("ls /only-in-the-builder"));
        println!("{refused}");
        assert_eq!(refused["status"], "refused");
        assert!(refused["output"].to_string().contains("No such file"));
        let accepted = bench.submit(submission(&format!("set -e\n{install}")));
        println!("{accepted}");
        assert_eq!(accepted["status"], "accepted");
    });
    assert_eq!(set_up["state"], "succeeded", "{set_up}");
    assert_eq!(setting.automation()["state"], "ready");
    println!("{}", setting.status());
}
