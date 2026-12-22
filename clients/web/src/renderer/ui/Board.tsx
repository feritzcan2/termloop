import type { TaskSourceFailureReason } from "@termloop/contract/current";
import { DONE_COLUMN_ID, STOPPED_COLUMN_ID, UNPLACED_COLUMN_ID, type BoardColumn, type ProjectBoard, type SourceView } from "../model/board-model.js";
import type { ChangeView } from "../model/change-model.js";
import { formatAgo } from "../model/duration.js";
import { routeHref } from "../state/route.js";
import { Glyph, StatusIcon } from "./icons.js";
import { AttentionNote, Elapsed, FixChip, GateBadge, PageHead, PullRequestRef, StatePanel, VerdictBadge } from "./parts.js";

export type BoardLayout = "board" | "list";

export function BoardView(props: { board: ProjectBoard; attentionOnly: boolean; layout?: BoardLayout; now: number }) {
  const { board, attentionOnly, now } = props;
  const layout = props.layout ?? "board";
  const href = (next: Partial<{ attentionOnly: boolean; layout: BoardLayout }>) => {
    const nextLayout = next.layout ?? layout;
    return routeHref({
      view: "board",
      projectId: board.projectId,
      attentionOnly: next.attentionOnly ?? attentionOnly,
      ...(nextLayout === "list" ? { layout: "list" as const } : {}),
    });
  };
  const hasChanges = board.pipelineName !== null && board.changeCount > 0;
  return <div className="board-view">
    <PageHead crumbs={[{ label: "Overview", href: routeHref({ view: "overview" }) }, { label: board.name }]}>
      <SourceStatus sources={board.sources} now={now} />
      <a className="button" href={routeHref({ view: "workflow", projectId: board.projectId })}>Workflow</a>
      <a className="button" href={routeHref({ view: "projectSettings", projectId: board.projectId })}>Settings</a>
    </PageHead>
    <div className="view-bar">
      <div className="view-title">
        <h2>{board.name}</h2>
        <p className="pipeline-name">
          {board.pipelineName ?? "No Playbook"} · {board.changeCount} open {board.changeCount === 1 ? "change" : "changes"}
        </p>
      </div>
      {hasChanges ? <div className="view-tools">
        <a className={`filter-chip${attentionOnly ? " on" : ""}`} href={href({ attentionOnly: !attentionOnly })}>
          <Glyph name="attention" />
          {attentionOnly ? "Showing only changes that need a person · show all" : "Show only changes that need a person"}
          <span className={`chip-count${board.attentionCount ? " hot" : ""}`}>{board.attentionCount}</span>
        </a>
        <nav className="segmented" aria-label="Layout">
          <a href={href({ layout: "board" })} aria-current={layout === "board" ? "true" : undefined}><Glyph name="board" />Board</a>
          <a href={href({ layout: "list" })} aria-current={layout === "list" ? "true" : undefined}><Glyph name="list" />List</a>
        </nav>
      </div> : null}
    </div>
    {board.pipelineName === null
      ? <div className="page-body"><StatePanel title="This Project has no Playbook">
        <p>Changes appear in columns once the Project has a Playbook with steps.</p>
      </StatePanel></div>
      : board.changeCount === 0
        ? <div className="page-body"><StatePanel title="No open changes">
          <p>Pull requests opened against {board.sources.flatMap((source) => source.trackedBranches).join(", ") || "a tracked branch"} become changes here automatically.</p>
        </StatePanel></div>
        : layout === "list"
          ? <ChangeList board={board} attentionOnly={attentionOnly} now={now} />
          : <ol className="board" aria-label={`${board.name} Playbook`}>
            {board.columns.map((column) => {
              const changes = attentionOnly ? column.changes.filter((change) => change.attention) : column.changes;
              return <li key={column.id} className={`column column-${column.id}`} aria-labelledby={`col-${column.id}`}>
                <ColumnHead column={column} />
                {changes.length === 0
                  ? <p className="column-empty">{attentionOnly && column.changes.length ? "Nothing here needs a person" : "Empty"}</p>
                  : <ul className="cards">{changes.map((change) => <li key={change.taskId}><ChangeCard change={change} now={now} /></li>)}</ul>}
              </li>;
            })}
          </ol>}
  </div>;
}

function ColumnHead(props: { column: BoardColumn }) {
  const { column } = props;
  return <header className="column-head">
    <StatusIcon tone={column.id === DONE_COLUMN_ID ? "done" : column.id === STOPPED_COLUMN_ID ? "stopped" : column.id === UNPLACED_COLUMN_ID ? "pending" : "waiting"} />
    <h3 id={`col-${column.id}`} title={column.title}>{column.title}</h3>
    <span className="column-count">{column.changes.length}</span>
    {column.attentionCount ? <span className="hot-count" title={`${column.attentionCount} need a person`}>{column.attentionCount}<span className="visually-hidden"> need a person</span></span> : null}
    {column.gate ? <GateBadge gate={column.gate} compact /> : null}
  </header>;
}

export function ChangeCard(props: { change: ChangeView; now: number }) {
  const { change, now } = props;
  const pr = change.pullRequest;
  return <article className={`card${change.attention ? " needs-person" : ""}`} aria-label={change.title}>
    <div className="card-top">
      <span className="card-id">{pr ? <PullRequestRef pullRequest={pr} /> : "No pull request"}</span>
      {pr?.draft ? <span className="draft-tag">Draft</span> : null}
      <Elapsed since={change.sinceEpochMs} now={now} prefix={change.verdict === "done" ? "done " : "for "} />
    </div>
    <h4 className="card-title">
      <a className="stretched" href={routeHref({ view: "change", projectId: change.projectId, taskId: change.taskId })}>{change.title}</a>
    </h4>
    {change.attention ? <AttentionNote attention={change.attention} /> : null}
    <div className="card-chips">
      <VerdictBadge verdict={change.verdict} />
      {change.fix ? <FixChip fix={change.fix} /> : null}
      {pr ? <span className="chip mono" title={pr.headBranch}><Glyph name="branch" /><span className="chip-text"><span className="visually-hidden">Head branch </span>{pr.headBranch}</span></span> : null}
    </div>
    <div className="card-foot">
      <span className="author"><Glyph name="person" /><span className="visually-hidden">Author </span>{pr?.authorLogin ? `@${pr.authorLogin}` : "unknown author"}</span>
      {change.headCommit ? <span className="mono commit"><Glyph name="commit" /><span className="visually-hidden">{change.headCommitReported ? "Head commit " : "Last reviewed commit "}</span>{change.headCommit}</span> : null}
    </div>
    {change.verdictOnOlderCommit ? <p className="stale-note">Verdict was given for an older commit</p> : null}
  </article>;
}

function ChangeList(props: { board: ProjectBoard; attentionOnly: boolean; now: number }) {
  const { board, attentionOnly, now } = props;
  const groups = board.columns
    .map((column) => ({ column, changes: attentionOnly ? column.changes.filter((change) => change.attention) : column.changes }))
    .filter((group) => group.changes.length > 0);
  if (groups.length === 0) {
    return <div className="page-body"><StatePanel title="Nothing needs a person">
      <p>Every open change in {board.name} is moving on its own.</p>
    </StatePanel></div>;
  }
  return <div className="list" aria-label={`${board.name} changes by step`}>
    {groups.map(({ column, changes }) => <section key={column.id} className={`list-group column-${column.id}`} aria-labelledby={`col-${column.id}`}>
      <ColumnHead column={column} />
      <ul className="rows">{changes.map((change) => <li key={change.taskId}><ChangeRow change={change} now={now} /></li>)}</ul>
    </section>)}
  </div>;
}

/** One change as a dense list row; the title link covers the whole row. */
export function ChangeRow(props: { change: ChangeView; now: number; showProject?: boolean }) {
  const { change, now } = props;
  const pr = change.pullRequest;
  return <div className={`row${change.attention ? " needs-person" : ""}`}>
    <VerdictBadge verdict={change.verdict} bare />
    <span className="row-id">{pr ? <PullRequestRef pullRequest={pr} /> : "—"}</span>
    <a className="row-title stretched" href={routeHref({ view: "change", projectId: change.projectId, taskId: change.taskId })}>{change.title}</a>
    {change.attention ? <span className={`attention-chip attention-${change.attention.kind}`}><Glyph name="attention" /><span className="visually-hidden">Needs a person: </span>{change.attention.label}</span> : null}
    {change.fix ? <FixChip fix={change.fix} /> : null}
    <span className="row-meta">
      {props.showProject ? <span className="chip"><Glyph name="project" />{change.projectName}</span> : null}
      {pr && !props.showProject ? <span className="chip mono row-branch" title={pr.headBranch}><Glyph name="branch" /><span className="chip-text">{pr.headBranch}</span></span> : null}
      <span className="row-author">{pr?.authorLogin ? `@${pr.authorLogin}` : ""}</span>
      <Elapsed since={change.sinceEpochMs} now={now} />
    </span>
  </div>;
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
  if (props.sources.length === 0) return <span className="source-status warn"><Glyph name="pullRequest" />No pull-request source</span>;
  if (troubled.length === 0) {
    const latest = Math.max(...props.sources.map((source) => source.lastSuccessfulAtEpochMs ?? 0));
    return <span className="source-status"><Glyph name="pullRequest" />Pull requests synced{latest ? ` ${formatAgo(latest, props.now)}` : ""}</span>;
  }
  const first = troubled[0];
  return <span className="source-status warn" role="note">
    <Glyph name="pullRequest" />Pull-request source needs attention{first?.failureReason ? `: ${SOURCE_FAILURES[first.failureReason] ?? "unknown failure"}` : first && !first.enabled ? ": disabled" : ""}
    {first?.lastSuccessfulAtEpochMs ? ` · last sync ${formatAgo(first.lastSuccessfulAtEpochMs, props.now)}` : ""}
  </span>;
}
