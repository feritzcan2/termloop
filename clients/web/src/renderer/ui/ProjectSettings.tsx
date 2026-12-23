import { useId, useState } from "react";
import type { TaskSourcePullRequestDto, TeamAgentDto } from "@termloop/contract/current";
import { formatAgo } from "../model/duration.js";
import { cleanLine } from "../model/untrusted.js";
import { PUBLISH_RESULTS_HINT, type ProjectSettingsPort } from "../state/project-settings.js";
import { routeHref } from "../state/route.js";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import type { GitHubAppAccess } from "./GitHubApp.js";
import { PageHead } from "./parts.js";
import { RunEnvironmentSection, type RunEnvironmentAccess } from "./RunEnvironment.js";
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

/** One Project's settings. Everyone sees them; `edit` lets an admin change
    them. */
export function ProjectSettingsView(props: { project: TeamsProjectSnapshot; edit: SettingsControls | null; teamAgents?: readonly TeamAgentDto[] | undefined; runEnvironment?: RunEnvironmentAccess; github?: GitHubAppAccess; now: number }) {
  const [environmentSaves, setEnvironmentSaves] = useState(0);
  const { project } = props.project;
  const sources = props.project.pullRequestSources;
  const name = cleanLine(project.name, 120) || "Unnamed Project";
  return <>
    <PageHead crumbs={[
      { label: "Overview", href: routeHref({ view: "overview" }) },
      { label: name, href: routeHref({ view: "board", projectId: project.id, attentionOnly: false }) },
      { label: "Settings" },
    ]} />
    <div className="settings-page">
      <h2 className="visually-hidden">Settings</h2>
      <section className="detail-section">
        <h3 className="section-title">Pull requests</h3>
        {sources.length === 0
          ? <p className="quiet">This Project follows no pull requests yet. On the server: <code className="setup-command">termloopctl source create --project {project.id} --branch &lt;branch&gt;</code></p>
          : sources.map((source) => <PublishSetting key={source.id} source={source} named={sources.length > 1} edit={props.edit} now={props.now} />)}
        {props.edit ? null : <p className="field-hint">Only an admin can change these settings.</p>}
      </section>
      <StepAgentsSection key={`steps:${project.id}`} projectId={project.id} playbook={props.project.playbook} agents={props.teamAgents} runEnvironment={props.runEnvironment} github={props.github} environmentSaves={environmentSaves} />
      {props.runEnvironment ? <RunEnvironmentSection key={project.id} projectId={project.id} access={props.runEnvironment} onSaved={() => setEnvironmentSaves((value) => value + 1)} /> : null}
    </div>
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

/** The checkbox itself, the same here and in "Add project". */
export function PublishResultsOption(props: { checked: boolean; disabled: boolean; describedBy?: string; onChange: (checked: boolean) => void }) {
  return <label className="setup-option setup-template">
    <input type="checkbox" checked={props.checked} disabled={props.disabled} aria-describedby={props.describedBy} onChange={(event) => props.onChange(event.target.checked)} />
    <span><strong>Publish results on the pull request</strong><span className="field-hint">{PUBLISH_RESULTS_HINT}</span></span>
  </label>;
}
