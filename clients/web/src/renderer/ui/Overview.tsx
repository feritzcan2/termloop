import type { Overview } from "../model/board-model.js";
import { DONE_COLUMN_ID, UNPLACED_COLUMN_ID } from "../model/board-model.js";
import { routeHref } from "../state/route.js";
import { ChangeRow } from "./Board.js";
import { Glyph } from "./icons.js";
import { GateBadge, PageHead, StatePanel } from "./parts.js";

export function OverviewView(props: { overview: Overview; now: number; canAdd?: boolean }) {
  const { overview, now } = props;
  const crumbs = [{ label: "Overview" }];
  if (overview.projects.length === 0) {
    return <>
      <PageHead crumbs={crumbs} />
      <div className="page-body"><StatePanel title="No Projects on this server yet">
        <p>When a Project is added with a pull-request Task Source and a Playbook, its changes appear here.</p>
        {props.canAdd ? <p><a className="button primary" href={routeHref({ view: "addProject" })}>Add project</a></p> : null}
      </StatePanel></div>
    </>;
  }
  return <div className="overview">
    <PageHead crumbs={crumbs} />
    <div className="view-bar">
      <div className="view-title">
        <h2>Overview</h2>
        <p className="pipeline-name">{overview.projects.length} {overview.projects.length === 1 ? "Project" : "Projects"} · {overview.changeCount} open changes</p>
      </div>
      {props.canAdd ? <a className="button" href={routeHref({ view: "addProject" })}>Add project</a> : null}
    </div>
    <div className="page-body overview-body">
      <section className="overview-attention" aria-labelledby="needs-person-heading">
        <header className="group-head">
          <Glyph name="attention" />
          <h3 id="needs-person-heading">Needs a person</h3>
          <span className={`column-count${overview.needsPerson.length ? " hot" : ""}`}>{overview.needsPerson.length}</span>
        </header>
        {overview.needsPerson.length === 0
          ? <p className="group-empty">Nothing is waiting on a person. Every change is moving on its own.</p>
          : <ol className="rows">
            {overview.needsPerson.map((change) => <li key={`${change.projectId}/${change.taskId}`}><ChangeRow change={change} now={now} showProject /></li>)}
          </ol>}
      </section>

      <section className="overview-projects" aria-labelledby="projects-heading">
        <header className="group-head plain">
          <Glyph name="project" />
          <h3 id="projects-heading">Projects</h3>
          <span className="column-count">{overview.projects.length}</span>
        </header>
      <ul className="project-grid">
        {overview.projects.map((project) => {
          const max = Math.max(1, ...project.steps.map((step) => step.count));
          return <li key={project.projectId} className="project-card">
            <header>
              <h4><a className="stretched" href={routeHref({ view: "board", projectId: project.projectId, attentionOnly: false })}>{project.name}</a></h4>
              {project.attentionCount
                ? <a className="chip hot" href={routeHref({ view: "board", projectId: project.projectId, attentionOnly: true })}>{project.attentionCount} need a person</a>
                : <span className="chip">{project.changeCount} open</span>}
            </header>
            {project.pipelineName ? <p className="pipeline-name">{project.pipelineName}</p> : null}
            {!project.hasPlaybook
              ? <p className="quiet">No Playbook configured.</p>
              : <table className="step-counts">
                <caption className="visually-hidden">Changes per step in {project.name}</caption>
                <thead className="visually-hidden"><tr><th scope="col">Step</th><th scope="col">Changes</th><th scope="col">Need a person</th></tr></thead>
                <tbody>
                  {project.steps.map((step) => <tr key={step.id} className={step.id === DONE_COLUMN_ID ? "done" : step.id === UNPLACED_COLUMN_ID ? "unplaced" : undefined}>
                    <th scope="row">
                      <span className="step-title">{step.gate ? <GateBadge gate={step.gate} compact /> : null}{step.title}</span>
                    </th>
                    <td className="bar-cell">
                      <span className="bar" aria-hidden="true">
                        <span className="bar-fill" style={{ width: `${(step.count / max) * 100}%` }}>
                          {step.attentionCount ? <span className="bar-hot" style={{ width: `${(step.attentionCount / Math.max(1, step.count)) * 100}%` }} /> : null}
                        </span>
                      </span>
                      <span className="bar-count">{step.count}</span>
                    </td>
                    <td className="hot-cell">{step.attentionCount ? <span className="hot-count">{step.attentionCount}<span className="visually-hidden"> need a person</span></span> : <span className="visually-hidden">0</span>}</td>
                  </tr>)}
                </tbody>
              </table>}
          </li>;
        })}
      </ul>
      </section>
    </div>
  </div>;
}
