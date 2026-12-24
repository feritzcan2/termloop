import { useEffect, useState } from "react";
import type { ProjectRunEnvironmentDetectResult, ProjectRunEnvironmentProposalDto, ProjectRunEnvironmentSetUpDto } from "@termloop/contract/current";
import { downloadLabel, downloadsLabel, missingLabel, noteLabels, refusalLabel, setUpEnd, setUpRuns, setUpSteps, standingWord, toolLabel, toolsLabel, type SetUpStep } from "../model/environment-setup.js";
import { setUpSizing } from "../model/docker-model.js";
import { formatDuration, formatTimestamp } from "../model/duration.js";
import { cleanLine, cleanText } from "../model/untrusted.js";
import type { RunEnvironmentPort } from "../state/run-environment.js";
import { useNow } from "./hooks.js";
import { StatusIcon } from "./icons.js";
import { loadedFrom, type Loaded } from "./parts.js";
import { SeeDocker } from "./SetUpEnvironment.js";

/** What the server finds in the repository, once `wanted`. The value is null
    on a server that cannot look. Another `changed` looks again. */
export function useDetection(port: RunEnvironmentPort | null, projectId: string, wanted: boolean, changed: unknown) {
  const [found, setFound] = useState<Loaded<ProjectRunEnvironmentDetectResult | null>>({ kind: "loading" });
  const [asked, setAsked] = useState(0);
  useEffect(() => {
    if (!port || !wanted) return;
    let current = true;
    setFound({ kind: "loading" });
    void port.detect(projectId).then((result) => { if (current) setFound(loadedFrom(result)); });
    return () => { current = false; };
  }, [port, projectId, wanted, changed, asked]);
  return { found, look: () => setAsked((value) => value + 1) };
}

/** What setting it up means, and the one button. */
export function SetUpProposal(props: {
  found: ProjectRunEnvironmentDetectResult; proposal: ProjectRunEnvironmentProposalDto; port: RunEnvironmentPort; connected: boolean;
  /** Something was set up or filled in before. */ replaces: boolean; /** The last try did not finish. */ repeats: boolean;
  onStarted: () => Promise<void>; /** The proposal holds no more. */ onStale: () => void;
  /** Said by the section, which outlives this proposal. */ onError: (message: string | null) => void;
}) {
  const { proposal, port, onError } = props;
  const [busy, setBusy] = useState(false);
  const press = () => {
    if (busy) return;
    setBusy(true);
    onError(null);
    void port.setUp(proposal.configuration.projectId, proposal.hash).then(async (result) => {
      if (!result.ok) onError(result.message);
      else if (result.value.accepted) await props.onStarted();
      else {
        onError(refusalLabel(result.value.refusal));
        if (result.value.refusal === "proposalChanged" || result.value.refusal === "notPossible") props.onStale();
      }
      setBusy(false);
    });
  };
  return <>
    <p><strong>This Project uses {toolsLabel(proposal.tools)}.</strong></p>
    {proposal.downloads.length ? <p>{downloadsLabel(proposal.downloads)}</p> : <p>Everything it needs is on the server already.</p>}
    {props.found.missing?.length ? <div className="access-notice" role="status">
      {props.found.missing.map((value, index) => <p key={index}>{missingLabel(value)}</p>)}
      <p>The setup leaves this out. Agents cannot build or test what needs it.</p>
    </div> : null}
    {proposal.sizing ? <p>{setUpSizing(proposal.sizing)} <SeeDocker /></p> : null}
    {noteLabels(proposal.notes.filter((note) => note !== "memoryTight" || !proposal.sizing)).map((note) => <p key={note}>{note}</p>)}
    {props.replaces ? <p>This replaces the run environment that is saved now.</p> : null}
    <div className="access-actions">
      <button type="button" className="button primary" disabled={busy || !props.connected} aria-busy={busy || undefined} onClick={press}>{props.repeats ? "Try again" : "Set up"}</button>
    </div>
    <details>
      <summary>What exactly, and where the server found it</summary>
      <ul className="team-list">{proposal.tools.map((tool, index) => <li key={index}><span>{toolLabel(tool)}</span><span>{tool.foundIn ? cleanLine(tool.foundIn, 300) : "No file names a version, so the server chose this one."}</span></li>)}</ul>
      {proposal.downloads.length ? <>
        <p className="field-hint">Downloads</p>
        <ul className="setup-downloads">{proposal.downloads.map((download, index) => <li key={index}>{downloadLabel(download)}</li>)}</ul>
      </> : null}
    </details>
  </>;
}

/** Why the server proposes nothing. */
export function NothingToPropose(props: { found: ProjectRunEnvironmentDetectResult }) {
  const missing = props.found.missing ?? [];
  return <div className="access-notice" role="status">
    {missing.length ? missing.map((value, index) => <p key={index}>{missingLabel(value)}</p>) : <p>{missingLabel({ reason: "nothingRecognised" })}</p>}
    <p>Fill in the details below instead.</p>
  </div>;
}

/** A setup under way. */
export function SetUpProgress(props: { setUp: ProjectRunEnvironmentSetUpDto; projectId: string; /** Null for someone who may only look. */ port: RunEnvironmentPort | null; connected: boolean; onChanged: () => Promise<void> }) {
  const { setUp, port } = props;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const cancel = () => {
    if (busy || !port) return;
    setBusy(true);
    setError(null);
    void port.cancelSetUp(props.projectId).then(async (result) => {
      if (result.ok) await props.onChanged(); else setError(result.message);
      setBusy(false);
    });
  };
  return <>
    <p role="status"><strong>Setting it up{setUp.tools.length ? ` with ${toolsLabel(setUp.tools)}` : ""}.</strong> This can take several minutes. You can leave this page.</p>
    <WorkingFor since={setUp.startedAtEpochMs} />
    <SetUpSteps steps={setUpSteps(setUp)} />
    {port ? <div className="access-actions"><button type="button" className="button" disabled={busy || !props.connected} aria-busy={busy || undefined} onClick={cancel}>Cancel</button></div> : null}
    {error ? <p className="access-error" role="alert">{error}</p> : null}
  </>;
}

/** Counts on, so a long step does not look stuck. */
function WorkingFor(props: { since: number }) {
  const now = useNow(1_000);
  return <p className="quiet">Working for {formatDuration(props.since, now)}</p>;
}

const STEP_TONES = { done: "passed", ended: "blocked", next: "pending" } as const;

export function SetUpSteps(props: { steps: readonly SetUpStep[] }) {
  return <ol className="setup-steps">{props.steps.map((step) => <li key={step.label} className={step.standing} aria-current={step.standing === "now" ? "step" : undefined}>
    {step.standing === "now" ? <i className="spinner" aria-hidden="true" /> : <StatusIcon tone={STEP_TONES[step.standing]} />}
    <div>{step.label}{standingWord(step) ? <span>{standingWord(step)}</span> : null}</div>
  </li>)}</ol>;
}

/** How the last setup ended. */
export function SetUpResult(props: { setUp: ProjectRunEnvironmentSetUpDto; /** The environment is on. */ on: boolean; admin: boolean }) {
  const { setUp, on, admin } = props;
  if (setUpRuns(setUp)) return null;
  if (setUp.state !== "succeeded") return <>
    <p className="access-notice" role="status">{setUpEnd(setUp)}{on ? " What was on before stays on." : ""}</p>
    {setUp.state === "failed" ? <SetUpSteps steps={setUpSteps(setUp)} /> : null}
    {admin ? <Output summary="The end of what it said" text={setUp.output} /> : null}
  </>;
  const { build } = setUp;
  return <>
    <p>Set up with {toolsLabel(setUp.tools)}{setUp.finishedAtEpochMs === undefined ? "" : `, ${formatTimestamp(setUp.finishedAtEpochMs)}`}.</p>
    {build && build.outcome !== "succeeded" ? <>
      <p className="access-notice" role="status">{build.outcome === "timedOut" ? "The Project's own build took too long there and was stopped." : "The Project itself did not build there."} Agents can work, but their builds may end the same way.</p>
      {admin ? <Output summary="The end of what the build said" command={build.command} text={build.output} /> : null}
    </> : null}
  </>;
}

/** Printed by the repository's own code, so only ever text. */
function Output(props: { summary: string; command?: string; text: string | undefined }) {
  return props.text ? <details>
    <summary>{props.summary}</summary>
    {props.command ? <p className="field-hint"><code className="setup-command">{cleanLine(props.command, 1_000)}</code></p> : null}
    <pre className="team-instructions">{cleanText(props.text, 9_000)}</pre>
  </details> : null;
}
