import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PlaybookJobDto, TeamAgentDto, WorkflowAssistantDto } from "@termloop/contract/current";
import { EXAMPLE_REQUESTS, FIRST_WORKFLOW_REQUESTS, NEW_AGENT_REQUEST, REDO_REQUEST, turnRuns } from "../model/assistant-model.js";
import { awaitedBranch, readsOnlyHere } from "../model/change-model.js";
import { cleanLine } from "../model/untrusted.js";
import { asksForCount, countingNow, failedCount, type PathFacts } from "../model/change-history.js";
import { changePathOf } from "../model/change-path.js";
import { flowChanges } from "../model/flow-changes.js";
import { flowScene } from "../model/flow-view.js";
import { jobsAfter, noRequest } from "../model/flow-words.js";
import { stepLabel } from "../model/workflow-exits.js";
import { STEP_ENTRIES_DEFAULT } from "../model/workflow-facts.js";
import { proposedFlow } from "../model/workflow-proposal.js";
import { isWorkflowSubject, routeHref, type WorkflowAsk, type WorkflowSubject } from "../state/route.js";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import type { AssistantResult, WorkflowPort } from "../state/workflow.js";
import { AssistantChat } from "./AssistantChat.js";
import { ZOOM } from "./FlowCanvas.js";
import { Glyph } from "./icons.js";
import type { RunEnvironmentAccess } from "./RunEnvironment.js";
import { FlowNotices, PathStory } from "./PathFacts.js";
import { loadedFrom, PageHead, type Loaded } from "./parts.js";
import { WorkflowFlow } from "./WorkflowFlow.js";
import { WorkflowHistory } from "./WorkflowHistory.js";
import { ProposalBar, ProposalChanges } from "./WorkflowProposal.js";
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

/** What the Project's run environment allows, or null while that is not
    known. */
function useEnvironment(projectId: string, access: RunEnvironmentAccess | undefined): Readonly<{ enabled: boolean; attempts: number | null }> | null {
  const [known, setKnown] = useState<Readonly<{ enabled: boolean; attempts: number | null }> | null>(null);
  const port = access?.connected ? access.port : null;
  useEffect(() => {
    if (!port) return;
    let current = true;
    void port.read(projectId).then((result) => { if (current && result.ok) setKnown({ enabled: result.value.configuration.enabled, attempts: result.value.configuration.fixerAttemptsMax ?? null }); });
    return () => { current = false; };
  }, [port, projectId]);
  return known;
}

const PANEL_ID = "workflow-details";
const NONE: PathFacts = { history: null, mismatch: null, counting: false, failure: null };

/** What stands beside the flow: a step, how changes travel, or everything a
    proposal would change. */
type Details = Readonly<{ kind: "step"; id: string }> | Readonly<{ kind: "start" | "changes" }>;

/** One Project's steps, where each answer leads, and the assistant that
    changes them. */
export function WorkflowView(props: { project: TeamsProjectSnapshot; agents: readonly TeamAgentDto[]; access: WorkflowAccess; ask?: WorkflowAsk | undefined; runEnvironment?: RunEnvironmentAccess | undefined; now: number }) {
  const { agents, access, now } = props;
  const { project, playbook: saved } = props.project;
  const playbook = saved?.milestones.length ? saved : null;
  const { jobs, conversation, show } = useWorkflowReads(props.project, access);
  const [asCurrent, setAsCurrent] = useState(false);
  const [text, setText] = useState(props.ask === "new-agent" ? NEW_AGENT_REQUEST : "");
  const [subject, setSubject] = useState<WorkflowSubject | null>(typeof props.ask === "object" ? props.ask : null);
  const [focus, setFocus] = useState(props.ask ? 1 : 0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [talking, setTalking] = useState(!playbook);
  const [zoom, setZoom] = useState<number | null>(null);
  const scale = useRef(1);

  const port = access.admin ? access.port : null;
  const knownJobs = useMemo(() => jobs.kind === "ready" ? jobs.value : [], [jobs]);
  const assistant = conversation.kind === "ready" ? conversation.value : null;
  const proposal = assistant?.proposal?.state === "open" ? assistant.proposal : null;
  const base = useMemo(() => ({ projectId: project.id, playbook, agents, jobs: knownJobs }), [project.id, playbook, agents, knownJobs]);
  const proposed = useMemo(() => proposal ? proposedFlow(proposal, base) : null, [proposal, base]);

  // Everything a new proposal would change is open until something else is.
  const [opened, setOpened] = useState<Readonly<{ under: string | null; details: Details | null }>>({ under: null, details: null });
  const under = proposal?.id ?? null;
  const details: Details | null = opened.under === under ? opened.details : under ? { kind: "changes" } : opened.details?.kind === "changes" ? null : opened.details;
  const setDetails = (next: Details | null) => setOpened({ under, details: next });
  // It is what the conversation was about.
  useEffect(() => { if (under) setTalking(false); }, [under]);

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
    if (port) run(() => port.send(project.id, message.trim(), about), () => { setTalking(true); then?.(); });
  };
  const facts: PathFacts = assistant ? { history: assistant.changeHistory ?? null, mismatch: assistant.changePathMismatch ?? null, counting: countingNow(assistant.turn), failure: failedCount(assistant.turn) } : NONE;
  // One question at a time: while one is answered nothing else starts.
  const findPath = port && access.connected && assistant && !busy && !turnRuns(assistant.turn) ? () => run(() => port.findChangePath(project.id)) : null;
  const ask = (about: WorkflowSubject) => { setSubject(about); setFocus((value) => value + 1); };
  const nameOf = ({ kind, id }: WorkflowSubject) => cleanLine(kind === "step" ? playbook?.milestones.find((step) => step.id === id)?.title
    : agents.find((value) => value.id === id)?.name, 120) || null;
  // Something that is not there (any more) is not asked about.
  const subjectName = subject && nameOf(subject);
  /** Added to what is being written; only the person sends it. */
  const request = (value: string) => { setText((known) => known.trim() ? `${known.trimEnd()}\n${value}` : value); setError(null); setFocus((count) => count + 1); };

  const shown = proposed && !asCurrent ? proposed : null;
  const drawn = shown?.playbook ?? playbook;
  // A step a proposal removes is told as it is now.
  const found = (id: string) => [drawn, playbook].flatMap((from) => {
    const index = from?.milestones.findIndex((step) => step.id === id) ?? -1;
    return from && index >= 0 ? [{ steps: from.milestones, index, entries: from.maxStepEntries ?? STEP_ENTRIES_DEFAULT }] : [];
  })[0];
  const step = details?.kind === "step" ? found(details.id) : undefined;
  const selected = step?.steps[step.index];

  const environment = useEnvironment(project.id, props.runEnvironment);
  const standingPath = useMemo(() => changePathOf(props.project), [props.project]);
  // A proposal says anew how changes go on.
  const path = useMemo(() => shown ? { ...standingPath, kind: shown.playbook.changePath ?? null } : standingPath, [standingPath, shown]);
  const changes = useMemo(() => flowChanges(props.project, standingPath, now), [props.project, standingPath, now]);
  const names = useMemo(() => [...agents, ...proposal?.content.teamAgents ?? []], [agents, proposal]);
  const working = useMemo(() => atWork(props.project), [props.project]);
  const enabled = environment?.enabled ?? false;
  const scene = useMemo(() => drawn && flowScene({ steps: drawn.milestones, proposed: shown, agents: names, path, changes, selected: selected?.id ?? null, environment: enabled }), [drawn, shown, names, path, changes, selected?.id, enabled]);

  const side = useRef<HTMLElement>(null);
  const open = (next: Details) => {
    setDetails(next);
    // On a phone the details are far below what opens them.
    requestAnimationFrame(() => {
      const heading = side.current?.querySelector<HTMLElement>("h3");
      if (heading && heading.getBoundingClientRect().top > window.innerHeight) heading.focus();
    });
  };
  const canAsk = port !== null && access.connected;
  const afterNo = (id: string) => { const at = playbook?.milestones.find((value) => value.id === id); if (at) request(noRequest(at)); };
  // Known about the workflow as it is, not about an agent a proposal names.
  const standing = playbook?.milestones.find((value) => value.id === selected?.id);
  const readingOnly = selected !== undefined && readsOnlyHere(props.project, selected) && standing?.teamAgentId === selected.teamAgentId;
  const pathProps = { facts, path, now: standingPath.kind, branches: scene?.branches ?? path.tracked, onFind: findPath };

  const title = !details ? null : details.kind === "start" ? "How changes travel" : details.kind === "changes" ? "All changes" : step ? stepLabel(step.steps, step.index) : null;
  const zoomBy = (by: number) => setZoom(Math.min(ZOOM.most, Math.max(ZOOM.least, Math.round((scale.current + by) * 100) / 100)));
  return <>
    <PageHead crumbs={[
      { label: "Overview", href: routeHref({ view: "overview" }) },
      { label: cleanLine(project.name, 120) || "Unnamed Project", href: routeHref({ view: "board", projectId: project.id, attentionOnly: false }) },
      { label: "Workflow" },
    ]}>
      {drawn && changes ? <p className="flow-counts"><span>{changes.moving} {changes.moving === 1 ? "change" : "changes"} in the flow{changes.needs ? ", " : ""}</span>{changes.needs ? <a href={routeHref({ view: "board", projectId: project.id, attentionOnly: true, layout: "list" })}>{changes.needs} {changes.needs === 1 ? "needs" : "need"} you</a> : null}</p> : null}
      {drawn ? <span className="flow-zoom" role="group" aria-label="Zoom">
        <button type="button" className="button" aria-label="Zoom out" onClick={() => zoomBy(-ZOOM.step)}><Glyph name="less" /></button>
        <button type="button" className="button" aria-pressed={zoom === null} onClick={() => setZoom(null)}>Fit</button>
        <button type="button" className="button" aria-label="Zoom in" onClick={() => zoomBy(ZOOM.step)}><Glyph name="add" /></button>
      </span> : null}
    </PageHead>
    <h2 className="visually-hidden">Workflow</h2>
    <div className="workflow">
      {scene ? <FlowNotices {...pathProps} changes={changes} projectId={project.id} /> : null}
      <div className="workflow-stage">
        {scene ? <WorkflowFlow
          scene={scene} label={shown ? "Workflow as proposed" : "Workflow"} zoom={zoom} scale={scale} panelId={PANEL_ID} projectId={project.id} working={working} done={changes?.done ?? null}
          onSelect={(id) => open({ kind: "step", id })} onStart={() => open({ kind: "start" })} startOpen={details?.kind === "start"}
          onAfterNo={canAsk && !shown ? afterNo : null}
        /> : <div className="workflow-none">
          <p>No workflow yet. {port ? "Ask the assistant for a first one." : "An admin can ask the assistant for one."}</p>
          <FlowNotices {...pathProps} changes={null} projectId={project.id} />
          <PathStory {...pathProps} />
        </div>}
        {details && title !== null ? <aside
          id={PANEL_ID} className="workflow-side" aria-label={title} ref={side} key={details.kind === "step" ? details.id : details.kind}
          onKeyDown={(event) => { if (event.key === "Escape" && !event.defaultPrevented) { event.preventDefault(); setDetails(null); } }}
        >
          <header>
            <h3 tabIndex={-1}>{title}</h3>
            <button type="button" className="icon-button" aria-label="Close details" onClick={() => setDetails(null)}><Glyph name="close" /></button>
          </header>
          {step ? <StepPanel
            {...step} agents={names} attempts={environment?.attempts ?? null} readingOnly={readingOnly} projectId={project.id} path={path}
            here={changes?.at.get(selected!.id) ?? []} releases={changes?.releases.get(awaitedBranch(selected!) ?? "") ?? []}
            onAsk={port && standing ? () => ask({ kind: "step", id: standing.id }) : null}
            add={canAsk && !shown && scene ? { jobs, onRequest: request, offers: jobs.kind === "ready" ? jobsAfter(jobs.value, step.steps, step.index, scene.lanes, scene.stops) : [] } : null}
          /> : details.kind === "changes" ? <>
            {jobs.kind === "failed" && (proposal?.content.jobs?.length || proposal?.content.removedJobIds?.length) ? <p className="access-error" role="alert">{jobs.message}</p> : null}
            <ProposalChanges proposal={proposal!} base={base} />
          </> : <>
            <PathStory {...pathProps} />
            {port ? <WorkflowHistory projectId={project.id} port={port} connected={access.connected} now={now} changed={playbook?.revision} /> : null}
          </>}
        </aside> : null}
      </div>
      {access.port ? <footer className="workflow-foot">
        {proposal ? <ProposalBar
          proposal={proposal} panelId={PANEL_ID} shown={details?.kind === "changes"} onShow={() => details?.kind === "changes" ? setDetails(null) : open({ kind: "changes" })}
          controls={port ? {
            busy: busy || !access.connected,
            onApply: () => run(() => port.apply(project.id, proposal.id), () => setAsCurrent(false)),
            onDiscard: () => run(() => port.discard(project.id, proposal.id)),
            onRedo: () => send(REDO_REQUEST, null),
          } : null}
        >{proposed && playbook ? <span className="segmented" role="group" aria-label="Show the workflow">
          <button type="button" aria-pressed={!asCurrent} onClick={() => setAsCurrent(false)}>Proposed</button>
          <button type="button" aria-pressed={asCurrent} onClick={() => setAsCurrent(true)}>Current</button>
        </span> : null}</ProposalBar> : null}
        <AssistantChat
          conversation={conversation} error={error} now={now} examples={playbook ? EXAMPLE_REQUESTS : FIRST_WORKFLOW_REQUESTS} open={talking} onOpen={setTalking}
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
        />
      </footer> : null}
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
