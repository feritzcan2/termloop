//! What pages show of the engine. An engine that is busy with a build answers
//! late, and no page may wait for that: they get what was last seen.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::proxy::AllowListState;
use super::{ContainerRuntime, ContainerRuntimeState, lock};

pub(super) const FRESH_FOR: Duration = Duration::from_secs(10);
/// How long a page waits for a newer look when an older one is known.
pub(super) const PATIENCE: Duration = Duration::from_secs(1);

/// The engine, and whether it can hold runs to an allow-list when it answers.
pub type ShownEngine = (ContainerRuntimeState, Option<AllowListState>);

#[derive(Default)]
pub(super) struct Shown {
    pub(super) last: Mutex<Option<(Instant, ShownEngine)>>,
    pub(super) looking: AtomicBool,
    /// Those who wait for the very first look share it.
    first: Mutex<()>,
}

impl ContainerRuntime {
    /// For display only; what starts a container asks the engine itself.
    /// Blocking: long for the first look, else about a second.
    pub fn shown_engine(self: &Arc<Self>) -> ShownEngine {
        let Some((at, seen)) = self.last_shown() else {
            let _first = lock(&self.shown.first);
            return match self.last_shown() {
                Some((_, seen)) => seen,
                None => self.look_for_pages(),
            };
        };
        if at.elapsed() < FRESH_FOR || self.shown.looking.swap(true, Ordering::AcqRel) {
            return seen;
        }
        let (answer, newer) = mpsc::channel();
        let runtime = Arc::clone(self);
        std::thread::spawn(move || {
            let seen = runtime.look_for_pages();
            runtime.shown.looking.store(false, Ordering::Release);
            // Whoever asked may have left with the older answer.
            let _ = answer.send(seen);
        });
        newer.recv_timeout(PATIENCE).unwrap_or(seen)
    }

    pub(super) fn last_shown(&self) -> Option<(Instant, ShownEngine)> {
        *lock(&self.shown.last)
    }

    fn look_for_pages(&self) -> ShownEngine {
        let state = self.availability();
        let seen = (
            state,
            (state == ContainerRuntimeState::Available).then(|| self.allow_list_state()),
        );
        *lock(&self.shown.last) = Some((Instant::now(), seen));
        seen
    }
}
