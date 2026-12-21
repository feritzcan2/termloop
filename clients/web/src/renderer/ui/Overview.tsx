import type { Overview } from "../model/board-model.js";
import { DONE_COLUMN_ID, UNPLACED_COLUMN_ID } from "../model/board-model.js";
import { routeHref } from "../state/route.js";
import { AttentionNote, Elapsed, GateBadge, PullRequestRef, StatePanel } from "./parts.js";

export function OverviewView(props: { overview: Overview; now: number }) {
  const { overview, now } = props;
  if (overview.projects.length === 0) {
    return <StatePanel title="No Projects on this server yet">
      <p>When a Project is added with a pull-request Task Source and a Playbook, its changes appear here.</p>
    </StatePanel>;
  }
  return <div className="overview">
    <section className="overview-attention" aria-labelledby="needs-person-heading">
      <header className="section-head">
        <h2 id="needs-person-heading">Needs a person</h2>
        <span className={`count-pill${overview.needsPerson.length ? " hot" : ""}`}>{overview.needsPerson.length}</span>
      </header>
      {overview.needsPerson.length === 0
        ? <p className="quiet">Nothing is waiting on a person. Every change is moving on its own.</p>
        : <ol className="attention-list">
          {overview.needsPerson.map((change) => <li key={`${change.projectId}/${change.taskId}`} className={`attention-row attention-${change.attention?.kind}`}>
            <div className="attention-row-main">
              <a className="change-link" href={routeHref({ view: "change", projectId: change.projectId, taskId: change.taskId })}>{change.title}</a>
              {change.attention ? <AttentionNote attention={change.attention} /> : null}
            </div>
            <div className="attention-row-meta">
              <span className="project-chip">{change.projectName}</span>
              {change.pullRequest ? <PullRequestRef pullRequest={change.pullRequest} /> : null}
              <Elapsed since={change.sinceEpochMs} now={now} />
            </div>
          </li>)}
        </ol>}
    </section>

    <section className="overview-projects" aria-labelledby="projects-heading">
      <header className="section-head">
        <h2 id="projects-heading">Projects</h2>
        <span className="count-pill">{overview.changeCount} open changes</span>
      </header>
      <ul className="project-grid">
        {overview.projects.map((project) => {
          const max = Math.max(1, ...project.steps.map((step) => step.count));
          return <li key={project.projectId} className="project-card">
            <header>
              <h3><a href={routeHref({ view: "board", projectId: project.projectId, attentionOnly: false })}>{project.name}</a></h3>
              {project.attentionCount
                ? <a className="count-pill hot" href={routeHref({ view: "board", projectId: project.projectId, attentionOnly: true })}>{project.attentionCount} need a person</a>
                : <span className="count-pill">{project.changeCount} open</span>}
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
  </div>;
}
