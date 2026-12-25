import { useCallback, useEffect, useRef, useState } from "react";
import type { ProjectSetupPort } from "../state/project-setup.js";
import { agentReady, type SetupReadiness } from "../state/server-readiness.js";
import type { TeamPort } from "../state/team.js";
import { AddRepository } from "./AddRepository.js";
import type { GitHubAppAccess } from "./GitHubApp.js";
import { PageHead } from "./parts.js";
import { AgentRow } from "./SetUpRow.js";

/** "Add project": only the repository is asked. Shown only to a session the
    server reported as full scope; the daemon refuses every step for any
    other. */
export function AddProjectView(props: { setup: ProjectSetupPort; github?: GitHubAppAccess; team?: TeamPort | null; connected: boolean; initialRepository?: string; projects?: readonly string[] | undefined }) {
  const { setup, connected } = props;
  const [server, setServer] = useState<SetupReadiness | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const latest = useRef(0);
  const check = useCallback(() => {
    if (!connected) return;
    const asked = ++latest.current;
    setChecking(true);
    void setup.readiness().then((result) => {
      if (asked !== latest.current) return;
      setChecking(false);
      setError(result.ok ? null : result.message);
      if (result.ok) setServer(result.value);
    });
  }, [setup, connected]);
  useEffect(check, [check]);
  return <>
    <PageHead crumbs={[{ label: "Add project" }]} />
    <div className="settings-page">
      <h2 className="visually-hidden">Add project</h2>
      {error ? <p className="access-error" role="alert">{error} <button type="button" className="link-button" disabled={checking} onClick={check}>Try again</button></p> : null}
      {server && !server.agents.some(agentReady) ? <section className="detail-section">
        <h3 className="section-title">Needed first</h3>
        <ul className="set-up-rows"><AgentRow agents={server.agents} controls={props.team ? { port: props.team.agentSetup, connected, checking, onEnded: check } : null} /></ul>
      </section> : null}
      <section className="detail-section">
        <h3 className="section-title">Repository</h3>
        <AddRepository setup={setup} github={props.github?.admin ? props.github.port : null} connected={connected} server={server} {...(props.initialRepository ? { initialRepository: props.initialRepository } : {})} projects={props.projects} onChecked={check} />
      </section>
    </div>
  </>;
}
