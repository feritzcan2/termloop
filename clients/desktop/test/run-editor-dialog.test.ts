import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type { RunConfigurationDto } from "@termloop/contract/current";
import { describe, expect, it } from "vitest";
import { DEV_SERVER_SEED, RunEditorDialog } from "../src/renderer/ui/TaskRuns.js";

const base = {
  projectId: "project-1",
  stateRevision: 1,
  canRun: false,
  improvement: { start: async () => undefined },
  setupImprovement: () => {},
  close: () => {},
  save: async () => "unused",
  remove: async () => undefined,
  run: async () => undefined,
};

const configuration = {
  id: "run-1",
  projectId: "project-1",
  name: "Dev server",
  kind: "devServer",
  command: "pnpm dev",
  workingDirectory: ".",
  env: [],
  setupCommand: null,
  setupPolicy: "oncePerWorktree",
  urlAutoDetect: true,
  fallbackUrls: [],
  autoOpenFirstUrl: false,
} as unknown as RunConfigurationDto;

describe("RunEditorDialog", () => {
  it("offers only the agent the first time a dev server is set up", () => {
    const markup = renderToStaticMarkup(createElement(RunEditorDialog, { ...base, seed: DEV_SERVER_SEED }));
    expect(markup).toContain("Set up the dev server");
    expect(markup).toContain("Improve with agent");
    expect(markup).not.toContain('id="run-command"');
    expect(markup).not.toContain(">Save<");
  });

  it("opens the manual fields once the configuration exists", () => {
    const markup = renderToStaticMarkup(createElement(RunEditorDialog, { ...base, configuration }));
    expect(markup).toContain('id="run-command"');
    expect(markup).toContain("pnpm dev");
    expect(markup).toContain(">Save<");
    expect(markup).toContain("Improve with agent");
  });
});
