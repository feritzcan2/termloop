import type { Overview } from "../model/board-model.js";
import { routeHref } from "../state/route.js";
import { ChangeRow } from "./Board.js";
import { PageHead, StatePanel } from "./parts.js";
import type { CheckAgain } from "./TryAgain.js";

export function OverviewView(props: { overview: Overview; now: number; /** Somebody else has to set the server up. */ viewer?: boolean; onCheckAgain?: CheckAgain | null }) {
  const { overview, now } = props;
  const crumbs = [{ label: "Overview" }];
  if (overview.projects.length === 0) {
    return <>
      <PageHead crumbs={crumbs} />
      <div className="page-body">{props.viewer ? <StatePanel title="An admin has to finish setting up this server." /> : <StatePanel title="No Projects on this server yet">
        <p>Pull requests of the Projects you add appear here.</p>
      </StatePanel>}</div>
    </>;
  }
  return <div className="overview">
    <PageHead crumbs={crumbs} />
    <h2 className="visually-hidden">Overview</h2>
    <section aria-labelledby="needs-person-heading">
      <header className="group-head">
        <h3 id="needs-person-heading">Needs a person</h3>
        <span className="column-count">{overview.needsPerson.length}</span>
      </header>
      {overview.needsPerson.length === 0
        ? <p className="group-empty">Nothing is waiting on a person.</p>
        : <ol className="rows">
          {overview.needsPerson.map((change) => <li key={`${change.projectId}/${change.taskId}`}><ChangeRow change={change} now={now} showProject onCheckAgain={props.onCheckAgain} /></li>)}
        </ol>}
    </section>

    <section className="overview-projects" aria-labelledby="projects-heading">
      <header className="group-head">
        <h3 id="projects-heading">Projects</h3>
        <span className="column-count">{overview.projects.length}</span>
      </header>
      <ul className="rows">{overview.projects.map((project) => <ProjectRow key={project.projectId} project={project} />)}</ul>
    </section>
  </div>;
}

/** A Project as a row: its Playbook drawn as a line of steps with the changes
    at each. */
function ProjectRow(props: { project: Overview["projects"][number] }) {
  const { project } = props;
  return <li className="project-row">
    <div>
      <h4><a className="stretched" href={routeHref({ view: "board", projectId: project.projectId, attentionOnly: false })}>{project.name}</a></h4>
      {project.pipelineName ? <p className="pipeline-name">{project.pipelineName}</p> : null}
    </div>
    {!project.hasPlaybook
      ? <p className="quiet">No Playbook configured.</p>
      : <ol className="track" aria-label={`Changes per step in ${project.name}`}>
        {project.steps.map((step) => <li key={step.id} className={step.count ? "occupied" : "empty"} title={`${step.title}: ${step.count}${step.attentionCount ? `, ${step.attentionCount} need a person` : ""}`}>
          <span className="track-title">{step.title}</span>
          <span className="track-count">{step.attentionCount ? <span className="status-dot" /> : null}{step.count}</span>
          {step.attentionCount ? <span className="visually-hidden">, {step.attentionCount} need a person</span> : null}
        </li>)}
      </ol>}
    <div className="project-open">
      <span>{project.changeCount} open</span>
      {project.attentionCount ? <a href={routeHref({ view: "board", projectId: project.projectId, attentionOnly: true })}>{project.attentionCount} need a person</a> : null}
    </div>
  </li>;
}
