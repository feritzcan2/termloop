import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import type { PlaybookCheckListResult, PlaybookDto, TeamAgentDto } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";
import { trackedBranches } from "../model/work-model.js";
import { addStep, chooseStepEntries, refusalProblem, STEP_ENTRIES_DEFAULT, STEP_ENTRIES_MAX, STEPS_MAX, workflowProblems, type WorkflowProblem } from "../model/workflow-draft.js";
import { flowCounts } from "../model/workflow-flow.js";
import { routeHref } from "../state/route.js";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import type { WorkflowPort } from "../state/workflow.js";
import { CheckLibrary } from "./CheckLibrary.js";
import { loadedFrom, PageHead, StatePanel, type Loaded } from "./parts.js";
import { WorkflowFlow } from "./WorkflowFlow.js";
import { StepEditor, StepPanel } from "./WorkflowStep.js";

/** What the Workflow page may do: anyone reads, only a connection the server
    reported as full scope edits. */
export type WorkflowAccess = Readonly<{ port: WorkflowPort | null; admin: boolean; connected: boolean }>;

type PageProps = Readonly<{ project: TeamsProjectSnapshot; agents: readonly TeamAgentDto[]; access: WorkflowAccess }>;

/** One Project's steps and where each answer leads. */
export function WorkflowView(props: PageProps) {
  const { project, playbook } = props.project;
  const name = cleanLine(project.name, 120) || "Unnamed Project";
  return <>
    <PageHead crumbs={[
      { label: "Overview", href: routeHref({ view: "overview" }) },
      { label: name, href: routeHref({ view: "board", projectId: project.id, attentionOnly: false }) },
      { label: "Workflow" },
    ]} />
    <div className="page-body workflow">
      {playbook
        ? <Workflow {...props} playbook={playbook} />
        : <StatePanel title="This Project has no workflow yet"><p>Its steps appear here once it has a Playbook.</p></StatePanel>}
    </div>
  </>;
}

/** The Project's Checks, read once the page is connected. */
function useChecks(projectId: string, access: WorkflowAccess) {
  const [checks, setChecks] = useState<Loaded<PlaybookCheckListResult>>({ kind: "loading" });
  const port = access.connected ? access.port : null;
  const load = useCallback(() => port ? port.checks(projectId).then(loadedFrom) : null, [port, projectId]);
  useEffect(() => {
    let current = true;
    void load()?.then((result) => { if (current) setChecks(result); });
    return () => { current = false; };
  }, [load]);
  return { checks, setChecks, reload: () => void load()?.then(setChecks) };
}

const LEAVE = "The workflow has changes that are not saved. Leave without saving them?";

/** Asks before a link, Escape or closing the page would lose the draft. */
function useUnsavedGuard(unsaved: boolean) {
  useEffect(() => {
    if (!unsaved) return;
    const onClick = (event: MouseEvent) => {
      const link = event.target instanceof Element ? event.target.closest('a[href^="#/"]') : null;
      if (link && !event.metaKey && !event.ctrlKey && !window.confirm(LEAVE)) event.preventDefault();
    };
    // Escape otherwise walks up to the board.
    const onKey = (event: KeyboardEvent) => { if (event.key === "Escape") event.preventDefault(); };
    const onUnload = (event: BeforeUnloadEvent) => event.preventDefault();
    document.addEventListener("click", onClick, true);
    document.addEventListener("keydown", onKey);
    window.addEventListener("beforeunload", onUnload);
    return () => {
      document.removeEventListener("click", onClick, true);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("beforeunload", onUnload);
    };
  }, [unsaved]);
}

function newStepId(): string {
  return `step-${[...crypto.getRandomValues(new Uint8Array(6))].map((byte) => byte.toString(16).padStart(2, "0")).join("")}`;
}

/** The workflow as it was on `base` and as it is now in `draft`. */
function Workflow(props: PageProps & Readonly<{ playbook: PlaybookDto }>) {
  const { playbook, agents, access } = props;
  const [base, setBase] = useState(playbook);
  const [draft, setDraft] = useState(playbook);
  const [selected, setSelected] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [refusal, setRefusal] = useState<WorkflowProblem | null>(null);
  const [saved, setSaved] = useState(false);
  const { checks, setChecks, reload } = useChecks(playbook.projectId, access);
  const id = useId();
  const edit = access.admin && access.port ? { port: access.port, connected: access.connected } : null;

  const unsaved = useMemo(() => JSON.stringify(draft) !== JSON.stringify(base), [draft, base]);
  const restart = (from: PlaybookDto) => { setBase(from); setDraft(from); setError(null); setRefusal(null); };
  // Right after a save the listed Playbook is still the one from before it.
  const newer = playbook.revision > base.revision;
  if (newer && !unsaved && !busy) restart(playbook);
  useUnsavedGuard(unsaved);

  const change = (next: PlaybookDto) => { setDraft(next); setError(null); setRefusal(null); setSaved(false); };
  const problems = useMemo(() => [...unsaved ? workflowProblems(draft, agents) : [], ...refusal ? [refusal] : []], [unsaved, draft, agents, refusal]);
  const blocked = problems.length > 0 && refusal === null;
  const counts = flowCounts(props.project.runtime);
  const add = (at?: number) => {
    const stepId = newStepId();
    change(addStep(draft, stepId, at));
    setSelected(stepId);
  };
  const saving = useRef(false);
  const save = () => {
    if (!edit || saving.current || !unsaved || blocked) return;
    saving.current = true;
    setBusy(true);
    setError(null);
    setRefusal(null);
    void edit.port.save(draft).then((result) => {
      saving.current = false;
      setBusy(false);
      if (result.ok) { restart(result.playbook); setSaved(true); return; }
      setError(result.message);
      if (!result.refusal) return;
      setRefusal(refusalProblem(result.refusal));
      setSelected(result.refusal.milestoneId);
    });
  };

  const steps = draft.milestones;
  const full = steps.length >= STEPS_MAX;
  const index = steps.findIndex((step) => step.id === selected);
  const step = steps[index];
  const panel = step ? { playbook: draft, step, index, agents, checks: checks.kind === "ready" ? checks.value.checks : null, onClose: () => setSelected(null) } : null;
  const entries = draft.maxStepEntries ?? STEP_ENTRIES_DEFAULT;
  return <>
    <div className="view-title team-title team-title-tools">
      <div>
        <h2>Workflow</h2>
        <p className="pipeline-name">{cleanLine(draft.activePipelineName, 120)} · each step asks a yes/no question about the change</p>
      </div>
      {edit ? <div className="workflow-save">
        {unsaved ? <span className="workflow-unsaved" role="status">Unsaved changes</span> : null}
        <button type="button" className="button" disabled={busy || !unsaved} onClick={() => restart(newer ? playbook : base)}>Discard</button>
        <button type="button" className="button primary" disabled={busy || !unsaved || blocked || !edit.connected} aria-busy={busy || undefined} onClick={save}>{busy ? "Saving…" : "Save workflow"}</button>
      </div> : null}
    </div>
    {newer && unsaved && !busy ? <p className="access-notice" role="status">
      The workflow changed on the server while you were editing, so it cannot be saved over. <button type="button" className="link-button" onClick={() => restart(playbook)}>Load the current workflow</button> (your changes are lost)
    </p> : null}
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    {blocked ? <p className="access-notice" role="status">{problems.length === 1 ? "One thing" : `${problems.length} things`} to fix before this can be saved: {problems.map((problem) => problemPlace(draft, problem)).join(", ")}.</p> : null}
    {saved && !unsaved ? <p className="decide-done" role="status">Saved.</p> : null}
    {edit ? null : <p className="field-hint">Only an admin can change the workflow.</p>}
    <WorkflowFlow
      playbook={draft} agents={agents} trackedBranches={trackedBranches(props.project)} counts={counts} problems={problems}
      selected={selected} onSelect={(value) => setSelected(value === selected ? null : value)} onInsert={edit && !busy && !full ? add : undefined}
    />
    {!panel ? steps.length ? <p className="workflow-hint">Select a step to see {edit ? "and change " : ""}its question and where its answers lead.</p> : null : edit
      ? <StepEditor key={panel.step.id} {...panel} problems={problems.filter((problem) => problem.stepId === panel.step.id)} waiting={counts?.steps.get(panel.step.id) ?? 0} disabled={busy} onChange={change} />
      : <StepPanel key={panel.step.id} {...panel} />}
    <div className="workflow-tools">
      {edit ? <>
        <button type="button" className="button" disabled={busy || full} onClick={() => add()}>Add step</button>
        <span>
          <label htmlFor={`${id}-entries`}>A step is entered at most</label>
          <select id={`${id}-entries`} className="setup-select" value={entries} disabled={busy} onChange={(event) => change(chooseStepEntries(draft, base, Number(event.target.value)))}>
            {Array.from({ length: STEP_ENTRIES_MAX }, (_, at) => <option key={at} value={at + 1}>{at + 1}</option>)}
          </select>
          {entries === 1 ? "time" : "times"} by one change; after that it stops and needs a person.
        </span>
      </> : <span>A step is entered at most {entries} {entries === 1 ? "time" : "times"} by one change; after that it stops and needs a person.</span>}
    </div>
    <CheckLibrary projectId={playbook.projectId} checks={checks} edit={edit} onListed={(value) => setChecks({ kind: "ready", value })} onReload={reload} />
  </>;
}

function problemPlace(draft: PlaybookDto, problem: WorkflowProblem): string {
  const index = draft.milestones.findIndex((step) => step.id === problem.stepId);
  return index >= 0 ? `step ${index + 1}` : problem.text.replace(/\.$/, "");
}
