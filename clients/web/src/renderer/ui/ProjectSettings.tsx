import { useId, useState } from "react";
import type { TaskSourcePullRequestDto, TeamAgentDto } from "@termloop/contract/current";
import { formatAgo } from "../model/duration.js";
import { cleanLine } from "../model/untrusted.js";
import { PUBLISH_RESULTS_HINT, type ProjectSettingsPort } from "../state/project-settings.js";
import { setUpProject, type ProjectSetupPort } from "../state/project-setup.js";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import type { GitHubAppAccess } from "./GitHubApp.js";
import { PageHead } from "./parts.js";
import { AgentRulesSection } from "./AgentRules.js";
import { EnvironmentSection, useRunEnvironment, type RunEnvironmentAccess } from "./EnvironmentState.js";
import { StepAgentsSection } from "./StepAgents.js";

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
export function ProjectSettingsView(props: { project: TeamsProjectSnapshot; edit: SettingsControls | null; /** Present for an admin. */ setup?: ProjectSetupPort | null; teamAgents?: readonly TeamAgentDto[] | undefined; runEnvironment?: RunEnvironmentAccess; github?: GitHubAppAccess; /** The section the link here named. */ openAt?: "runEnvironment" | undefined; /** Moves with every change on the server. */ changed?: number; now: number }) {
  const { project } = props.project;
  const access = props.runEnvironment ?? NO_ENVIRONMENT;
  const { state: read, again } = useRunEnvironment(project.id, access, props.changed);
  const environment = read.kind === "ready" ? read.value : null;
  const sources = props.project.pullRequestSources;
  return <>
    <PageHead crumbs={[{ label: "Project settings" }]} />
    <div className="settings-page">
      <h2 className="visually-hidden">Project settings</h2>
      <section className="detail-section">
        <h3 className="section-title">Pull requests</h3>
        {props.setup && !props.project.playbook ? <FinishSetUp key={project.id} projectId={project.id} followed={sources.length > 0} setup={props.setup} connected={props.edit?.connected ?? false} /> : null}
        {sources.length === 0 && props.setup && !props.project.playbook ? null : sources.length === 0
          ? <p className="quiet">This Project follows no pull requests yet. On the server: <code className="setup-command">termloopctl source create --project {project.id} --branch &lt;branch&gt;</code></p>
          : sources.map((source) => <PublishSetting key={source.id} source={source} named={sources.length > 1} edit={props.edit} now={props.now} />)}
        {props.edit ? null : <p className="field-hint">Only an admin can change these settings.</p>}
      </section>
      <StepAgentsSection key={`steps:${project.id}`} projectId={project.id} playbook={props.project.playbook} agents={props.teamAgents} environment={environment} github={props.github} />
      {access.port ? <EnvironmentSection projectId={project.id} access={access} status={read} opened={props.openAt === "runEnvironment"} onChanged={again} /> : null}
      {environment ? <AgentRulesSection configuration={environment.configuration} port={access.admin ? access.port : null} ready={access.connected && environment.setUp?.state !== "running"} onSaved={again} /> : null}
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
  return <>
    <p>{props.followed ? "This Project has no workflow yet." : "This Project follows no pull requests yet."}</p>
    <div className="access-actions"><button type="button" className="button" disabled={busy || !props.connected} aria-busy={busy || undefined} onClick={finish}>{busy ? "Setting up…" : "Finish setting up"}</button></div>
    {error ? <p className="access-error" role="alert">{error}</p> : null}
  </>;
}

function PublishSetting(props: { source: TaskSourcePullRequestDto; named: boolean; edit: SettingsControls | null; now: number }) {
  const { source, edit } = props;
  const [sent, setSent] = useState<Readonly<{ generation: number; publish: boolean }> | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const hintId = useId();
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
  return <div className="project-setting">
    {props.named ? <p className="field-hint">{cleanLine(source.name, 120)}</p> : null}
    <PublishResultsOption checked={publish} disabled={!edit?.connected || busy} describedBy={hintId} onChange={change} />
    <p id={hintId} className="field-hint">{busy ? "Saving…" : publicationState(source, publish, props.now)}</p>
    {error ? <p className="access-error" role="alert">{error}</p> : null}
  </div>;
}

function publicationState(source: TaskSourcePullRequestDto, publish: boolean, now: number): string {
  if (!publish) return "Off. Results stay in this dashboard.";
  const publication = source.publishVerdicts ? source.verdictPublication : undefined;
  if (publication?.failureReason) return `On, but the last write failed: ${PUBLICATION_FAILURES[publication.failureReason] ?? "unknown failure"}.`;
  return publication?.lastPublishedAtEpochMs ? `On. Last written ${formatAgo(publication.lastPublishedAtEpochMs, now)}.` : "On. Nothing written yet.";
}

function PublishResultsOption(props: { checked: boolean; disabled: boolean; describedBy?: string; onChange: (checked: boolean) => void }) {
  return <label className="setup-option setup-template">
    <input type="checkbox" checked={props.checked} disabled={props.disabled} aria-describedby={props.describedBy} onChange={(event) => props.onChange(event.target.checked)} />
    <span><strong>Publish results on the pull request</strong><span className="field-hint">{PUBLISH_RESULTS_HINT}</span></span>
  </label>;
}
