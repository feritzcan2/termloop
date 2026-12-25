//! A setup whose command was killed for want of memory.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::runtime::playbook_evaluation::run_container::ContainerCli;

/// An engine that kills the first `kills` tries of what holds `victim`.
fn killing(setting: &mut Setting, victim: &'static str, kills: usize) -> Arc<AtomicUsize> {
    let usual = setting.run.cli.clone();
    let tries = Arc::new(AtomicUsize::new(0));
    let counted = tries.clone();
    let cli = FakeCli::new(move |call| {
        let all = call.join(" ");
        if call[0] == "exec" && all.contains(victim) {
            let is_killed = counted.fetch_add(1, Ordering::SeqCst) < kills;
            return exited(if is_killed { 137 } else { 0 }, "");
        }
        if all.contains("OOMKilled") {
            return exited(0, "true\n");
        }
        if all.contains("processes before <\"$1\"") {
            return exited(0, "0 1\n");
        }
        // It cannot be told that nothing changed.
        usual.call(call, std::time::Duration::from_secs(1), 1_024)
    });
    setting
        .run
        .runtime
        .configure_run_containers(Arc::new(ContainerRuntime::with_cli(
            ContainerProgram::Docker,
            &setting.run.root,
            cli.clone(),
        )));
    setting.run.cli = cli;
    tries
}

#[test]
fn it_begins_once_more_from_a_clean_state() {
    for victim in ["--store-dir /cache/pnpm", "pnpm run build"] {
        let mut setting = Setting::new();
        let tries = killing(&mut setting, victim, 1);
        assert!(setting.set_up(), "{victim}");
        assert_eq!(tries.load(Ordering::SeqCst), 2, "{victim}");
        let build = &setting.status()["setUp"]["build"];
        assert_eq!(build["outcome"], "succeeded", "{victim}");
        // The half filled cache went before the second one was made.
        let volumes = setting.run.cli.calls_of("volume");
        let of = |verb: &str| {
            let is_cache =
                |call: &&Vec<String>| call[1] == verb && call.last().unwrap().ends_with("-cache");
            volumes.iter().filter(is_cache).count()
        };
        assert_eq!((of("create"), of("rm")), (2, 1), "{victim}");
    }
}

#[test]
fn it_begins_only_once_more() {
    let mut setting = Setting::new();
    let tries = killing(&mut setting, "--store-dir /cache/pnpm", usize::MAX);
    assert!(!setting.set_up());
    assert_eq!(tries.load(Ordering::SeqCst), 2);
    assert_eq!(setting.status()["setUp"]["failure"], "cacheFailed");
}
