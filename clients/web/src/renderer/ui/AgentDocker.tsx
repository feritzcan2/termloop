import { useId, useState } from "react";
import type { ProjectAgentDockerDto } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";
import type { RunEnvironmentAccess } from "./EnvironmentState.js";

/** What it is, once; why it is on or off, the server says. */
const WHAT = "Each job can get an empty Docker of its own, for tests that start containers. It is removed with the job, and has wider rights on the server than the job itself. Never for changes from people outside the repository.";

/** Whether the Project's jobs get a Docker of their own. */
export function AgentDockerSetting(props: { docker: ProjectAgentDockerDto; /** The Project is being prepared. */ preparing: boolean; projectId: string; access: RunEnvironmentAccess; onChanged: () => Promise<void> }) {
  const { docker, projectId, access } = props;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const id = useId();
  const change = (on: boolean) => {
    if (busy || !access.port) return;
    setBusy(true);
    setError(null);
    void access.port.setAgentDocker(projectId, on).then(async (result) => {
      if (!result.ok) setError(result.message);
      await props.onChanged();
      setBusy(false);
    });
  };
  const asks = docker.asks === true && !docker.on;
  // Nobody decided yet: the setup that runs finds out.
  const trying = props.preparing && !docker.on && !asks && !docker.decidedBy && docker.need !== undefined;
  const state = <span aria-hidden={access.admin && !trying || undefined}>{docker.on ? "On" : trying ? "Trying…" : "Off"}</span>;
  return <div className="setting">
    <div className="setting-words">
      <p id={id} className="setting-title">Docker for agents</p>
      {asks ? <p className="setting-problem">{docker.need?.kind === "testcontainers" ? "Tests here need Docker." : "Tests here may need Docker."}</p> : null}
      <p id={`${id}-hint`}>{cleanLine(docker.explanation, 800)}</p>
      <p className="setting-note">{WHAT}</p>
    </div>
    {!access.admin ? <span className="quiet">{state}</span>
      : asks ? <button type="button" className="button" aria-describedby={`${id} ${id}-hint`} aria-busy={busy || undefined} disabled={!access.connected || busy} onClick={() => change(true)}>Allow</button>
        : <button
          type="button" role="switch" className="switch" aria-checked={docker.on} aria-labelledby={id} aria-describedby={`${id}-hint`}
          aria-busy={busy || undefined} disabled={!access.connected || busy} onClick={() => change(!docker.on)}
        ><span className="switch-track" aria-hidden="true" />{state}</button>}
    {error ? <p className="access-error setting-more" role="alert">{error}</p> : null}
  </div>;
}
