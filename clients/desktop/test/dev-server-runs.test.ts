// @vitest-environment jsdom

import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { startRunBatch } from "../src/renderer/composition/run-start-batch.js";
import { devServerConfigurations, devServerRuns } from "../src/renderer/dev-server-runs.js";
import type { RunConfiguration, RunRuntime, Session } from "../src/renderer/model.js";
import { DevServerMenu } from "../src/renderer/ui/DevServerMenu.js";

function configuration(id: string, name: string, kind: RunConfiguration["kind"] = "devServer"): RunConfiguration {
  return {
    id, projectId: "project-1", name, kind, command: `run ${id}`, workingDirectory: ".", env: [],
    setupCommand: null, setupPolicy: "never", urlAutoDetect: true, fallbackUrls: [],
    autoOpenFirstUrl: false, generation: 1, updatedAtEpochMs: 1,
  };
}

function runtime(configurationId: string, taskId: string | null = null): RunRuntime {
  return { sessionId: `session-${configurationId}`, taskId, configurationId, urls: [], exitCode: null };
}

function session(configurationId: string, lifecycle_state: Session["lifecycle_state"] = "running"): Session {
  return {
    id: `session-${configurationId}`, project_id: "project-1", name: configurationId, kind: "Terminal",
    lifecycle_state, runtime_epoch: 1, archived_at_epoch_ms: null, resume_failure_reason: null,
    retryable: false, closable: true, forkable: false, ask_to_source_session_id: null,
    run_configuration_id: configurationId,
    process: { program: "sh", args: [], cwd: "/repo", agent_id: null, template_ref: null, template_version: null },
  };
}

const web = configuration("web", "Web");
const api = configuration("api", "API");

afterEach(() => {
  document.body.replaceChildren();
  delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
});

describe("dev server runs", () => {
  it("counts only dev servers", () => {
    expect(devServerConfigurations([web, configuration("build", "Build", "build"), api])).toEqual([web, api]);
    expect(devServerRuns([], [], [], null)).toBeUndefined();
  });

  it("starts all of them, then only the missing ones, then opens a live one", () => {
    expect(devServerRuns([web, api], [], [], null)).toEqual({
      several: true, running: false, name: "Web, API", missing: [web, api], openSessionId: undefined,
    });
    expect(devServerRuns([web, api], [runtime("web")], [session("web")], null)).toEqual({
      several: true, running: false, name: "API", missing: [api], openSessionId: undefined,
    });
    expect(devServerRuns([web, api], [runtime("web"), runtime("api")], [session("web"), session("api")], null)).toEqual({
      several: true, running: true, name: "Web, API", missing: [], openSessionId: "session-web",
    });
  });

  it("ignores exited runs and runs of another checkout", () => {
    const runs = devServerRuns(
      [web, api],
      [runtime("web"), runtime("api", "task-1")],
      [session("web", "exited"), session("api")],
      null,
    );
    expect(runs?.missing).toEqual([web, api]);
    expect(devServerRuns([web, api], [runtime("api", "task-1")], [session("api")], "task-1")?.missing).toEqual([web]);
  });

  it("starts the others when one fails and names the one that failed", async () => {
    const start = vi.fn(async ({ id }: RunConfiguration) => {
      if (id === "web") throw new Error("folder is missing");
      return undefined;
    });
    expect(await startRunBatch([web, api], start)).toBe("Web could not start: folder is missing");
    expect(start.mock.calls.map(([run]) => run.id)).toEqual(["web", "api"]);
    expect(await startRunBatch([api], start)).toBeUndefined();
  });

  it("opens the chosen dev server for editing", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const edit = vi.fn();
    await act(async () => root.render(createElement(DevServerMenu, {
      anchor: host, configurations: [web, api], close: vi.fn(), edit,
    })));
    const items = [...host.querySelectorAll<HTMLButtonElement>('button[role="menuitem"]')];
    expect(items.map((item) => item.querySelector("strong")?.textContent)).toEqual(["Web", "API"]);
    await act(async () => items[1]!.click());
    expect(edit).toHaveBeenCalledWith(api);
    await act(async () => root.unmount());
  });
});
