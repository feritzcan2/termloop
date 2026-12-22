//! Carries out what Playbook steps do once they are answered.

use termloop_core::PLAYBOOK_ACTIONS_PER_ROUND_MAX;
use tokio::time::Duration;

use super::AppState;

const TICK: Duration = Duration::from_secs(30);

/// One action at a time: planned and recorded under the core lock, carried
/// out with no lock held, settled under it again. Rounds never overlap, and a
/// round with nothing due touches nothing.
pub(super) async fn run(state: AppState) {
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let before = state.core.lock().await.state_revision();
        for _ in 0..PLAYBOOK_ACTIONS_PER_ROUND_MAX {
            let planned = state
                .core
                .lock()
                .await
                .plan_next_playbook_action(super::current_epoch_ms());
            let Some(plan) = planned else { break };
            let plan = std::sync::Arc::new(plan);
            let outcome = tokio::task::spawn_blocking({
                let plan = plan.clone();
                move || plan.execute()
            })
            .await
            .unwrap_or_else(|_| plan.abandoned());
            state.core.lock().await.settle_playbook_action(
                &plan,
                outcome,
                super::current_epoch_ms(),
            );
        }
        if state.core.lock().await.state_revision() != before {
            super::playbook_fixer::invalidate(&state).await;
        }
    }
}
