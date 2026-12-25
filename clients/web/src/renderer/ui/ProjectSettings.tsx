import { useId, useState } from "react";
import type { TaskSourcePullRequestDto } from "@termloop/contract/current";
import { formatAgo } from "../model/duration.js";
import { cleanLine } from "../model/untrusted.js";
import type { ProjectSettingsPort } from "../state/project-settings.js";
import { setUpProject, type ProjectSetupPort } from "../state/project-setup.js";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import type { GitHubAppAccess } from "./GitHubApp.js";
import { PageHead } from "./parts.js";
import { AgentRulesSection } from "./AgentRules.js";
import { EnvironmentSection, useRunEnvironment, type RunEnvironmentAccess } from "./EnvironmentState.js";
import { StatusIcon } from "./icons.js";

/** Present only for a session the server reported as full scope. */
export type SettingsControls = Readonly<{ port: ProjectSettingsPort; connected: boolean }>;

const PUBLICATION_FAILURES: Record<NonNullable<NonNullable<TaskSourcePullRequestDto["verdictPublication"]>["failureReason"]>, string> = {
  permissionDenied: "GitHub refused the write; the server's GitHub account needs write access to commit statuses and pull request comments. With an access token, the GitHub page shows what is missing",
  credentialsInvalid: "GitHub refused the server's credentials",
  rateLimited: "GitHub rate-limited the writes",
  providerUnavailable: "GitHub could not be reached",
  notFound: "GitHub no longer finds the pull request or commit",
  rejected: "GitHub rejected the status or comment",
  malformedResponse: "GitHub's answer could not be read",
};

const NO_ENVIRONMENT: RunEnvironmentAccess = { port: null, admin: false, connected: false };

/** One Project's settings. Everyone sees them; `edit` lets an admin change
    them. */
export function ProjectSettingsView(props: { project: TeamsProjectSnapshot; edit: SettingsControls | null; /** Present for an admin. */ setup?: ProjectSetupPort | null; runEnvironment?: RunEnvironmentAccess; github?: GitHubAppAccess; /** The section the link here named. */ openAt?: "runEnvironment" | undefined; /** Moves with every change on the server. */ changed?: number; now: number }) {
  const { project } = props.project;
  const access = props.runEnvironment ?? NO_ENVIRONMENT;
  const { state: read, again } = useRunEnvironment(project.id, access, props.changed);
  const environment = read.kind === "ready" ? read.value : null;
  const sources = props.project.pullRequestSources;
  const unfinished = props.setup && !props.project.playbook ? props.setup : null;
  return <>
    <PageHead crumbs={[{ label: "Project settings" }]} />
    <div className="project-settings">
      <h2 className="visually-hidden">Project settings</h2>
      {access.port ? <EnvironmentSection projectId={project.id} access={access} status={read} opened={props.openAt === "runEnvironment"} onChanged={again} now={props.now} /> : null}
      <section className="setting-group">
        <h3>Pull requests</h3>
        {unfinished ? <FinishSetUp key={project.id} projectId={project.id} followed={sources.length > 0} setup={unfinished} connected={props.edit?.connected ?? false} /> : null}
        {sources.length === 0 && !unfinished ? <p className="setting quiet">This Project follows no pull requests yet. On the server: <code className="setup-command">termloopctl source create --project {project.id} --branch &lt;branch&gt;</code></p> : null}
        {sources.map((source) => <PublishSetting key={source.id} source={source} named={sources.length > 1} edit={props.edit} now={props.now} />)}
      </section>
      {environment ? <AgentRulesSection configuration={environment.configuration} port={access.admin ? access.port : null} ready={access.connected && environment.setUp?.state !== "running"} playbook={props.project.playbook} github={props.github} onSaved={again} /> : null}
      {props.edit ? null : <p className="field-hint">Only an admin can change these settings.</p>}
    </div>
  </>;
}

/** For a Project whose setup stopped halfway. */
function FinishSetUp(props: { projectId: string; followed: boolean; setup: ProjectSetupPort; connected: boolean }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const finish = () => {
    setBusy(true);
    setError(null);
    void setUpProject(props.setup, props.projectId).then((result) => { setBusy(false); if (!result.ok) setError(result.message); });
  };
  return <div className="setting">
    <div className="setting-words">
      <p className="setting-status"><StatusIcon tone="waiting" />Setup is not finished</p>
      <p>{props.followed ? "This Project has no workflow yet." : "This Project follows no pull requests yet."}</p>
    </div>
    <button type="button" className="button primary" disabled={busy || !props.connected} aria-busy={busy || undefined} onClick={finish}>{busy ? "Setting up…" : "Finish setting up"}</button>
    {error ? <p className="access-error setting-more" role="alert">{error}</p> : null}
  </div>;
}

function PublishSetting(props: { source: TaskSourcePullRequestDto; named: boolean; edit: SettingsControls | null; now: number }) {
  const { source, edit } = props;
  const [sent, setSent] = useState<Readonly<{ generation: number; publish: boolean }> | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const id = useId();
  // What was just saved shows until the server lists the source again.
  const publish = sent?.generation === source.generation ? sent.publish : source.publishVerdicts ?? false;
  const change = (next: boolean) => {
    if (!edit || busy) return;
    setBusy(true);
    setError(null);
    setSent({ generation: source.generation, publish: next });
    void edit.port.setPublishResults(source.projectId, source.id, next).then((result) => {
      setBusy(false);
      if (result.ok) return;
      setSent(null);
      setError(result.message);
    });
  };
  const { words, failed } = publicationState(source, publish, props.now);
  return <div className="setting">
    <div className="setting-words">
      <p id={id} className="setting-title">Publish results{props.named ? <span className="quiet"> of {cleanLine(source.name, 120)}</span> : null}</p>
      <p id={`${id}-hint`} className={failed ? "setting-problem" : undefined}>{words}</p>
    </div>
    {edit ? <button
      type="button" role="switch" className="switch" aria-checked={publish} aria-labelledby={id} aria-describedby={`${id}-hint`}
      aria-busy={busy || undefined} disabled={!edit.connected || busy} onClick={() => change(!publish)}
    ><span className="switch-track" aria-hidden="true" /><span aria-hidden="true">{publish ? "On" : "Off"}</span></button> : <span className="quiet">{publish ? "On" : "Off"}</span>}
    {error ? <p className="access-error setting-more" role="alert">{error}</p> : null}
  </div>;
}

function publicationState(source: TaskSourcePullRequestDto, publish: boolean, now: number): Readonly<{ words: string; failed: boolean }> {
  if (!publish) return { words: "Results stay in this dashboard.", failed: false };
  const publication = source.publishVerdicts ? source.verdictPublication : undefined;
  if (publication?.failureReason) return { words: `The last write failed: ${PUBLICATION_FAILURES[publication.failureReason] ?? "unknown failure"}.`, failed: true };
  return { words: `The pull request shows a status for each step and one comment. ${publication?.lastPublishedAtEpochMs ? `Last written ${formatAgo(publication.lastPublishedAtEpochMs, now)}` : "Nothing written yet"}.`, failed: false };
}
