import type { PlaybookJobDto, PlaybookMilestoneDto } from "@termloop/contract/current";
import { agentName, JOB_KINDS, jobText, type NamedAgents } from "../model/workflow-facts.js";
import { cleanLine } from "../model/untrusted.js";
import { Glyph, type GlyphName } from "./icons.js";
import type { Loaded } from "./parts.js";

const KIND_GLYPHS: Record<PlaybookJobDto["kind"], GlyphName> = { ask: "agent", do: "commit", wait: "tick", tell: "comment" };

/** The Jobs a workflow is made from. A step copies its Job, so a Job says
    nothing about what a step does now. */
export function JobList(props: { jobs: Loaded<readonly PlaybookJobDto[]>; steps: readonly PlaybookMilestoneDto[]; agents: NamedAgents; onAsk: ((job: PlaybookJobDto) => void) | null }) {
  const { jobs, onAsk } = props;
  return <section className="job-list" aria-labelledby="workflow-jobs">
    <header className="group-head"><h3 id="workflow-jobs">Jobs</h3></header>
    {jobs.kind === "loading" ? <p className="group-empty" role="status">Loading…</p>
      : jobs.kind === "failed" ? <p className="access-error" role="alert">{jobs.message}</p>
        : <ul className="rows">
          {jobs.value.map((job) => {
            const { word, hint } = JOB_KINDS[job.kind];
            const used = props.steps.filter((step) => step.checkId === job.id || step.fixerJob?.jobId === job.id).length;
            return <li key={job.id}>
              <details className="job">
                <summary>
                  <span className="job-kind" title={hint}><Glyph name={KIND_GLYPHS[job.kind]} />{word}</span>
                  <span className="job-name">{cleanLine(job.name, 80)}</span>
                  <span className="job-fact">{job.teamAgentId ? agentName(job.teamAgentId, props.agents) : job.kind === "wait" || job.kind === "tell" ? "No agent" : "Chosen by the step"}</span>
                  <span className="job-fact">{used ? `In ${used} ${used === 1 ? "step" : "steps"}` : ""}</span>
                  <span className="job-fact">{job.builtIn ? "Built in" : "This Project"}</span>
                </summary>
                <div className="job-text">
                  <p>{jobText(job)}</p>
                  {onAsk && !job.builtIn ? <button type="button" className="button small" onClick={() => onAsk(job)}>Ask to change this</button> : null}
                </div>
              </details>
            </li>;
          })}
        </ul>}
  </section>;
}
