import type { TaskSourceFailureReason } from "@termloop/contract/current";
import type { ProjectBoard, SourceView } from "../model/board-model.js";
import type { ChangeView } from "../model/change-model.js";
import { formatAgo } from "../model/duration.js";
import { routeHref } from "../state/route.js";
import { AttentionNote, Elapsed, GateBadge, PullRequestRef, StatePanel, VerdictBadge } from "./parts.js";

export function BoardView(props: { board: ProjectBoard; attentionOnly: boolean; now: number }) {
  const { board, attentionOnly, now } = props;
  const filterHref = routeHref({ view: "board", projectId: board.projectId, attentionOnly: !attentionOnly });
  return <div className="board-view">
    <header className="board-head">
      <div>
        <h2>{board.name}</h2>
        <p className="pipeline-name">
          {board.pipelineName ?? "No Playbook"} · {board.changeCount} open {board.changeCount === 1 ? "change" : "changes"}
        </p>
      </div>
      <div className="board-tools">
        <SourceStatus sources={board.sources} now={now} />
        <a className={`filter-toggle${attentionOnly ? " on" : ""}`} href={filterHref}>
          <span className="attention-mark" aria-hidden="true">!</span>
          {attentionOnly ? "Showing only changes that need a person · show all" : "Show only changes that need a person"}
          <span className={`count-pill${board.attentionCount ? " hot" : ""}`}>{board.attentionCount}</span>
        </a>
      </div>
    </header>
    {board.pipelineName === null
      ? <StatePanel title="This Project has no Playbook">
        <p>Changes appear in columns once the Project has a Playbook with milestones.</p>
      </StatePanel>
      : board.changeCount === 0
        ? <StatePanel title="No open changes">
          <p>Pull requests opened against {board.sources.flatMap((source) => source.trackedBranches).join(", ") || "a tracked branch"} become changes here automatically.</p>
        </StatePanel>
        : <ol className="board" aria-label={`${board.name} Playbook`}>
          {board.columns.map((column) => {
            const changes = attentionOnly ? column.changes.filter((change) => change.attention) : column.changes;
            return <li key={column.id} className={`column column-${column.id}`} aria-labelledby={`col-${column.id}`}>
              <header className="column-head">
                <h3 id={`col-${column.id}`}>{column.title}</h3>
                {column.gate ? <GateBadge gate={column.gate} compact /> : null}
                <span className="column-count">{column.changes.length}</span>
                {column.attentionCount ? <span className="hot-count" title={`${column.attentionCount} need a person`}>{column.attentionCount}<span className="visually-hidden"> need a person</span></span> : null}
              </header>
              {changes.length === 0
                ? <p className="column-empty">{attentionOnly && column.changes.length ? "Nothing here needs a person" : "Empty"}</p>
                : <ul className="cards">{changes.map((change) => <li key={change.taskId}><ChangeCard change={change} now={now} /></li>)}</ul>}
            </li>;
          })}
        </ol>}
  </div>;
}

export function ChangeCard(props: { change: ChangeView; now: number }) {
  const { change, now } = props;
  const pr = change.pullRequest;
  return <article className={`card verdict-edge-${change.verdict}${change.attention ? " needs-person" : ""}`} aria-label={change.title}>
    <h4 className="card-title">
      <a href={routeHref({ view: "change", projectId: change.projectId, taskId: change.taskId })}>{change.title}</a>
    </h4>
    {change.attention ? <AttentionNote attention={change.attention} /> : null}
    <div className="card-row">
      <VerdictBadge verdict={change.verdict} />
      <Elapsed since={change.sinceEpochMs} now={now} prefix={change.verdict === "done" ? "done " : "for "} />
    </div>
    <dl className="card-meta">
      {pr ? <>
        <div><dt className="visually-hidden">Pull request</dt><dd><PullRequestRef pullRequest={pr} />{pr.draft ? <span className="draft-tag">Draft</span> : null}</dd></div>
        <div><dt className="visually-hidden">Author</dt><dd className="author">{pr.authorLogin ? `@${pr.authorLogin}` : "unknown author"}</dd></div>
        <div className="branch-line"><dt className="visually-hidden">Head branch</dt><dd className="mono" title={pr.headBranch}>{pr.headBranch}</dd></div>
      </> : <div><dt className="visually-hidden">Pull request</dt><dd className="quiet">No pull request linked</dd></div>}
      {change.headCommit ? <div><dt className="visually-hidden">Commit</dt><dd className="mono commit">{change.headCommit}</dd></div> : null}
    </dl>
    {change.verdictOnOlderCommit ? <p className="stale-note">Verdict was given for an older commit</p> : null}
  </article>;
}

const SOURCE_FAILURES: Record<TaskSourceFailureReason, string> = {
  credentialsMissing: "GitHub credentials are missing",
  credentialsInvalid: "GitHub credentials were rejected",
  credentialsUnavailable: "GitHub credentials are unavailable",
  scopeInvalid: "the GitHub token lacks a needed scope",
  rateLimited: "GitHub rate-limited the server",
  providerUnavailable: "GitHub is unavailable",
  responseTooLarge: "GitHub's answer was too large",
  malformedResponse: "GitHub's answer could not be read",
};

function SourceStatus(props: { sources: readonly SourceView[]; now: number }) {
  const troubled = props.sources.filter((source) => source.runtimeState === "attention" || !source.enabled);
  if (props.sources.length === 0) return <span className="source-status warn">No pull-request source</span>;
  if (troubled.length === 0) {
    const latest = Math.max(...props.sources.map((source) => source.lastSuccessfulAtEpochMs ?? 0));
    return <span className="source-status">Pull requests synced{latest ? ` ${formatAgo(latest, props.now)}` : ""}</span>;
  }
  const first = troubled[0];
  return <span className="source-status warn" role="note">
    Pull-request source needs attention{first?.failureReason ? `: ${SOURCE_FAILURES[first.failureReason] ?? "unknown failure"}` : first && !first.enabled ? ": disabled" : ""}
    {first?.lastSuccessfulAtEpochMs ? ` · last sync ${formatAgo(first.lastSuccessfulAtEpochMs, props.now)}` : ""}
  </span>;
}
