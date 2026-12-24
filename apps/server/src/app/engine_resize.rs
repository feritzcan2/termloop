//! Carries out what `termloop_core::EngineResize` decides: gives Docker
//! Desktop other memory once nothing of this server runs in it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use termloop_contract::current::{
    ContainerAssistantProposalParams, ContainerEngineResizeCancelParams,
    ContainerEngineResizeParams, ProjectionTopic,
};
use termloop_core::{
    BeforeStop, ContainerRuntime, CoreError, EngineResize, PlaybookDecisionActor, ResizeRefusal,
};

use super::AppState;
use super::container_engine::blocking;

/// How often it is looked whether runs are over.
const RUNS_ASKED_EVERY: Duration = Duration::from_secs(2);

/// Asks the engine what it has, and how far that can be changed from here.
pub(super) async fn look(state: &AppState, containers: Arc<ContainerRuntime>) {
    let resize = state.engine_resize.clone();
    let range = blocking(move || {
        let machine = containers.machine();
        containers.note_machine(machine);
        resize.map(|resize| {
            resize.look(&containers, machine);
            resize.range()
        })
    });
    if let Some(range) = range.await.flatten() {
        state.core.lock().await.note_engine_resize(range);
    }
}

/// `containerEngine.resize` and `containerEngine.resizeCancel`.
pub(super) async fn change(
    method: &str,
    params: Value,
    actor: PlaybookDecisionActor,
    state: &AppState,
) -> Result<Value, CoreError> {
    let resize = state
        .engine_resize
        .clone()
        .ok_or(CoreError::MethodNotFound)?;
    let changed = if method == "containerEngine.resizeCancel" {
        let params = serde_json::from_value::<ContainerEngineResizeCancelParams>(params)
            .expect("validated container engine cancel params");
        let cancelling = resize.clone();
        let cancelled = blocking(move || cancelling.cancel(&params.change_id)).await;
        cancelled.unwrap_or(Err(ResizeRefusal::NotRunning))
    } else {
        let params = serde_json::from_value::<ContainerEngineResizeParams>(params)
            .expect("validated container engine resize params");
        let confirmed = params.confirmed_other_containers.unwrap_or_default();
        begin(params.memory_mb, confirmed, actor, state).await
    };
    if changed.is_ok() {
        tell(state).await;
    }
    Ok(answer(changed.err(), resize.value()))
}

fn answer(refusal: Option<ResizeRefusal>, resize: Value) -> Value {
    let mut answer = json!({ "accepted": refusal.is_none(), "resize": resize });
    if let Some(refusal) = refusal {
        answer["refusal"] = json!(refusal.code());
        if let Some(others) = refusal.other_containers() {
            answer["otherContainers"] = others;
        }
    }
    answer
}

/// Begins what the proposal of the Docker setup agent asks for, when it is
/// about the engine. The refusal, or `None` when that proposal can be marked
/// as applied like any other.
pub(super) async fn apply(
    params: &Value,
    actor: &PlaybookDecisionActor,
    state: &AppState,
) -> Result<Option<Value>, CoreError> {
    let params = serde_json::from_value::<ContainerAssistantProposalParams>(params.clone())
        .expect("validated container proposal params");
    let proposed = state
        .core
        .lock()
        .await
        .engine_proposal(&params.proposal_id)?;
    let Some(memory_mb) = proposed else {
        return Ok(None);
    };
    let confirmed = params.confirmed_other_containers.unwrap_or_default();
    let begun = begin(memory_mb, confirmed, actor.clone(), state).await;
    Ok(match begun {
        Ok(()) => None,
        Err(refusal) => Some(state.core.lock().await.refuse_engine_proposal(&refusal)),
    })
}

/// Goes on when whoever asked is gone: a change that was noted and that
/// nobody carries out would hold every run.
async fn begin(
    memory_mb: u32,
    confirmed: Vec<String>,
    actor: PlaybookDecisionActor,
    state: &AppState,
) -> Result<(), ResizeRefusal> {
    let state = state.clone();
    let begun =
        tokio::spawn(async move { note_and_start(memory_mb, confirmed, actor, &state).await });
    begun.await.unwrap_or(Err(ResizeRefusal::NotPossible))
}

async fn note_and_start(
    memory_mb: u32,
    confirmed: Vec<String>,
    actor: PlaybookDecisionActor,
    state: &AppState,
) -> Result<(), ResizeRefusal> {
    let containers = state.core.lock().await.run_containers();
    let (Some(resize), Some(containers)) = (state.engine_resize.clone(), containers) else {
        return Err(ResizeRefusal::NotPossible);
    };
    let (asking, asked) = (resize.clone(), containers.clone());
    let begun = blocking(move || asking.request(&asked, memory_mb, confirmed, actor)).await;
    let change_id = begun.unwrap_or(Err(ResizeRefusal::NotPossible))?;
    state.core.lock().await.hold_containers(true);
    let state = state.clone();
    tokio::spawn(async move {
        if runs_are_over(&change_id, &resize, &state).await {
            let (changing, telling) = (resize.clone(), state.clone());
            let used = containers.clone();
            let handle = tokio::runtime::Handle::current();
            let told = move || {
                let state = telling.clone();
                handle.spawn(async move { tell(&state).await });
            };
            blocking(move || changing.carry_out(&change_id, &used, &told)).await;
        }
        let_go(&resize, Some(containers), &state).await;
    });
    Ok(())
}

/// Waits for the runs that are at work. `false` when it was called off or
/// given up meanwhile.
async fn runs_are_over(change_id: &str, resize: &Arc<EngineResize>, state: &AppState) -> bool {
    let mut told = None;
    loop {
        let at_work = state.core.lock().await.containers_at_work();
        let (asked, id) = (resize.clone(), change_id.to_owned());
        let now = termloop_platform::current_epoch_ms();
        let next = blocking(move || asked.before_stop(&id, at_work, now)).await;
        match next.unwrap_or(BeforeStop::Over) {
            BeforeStop::GoOn => return true,
            BeforeStop::Over => return false,
            BeforeStop::Wait => {}
        }
        if told != Some(at_work) {
            tell(state).await;
            told = Some(at_work);
        }
        tokio::time::sleep(RUNS_ASKED_EVERY).await;
    }
}

/// Lets runs start again, with the engine as it is now.
async fn let_go(
    resize: &EngineResize,
    containers: Option<Arc<ContainerRuntime>>,
    state: &AppState,
) {
    if let Some(containers) = containers {
        look(state, containers).await;
    }
    {
        let mut core = state.core.lock().await;
        // Another change may have been asked for since.
        core.hold_containers(resize.is_working());
    }
    tell(state).await;
    state.tracker_runtime_wake.notify_one();
}

/// Ends what an earlier server was in the middle of.
pub(super) fn recover(state: &AppState) {
    let Some(resize) = state.engine_resize.clone().filter(|it| it.is_working()) else {
        return;
    };
    let state = state.clone();
    tokio::spawn(async move {
        let containers = state.core.lock().await.run_containers();
        let (changing, used) = (resize.clone(), containers.clone());
        blocking(move || changing.recover(used.as_deref(), &|| ())).await;
        let_go(&resize, containers, &state).await;
    });
}

async fn tell(state: &AppState) {
    let topics = vec![ProjectionTopic::Project];
    super::playbook_run_command::invalidate(state, topics).await;
}

#[cfg(test)]
mod tests {
    use termloop_contract::current::{ContainerAssistantResult, ContainerEngineResizeResult};

    use super::*;

    #[test]
    fn every_answer_is_what_the_contract_says() {
        let root = std::env::temp_dir().join(format!(
            "termloop-engine-resize-{}",
            termloop_platform::generate_opaque_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let resize = EngineResize::open(&root);
        assert!(!resize.is_working());
        let core = termloop_core::CoreRuntime::open(
            root.join("state.json"),
            termloop_terminal::TerminalService::default(),
            1,
        )
        .unwrap();
        let refusals = || {
            [
                ResizeRefusal::NotPossible,
                ResizeRefusal::AlreadyWorking,
                ResizeRefusal::OutOfRange,
                ResizeRefusal::OtherContainers(vec!["db".into()]),
                ResizeRefusal::NotRunning,
                ResizeRefusal::TooLate,
            ]
        };
        for refusal in refusals().into_iter().map(Some).chain([None]) {
            let answer = answer(refusal, resize.value());
            serde_json::from_value::<ContainerEngineResizeResult>(answer).unwrap();
        }
        for refusal in refusals() {
            let answer = core.refuse_engine_proposal(&refusal);
            serde_json::from_value::<ContainerAssistantResult>(answer).unwrap();
        }
        drop(core);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
