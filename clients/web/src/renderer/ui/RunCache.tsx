import { useEffect, useState } from "react";
import type { ProjectRunCacheCommandDto, ProjectRunCacheDto } from "@termloop/contract/current";
import { cleanLine, cleanText, shortCommit } from "../model/untrusted.js";
import { warmUpOutcome, type RunEnvironmentPort } from "../state/run-environment.js";

/** How often the page looks again while a warm-up runs. */
const REFRESH_MS = 4_000;

/** A Project's dependency cache: what runs read, and how the last warm-up
    went. An admin starts one here. */
export function RunCachePanel(props: { projectId: string; cache: ProjectRunCacheDto; port: RunEnvironmentPort | null; admin: boolean; connected: boolean }) {
  const { projectId, port, admin, connected } = props;
  const [cache, setCache] = useState(props.cache);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const warming = cache.warmingSinceEpochMs !== undefined;
  const refresh = async () => {
    const result = await port?.read(projectId);
    if (result?.ok && result.value.cache) setCache(result.value.cache);
  };
  useEffect(() => {
    if (!warming || !port || !connected) return;
    const timer = setInterval(() => void refresh(), REFRESH_MS);
    return () => clearInterval(timer);
  }, [warming, port, connected, projectId]);
  const warm = () => {
    if (busy || !port) return;
    setBusy(true);
    setError(null);
    void port.warmCache(projectId).then(async (result) => {
      if (!result.ok) setError(result.message);
      await refresh();
      setBusy(false);
    });
  };
  const last = cache.lastWarmUp;
  return <>
    <h4 className="section-title">Dependency cache</h4>
    <p role="status">{warming ? "Warming the cache now. Runs use the earlier one until it succeeds."
      : cache.current ? <>Runs read the cache warmed {time(cache.current.warmedAtEpochMs)} at {place(cache.current.branch, cache.current.commit)}.</>
        : "Not warmed yet: runs find an empty /cache."}</p>
    {last ? <>
      <p className="field-hint">The last warm-up, at {place(last.branch, last.commit)}, {warmUpOutcome(last.outcome)} ({time(last.finishedAtEpochMs)}).{last.outcome !== "succeeded" && cache.current ? " Runs still read the earlier cache." : ""}</p>
      {last.commands.length ? <details open={last.outcome === "commandFailed" || undefined}>
        <summary>Its commands</summary>
        {last.commands.map((command, index) => <div key={index}>
          <p className="field-hint"><code className="setup-command">{cleanLine(command.command, 1_000)}</code> {commandEnd(command)}</p>
          {command.output ? <pre className="team-instructions">{cleanText(command.output, 9_000)}</pre> : null}
        </div>)}
      </details> : null}
    </> : null}
    {admin ? <div className="access-actions">
      <button type="button" className="button" disabled={busy || warming || !connected} aria-busy={busy || warming || undefined} onClick={warm}>{warming ? "Warming…" : "Warm the cache now"}</button>
    </div> : null}
    {error ? <p className="access-error" role="alert">{error}</p> : null}
  </>;
}

function place(branch: string, commit: string | undefined): string {
  const short = shortCommit(commit);
  return short ? `${cleanLine(branch, 255)} (${short})` : cleanLine(branch, 255);
}

function time(epochMs: number): string {
  return new Date(epochMs).toLocaleString("en", { dateStyle: "medium", timeStyle: "short" });
}

function commandEnd(command: ProjectRunCacheCommandDto): string {
  if (command.outcome === "timedOut") return "ran out of time";
  if (command.outcome === "notRun") return "did not run";
  return command.exitCode === 0 ? "succeeded" : `failed with exit code ${command.exitCode ?? "?"}`;
}
