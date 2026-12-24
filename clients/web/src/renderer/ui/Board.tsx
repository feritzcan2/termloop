import type { TaskSourceFailureReason } from "@termloop/contract/current";
import { DONE_COLUMN_ID, OFF_COLUMN_ID, STOPPED_COLUMN_ID, type BoardColumn, type ProjectBoard, type SourceView } from "../model/board-model.js";
import type { ChangeView } from "../model/change-model.js";
import { formatAgo } from "../model/duration.js";
import { needsYou } from "../model/line-changes.js";
import { OFF_WORDS } from "../model/off-change.js";
import { nextActor } from "../model/next-actor.js";
import { routeHref } from "../state/route.js";
import { Glyph, StatusIcon } from "./icons.js";
import { EveryoneOff } from "./Developers.js";
import { LineStates } from "./LineStates.js";
import { AttentionNote, Elapsed, FixChip, GateBadge, NextActorCell, PageHead, PullRequestRef, StatePanel, VerdictBadge } from "./parts.js";
import { ErrorCell, type CheckAgain } from "./TryAgain.js";

export type BoardLayout = "board" | "list";

export function BoardView(props: { board: ProjectBoard; attentionOnly: boolean; layout?: BoardLayout; step?: string | undefined; now: number; onCheckAgain?: CheckAgain | null }) {
  const { attentionOnly, now, step } = props;
  const board = step === undefined ? props.board : onlyAtStep(props.board, step);
  const layout = props.layout ?? "board";
  const href = (next: Partial<{ attentionOnly: boolean; layout: BoardLayout; step: undefined }>) => {
    const nextLayout = next.layout ?? layout;
    return routeHref({
      view: "board",
      projectId: board.projectId,
      attentionOnly: next.attentionOnly ?? attentionOnly,
      ...(nextLayout === "list" ? { layout: "list" as const } : {}),
      ...(step === undefined || "step" in next ? {} : { step }),
    });
  };
  const hasChanges = board.pipelineName !== null && props.board.changeCount > 0;
  return <div className="board-view calm">
    <PageHead crumbs={[{ label: "Changes" }]}><SourceStatus sources={board.sources} now={now} /></PageHead>
    <h2 className="visually-hidden">Changes</h2>
    {board.everyoneOff ? <EveryoneOff projectId={board.projectId} /> : null}
    {hasChanges ? <div className="view-bar">
      <nav className="segmented" aria-label="Layout">
        <a href={href({ layout: "board" })} aria-current={layout === "board" ? "true" : undefined}><Glyph name="board" />Board</a>
        <a href={href({ layout: "list" })} aria-current={layout === "list" ? "true" : undefined}><Glyph name="list" />List</a>
      </nav>
      <div className="view-tools">
        {step === undefined ? null : <a className="filter-chip on" href={href({ step: undefined })} aria-label="Showing only the changes at one step. Show all">{board.columns.find((column) => column.id === step)?.title ?? "A removed step"} <span className="chip-count" aria-hidden="true">Show all</span></a>}
        <span className="view-count">{board.changeCount} open</span>
        <a className={`filter-chip${attentionOnly ? " on" : ""}`} href={href({ attentionOnly: !attentionOnly })} aria-label={attentionOnly ? "Showing only changes that need a person. Show all" : `Show only the ${board.attentionCount} changes that need a person`}>
          <Glyph name="person" />Needs a person <span className="chip-count">{board.attentionCount}</span>
        </a>
      </div>
    </div> : null}
    {board.pipelineName === null
      ? <div className="page-body"><StatePanel title="This Project has no Playbook">
        <p>Its changes appear here once it has one.</p>
      </StatePanel></div>
      : board.changeCount === 0
        ? <div className="page-body"><StatePanel title="No open changes">
          <p>{step === undefined ? null : "At this step. "}Pull requests opened against {board.sources.flatMap((source) => source.trackedBranches).join(", ") || "a tracked branch"} appear here.</p>
        </StatePanel></div>
        : layout === "list"
          ? <ChangeList board={board} attentionOnly={attentionOnly} now={now} onCheckAgain={props.onCheckAgain} />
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

/** The board with only the changes that stand, or stopped, at one step. */
function onlyAtStep(board: ProjectBoard, step: string): ProjectBoard {
  const columns = board.columns.map((column) => {
    const changes = column.changes.filter(({ position }) => "milestoneId" in position && position.milestoneId === step);
    return { ...column, changes, attentionCount: changes.filter((change) => change.attention).length };
  });
  const count = (of: "attentionCount" | "changes") => columns.reduce((sum, column) => sum + (of === "changes" ? column.changes.length : column.attentionCount), 0);
  return { ...board, columns, changeCount: count("changes"), attentionCount: count("attentionCount") };
}

function ColumnHead(props: { column: BoardColumn }) {
  const { column } = props;
  return <header className="column-head">
    {column.gate
      ? <GateBadge gate={column.gate} compact />
      : <StatusIcon tone={column.id === DONE_COLUMN_ID ? "done" : column.id === STOPPED_COLUMN_ID ? "stopped" : column.id === OFF_COLUMN_ID ? "off" : "pending"} />}
    <h3 id={`col-${column.id}`} title={column.title}>{column.title}</h3>
    <span className="column-count">{column.changes.length}</span>
    {column.attentionCount ? <span className="status-dot" title={`${column.attentionCount} need a person`}><span className="visually-hidden">{column.attentionCount} need a person</span></span> : null}
  </header>;
}

export function ChangeCard(props: { change: ChangeView; now: number }) {
  const { change, now } = props;
  const pr = change.pullRequest;
  return <article className="card" aria-label={change.title}>
    <div className="card-top">
      <span className="card-id">{pr ? <PullRequestRef pullRequest={pr} short /> : "No pull request"}</span>
      {pr?.draft ? <span className="draft-tag">Draft</span> : null}
      <Elapsed since={change.sinceEpochMs} now={now} />
    </div>
    <h4 className="card-title">
      <a className="stretched" href={routeHref({ view: "change", projectId: change.projectId, taskId: change.taskId })}>{change.title}</a>
    </h4>
    {change.attention ? <AttentionNote attention={change.attention} /> : null}
    <div className="card-chips">
      {change.lines.length > 1 && !change.closedUnmerged && !change.off ? <LineStates lines={change.lines} /> : <VerdictBadge verdict={change.verdict} asks={needsYou(change)} />}
      {change.fix ? <FixChip fix={change.fix} /> : null}
    </div>
    <div className="card-foot">
      {pr ? <span className="mono" title={pr.headBranch}><span className="visually-hidden">Head branch </span>{pr.headBranch}</span> : null}
      <span className="author"><span className="visually-hidden">Author </span>{pr?.authorLogin ? `@${pr.authorLogin}` : "unknown author"}</span>
    </div>
    {change.verdictOnOlderCommit ? <p className="stale-note">Verdict was given for an older commit</p> : null}
  </article>;
}

function ChangeList(props: { board: ProjectBoard; attentionOnly: boolean; now: number; onCheckAgain?: CheckAgain | null | undefined }) {
  const { board, attentionOnly, now } = props;
  const groups = board.columns
    .map((column) => ({ column, changes: attentionOnly ? column.changes.filter((change) => change.attention) : column.changes }))
    .filter((group) => group.changes.length > 0);
  if (groups.length === 0) {
    return <div className="page-body"><StatePanel title="Nothing needs a person">
      <p>No open change in {board.name} waits for one.</p>
    </StatePanel></div>;
  }
  return <div className="list" aria-label={`${board.name} changes by step`}>
    {groups.map(({ column, changes }) => <section key={column.id} className={`list-group column-${column.id}`} aria-labelledby={`col-${column.id}`}>
      <ColumnHead column={column} />
      <ul className="rows">{changes.map((change) => <li key={change.taskId}><ChangeRow change={change} now={now} onCheckAgain={props.onCheckAgain} /></li>)}</ul>
    </section>)}
  </div>;
}

/** One change as a row of an aligned list; the title link covers the whole
    row. With `showProject` the list mixes Projects, so the row names its
    Project instead of its branch and author. */
export function ChangeRow(props: { change: ChangeView; now: number; showProject?: boolean; onCheckAgain?: CheckAgain | null | undefined }) {
  const { change, now } = props;
  const pr = change.pullRequest;
  const actor = nextActor(change);
  const failedAt = change.attention?.kind === "cannotEvaluate" && change.position.kind === "step" ? change.position.milestoneId : null;
  return <div className={`row change-row calm${props.showProject ? " with-project" : ""}`}>
    <VerdictBadge verdict={change.verdict} asks={needsYou(change)} bare />
    <span className="row-id">{pr ? <PullRequestRef pullRequest={pr} short /> : <span title="No pull request">—</span>}</span>
    <span className="row-main">
      <a className="row-title stretched" href={routeHref({ view: "change", projectId: change.projectId, taskId: change.taskId })}>{change.title}</a>
      {pr?.draft ? <span className="draft-tag">Draft</span> : null}
      {change.fix ? <FixChip fix={change.fix} /> : null}
    </span>
    {props.showProject
      ? <span className="row-fact row-minor row-step" title={change.positionTitle}>{change.lines.length > 1 ? <LineStates lines={change.lines} /> : change.positionTitle}</span>
      : <>
        {change.lines.length > 1 ? <span className="row-fact row-lines"><LineStates lines={change.lines} /></span> : <span className="row-fact row-minor mono" title={pr?.headBranch}>{pr?.headBranch}</span>}
        <span className="row-fact row-minor">{pr?.authorLogin ? `@${pr.authorLogin}` : ""}</span>
      </>}
    {change.off ? <span className="next-actor" aria-hidden="true"><span>{OFF_WORDS}</span></span> : actor && failedAt !== null && props.onCheckAgain ? <ErrorCell change={change} milestoneId={failedAt} actor={actor} onCheckAgain={props.onCheckAgain} /> : <NextActorCell actor={actor} />}
    {props.showProject ? <span className="row-fact row-project">{change.projectName}</span> : null}
    <Elapsed since={change.sinceEpochMs} now={now} />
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
    return <span className="source-status">Synced{latest ? ` ${formatAgo(latest, props.now)}` : ""}</span>;
  }
  const first = troubled[0];
  return <span className="source-status warn" role="note">
    <Glyph name="pullRequest" />Pull-request source needs attention{first?.failureReason ? `: ${SOURCE_FAILURES[first.failureReason] ?? "unknown failure"}` : first && !first.enabled ? ": disabled" : ""}
    {first?.lastSuccessfulAtEpochMs ? ` · last sync ${formatAgo(first.lastSuccessfulAtEpochMs, props.now)}` : ""}
  </span>;
}
