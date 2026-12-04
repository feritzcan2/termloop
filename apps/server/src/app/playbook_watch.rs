//! Runs the two Core-owned Playbook waits that need no model: reading the
//! watched thing a waiting step names, and handing a step's "on enter"
//! instruction to its Task Agent. Core plans both under its lock; the reads
//! and resumes happen here, outside it.

use std::collections::HashSet;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use std::sync::atomic::Ordering;
use termloop_contract::current::ProjectionTopic;
use termloop_core::companion_integrations::playbook_watch::{
    PlaybookOnEnterDelivery, WATCH_COMMAND_TIMEOUT,
};
use termloop_core::companion_integrations::steward::AgentMessageDelivery;

use super::AppState;
use super::invalidation::InvalidationRequest;

/// How often the loop plans watch reads and due "on enter" instructions.
const PASS_INTERVAL: Duration = Duration::from_secs(30);
/// How long one "on enter" instruction waits for a resumed Agent.
const RESUME_DELIVERY_ATTEMPTS: u32 = 90;
const RESUME_DELIVERY_INTERVAL: Duration = Duration::from_secs(1);

/// The most watch reads run at once.
const CONCURRENT_WATCH_READS: usize = 4;

pub(super) async fn run(state: AppState) {
    // Slow watch reads never hold back a due "on enter" instruction.
    let on_enter_state = state.clone();
    tokio::spawn(async move {
        let resuming: Arc<StdMutex<HashSet<PlaybookOnEnterDelivery>>> = Arc::default();
        loop {
            tokio::time::sleep(PASS_INTERVAL).await;
            deliver_on_enter(&on_enter_state, &resuming).await;
        }
    });
    loop {
        tokio::time::sleep(PASS_INTERVAL).await;
        read_watches(&state).await;
    }
}

async fn read_watches(state: &AppState) {
    let (pruned, probes) = {
        let mut core = state.core.lock().await;
        let now = termloop_platform::current_epoch_ms();
        // A watch no step names any more is dropped without asking anyone.
        let pruned = core.prune_unused_playbook_watches(now);
        (pruned, core.plan_playbook_watches(now))
    };
    if pruned {
        invalidate(state, vec![ProjectionTopic::Playbook]).await;
    }
    if probes.is_empty() {
        return;
    }
    let permits = Arc::new(tokio::sync::Semaphore::new(CONCURRENT_WATCH_READS));
    let mut reads = tokio::task::JoinSet::new();
    for probe in probes {
        let permits = permits.clone();
        reads.spawn(async move {
            let _permit = permits.acquire_owned().await.ok()?;
            // A read that outlives its own timeout is abandoned, never awaited.
            match tokio::time::timeout(
                WATCH_COMMAND_TIMEOUT + Duration::from_secs(5),
                tokio::task::spawn_blocking(move || probe.observe()),
            )
            .await
            {
                Ok(Ok(observation)) => Some(observation),
                Ok(Err(error)) => {
                    tracing::warn!(%error, "Playbook watch read panicked");
                    None
                }
                Err(_) => {
                    tracing::warn!("Playbook watch read timed out");
                    None
                }
            }
        });
    }
    let mut observations = Vec::new();
    while let Some(read) = reads.join_next().await {
        if let Ok(Some(observation)) = read {
            observations.push(observation);
        }
    }
    let nudged = {
        let mut core = state.core.lock().await;
        core.apply_playbook_watch_observations(observations, termloop_platform::current_epoch_ms())
    };
    if nudged {
        invalidate(state, vec![ProjectionTopic::Playbook]).await;
        state.tracker_runtime_wake.notify_one();
    }
}

async fn deliver_on_enter(
    state: &AppState,
    resuming: &Arc<StdMutex<HashSet<PlaybookOnEnterDelivery>>>,
) {
    let due = {
        let core = state.core.lock().await;
        core.due_playbook_on_enter_deliveries(termloop_platform::current_epoch_ms())
    };
    for delivery in due {
        let Some(session_id) = delivery.session_id.clone() else {
            continue;
        };
        if resuming
            .lock()
            .expect("on-enter resume set")
            .contains(&delivery)
        {
            continue;
        }
        let attempt = {
            let mut core = state.core.lock().await;
            core.deliver_playbook_on_enter(&delivery, termloop_platform::current_epoch_ms())
        };
        match attempt {
            Ok(AgentMessageDelivery::Submitting) => invalidate_delivered(state).await,
            Ok(AgentMessageDelivery::ResumeFirst)
            | Err(termloop_core::CoreError::ConversationBusy) => {
                resuming
                    .lock()
                    .expect("on-enter resume set")
                    .insert(delivery.clone());
                let state = state.clone();
                let resuming = resuming.clone();
                tokio::spawn(async move {
                    super::control::resume_agent_for_delivery(&session_id, &state).await;
                    for _ in 0..RESUME_DELIVERY_ATTEMPTS {
                        tokio::time::sleep(RESUME_DELIVERY_INTERVAL).await;
                        let attempt = state.core.lock().await.deliver_playbook_on_enter(
                            &delivery,
                            termloop_platform::current_epoch_ms(),
                        );
                        match attempt {
                            Ok(AgentMessageDelivery::Submitting) => {
                                invalidate_delivered(&state).await;
                                break;
                            }
                            Ok(AgentMessageDelivery::ResumeFirst)
                            | Err(termloop_core::CoreError::ConversationBusy) => continue,
                            Err(error) => {
                                tracing::warn!(%error, "Playbook on-enter instruction not delivered");
                                break;
                            }
                        }
                    }
                    resuming
                        .lock()
                        .expect("on-enter resume set")
                        .remove(&delivery);
                });
            }
            Err(termloop_core::CoreError::TrackerReportStale) => {}
            Err(error) => {
                tracing::warn!(%error, "Playbook on-enter instruction not delivered");
            }
        }
    }
}

/// A delivered instruction changes the Task's step, Steward, and Task views.
async fn invalidate_delivered(state: &AppState) {
    invalidate(
        state,
        vec![
            ProjectionTopic::Playbook,
            ProjectionTopic::Steward,
            ProjectionTopic::Task,
        ],
    )
    .await;
}

async fn invalidate(state: &AppState, topics: Vec<ProjectionTopic>) {
    let state_revision = state.core.lock().await.state_revision();
    super::invalidation::queue_invalidation(
        &state.invalidation_requests,
        InvalidationRequest {
            topics,
            state_revision,
            observation_sequence: state.observation_sequence.load(Ordering::Relaxed),
        },
    )
    .await;
}
