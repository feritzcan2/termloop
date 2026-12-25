use serde_json::json;

use super::sizing::{guess, sizing};
use super::*;
use crate::runtime::playbook_evaluation::environment_setup::files::SourceSize;
use crate::runtime::playbook_evaluation::run_container::images::EngineKind;

const NOW: u64 = 100 * DAY_MS;

fn machine(kind: EngineKind, memory_mb: u32) -> Option<EngineMachine> {
    Some(EngineMachine {
        kind,
        cpus: 8,
        memory_mb,
        free_disk_mb: None,
    })
}

fn project(id: &str, limit_mb: u32, expected_mb: u32) -> EngineProject {
    EngineProject {
        project_id: id.into(),
        limit_mb,
        proxy_mb: 0,
        expected_mb,
        measured: (expected_mb < limit_mb).then_some((expected_mb * 10 / 13, 5)),
    }
}

fn view(engine_mb: u32, projects: Vec<EngineProject>) -> ContainerEngineView {
    ContainerEngineView {
        machine: machine(EngineKind::DockerDesktop, engine_mb),
        computer_memory_mb: Some(65_536),
        jobs_at_once: 4,
        project_ids: projects.iter().map(|of| of.project_id.clone()).collect(),
        projects,
        ..ContainerEngineView::default()
    }
}

fn run(id: &str, project_id: &str, days_ago: u64) -> ContainerRunRecord {
    let finished = NOW - days_ago * DAY_MS;
    serde_json::from_value(json!({
        "id": id, "kind": "run", "projectId": project_id,
        "startedAtEpochMs": finished - 60_000, "finishedAtEpochMs": finished,
        "image": "node:22", "memoryLimitMb": 4096, "cpuLimit": 2,
        "diskLimitMb": 1024, "expectedMb": 4096, "engineMemoryMb": 7936,
        "commandCount": 2, "failedCommandCount": 1,
    }))
    .unwrap()
}

fn codes(capacity: &Value) -> Vec<&str> {
    let reasons = capacity["reasons"].as_array().unwrap().iter();
    reasons
        .map(|reason| reason["code"].as_str().unwrap())
        .collect()
}

fn need(per_run_mb: u32) -> Need {
    Need {
        basis: Basis::Measured,
        per_run_mb,
        reasons: vec![],
    }
}

#[test]
fn advice_fits_the_engine_and_the_computer() {
    let desktop = EngineKind::DockerDesktop;
    let advice = |per_run, kind, engine, computer| {
        let advice = sizing(need(per_run), machine(kind, engine), Some(computer), 4);
        (
            advice.recommended_mb,
            advice.runs_that_fit,
            advice.larger_computer_needed,
        )
    };
    let gb = 1_024;
    // The case of the brief: 3.4 GB for each of four.
    assert_eq!(
        advice(3_482, desktop, 7_936, 32 * gb),
        (Some(16 * gb), Some(4), false)
    );
    let another = EngineKind::VirtualMachine;
    assert_eq!(
        advice(3_482, another, 7_936, 32 * gb),
        (Some(16 * gb), Some(4), false)
    );
    // Enough already, and nothing to set again once it was followed.
    assert_eq!(
        advice(3_482, desktop, 15_900, 32 * gb),
        (None, Some(4), false)
    );
    assert_eq!(
        advice(3_840, desktop, 17_600, 32 * gb),
        (None, Some(4), false)
    );
    // The server keeps 40 % of a larger computer and 4 GB of a small one.
    assert_eq!(
        advice(4 * gb, desktop, 4 * gb, 16 * gb),
        (Some(9 * gb), Some(2), true)
    );
    assert_eq!(
        advice(4 * gb, desktop, 2 * gb, 8 * gb),
        (Some(4 * gb), Some(0), true)
    );
    // It has what the computer can give.
    assert_eq!(
        advice(4 * gb, desktop, 9 * gb - 280, 16 * gb),
        (None, Some(2), true)
    );
    // Linux without a virtual machine: there is nothing to set.
    assert_eq!(
        advice(4 * gb, EngineKind::NativeLinux, 16 * gb, 16 * gb),
        (None, Some(3), true)
    );
    let unknown = sizing(need(4 * gb), None, None, 4);
    assert_eq!(unknown.engine_kind, EngineKind::Unknown);
    assert_eq!(
        (unknown.recommended_mb, unknown.engine_memory_mb),
        (Some(18 * gb), None)
    );
    assert_eq!((unknown.one_run_mb, unknown.all_runs_mb), (4_608, 16_896));
}

#[test]
fn a_project_is_sized_by_what_there_is_to_build() {
    let mut size = SourceSize::default();
    size.add("package.json", 1_000);
    size.add("clients/web/package.json", 1_000);
    size.add("modules/core/Cargo.toml", 1_000);
    size.add("api/go.mod", 1_000);
    size.add("node_modules/left/package.json", 1_000);
    size.add("video.mp4", 80_000_000);
    assert_eq!((size.packages, size.crates, size.modules), (2, 1, 1));
    assert_eq!(size.source_bytes, 4_000);
    let small = guess(8_192, ["Rust", "Node.js"], Some(&size));
    assert_eq!((small.per_run_mb, small.basis), (4_096, Basis::ProjectSize));
    assert_eq!(
        json!(small.reasons),
        json!([
            {"code": "language", "name": "Rust"},
            {"code": "language", "name": "Node.js"},
            {"code": "packages", "count": 2},
            {"code": "crates", "count": 1},
            {"code": "modules", "count": 1},
            {"code": "sourceSize", "mb": 1},
        ])
    );
    size.crates = 60;
    assert_eq!(guess(8_192, ["Rust"], Some(&size)).per_run_mb, 8_192);
    size.source_bytes = 900 * 1_048_576;
    assert_eq!(guess(8_192, ["Rust"], Some(&size)).per_run_mb, 12_288);
    // Not read: what the language may want.
    assert_eq!(guess(8_192, ["Rust"], None).per_run_mb, 8_192);
}

#[test]
fn a_warning_comes_with_its_reasons_and_goes_by_itself() {
    let none = capacity::of(&view(7_936, vec![]), &[], NOW);
    assert_eq!(none, json!({ "state": "unknown", "reasons": [] }));
    let mut unknown = view(7_936, vec![project("payments", 4_096, 4_096)]);
    unknown.machine = None;
    assert_eq!(capacity::of(&unknown, &[], NOW)["state"], "unknown");

    // Limits larger than the engine say nothing while no command needs it.
    let guessed = view(2_048, vec![project("payments", 4_096, 4_096)]);
    let state = capacity::of(&guessed, &[], NOW);
    assert_eq!(state["state"], "ok");

    let fine = view(7_936, vec![project("payments", 4_096, 3_400)]);
    let state = capacity::of(&fine, &[run("a", "payments", 0)], NOW);
    assert_eq!(
        (state["state"].as_str(), codes(&state).len()),
        (Some("ok"), 0)
    );
    assert_eq!(state["sizing"]["basis"], "measured");

    let waited = ContainerRunRecord {
        waited: Some((300_000, "engineMemory".into())),
        ..run("a", "payments", 1)
    };
    // Not worth a word.
    let shortly = ContainerRunRecord {
        waited: Some((30_000, "engineMemory".into())),
        ..run("b", "payments", 1)
    };
    let runs = [waited, shortly];
    let state = capacity::of(&fine, &runs, NOW);
    assert_eq!(state["state"], "tight");
    assert_eq!(codes(&state), ["waitedForMemory"]);
    assert_eq!(state["reasons"][0]["count"], 1);
    assert_eq!(state["reasons"][0]["waitedMs"], 300_000);
    assert_eq!(state["reasons"][0]["waitingNow"], 0);
    // A larger engine, or a week without it, and it is gone.
    let larger = view(15_900, fine.projects.clone());
    assert_eq!(capacity::of(&larger, &runs, NOW)["state"], "ok");
    assert_eq!(capacity::of(&fine, &runs, NOW + 7 * DAY_MS)["state"], "ok");
    // A Project that left counts no more.
    let left = view(7_936, vec![project("shop", 4_096, 3_400)]);
    assert_eq!(capacity::of(&left, &runs, NOW)["state"], "ok");

    let mut waiting = view(7_936, vec![project("payments", 4_096, 3_400)]);
    let since = |at| RunMeasure {
        waiting_since_epoch_ms: Some(at),
        ..RunMeasure::default()
    };
    waiting.at_work = vec![
        (run("a", "payments", 0), since(NOW - 120_000)),
        (run("b", "payments", 0), since(NOW - 5_000)),
    ];
    let state = capacity::of(&waiting, &[], NOW);
    assert_eq!(state["reasons"][0]["waitingNow"], 1);
}

#[test]
fn a_run_killed_for_memory_blames_the_limit_or_the_engine() {
    let killed = |peak, used| ContainerRunRecord {
        killed_for_memory: Some(true),
        memory_peak_mb: Some(peak),
        engine_used_peak_mb: Some(used),
        ..run("a", "payments", 1)
    };
    let roomy = view(7_936, vec![project("payments", 4_096, 4_096)]);
    // At its own limit, or on the way there between two looks. That the
    // engine was full as well does not matter then.
    for runs in [
        [killed(4_000, 4_100)],
        [killed(1_000, 1_100)],
        [killed(4_000, 7_800)],
    ] {
        let state = capacity::of(&roomy, &runs, NOW);
        assert_eq!(state["state"], "tight");
        assert_eq!(codes(&state), ["limitTooLow"]);
        assert_eq!(state["reasons"][0]["limitMb"], 4_096);
        assert_eq!(state["reasons"][0]["neededMb"], 6_144);
        assert_eq!(state["reasons"][0]["killedCount"], 1);
        assert_eq!(state["sizing"]["perRunMb"], 6_144);
        assert_eq!(state["sizing"]["basis"], "measured");
        // What the raised limit needs no longer fits this engine.
        let small = view(6_000, roomy.projects.clone());
        let state = capacity::of(&small, &runs, NOW);
        assert_eq!(state["state"], "tooSmall");
        assert_eq!(codes(&state), ["runDoesNotFit", "limitTooLow"]);
        assert_eq!(state["reasons"][0]["neededMb"], 6_144);
        // The Project was given more since.
        let raised = view(7_936, vec![project("payments", 6_144, 6_144)]);
        assert_eq!(capacity::of(&raised, &runs, NOW)["state"], "ok");
    }
    // Reached and not killed: the limit is low all the same.
    let reached = ContainerRunRecord {
        killed_for_memory: Some(false),
        ..killed(4_000, 4_100)
    };
    let state = capacity::of(&roomy, &[reached], NOW);
    assert_eq!(codes(&state), ["limitTooLow"]);
    assert!(state["reasons"][0].get("killedCount").is_none());

    // Far from its limit while the engine had nothing left: the engine.
    let runs = [killed(2_000, 7_700)];
    let state = capacity::of(&roomy, &runs, NOW);
    assert_eq!(state["state"], "tooSmall");
    assert_eq!(codes(&state), ["killedForMemory"]);
    assert_eq!(state["sizing"]["perRunMb"], 4_096);
    let larger = view(15_900, roomy.projects.clone());
    assert_eq!(capacity::of(&larger, &runs, NOW)["state"], "ok");

    // The limit is all this engine has: only a larger one helps, whether the
    // run reached it or others had a part of the memory.
    let whole = view(7_936, vec![project("payments", 7_168, 7_168)]);
    let killed_in_whole = |peak, used| ContainerRunRecord {
        memory_limit_mb: 7_168,
        ..killed(peak, used)
    };
    for (run, code) in [
        (killed_in_whole(7_100, 7_200), None),
        (killed_in_whole(3_000, 3_100), None),
        (killed_in_whole(4_000, 7_800), Some("killedForMemory")),
    ] {
        let state = capacity::of(&whole, &[run], NOW);
        assert_eq!(state["state"], "tooSmall");
        let expected = code.into_iter().chain(["runDoesNotFit"]);
        assert_eq!(codes(&state), expected.collect::<Vec<_>>());
        for reason in state["reasons"].as_array().unwrap() {
            assert_eq!(reason["projectIds"], json!(["payments"]));
        }
        // From here an admin is offered a larger engine.
        assert_eq!(state["sizing"]["perRunMb"], 10_752);
        assert!(state["sizing"]["recommendedMb"].as_u64().unwrap() > 7_936);
    }

    let mut full = view(7_936, vec![project("payments", 4_096, 3_400)]);
    full.machine.as_mut().unwrap().free_disk_mb = Some(2_000);
    assert_eq!(codes(&capacity::of(&full, &[], NOW)), ["diskLow"]);
}

fn state_directory() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "termloop-container-engine-{}",
        termloop_platform::generate_opaque_id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn the_report_shows_what_is_at_work_before_what_is_over() {
    let root = state_directory();
    let watch = ContainerEngineWatch::new(&root);
    let mut view = view(7_936, vec![project("payments", 4_096, 3_400)]);
    watch.with(NOW, |history| {
        for (id, project, days) in [
            ("old", "payments", 3),
            ("gone", "shop", 2),
            ("new", "payments", 1),
        ] {
            history.add_run(run(id, project, days), vec![], NOW);
        }
    });
    view.at_work = vec![(run("working", "payments", 0), RunMeasure::default())];
    let report = watch.report(&view, ServerHealthSpan::Week, NOW);
    let ids = report["runs"].as_array().unwrap().iter();
    assert_eq!(
        ids.map(|run| run["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["working", "new", "old"]
    );
    assert!(report["runs"][0].get("finishedAtEpochMs").is_none());
    assert_eq!(report["projects"][0]["expectedMb"], 3_400);
    // What an earlier server kept is there again.
    let again = ContainerEngineWatch::new(&root);
    assert_eq!(again.runs(NOW).len(), 3);
    again.keep(vec![], vec![], &view.project_ids, NOW);
    assert_eq!(again.runs(NOW).len(), 2);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_warning_is_kept_without_secrets_and_paths() {
    let root = state_directory();
    let watch = ContainerEngineWatch::new(&root);
    watch.keep_warning(
        &format!(
            "bind /Users/dana/key: \"{}/runs/a\" is missing (https://docs.docker.com/go)",
            root.display()
        ),
        NOW,
    );
    watch.keep_warning("denied ghp_abcdefghijklmnopqrstuvwxyz0123456789", NOW);
    let texts = watch.with(NOW, |history| {
        let warnings = history.warnings().iter();
        warnings
            .map(|warning| warning.text.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        texts[0],
        "bind (path) \"(state folder)/runs/a\" is missing (https://docs.docker.com/go)"
    );
    assert!(!texts[1].contains("ghp_"));
    std::fs::remove_dir_all(root).unwrap();
}
