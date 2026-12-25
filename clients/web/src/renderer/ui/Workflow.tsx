import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PlaybookJobDto, PlaybookStepAnswer, TeamAgentDto, WorkflowAssistantDto } from "@termloop/contract/current";
import { EXAMPLE_REQUESTS, FIRST_WORKFLOW_REQUESTS, NEW_AGENT_REQUEST, REDO_REQUEST, turnRuns } from "../model/assistant-model.js";
import { awaitedBranch, readsOnlyHere } from "../model/change-model.js";
import { cleanLine } from "../model/untrusted.js";
import { asksForCount, countingNow, failedCount, type PathFacts } from "../model/change-history.js";
import { changePathOf } from "../model/change-path.js";
import { messagesSent } from "../model/developer-message.js";
import { everyoneOff } from "../model/developer-model.js";
import { flowChanges } from "../model/flow-changes.js";
import { jobsAfter } from "../model/flow-words.js";
import { changeAnswer, changeNote, changesCounted, countedParts, lineCounts, type Counted } from "../model/line-changes.js";
import { lineRows } from "../model/line-view.js";
import { candidatesByTask, changeView, projectChanges } from "../model/change-model.js";
import { proposedBuild } from "../model/request-flow.js";
import { actionDetails, type ActRef } from "../model/action-details.js";
import { actionGroups } from "../model/action-groups.js";
import { stepGroups } from "../model/step-groups.js";
import { stepLearning } from "../model/step-learning.js";
import { actionHasTrial, actionTrials, stepHasTrial, stepTrials, trialChanges } from "../model/step-trials.js";
import { stepActions } from "../model/workflow-actions.js";
import { stepLabel } from "../model/workflow-exits.js";
import { STEP_ENTRIES_DEFAULT } from "../model/workflow-facts.js";
import { environmentUse, proposedFlow } from "../model/workflow-proposal.js";
import { isWorkflowSubject, routeHref, type WorkflowAsk, type WorkflowSubject } from "../state/route.js";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import type { AssistantResult, WorkflowPort } from "../state/workflow.js";
import { AssistantChat } from "./AssistantChat.js";
import { EveryoneOff } from "./Developers.js";
import { Glyph } from "./icons.js";
import type { RunEnvironmentAccess } from "./EnvironmentState.js";
import { FlowNotices, PathStory } from "./PathFacts.js";
import { loadedFrom, PageHead, type Loaded } from "./parts.js";
import type { ActAgain, CheckAgain } from "./TryAgain.js";
import type { SetTrial } from "./StepLearning.js";
import type { RunActionTrial, RunStepTrial } from "./RunTrial.js";
import type { RequestsAccess } from "./Requests.js";
import { hasRequests, LinesHeading, RequestLine, useRequestFlow } from "./RequestFlow.js";
import { WorkflowHistory } from "./WorkflowHistory.js";
import { FollowedChange, WorkflowLines } from "./WorkflowLines.js";
import { SentMessages } from "./SentMessages.js";
import { ProposalBar, ProposalChanges } from "./WorkflowProposal.js";
import { ActionPanel } from "./WorkflowAction.js";
import { CountedChanges, StepPanel } from "./WorkflowStep.js";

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

/** What the Project's environment allows, or null while that is not
    known. */
function useEnvironment(projectId: string, access: RunEnvironmentAccess | undefined, changed: unknown): Readonly<{ enabled: boolean; ownDocker: boolean; attempts: number | null }> | null {
  const [known, setKnown] = useState<Readonly<{ enabled: boolean; ownDocker: boolean; attempts: number | null }> | null>(null);
  const port = access?.connected ? access.port : null;
  useEffect(() => {
    if (!port) return;
    let current = true;
    void port.read(projectId).then((result) => { if (current && result.ok) setKnown({ enabled: result.value.configuration.enabled, ownDocker: result.value.agentDocker?.on ?? false, attempts: result.value.configuration.fixerAttemptsMax ?? null }); });
    return () => { current = false; };
    // The server may have prepared it meanwhile.
  }, [port, projectId, changed]);
  return known;
}

const PANEL_ID = "workflow-details";
const NONE: PathFacts = { history: null, mismatch: null, counting: false, failure: null };

/** What stands beside the lines: a step, how changes travel, or everything a
    proposal would change. */
type Details = Readonly<{ kind: "step"; id: string; /** Only the changes behind this number of it. */ only?: Counted; /** Only the messages sent after this answer of it. */ sent?: PlaybookStepAnswer; /** Only this card behind an answer of it. */ act?: ActRef; /** Asked for the pull request of its trial, and which time. */ trial?: number }> | Readonly<{ kind: "start" | "changes" }>;

/** One Project's workflow as rows, how its changes stand on them, and the assistant that
    changes them. */
export function WorkflowView(props: { project: TeamsProjectSnapshot; agents: readonly TeamAgentDto[]; access: WorkflowAccess; requests?: RequestsAccess; ask?: WorkflowAsk | undefined; /** The change to follow on every line. */ taskId?: string | undefined; runEnvironment?: RunEnvironmentAccess | undefined; onCheckAgain?: CheckAgain | null; onActAgain?: ActAgain | null; onRunStepTrial?: RunStepTrial | null; onRunActionTrial?: RunActionTrial | null; onSetTrial?: SetTrial | null; now: number }) {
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

  const port = access.admin ? access.port : null;
  const knownJobs = useMemo(() => jobs.kind === "ready" ? jobs.value : [], [jobs]);
  const assistant = conversation.kind === "ready" ? conversation.value : null;
  const proposal = assistant?.proposal?.state === "open" ? assistant.proposal : null;
  const settled = assistant?.proposal?.state;
  // Applying a proposal may have changed it.
  const changed = useMemo(() => ({ project: props.project, settled }), [props.project, settled]);
  const requests = useRequestFlow(props.requests, project.id, changed);
  const build = useMemo(() => proposal && proposedBuild(proposal.content, requests?.flow ?? null), [proposal, requests]);
  const standingPath = useMemo(() => changePathOf(props.project), [props.project]);
  const base = useMemo(() => ({ projectId: project.id, playbook, agents, jobs: knownJobs, build, tracked: standingPath.tracked }), [project.id, playbook, agents, knownJobs, build, standingPath]);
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
    return from && index >= 0 ? [{ steps: from.milestones, index, entries: from.maxStepEntries ?? STEP_ENTRIES_DEFAULT, independent: from.independentLines ?? false }] : [];
  })[0];
  const step = details?.kind === "step" ? found(details.id) : undefined;
  const selected = step?.steps[step.index];

  const environment = useEnvironment(project.id, props.runEnvironment, props.project);
  // A proposal says anew how changes go on.
  const path = useMemo(() => shown ? { ...standingPath, kind: shown.playbook.changePath ?? null } : standingPath, [standingPath, shown]);
  const changes = useMemo(() => flowChanges(props.project, standingPath, now), [props.project, standingPath, now]);
  const names = useMemo(() => [...agents, ...proposal?.content.teamAgents ?? []], [agents, proposal]);
  const attempts = environment?.attempts ?? null;
  const rows = useMemo(() => drawn && lineRows({ playbook: drawn, proposed: shown, agents: names, path, place: environment, attempts }), [drawn, shown, names, path, environment, attempts]);
  const all = useMemo(() => projectChanges(props.project), [props.project]);
  const counts = useMemo(() => lineCounts(all), [all]);
  const followed = useMemo(() => {
    const task = props.taskId === undefined ? undefined : props.project.tasks.find((value) => value.id === props.taskId);
    return task ? changeView(task, props.project, candidatesByTask(props.project.pullRequestCandidates).get(task.id), agents) : null;
  }, [props.project, props.taskId, agents]);

  // Following one change, only its own way counts.
  const line = requests && props.taskId === undefined && hasRequests(requests) ? <RequestLine {...requests} proposed={asCurrent ? null : build} /> : null;

  const side = useRef<HTMLElement>(null);
  const choosesTrial = details?.kind === "step" && details.trial !== undefined;
  const open = (next: Details) => {
    setDetails(next);
    // On a phone the details are far below what opens them.
    requestAnimationFrame(() => {
      const choice = next.kind === "step" && next.trial !== undefined ? side.current?.querySelector<HTMLElement>(".step-trial-form select") : null;
      if (choice) { choice.focus(); return; }
      const heading = side.current?.querySelector<HTMLElement>("h3");
      if (heading && heading.getBoundingClientRect().top > window.innerHeight) heading.focus();
    });
  };
  const only = details?.kind === "step" ? details.only : undefined;
  const number = only && selected ? countedParts(counts.steps.get(selected.id)).find((part) => part.key === only) : undefined;
  const counted = number && { number, changes: changesCounted(all, selected!.id, number.key, standingPath) };
  const sent = details?.kind === "step" && details.sent && selected ? messagesSent(all, selected.id, details.sent, standingPath) : [];
  const act = details?.kind === "step" ? details.act : undefined;
  const acting = act && step ? actionDetails(act, step.steps, selected!, playbook?.milestones.find((value) => value.id === selected!.id), shown?.actions ?? null, names, path) : null;
  const canAsk = port !== null && access.connected;
  // Known about the workflow as it is, not about an agent a proposal names.
  const standing = playbook?.milestones.find((value) => value.id === selected?.id);
  const readingOnly = selected !== undefined && readsOnlyHere(props.project, selected) && standing?.teamAgentId === selected.teamAgentId;
  const branches = [...new Set(drawn?.milestones.flatMap((value) => awaitedBranch(value) ?? []) ?? path.tracked)];
  const pathProps = { facts, path, now: standingPath.kind, branches, onFind: findPath };

  const none = <div className="workflow-none">
    <p>No workflow yet. {port ? "Ask the assistant for a first one." : "An admin can ask the assistant for one."}</p>
    <FlowNotices {...pathProps} changes={null} projectId={project.id} />
    <PathStory {...pathProps} />
  </div>;
  const title = !details ? null : details.kind === "start" ? "How changes travel" : details.kind === "changes" ? "All changes" : acting ? acting.title : step ? stepLabel(step.steps, step.index) : null;
  return <>
    <PageHead crumbs={[{ label: "Workflow" }]}>
      {drawn && changes ? <p className="flow-counts"><span>{changes.moving} {changes.moving === 1 ? "change" : "changes"} under way{changes.needs ? ", " : ""}</span>{changes.needs ? <a href={routeHref({ view: "board", projectId: project.id, attentionOnly: true, layout: "list" })}>{changes.needs} {changes.needs === 1 ? "needs" : "need"} you</a> : null}</p> : null}
    </PageHead>
    <h2 className="visually-hidden">Workflow</h2>
    <div className="workflow">
      {everyoneOff(props.project) ? <EveryoneOff projectId={project.id} /> : null}
      {rows ? <FlowNotices {...pathProps} changes={changes} projectId={project.id} /> : null}
      <div className="workflow-stage">
        {rows || line ? <div className="workflow-lines">
          {line}
          {line ? <LinesHeading count={changes?.moving ?? 0}>Pull requests</LinesHeading> : null}
          {followed ? <FollowedChange change={followed} note={changeNote(followed)} />
            : props.taskId !== undefined ? <p className="lines-head" role="status">This Project has no change with that link. <a href={routeHref({ view: "workflow", projectId: project.id })}>Show all changes</a></p> : null}
          {rows ? <WorkflowLines
            rows={rows} label={shown ? "Workflow as proposed" : "Workflow"} change={followed} counts={counts} flow={changes} now={now}
            selected={acting ? null : selected?.id ?? null} selectedAct={acting && selected ? { stepId: selected.id, ...act! } : null} onAct={(id, act) => open({ kind: "step", id, act })} startOpen={details?.kind === "start"} panelId={PANEL_ID} onSelect={(id) => open({ kind: "step", id })} onCounted={(id, only) => open({ kind: "step", id, only })} onSent={(id, sent) => open({ kind: "step", id, sent })} onStart={() => open({ kind: "start" })}
            onChooseTrial={(id, act) => open({ kind: "step", id, ...act ? { act } : {}, trial: (details?.kind === "step" ? details.trial ?? 0 : 0) + 1 })}
            onAdd={canAsk && !shown ? request : null}
            {...shown ? {} : { onTrialOff: props.onSetTrial ? (id: string, act: ActRef | null) => props.onSetTrial!({ projectId: project.id, milestoneId: id, act, on: false }) : null }}
          /> : none}
        </div> : none}
        {details && title !== null ? <aside
          id={PANEL_ID} className="workflow-side" aria-label={title} ref={side} key={details.kind === "step" ? `${details.id}${acting ? `:${act!.answer}:${act!.kind}` : ""}:${details.trial ?? ""}` : details.kind}
          onKeyDown={(event) => { if (event.key === "Escape" && !event.defaultPrevented) { event.preventDefault(); setDetails(null); } }}
        >
          <header>
            <h3 tabIndex={-1}>{title}</h3>
            <button type="button" className="icon-button" aria-label="Close details" onClick={() => setDetails(null)}><Glyph name="close" /></button>
          </header>
          {step && acting ? <ActionPanel
            details={acting} answer={act!.answer} step={stepLabel(step.steps, step.index)} onStep={() => setDetails({ kind: "step", id: selected!.id })} projectId={project.id}
            actions={actionGroups(all, selected!.id, standingPath, act)} onActAgain={props.onActAgain ?? null}
            groups={act!.kind === "fixer" ? stepGroups(all, changes?.at.get(selected!.id) ?? [], counts.steps.get(selected!.id), selected!.id, standingPath).filter((group) => group.key === "fixing") : []}
            trials={standing ? actionTrials(props.project.runtime?.actionTrials, all, standing.id, act!, project.id, standingPath) : []} now={now}
            runTrial={props.onRunActionTrial && standing && !shown && actionHasTrial(act!.kind) && stepActions(standing, act!.answer).some((action) => action.kind === act!.kind) ? { changes: trialChanges(all, standing.id, standingPath), asked: choosesTrial, onRun: (taskId) => props.onRunActionTrial!({ projectId: project.id, taskId, milestoneId: standing.id, ...act! }) } : null}
            learning={standing && !shown ? stepLearning(standing, act!) : null} onRequest={canAsk ? request : null}
            onAsk={port && standing ? () => ask({ kind: "step", id: standing.id }) : null}
          /> : step && sent.length ? <SentMessages messages={sent} projectId={project.id} now={now} onAll={() => setDetails({ kind: "step", id: selected!.id })} />
          : step && counted ? <CountedChanges
            {...counted} projectId={project.id} onAll={() => setDetails({ kind: "step", id: selected!.id })}
            onTry={number!.key === "unchecked" && props.onCheckAgain ? (taskId) => props.onCheckAgain!({ projectId: project.id, taskId, milestoneId: selected!.id }) : null}
          /> : step ? <StepPanel
            {...step} agents={names} attempts={attempts} readingOnly={readingOnly} projectId={project.id} path={path}
            followed={followed && playbook?.milestones.some((value) => value.id === selected!.id) ? { taskId: followed.taskId, label: followed.title, answer: changeAnswer(followed, selected!.id, changes?.at.get(selected!.id)?.find((value) => value.taskId === followed.taskId)?.text) } : null}
            actions={actionGroups(all, selected!.id, standingPath)} onActAgain={props.onActAgain ?? null}
            groups={stepGroups(all, changes?.at.get(selected!.id) ?? [], counts.steps.get(selected!.id), selected!.id, standingPath)} releases={changes?.releases.get(awaitedBranch(selected!) ?? "") ?? []}
            trials={standing ? stepTrials(props.project.runtime?.stepTrials, all, standing.id, project.id, standingPath) : []} now={now}
            runTrial={props.onRunStepTrial && standing && !shown && stepHasTrial(standing) ? { changes: trialChanges(all, standing.id, standingPath), asked: choosesTrial, onRun: (taskId) => props.onRunStepTrial!({ projectId: project.id, taskId, milestoneId: standing.id }) } : null}
            onAsk={port && standing ? () => ask({ kind: "step", id: standing.id }) : null}
            learning={standing && !shown ? stepLearning(standing, null) : null} onRequest={canAsk ? request : null}
            add={canAsk && !shown ? { jobs, onRequest: request, offers: jobs.kind === "ready" ? jobsAfter(jobs.value, step.steps, step.index) : [] } : null}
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
          proposal={proposal} playbook={playbook} build={build} projectId={project.id} environment={environment && !environment.enabled ? environmentUse(proposal.content, playbook, agents, build) : null} panelId={PANEL_ID} shown={details?.kind === "changes"} onShow={() => details?.kind === "changes" ? setDetails(null) : open({ kind: "changes" })}
          controls={port ? {
            busy: busy || !access.connected,
            onApply: () => run(() => port.apply(project.id, proposal.id), () => setAsCurrent(false)),
            onDiscard: () => run(() => port.discard(project.id, proposal.id)),
            onRedo: () => send(REDO_REQUEST, null),
          } : null}
        >{(proposed && playbook) || (line && build) ? <span className="segmented" role="group" aria-label="Show the workflow">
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
