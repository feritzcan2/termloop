import type { PlaybookEvaluationDto } from "@termloop/contract/current";
import type { Session } from "../model.js";
import "./playbook-evaluation.css";

const waitingReason: Record<NonNullable<PlaybookEvaluationDto["reason"]>, string> = {
  noUnambiguousTaskAgent: "This Task has no single running agent to check it, so no evaluator was started.",
  forkUnsupported: "The task agent does not support conversation forks.",
  forkUnavailable: "The task agent fork could not start.",
  evaluatorUnavailable: "The evaluator could not start.",
  evaluationCapacity: "All task evaluation slots are busy.",
  noEvaluatorAgent: "No agent configured for this Project can run the evaluator.",
  teamAgentMissing: "The Team agent this step names does not exist on this server.",
  teamAgentUnavailable: "The Team agent this step names cannot run on this server.",
  outsideToolNotAllowed: "The Team agent this step names uses an outside tool that is not allowed on this server.",
  runEnvironmentMissing: "This step's agent runs commands, but the Project has no run environment turned on.",
  containerRuntimeUnavailable: "The server cannot run containers now.",
  engineMemory: "Docker has no memory free for it now. It starts when there is enough.",
  engineRestarting: "Docker is being given more memory. It starts after that.",
  runImageMissing: "The run environment's image is not on the server.",
  runContainerFailed: "The container for this step's commands could not be started.",
  runDiskLimit: "This step's run used more disk than the run environment allows and was stopped.",
  runCacheMissing: "The Project's dependency cache is gone from the container engine and must be warmed again.",
  runNetworkUnavailable: "The server's container engine cannot limit this step's commands to the allowed hosts.",
  runProxyImageMissing: "The proxy image this step's allowed hosts need is not on the server.",
  runProxyFailed: "The proxy for this step's allowed hosts could not be started.",
};

export function PlaybookEvaluationStatus(props: {
  evaluation: PlaybookEvaluationDto;
  sessions: readonly Session[];
  openAgentTerminal(sessionId: string): void;
}) {
  const { evaluation } = props;
  const source = props.sessions.find((session) => session.id === evaluation.sourceSessionId);
  const executor = props.sessions.find((session) => session.id === evaluation.sessionId);
  const running = evaluation.mode === "taskAgentFork" || evaluation.mode === "freshEvaluator";
  const canOpen = executor?.lifecycle_state === "running" && running;
  const waiting = evaluation.mode === "waitingForTaskAgent";
  const label = evaluation.mode === "starting" ? "Starting task review"
    : waiting ? "Waiting · Task agent"
    : evaluation.mode === "freshEvaluator" ? "Checking · Evaluator" : "Checking · Task agent";
  const title = "Open task agent evaluation terminal";
  return <div className="ar-playbook-evaluation" data-evaluation-mode={evaluation.mode} role="status">
    {canOpen ? <button type="button" className="ar-evaluation-open" aria-label={title} title={title}
      onClick={() => props.openAgentTerminal(executor.id)}>
      <span className="ar-evaluation-pip" aria-hidden="true" />{label}<span aria-hidden="true">↗</span>
    </button> : <span className="ar-evaluation-label">{label}</span>}
    {waiting ? <small>{evaluation.reason ? waitingReason[evaluation.reason] : "Task agent review is unavailable."} No check was performed.</small>
      : <small>{source ? `Source: ${source.name ?? source.process.agent_id ?? "Task agent"}`
        : evaluation.mode === "starting" ? "Selecting and starting the task evaluator."
        : evaluation.mode === "freshEvaluator" ? "Read-only fresh evaluation. The task agent cannot be forked."
        : "Read-only task agent evaluation."}</small>}
    {running && !canOpen ? <small>Connecting to the evaluation terminal…</small> : null}
  </div>;
}
