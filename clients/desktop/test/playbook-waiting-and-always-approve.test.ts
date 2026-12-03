import { describe, expect, it } from "vitest";
import { playbookWaitingOnCaption } from "../src/renderer/ui/AssistantTaskRows.js";
import { proposalMayBeAlwaysApproved } from "../src/renderer/ui/proposed-action.js";

describe("playbookWaitingOnCaption", () => {
  it("reads a connector wait as an evaluation that cannot run", () => {
    expect(playbookWaitingOnCaption({ kind: "connector", reference: "Jira" })).toBe("Can't evaluate: Jira unavailable");
  });

  it("names a watch by its Project title", () => {
    expect(playbookWaitingOnCaption(
      { kind: "watch", watchId: "release", reference: "481" },
      [{ id: "release", title: "Release pipeline", command: "az pipelines runs show --id {ref}" }],
    )).toBe("Waiting on Release pipeline 481");
  });

  it("shows nothing without a wait", () => {
    expect(playbookWaitingOnCaption(undefined)).toBeUndefined();
    expect(playbookWaitingOnCaption({ kind: "other" })).toBeUndefined();
  });
});

describe("proposalMayBeAlwaysApproved", () => {
  it("offers a lasting approval only for named actions that run no command and destroy nothing", () => {
    expect(proposalMayBeAlwaysApproved({ kind: "taskClose", evidence: [] })).toBe(true);
    expect(proposalMayBeAlwaysApproved({ kind: "taskReopen", evidence: [] })).toBe(true);
    expect(proposalMayBeAlwaysApproved({ kind: "playbookWatchAdd", evidence: [] })).toBe(false);
    expect(proposalMayBeAlwaysApproved({ kind: "taskDelete", evidence: [] })).toBe(false);
    expect(proposalMayBeAlwaysApproved({ kind: "other", evidence: [] })).toBe(false);
    expect(proposalMayBeAlwaysApproved({ kind: "stewardSystemPromptUpdate", evidence: [] })).toBe(false);
    expect(proposalMayBeAlwaysApproved(undefined)).toBe(false);
  });
});
