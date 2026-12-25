use std::sync::atomic::Ordering;

use super::*;
use crate::runtime::playbook_evaluation::run_container::shown::{FRESH_FOR, PATIENCE};

#[test]
fn a_page_never_waits_for_a_busy_engine_once_it_was_seen() {
    let folders = Folders::new();
    let busy = Arc::new(Mutex::new(()));
    let engine = Arc::clone(&busy);
    let cli = FakeCli::new(move |_| {
        drop(lock(&engine));
        exited(0, "29.0.0")
    });
    let runtime = runtime(&folders, cli.clone());
    let seen = runtime.shown_engine();
    assert_eq!(seen.0, ContainerRuntimeState::Available);
    let calls = || cli.calls.lock().unwrap().len();
    let first = calls();
    assert_eq!(runtime.shown_engine(), seen);
    assert_eq!(calls(), first, "a fresh look is used again");

    let long_ago = Instant::now().checked_sub(FRESH_FOR * 2).unwrap();
    *lock(&runtime.shown.last) = Some((long_ago, seen));
    runtime.forget_availability();
    let held = lock(&busy);
    assert_eq!(runtime.shown_engine(), seen);
    let asked = Instant::now();
    assert_eq!(runtime.shown_engine(), seen);
    assert!(asked.elapsed() < PATIENCE, "only one looks at a time");
    drop(held);
    while runtime.shown.looking.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(runtime.last_shown().unwrap().0 > long_ago);
}
