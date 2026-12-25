//! What people see of a setup's agent, in the list of runs and while it works.

use std::sync::atomic::AtomicBool;

use super::agent::ruby;
use super::automation::RUBY;
use super::*;
use crate::RunWatch;

fn listed(runtime: &mut CoreRuntime, for_admin: bool) -> Value {
    let answer = runtime.agent_runs("agentRun.list", json!({}), for_admin);
    answer.unwrap()
}

fn read(runtime: &mut CoreRuntime, project: &str, id: &Value, for_admin: bool) -> Value {
    let params = json!({ "projectId": project, "kind": "setup", "id": id });
    let answer = runtime.agent_runs("agentRun.get", params, for_admin);
    answer.unwrap()
}

#[test]
fn a_setups_agent_is_a_run_that_can_be_followed() {
    let mut setting = Setting::automatic();
    setting.run.runtime.keep_run_history(true);
    setting.has_agent(true);
    setting.holds(&RUBY);
    setting.engine(Engine {
        fails: "rake wrong",
        ..ENGINE
    });
    let project = setting.run.project.clone();
    let mut watch = RunWatch::default();
    let mut id = Value::Null;
    let look = |watch: &mut RunWatch, runtime: &mut CoreRuntime| {
        let looked = watch.look(runtime.runs_at_work(), &AtomicBool::new(false));
        runtime.keep_ended_run_activities(looked.ended);
        looked.changed
    };
    let set_up = setting.sets_up_seen(|runtime, bench, _| {
        let run = listed(runtime, true)["current"][0].clone();
        assert_eq!(
            (&run["kind"], &run["result"]),
            (&json!("setup"), &json!("running"))
        );
        assert_eq!(run["agentName"], "Environment setup");
        assert!(run.get("now").is_none());
        id = run["id"].clone();
        let status = runtime.environment_set_up_status(&project).unwrap();
        assert_eq!(status["agentRunId"], id);
        assert!(status.get("agentRun").is_none());

        bench.run_command("gem --version", None, false).unwrap();
        assert!(look(&mut watch, runtime) && !look(&mut watch, runtime));
        bench.submit(ruby("bundle exec rake wrong"));
        bench.submit(ruby("bundle exec rake test"));
        assert!(look(&mut watch, runtime));
        let seen = read(runtime, &project, &id, true);
        assert_eq!(
            seen["commands"],
            json!({"ran": 1, "failed": 0, "lastExitCode": 0})
        );
        let entries = seen["activity"]["entries"].as_array().unwrap();
        // Not what the server ran itself.
        assert_eq!(entries.len(), 3, "{entries:?}");
        assert_eq!(
            (&entries[0]["text"], &entries[0]["exitCode"]),
            (&json!("gem --version"), &json!(0))
        );
        assert_eq!(entries[1]["answer"], "refused");
        assert!(entries[1]["output"].as_str().unwrap().contains("it broke"));
        assert_eq!(entries[2]["answer"], "accepted");
        assert_eq!(entries[2]["text"], "bundle exec rake test");
    });
    assert_eq!(set_up["state"], "succeeded");
    assert_eq!(set_up["agentRunId"], id);
    let runtime = &mut setting.run.runtime;
    // Also between the end and the next look.
    for _ in 0..2 {
        let seen = read(runtime, &project, &id, true);
        assert_eq!(
            (&seen["run"]["result"], &seen["run"]["outcome"]),
            (&json!("yes"), &json!("done"))
        );
        assert_eq!(seen["activity"]["entries"].as_array().unwrap().len(), 3);
        assert_eq!(seen["commands"]["ran"], 1);
        look(&mut watch, runtime);
    }
    // Everybody else sees that it ran and how it ended.
    let seen = read(runtime, &project, &id, false);
    assert!(seen.get("activity").is_none());
    assert_eq!(seen["run"]["outcome"], "done");
    assert_eq!(listed(runtime, false)["entries"][0]["id"], id);
}

#[test]
fn a_viewer_sees_that_a_command_runs_but_not_which() {
    let mut setting = Setting::automatic();
    setting.run.runtime.keep_run_history(true);
    setting.has_agent(true);
    setting.holds(&RUBY);
    let project = setting.run.project.clone();
    let set_up = setting.sets_up_seen(|runtime, _, _| {
        let run_id = listed(runtime, true)["current"][0]["id"].clone();
        let journals = runtime.playbook_evaluation.journals().clone();
        journals.command_begins(run_id.as_str().unwrap(), "bundle install");
        for (for_admin, command) in [(true, json!("bundle install")), (false, Value::Null)] {
            let listed = listed(runtime, for_admin)["current"][0]["now"].clone();
            let read = read(runtime, &project, &run_id, for_admin)["run"]["now"].clone();
            for now in [listed, read] {
                assert_eq!(
                    (&now["kind"], &now["command"]),
                    (&json!("command"), &command)
                );
                assert!(now["sinceEpochMs"].is_u64());
            }
        }
        // Nobody who asks another way gets more than a viewer.
        let answer = runtime.handle("agentRun.list", json!({})).unwrap();
        assert!(answer["current"][0]["now"].get("command").is_none());
    });
    assert_eq!(set_up["failure"], "agentGaveUp");
    let first = set_up["agentRunId"].clone();
    let attempts = setting.automation()["attempts"].clone();
    assert!(attempts[0].get("agentRunId").is_none());
    assert_eq!(attempts[1]["agentRunId"], first);
    let runtime = &mut setting.run.runtime;
    let seen = read(runtime, &project, &first, false);
    assert_eq!(
        (&seen["run"]["result"], &seen["run"]["outcome"]),
        (&json!("failed"), &json!("failed"))
    );
    assert_eq!(seen["detail"], "The agent found no way that works.");

    // It stays in the list after the next setup, which is no agent's.
    setting.prepares();
    assert!(setting.status()["setUp"].get("agentRunId").is_none());
    let entries = listed(&mut setting.run.runtime, true)["entries"].clone();
    let runs = entries.as_array().unwrap().iter();
    let ids = runs.map(|run| run["id"].clone()).collect::<Vec<_>>();
    assert_eq!(ids, [first]);
}
