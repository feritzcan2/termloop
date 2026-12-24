import { useCallback, useEffect, useId, useRef, useState, type ReactNode } from "react";
import type { ProjectDto } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";
import type { GitHubAppPort } from "../state/github-app.js";
import type { GitHubToken } from "../state/github-token.js";
import { homeRoute } from "../state/project-choice.js";
import { repositoryInputProblem, setUpProject, type ProjectSetupPort } from "../state/project-setup.js";
import { routeHref } from "../state/route.js";
import { agentReady, readinessBlocks, type SetupReadiness } from "../state/server-readiness.js";
import { ConnectGitHub, TokenForm, TokenStored } from "./GitHubToken.js";
import { RepositoryChoicesState, RepositoryField, type RepositoryChoices } from "./RepositoryField.js";

const WORKING = { cloning: "Cloning on the server…", settingUp: "Setting up…", opening: "Opening…" } as const;

/** Asks for a repository, has the server clone it, gives the Project its
    defaults and opens it. */
export function AddRepository(props: {
  setup: ProjectSetupPort;
  /** Null when repositories can only be typed. */
  github: GitHubAppPort | null;
  connected: boolean;
  /** Null while not known. */
  server: SetupReadiness | null;
  initialRepository?: string;
  /** The Projects the dashboard lists, so that a new one opens once it is among them. */
  projects?: readonly string[] | undefined;
  /** What the server can do may have changed. */
  onChecked: () => void;
  /** Whether a Project is on its way. */
  onAdding?: ((adding: boolean) => void) | undefined;
}) {
  const { setup, github: port, connected, server, projects, onAdding } = props;
  const [repository, setRepository] = useState(props.initialRepository ?? "");
  const [error, setError] = useState<string | null>(null);
  const [stage, setStage] = useState<keyof typeof WORKING | null>(null);
  const [refused, setRefused] = useState(false);
  const [storing, setStoring] = useState(false);
  const [stored, setStored] = useState<GitHubToken | null>(null);
  /** Cloned, but not everything after that worked. */
  const [unfinished, setUnfinished] = useState<Readonly<{ project: ProjectDto; message: string }> | null>(null);
  const [opening, setOpening] = useState<string | null>(null);
  const [choices, setChoices] = useState<RepositoryChoices>({ list: null, loading: false, error: null });
  const field = useRef<HTMLInputElement>(null);
  const id = useId();
  const signedOut = server?.github.ok === false;

  const latestList = useRef(0);
  const listRepositories = useCallback(() => {
    if (!port || !connected) return;
    const asked = ++latestList.current;
    setChoices((known) => ({ ...known, loading: true, error: null }));
    void port.repositories().then((result) => {
      if (asked !== latestList.current) return;
      setChoices((known) => result.ok ? { list: result.value, loading: false, error: null } : { ...known, loading: false, error: result.message });
    });
  }, [port, connected]);
  useEffect(listRepositories, [listRepositories]);
  useEffect(() => () => onAdding?.(false), [onAdding]);
  // Somebody who left this page meanwhile is not taken to the Project.
  useEffect(() => {
    if (opening !== null && (!projects || projects.includes(opening))) window.location.hash = routeHref(homeRoute(opening));
  }, [opening, projects]);

  /** The typed repository, or null once the field says what is wrong. */
  const typed = () => {
    const problem = repositoryInputProblem(repository);
    setError(problem);
    if (!problem) return repository.trim();
    field.current?.focus();
    return null;
  };
  const finish = async (project: ProjectDto) => {
    setStage("settingUp");
    const result = await setUpProject(setup, project.id);
    setUnfinished(result.ok ? null : { project, message: result.message });
    setStage(result.ok ? "opening" : null);
    if (result.ok) setOpening(project.id);
  };
  const add = async (name: string) => {
    setStage("cloning");
    setError(null);
    onAdding?.(true);
    const result = await setup.cloneRepository(name);
    setRefused(!result.ok);
    if (result.ok) return finish(result.value);
    setStage(null);
    setError(result.message);
    onAdding?.(false);
  };
  const sendToken = (token: string) => {
    const name = port ? typed() : null;
    if (!port || !name) return null;
    setStoring(true);
    const sent = port.setToken(name, token);
    void sent.then(() => setStoring(false));
    return sent;
  };
  const tokenStored = (token: GitHubToken) => {
    setStored(token);
    setRefused(false);
    setError(null);
    props.onChecked();
    listRepositories();
    // What GitHub kept from being cloned can go on; without an agent that
    // runs, the button stays off.
    if (server?.agents.some(agentReady)) void add(repository.trim());
  };

  if (unfinished) {
    const { project, message } = unfinished;
    return <>
      <p className="access-error" role="alert">{cleanLine(project.name, 120)} was added, but not everything is set up. {message}</p>
      <div className="access-actions">
        <button type="button" className="button primary" disabled={!connected || stage !== null} aria-busy={stage !== null || undefined} onClick={() => void finish(project)}>{stage ? WORKING[stage] : "Try again"}</button>
        <a className="button" href={routeHref(homeRoute(project.id))}>Open it</a>
      </div>
    </>;
  }
  const locked = stage !== null || storing;
  const blocked = !connected || (server !== null && readinessBlocks(server));
  return <>
    <form className="access-form setup-form" onSubmit={(event) => { event.preventDefault(); const name = locked || blocked ? null : typed(); if (name) void add(name); }}>
      <label htmlFor={id}>GitHub repository</label>
      <RepositoryField field={field} id={id} value={repository} list={choices.list} disabled={locked} invalid={error !== null} describedBy={`${id}-hint${error ? ` ${id}-error` : ""}`} onValue={setRepository} />
      <p id={`${id}-hint`} className="field-hint">The server clones it. A large repository can take a few minutes.</p>
      <RepositoryChoicesState choices={choices} onRetry={listRepositories} />
      {error ? <p id={`${id}-error`} className="access-error" role="alert">{error}</p> : null}
      <div className="access-actions">
        <button type="submit" className="button primary" disabled={locked || blocked} aria-busy={stage !== null || undefined}>{stage ? WORKING[stage] : "Add project"}</button>
      </div>
    </form>
    {stored ? <TokenStored token={stored} next={stage || refused ? null : "Press Add project to go on."} /> : null}
    {port && (signedOut || refused) ? <ConnectSection signedOut={signedOut}>
      <TokenForm connected={connected && stage === null} send={sendToken} onSent={tokenStored} />
    </ConnectSection> : null}
  </>;
}

/** The ways to let the server read a repository it cannot reach yet. */
function ConnectSection(props: { signedOut: boolean; children: ReactNode }) {
  const headingId = useId();
  return <section aria-labelledby={headingId}>
    <h4 id={headingId} className="section-title">Connect GitHub</h4>
    <p className="quiet">{props.signedOut ? "This server has no access to GitHub yet." : "If the repository is private, give this server access to it."}</p>
    <ConnectGitHub
      app={<p className="access-actions"><a className="button" href={routeHref({ view: "github" })}>Set up the GitHub App</a></p>}
      token={<>
        <p className="field-hint">The token is checked against the repository above and used for all repositories of its owner. Then the server clones it.</p>
        {props.children}
      </>} />
  </section>;
}
