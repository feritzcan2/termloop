import { useCallback, useEffect, useRef, useState } from "react";
import type { ContainerRuntimeState } from "@termloop/contract/current";
import { dockerDown, DOWN_STEPS, type DockerDown } from "../model/docker-down.js";
import { cleanLine } from "../model/untrusted.js";
import { githubUrl, type GitHubAppPort, type PendingGitHubReturn } from "../state/github-app.js";
import type { GitHubTokenListing } from "../state/github-token.js";
import type { ProjectSetupPort } from "../state/project-setup.js";
import { routeHref } from "../state/route.js";
import { agentReady, type SetupReadiness } from "../state/server-readiness.js";
import type { TeamPort } from "../state/team.js";
import { AddRepository } from "./AddRepository.js";
import type { DockerAccess } from "./Docker.js";
import { CreateApp } from "./GitHubApp.js";
import { ConnectGitHub, TokenForm } from "./GitHubToken.js";
import { TokenListing } from "./GitHubTokenListing.js";
import { PageHead } from "./parts.js";
import { usePolled } from "./Requests.js";
import { AgentRow, LastResort, SetUpRow } from "./SetUpRow.js";

/** The last read of the server. `uninstalled`: its GitHub App is made, but
    sees no repository yet. */
type Read = Readonly<{ server: SetupReadiness; uninstalled: boolean }>;

async function readServer(setup: ProjectSetupPort, github: GitHubAppPort | null, cached: boolean) {
  const result = await setup.readiness(cached);
  if (!result.ok) return result;
  const status = result.value.githubStatus;
  const onlyApp = status?.state === "connected" && !status.tokens?.some((token) => token.state === "accepted");
  const seen = onlyApp && github ? await github.repositories() : null;
  return { ok: true, value: { server: result.value, uninstalled: seen !== null && !(seen.ok && seen.value.owners.some((entry) => entry.repositories.length)) } } as const;
}

/** Changes soon: the App is being installed, or a program set up elsewhere. */
const goesOn = ({ server, uninstalled }: Read) => uninstalled || server.agents.some((agent) => agent.setup?.blocked);

/** What a new server needs before its first Project, one row each. Only the
    first open row carries a button; the rows turn ready by themselves. */
export function SetUpView(props: { setup: ProjectSetupPort; github: GitHubAppPort | null; team: TeamPort | null; docker: DockerAccess; connected: boolean; returned: PendingGitHubReturn | null; projects: readonly string[]; onAdding: (adding: boolean) => void }) {
  const { setup, github, team, docker, connected, returned } = props;
  const looked = useRef(false);
  const read = useCallback(() => {
    const cached = looked.current;
    looked.current = true;
    return readServer(setup, github, cached);
  }, [setup, github]);
  const [finishing, setFinishing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { state, again } = usePolled<Read>(connected && !finishing ? read : null, goesOn, null);
  useEffect(() => {
    // GitHub's answer is used once: it leaves the holder before it is sent.
    const answer = github && connected ? returned?.take() ?? null : null;
    if (!github || !answer) return;
    setFinishing(true);
    void github.complete(answer).then((result) => {
      setError(result.ok ? null : result.message);
      setFinishing(false);
    });
  }, [github, connected, returned]);
  // Another tab is where a sign-in or an installation ends.
  useEffect(() => {
    const back = () => { if (document.visibilityState === "visible") void again(); };
    document.addEventListener("visibilitychange", back);
    return () => document.removeEventListener("visibilitychange", back);
  }, [again]);

  const known = state.kind === "ready" ? state.value : null;
  const server = known?.server ?? null;
  const agent = server?.agents.some(agentReady) ?? false;
  const connection = known !== null && known.server.github.ok !== false && !known.uninstalled;
  const open = !server ? null : !agent ? "agent" : !connection ? "github" : "project";

  // The button that was pressed goes with its row: go on at the next one.
  const rows = useRef<HTMLUListElement>(null);
  const before = useRef(open);
  useEffect(() => {
    if (before.current !== null && before.current !== open && (!document.activeElement || document.activeElement === document.body)) rows.current?.querySelector<HTMLElement>("[data-open]")?.focus();
    before.current = open;
  }, [open]);

  return <>
    <PageHead crumbs={[{ label: "Set up TermLoop" }]} />
    <div className="settings-page set-up">
      <h2 className="visually-hidden">Set up TermLoop</h2>
      {state.kind === "failed" ? <p className="access-error" role="alert">{state.message} <button type="button" className="link-button" disabled={!connected} onClick={() => void again()}>Try again</button></p> : null}
      <ul ref={rows} className="set-up-rows">
        {docker.port ? <DockerRow docker={docker} connected={connected} /> : null}
        <AgentRow agents={server?.agents ?? null} controls={team ? { port: team.agentSetup, connected, checking: false, onEnded: () => void again() } : null} />
        {finishing ? <SetUpRow title="GitHub" state="Finishing the GitHub App…" />
          : connection && known ? <SetUpRow ready={known.server.github.ok === true} title="GitHub" state={known.server.github.ok ? "Connected" : known.server.github.detail} />
          : open === "github" && known ? <GitHubRow known={known} port={github} connected={connected} error={error} onChanged={() => void again()} />
          : <SetUpRow title="GitHub">{error ? <p className="access-error" role="alert">{error}</p> : null}</SetUpRow>}
        {open === "project" ? <SetUpRow open title="First project">
          <AddRepository setup={setup} github={github} connected={connected} server={server} projects={props.projects} onChecked={() => void again()} onAdding={props.onAdding} />
        </SetUpRow> : <SetUpRow title="First project" />}
      </ul>
    </div>
  </>;
}

function DockerRow(props: { docker: DockerAccess; connected: boolean }) {
  const { port, onCapacity } = props.docker;
  const read = useCallback(async () => {
    const result = await port!.capacity();
    if (result.ok) onCapacity(result.value);
    return result.ok ? { ok: true, value: result.value.runtime } as const : result;
  }, [port, onCapacity]);
  const { state } = usePolled<ContainerRuntimeState | undefined>(props.connected ? read : null, (runtime) => dockerDown(runtime) !== null, null);
  if (state.kind === "loading") return <SetUpRow title="Docker" state="Checking…" />;
  if (state.kind === "failed") return <SetUpRow waits title="Docker" state={state.message} />;
  const down = dockerDown(state.value);
  return down ? <SetUpRow waits title="Docker" state={<DockerWords down={down} />} /> : <SetUpRow ready title="Docker" state="Ready" />;
}

function DockerWords({ down }: { down: DockerDown }) {
  const link = DOWN_STEPS.programMissing.steps[0]?.link;
  return down === "programMissing"
    ? <>Install Docker on the server's computer and open it once.{link ? <> <a href={link.href} target="_blank" rel="noopener noreferrer">{link.label}</a></> : null}</>
    : <>Start Docker on the server's computer.</>;
}

function GitHubRow(props: { known: Read; port: GitHubAppPort | null; connected: boolean; error: string | null; onChanged: () => void }) {
  const { port, connected } = props;
  const { server, uninstalled } = props.known;
  const [connecting, setConnecting] = useState(false);
  const [listing, setListing] = useState<GitHubTokenListing | null>(null);
  const panel = useRef<HTMLDivElement>(null);
  useEffect(() => { if (connecting) panel.current?.focus(); }, [connecting]);
  const shown = useRef(true);
  useEffect(() => { shown.current = true; return () => { shown.current = false; }; }, []);
  const listed = (value: GitHubTokenListing) => {
    // Nobody is left to choose: the server need not keep the token.
    if (!shown.current && value.choice) void port?.cancelTokenChoice(value.choice.id);
    setListing(value.choice ? value : null);
    if (value.tokens) props.onChanged();
  };
  const app = server.githubStatus?.app;
  const error = props.error ? <p className="access-error" role="alert">{props.error}</p> : null;
  if (server.githubStatus?.state === "unusable" || server.githubStatus?.tokensUnreadable) {
    return <SetUpRow open title="GitHub" state="The server cannot read what it stored." action={<a className="button primary" href={routeHref({ view: "github" })}>Open GitHub</a>} />;
  }
  if (uninstalled && app) {
    const install = githubUrl(app.installUrl);
    return <SetUpRow open title="GitHub" state={`${cleanLine(app.name, 100)} is not installed on a repository yet.`} action={install ? <a className="button primary" href={install} target="_blank" rel="noopener noreferrer nofollow">Install</a> : null}>{error}</SetUpRow>;
  }
  if (!port) return <SetUpRow open title="GitHub" state={server.github.detail}>{server.github.next ? <LastResort>{server.github.next}</LastResort> : null}</SetUpRow>;
  return <SetUpRow open title="GitHub" state="Not connected." action={connecting ? null : <button type="button" className="button primary" disabled={!connected} onClick={() => setConnecting(true)}>Connect GitHub</button>}>
    {error}
    {connecting ? <div ref={panel} className="set-up-connect" tabIndex={-1} role="group" aria-label="Connect GitHub">
      {listing ? <TokenListing listing={listing} port={port} connected={connected} onStored={listed} onClose={() => setListing(null)} />
        : <ConnectGitHub app={<CreateApp port={port} connected={connected} />} token={<TokenForm connected={connected} send={(secret) => port.discoverToken(secret)} onSent={listed} />} />}
      {server.github.next ? <LastResort>{server.github.next}</LastResort> : null}
    </div> : null}
  </SetUpRow>;
}
