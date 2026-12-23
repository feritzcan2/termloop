import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PlaybookDto, PlaybookJobDto, TeamAgentDto, WorkflowAssistantDto } from "@termloop/contract/current";
import { EXAMPLE_REQUESTS, FIRST_WORKFLOW_REQUESTS, NEW_AGENT_REQUEST, REDO_REQUEST, turnRuns } from "../model/assistant-model.js";
import { awaitedBranch, readsOnlyHere } from "../model/change-model.js";
import { cleanLine } from "../model/untrusted.js";
import { asksForCount, countingNow, failedCount, type PathFacts } from "../model/change-history.js";
import { changePathOf } from "../model/change-path.js";
import { flowChanges } from "../model/flow-changes.js";
import { agentDecides, STEP_ENTRIES_DEFAULT } from "../model/workflow-facts.js";
import { proposedFlow } from "../model/workflow-proposal.js";
import { isWorkflowSubject, routeHref, type WorkflowAsk, type WorkflowSubject } from "../state/route.js";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import type { AssistantResult, WorkflowPort } from "../state/workflow.js";
import { AssistantChat } from "./AssistantChat.js";
import type { RunEnvironmentAccess } from "./RunEnvironment.js";
import { PathFactLines } from "./PathFacts.js";
import { loadedFrom, PageHead, type Loaded } from "./parts.js";
import { WorkflowFlow } from "./WorkflowFlow.js";
import { WorkflowHistory } from "./WorkflowHistory.js";
import { ProposalPanel } from "./WorkflowProposal.js";
import { StepPanel } from "./WorkflowStep.js";

/** What the Workflow page may do: anyone reads, only a connection the server
    reported as full scope asks for changes and applies them. */
export type WorkflowAccess = Readonly<{ port: WorkflowPort | null; admin: boolean; connected: boolean }>;

const RUNNING_POLL_MS = 4_000;

/** What the page reads beside the snapshot, again after each change the
    server reports. The Jobs are what a + offers, and what a proposal is
    compared with. */
function useWorkflowReads(project: TeamsProjectSnapshot, access: WorkflowAccess) {
  const projectId = project.project.id;
  const port = access.connected ? access.port : null;
  const [jobs, setJobs] = useState<Loaded<readonly PlaybookJobDto[]>>({ kind: "loading" });
  const [conversation, setConversation] = useState<Loaded<WorkflowAssistantDto>>({ kind: "loading" });
  // An answer that was asked for before a newer one is dropped.
  const asked = useRef(0);
  const show = useCallback((value: WorkflowAssistantDto) => { asked.current += 1; setConversation({ kind: "ready", value }); }, []);
  const readConversation = useCallback(async () => {
    if (!port) return;
    const mine = asked.current += 1;
    const result = loadedFrom(await port.assistant(projectId));
    // What is shown stays when only the next read failed.
    if (mine === asked.current) setConversation((known) => result.kind === "failed" && known.kind === "ready" ? known : result);
  }, [port, projectId]);
  useEffect(() => {
    if (!port) return;
    let current = true;
    void readConversation();
    void port.jobs(projectId).then((result) => { if (current) setJobs(loadedFrom(result)); });
    return () => { current = false; };
  }, [port, projectId, readConversation, project]);
  const running = conversation.kind === "ready" && turnRuns(conversation.value.turn);
  useEffect(() => {
    if (!running) return;
    const timer = setInterval(() => void readConversation(), RUNNING_POLL_MS);
    return () => clearInterval(timer);
  }, [running, readConversation]);
  return { jobs, conversation, show };
}

/** How often a step's fixer may try, or null while that is not known. */
function useFixAttempts(projectId: string, access: RunEnvironmentAccess | undefined, wanted: boolean): number | null {
  const [attempts, setAttempts] = useState<number | null>(null);
  const port = wanted && access?.connected ? access.port : null;
  useEffect(() => {
    if (!port) return;
    let current = true;
    void port.read(projectId).then((result) => { if (current && result.ok) setAttempts(result.value.configuration.fixerAttemptsMax ?? null); });
    return () => { current = false; };
  }, [port, projectId]);
  return attempts;
}

const PANEL_ID = "workflow-step";

/** One Project's steps, where each answer leads, and the assistant that
    changes them. */
export function WorkflowView(props: { project: TeamsProjectSnapshot; agents: readonly TeamAgentDto[]; access: WorkflowAccess; ask?: WorkflowAsk | undefined; runEnvironment?: RunEnvironmentAccess | undefined; now: number }) {
  const { agents, access, now } = props;
  const { project, playbook: saved } = props.project;
  const playbook = saved?.milestones.length ? saved : null;
  const { jobs, conversation, show } = useWorkflowReads(props.project, access);
  const [picked, setPicked] = useState<string | null>(null);
  const [asCurrent, setAsCurrent] = useState(false);
  const [text, setText] = useState(props.ask === "new-agent" ? NEW_AGENT_REQUEST : "");
  const [subject, setSubject] = useState<WorkflowSubject | null>(typeof props.ask === "object" ? props.ask : null);
  const [focus, setFocus] = useState(props.ask ? 1 : 0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const port = access.admin ? access.port : null;
  const known = useMemo(() => jobs.kind === "ready" ? jobs.value : [], [jobs]);
  const assistant = conversation.kind === "ready" ? conversation.value : null;
  const proposal = assistant?.proposal?.state === "open" ? assistant.proposal : null;
  const base = useMemo(() => ({ projectId: project.id, playbook, agents, jobs: known }), [project.id, playbook, agents, known]);
  const proposed = useMemo(() => proposal ? proposedFlow(proposal, base) : null, [proposal, base]);

  const run = (what: () => Promise<AssistantResult>, then?: () => void) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    void what().then((result) => {
      setBusy(false);
      const standing = result.ok ? result.value : result.standing;
      if (standing) show(standing);
      if (result.ok) then?.();
      else setError(result.message);
    });
  };
  const send = (message: string, about: WorkflowSubject | null, then?: () => void) => {
    if (port) run(() => port.send(project.id, message.trim(), about), then);
  };
  const facts: PathFacts = { history: assistant?.changeHistory ?? null, mismatch: assistant?.changePathMismatch ?? null, counting: countingNow(assistant?.turn), failure: failedCount(assistant?.turn) };
  // One question at a time: while one is answered nothing else starts.
  const findPath = port && access.connected && assistant && !busy && !turnRuns(assistant.turn) ? () => run(() => port.findChangePath(project.id)) : null;
  const ask = (about: WorkflowSubject) => { setSubject(about); setFocus((value) => value + 1); };
  const nameOf = ({ kind, id }: WorkflowSubject) => cleanLine(kind === "step" ? playbook?.milestones.find((step) => step.id === id)?.title
    : agents.find((value) => value.id === id)?.name, 120) || null;
  // Something that is not there (any more) is not asked about.
  const subjectName = subject && nameOf(subject);

  const shown = proposed && !asCurrent ? proposed : null;
  const drawn = shown?.playbook ?? playbook;
  // A step a proposal removes is told as it is now. The first one is shown
  // until another is picked, so the page is not empty.
  const found = (id: string | undefined) => [drawn, playbook].flatMap((from) => {
    const index = from?.milestones.findIndex((step) => step.id === id) ?? -1;
    return from && index >= 0 ? [{ id: id!, steps: from.milestones, index, entries: from.maxStepEntries ?? STEP_ENTRIES_DEFAULT }] : [];
  })[0];
  const panel = found(picked ?? undefined) ?? found(drawn?.milestones[0]?.id);
  const asksOf = (id: string) => port && playbook?.milestones.some((step) => step.id === id) ? () => ask({ kind: "step", id }) : null;
  const names = useMemo(() => [...agents, ...proposal?.content.teamAgents ?? []], [agents, proposal]);
  const attempts = useFixAttempts(project.id, props.runEnvironment, Boolean(drawn?.milestones.some((step) => agentDecides(step) && step.fixerTeamAgentId)));
  const path = useMemo(() => changePathOf(props.project), [props.project]);
  const changes = useMemo(() => flowChanges(props.project, path, now), [props.project, path, now]);
  const working = useMemo(() => atWork(props.project), [props.project]);
  const below = useRef<HTMLDivElement>(null);
  const select = (id: string) => {
    setPicked(id);
    // On a phone what it does is far below the step.
    requestAnimationFrame(() => {
      const heading = below.current?.querySelector<HTMLElement>(".step-panel h3");
      if (heading && heading.getBoundingClientRect().top > window.innerHeight) heading.focus();
    });
  };
  /** Added to what is being written; only the person sends it. */
  const request = (value: string) => { setText((known) => known.trim() ? `${known.trimEnd()}\n${value}` : value); setError(null); setFocus((count) => count + 1); };

  // Known about the workflow as it is, not about an agent a proposal names.
  const shownStep = panel?.steps[panel.index];
  const readingOnly = shownStep !== undefined && readsOnlyHere(props.project, shownStep)
    && playbook?.milestones.find((step) => step.id === shownStep.id)?.teamAgentId === shownStep.teamAgentId;

  const stepPanel = panel ? <StepPanel key={panel.id} {...panel} id={PANEL_ID} agents={names} attempts={attempts} readingOnly={readingOnly} projectId={project.id} releases={changes?.releases.get(awaitedBranch(panel.steps[panel.index]!) ?? "") ?? []} path={shown ? { ...path, kind: shown.playbook.changePath ?? null } : path} onAsk={asksOf(panel.id)} /> : null;
  return <>
    <PageHead crumbs={[
      { label: "Overview", href: routeHref({ view: "overview" }) },
      { label: cleanLine(project.name, 120) || "Unnamed Project", href: routeHref({ view: "board", projectId: project.id, attentionOnly: false }) },
      { label: "Workflow" },
    ]}>{drawn && changes ? <p className="flow-counts"><span>{changes.moving} {changes.moving === 1 ? "change" : "changes"} in the flow{changes.needs ? ", " : ""}</span>{changes.needs ? <a href={routeHref({ view: "board", projectId: project.id, attentionOnly: true, layout: "list" })}>{changes.needs} {changes.needs === 1 ? "needs" : "need"} you</a> : null}</p> : null}</PageHead>
    <h2 className="visually-hidden">Workflow</h2>
    <div className="workflow">
      {drawn ? <div className="workflow-flow">
        <WorkflowFlow
          playbook={drawn} proposed={shown} agents={names} path={path} changes={changes} working={working} selected={panel?.id ?? null} panelId={PANEL_ID} onSelect={select}
          facts={facts} onFind={findPath}
          add={port && access.connected ? { jobs, onRequest: request } : null}
        >
          {proposed && playbook ? <span className="segmented" role="group" aria-label="Show the workflow">
            <button type="button" aria-pressed={!asCurrent} onClick={() => setAsCurrent(false)}>Proposed</button>
            <button type="button" aria-pressed={asCurrent} onClick={() => setAsCurrent(true)}>Current</button>
          </span> : null}
        </WorkflowFlow>
      </div> : <div className="workflow-none">
        <p>No workflow yet. {port ? "Ask the assistant for a first one." : "An admin can ask the assistant for one."}</p>
        <PathFactLines facts={facts} path={path} chosen={false} branches={path.tracked} onFind={findPath} />
      </div>}
      <div className="workflow-below" ref={below}>
        <div className="workflow-read">
          {picked || !proposal ? stepPanel : null}
          {jobs.kind === "failed" && (proposal?.content.jobs?.length || proposal?.content.removedJobIds?.length) ? <p className="access-error" role="alert">{jobs.message}</p> : null}
          {proposal ? <ProposalPanel proposal={proposal} base={base} controls={port ? {
            busy: busy || !access.connected,
            onApply: () => run(() => port.apply(project.id, proposal.id), () => setAsCurrent(false)),
            onDiscard: () => run(() => port.discard(project.id, proposal.id)),
            onRedo: () => send(REDO_REQUEST, null),
          } : null} /> : null}
          {picked || !proposal ? null : stepPanel}
          {port ? <WorkflowHistory projectId={project.id} port={port} connected={access.connected} now={now} changed={playbook?.revision} /> : null}
        </div>
        {access.port ? <AssistantChat
          conversation={conversation} error={error} now={now} examples={playbook ? EXAMPLE_REQUESTS : FIRST_WORKFLOW_REQUESTS}
          composer={port ? {
            text, focus, subject: subjectName, disabled: busy || !access.connected,
            onText: (value) => { setText(value); setError(null); },
            onExample: (value) => { setText(value); setFocus((count) => count + 1); },
            onDropSubject: () => setSubject(null),
            onSend: () => send(text, subjectName ? subject : null, () => { setText(""); setSubject(null); }),
            onCancel: (turnId) => run(() => port.cancel(project.id, turnId)),
            onSendAgain: (message) => {
              if (asksForCount(assistant?.turn)) return run(() => port.findChangePath(project.id));
              const about = message.subject && isWorkflowSubject(message.subject) ? message.subject : null;
              send(message.text, about && nameOf(about) ? about : null);
            },
            onClear: () => run(() => port.clear(project.id)),
          } : null}
        /> : null}
      </div>
    </div>
  </>;
}

/** The steps whose agent answers now, or whose fixer is at work. */
function atWork({ runtime }: TeamsProjectSnapshot): ReadonlySet<string> {
  return new Set([
    ...(runtime?.steps ?? []).filter((step) => runtime!.evaluations.some((run) => run.routineId === step.routineId && run.sessionId !== null && !run.reason)).map((step) => step.milestoneId),
    ...(runtime?.fixerRuns ?? []).filter((run) => run.outcome === "inProgress").map((run) => run.milestoneId),
  ]);
}
