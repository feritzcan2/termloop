//! Looks at what a Teams server's containers use, keeps it, and tells whether
//! the engine is big enough. A Desktop daemon does none of it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use termloop_contract::current::{
    ContainerAssistantProposalParams, ContainerEngineGetParams, ProjectionTopic,
};
use termloop_core::{
    ContainerEngineView, ContainerEngineWatch, ContainerRuntime, ContainerRuntimeState, CoreError,
    PlaybookDecisionActor, ServerHealthSpan,
};
use termloop_platform::current_epoch_ms;

use super::AppState;

/// The one tool with which its agent answers.
pub(super) const REPLY_TOOL: &str = "container_help_reply";

/// Often enough to see the peak of a build.
const RUNS_EVERY: Duration = Duration::from_secs(5);
/// How much memory the engine has changes only when somebody changes it.
const ENGINE_EVERY: Duration = Duration::from_secs(2 * 60);
const MISSING_ENGINE_EVERY: Duration = Duration::from_secs(15);

pub(super) fn watch(state: &AppState) {
    let state = state.clone();
    tokio::spawn(async move {
        let engine = state.container_engine.clone();
        let earlier = blocking(move || {
            let now = current_epoch_ms();
            (engine.runs(now), engine.recent_commands(now))
        });
        if let Some((runs, commands)) = earlier.await {
            state
                .core
                .lock()
                .await
                .learn_container_runs(&runs, &commands);
        }
        tokio::spawn(watch_engine(state.clone()));
        loop {
            measure_runs(&state).await;
            tokio::time::sleep(RUNS_EVERY).await;
        }
    });
}

pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let worked = tokio::task::spawn_blocking(work).await;
    worked
        .inspect_err(|error| tracing::warn!(%error, "a look at the container engine failed"))
        .ok()
}

async fn view_of(state: &AppState) -> ContainerEngineView {
    let (mut view, containers) = {
        let core = state.core.lock().await;
        (core.container_engine_view(), core.run_containers())
    };
    view.runtime = Some(runtime_state(containers, state).await);
    view
}

/// Whether the engine can be used now. The last answer is reused for a few
/// seconds.
async fn runtime_state(
    containers: Option<Arc<ContainerRuntime>>,
    state: &AppState,
) -> ContainerRuntimeState {
    let Some(containers) = containers else {
        return ContainerRuntimeState::ProgramMissing;
    };
    let resize = state.engine_resize.clone();
    let asked = blocking(move || match resize {
        Some(resize) => resize.runtime_state(&containers),
        None => containers.availability(),
    });
    asked
        .await
        .unwrap_or(ContainerRuntimeState::EngineNotAnswering)
}

/// Measures what runs, and keeps what ended since the last time.
async fn measure_runs(state: &AppState) {
    let (containers, view, ended) = {
        let mut core = state.core.lock().await;
        let ended = core.take_ended_container_runs();
        (core.run_containers(), core.container_engine_view(), ended)
    };
    let Some(containers) = containers else {
        return;
    };
    let engine = state.container_engine.clone();
    blocking(move || {
        let now = current_epoch_ms();
        let points = containers.sample_runs(view.engine_memory_mb(), now);
        engine.keep(ended, points, view.project_ids(), now);
    })
    .await;
}

async fn watch_engine(state: AppState) {
    let mut told = None;
    loop {
        let containers = state.core.lock().await.used_run_containers();
        if let Some(containers) = containers {
            super::engine_resize::look(&state, containers).await;
        }
        let view = view_of(&state).await;
        let is_available = view.runtime == Some(ContainerRuntimeState::Available);
        let engine = state.container_engine.clone();
        let warning = blocking(move || warning_in(&engine, &view)).await;
        // Clients read it again only when it says something else.
        if warning.is_some() && warning != told {
            if told.is_some() {
                let topics = vec![ProjectionTopic::Project];
                super::playbook_run_command::invalidate(&state, topics).await;
            }
            told = warning;
        }
        // Somebody may be starting it right now.
        let every = if is_available {
            ENGINE_EVERY
        } else {
            MISSING_ENGINE_EVERY
        };
        tokio::time::sleep(every).await;
    }
}

/// What the warning says, without the numbers that change all the time.
fn warning_in(engine: &ContainerEngineWatch, view: &ContainerEngineView) -> Value {
    let capacity = engine.capacity(view, current_epoch_ms());
    let reasons = capacity["reasons"].as_array().into_iter().flatten();
    let codes = reasons
        .map(|reason| json!([reason["code"], reason["projectIds"], reason["count"]]))
        .collect::<Vec<_>>();
    json!([
        capacity["runtime"],
        capacity["state"],
        codes,
        capacity["sizing"]
    ])
}

/// `containerEngine.capacity` and `containerEngine.get`.
pub(super) async fn read(
    method: &str,
    params: Value,
    state: &AppState,
) -> Result<Value, CoreError> {
    let span = if method == "containerEngine.get" {
        let params = serde_json::from_value::<ContainerEngineGetParams>(params)
            .expect("validated container engine params");
        Some(match params.span.as_str() {
            "week" => ServerHealthSpan::Week,
            _ => ServerHealthSpan::Day,
        })
    } else {
        None
    };
    let view = view_of(state).await;
    let limits = state.core.lock().await.run_limits_value();
    let engine: Arc<ContainerEngineWatch> = state.container_engine.clone();
    let resize = state.engine_resize.clone();
    blocking(move || match span {
        Some(span) => {
            let mut report = engine.report(&view, span, current_epoch_ms());
            report["limits"] = limits;
            if let Some(resize) = resize {
                report["resize"] = resize.value();
            }
            report
        }
        None => engine.capacity(&view, current_epoch_ms()),
    })
    .await
    .ok_or_else(|| CoreError::Terminal("reading the container engine's facts stopped".into()))
}

/// `containerEngine.setLimits`: the one setting for every Project's jobs.
pub(super) async fn set_limits(params: Value, state: &AppState) -> Result<Value, CoreError> {
    let answer = state.core.lock().await.set_run_limits(params)?;
    let topics = vec![ProjectionTopic::Project, ProjectionTopic::Playbook];
    super::playbook_run_command::invalidate(state, topics).await;
    state.tracker_runtime_wake.notify_one();
    Ok(answer)
}

/// `containerAssistant.*`. `actor` is who the connection belongs to.
pub(super) async fn assistant(
    method: &str,
    params: Value,
    actor: PlaybookDecisionActor,
    state: &AppState,
) -> Result<Value, CoreError> {
    if method == "containerAssistant.apply"
        && let Some(refused) = super::engine_resize::apply(&params, &actor, state).await?
    {
        return Ok(refused);
    }
    let mut core = state.core.lock().await;
    let mut warm_up = None;
    let answer = match method {
        "containerAssistant.get" => return Ok(core.get_container_assistant()),
        "containerAssistant.apply" => {
            let params = serde_json::from_value::<ContainerAssistantProposalParams>(params)
                .expect("validated container proposal params");
            let applied = core.apply_container_proposal(&params.proposal_id, actor)?;
            warm_up = applied.1;
            applied.0
        }
        _ => core.change_container_assistant(method, params, actor, current_epoch_ms())?,
    };
    drop(core);
    if answer["accepted"] != true {
        return Ok(answer);
    }
    if method == "containerAssistant.cancel" {
        // Its agent is gone, or on its way, when this answers.
        super::playbook_evaluation::reap_obsolete_evaluators(state).await;
    }
    if let Some(plan) = warm_up {
        super::playbook_run_command::run_warm_up(plan, state).await;
    }
    // Checks that waited for a run environment are asked again after apply.
    let topics = vec![ProjectionTopic::Project, ProjectionTopic::Playbook];
    super::playbook_run_command::invalidate(state, topics).await;
    state.tracker_runtime_wake.notify_one();
    Ok(answer)
}

/// One reading call of the agent. What core knows is copied first; files are
/// read without its lock.
pub(super) async fn answer_agent(
    token: &str,
    tool: &str,
    arguments: Value,
    state: &AppState,
) -> Result<Value, CoreError> {
    let (mut facts, containers, limits) = {
        let mut core = state.core.lock().await;
        let facts = core.container_facts(token)?;
        (facts, core.run_containers(), core.run_limits_value())
    };
    facts.view.runtime = Some(runtime_state(containers, state).await);
    let resize = state.engine_resize.as_ref();
    facts.resize = resize.map_or(Value::Null, |resize| resize.value());
    facts.limits = limits;
    let engine = state.container_engine.clone();
    let health = state.server_health.clone();
    let tool = tool.to_owned();
    blocking(move || engine.answer_agent(&facts, &health, &tool, arguments, current_epoch_ms()))
        .await
        .unwrap_or_else(|| {
            Err(CoreError::Terminal(
                "reading the engine's facts stopped".into(),
            ))
        })
}

#[cfg(test)]
mod tests {
    use termloop_contract::current::{ContainerCapacityDto, ContainerEngineGetResult};

    use super::*;

    #[tokio::test]
    async fn what_is_sent_is_what_the_contract_says() {
        let root = std::env::temp_dir().join(format!(
            "termloop-container-watch-{}",
            termloop_platform::generate_opaque_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let engine = ContainerEngineWatch::new(&root);
        // Nothing is written before there is something to keep.
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        let view = ContainerEngineView::default();
        let capacity = engine.capacity(&view, current_epoch_ms());
        assert_eq!(capacity["state"], "unknown");
        serde_json::from_value::<ContainerCapacityDto>(capacity).unwrap();
        let report = engine.report(&view, ServerHealthSpan::Day, current_epoch_ms());
        serde_json::from_value::<ContainerEngineGetResult>(report).unwrap();
        // Whether it is there at all is told even while no Project uses it.
        let first = warning_in(&engine, &view);
        for runtime in [
            ContainerRuntimeState::Available,
            ContainerRuntimeState::ProgramMissing,
            ContainerRuntimeState::EngineNotAnswering,
        ] {
            let mut view = ContainerEngineView::default();
            view.runtime = Some(runtime);
            let capacity = engine.capacity(&view, current_epoch_ms());
            assert_eq!(capacity["runtime"], runtime.code());
            serde_json::from_value::<ContainerCapacityDto>(capacity).unwrap();
            assert_ne!(first, warning_in(&engine, &view));
        }
        assert_eq!(first, warning_in(&engine, &view));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
