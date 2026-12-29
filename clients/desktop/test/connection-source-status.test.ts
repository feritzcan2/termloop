import { describe, expect, it } from "vitest";
import {
  connectionStatusSuffix,
  isVersionMismatchMessage,
} from "../src/renderer/connection-source-status.js";

const mismatch = "Version mismatch: server termloop.v2, desktop termloop.v3";

describe("isVersionMismatchMessage", () => {
  it("recognizes the remote access version rejection", () => {
    expect(isVersionMismatchMessage(mismatch)).toBe(true);
  });

  it("rejects a missing or empty message", () => {
    expect(isVersionMismatchMessage(undefined)).toBe(false);
    expect(isVersionMismatchMessage("")).toBe(false);
  });

  it("matches only the exact prefix at the start of the message", () => {
    for (const message of [
      "Connection lost; reconnecting",
      "Version mismatch",
      "version mismatch: server termloop.v2, desktop termloop.v3",
      `Error: ${mismatch}`,
    ]) {
      expect(isVersionMismatchMessage(message), message).toBe(false);
    }
  });
});

describe("connectionStatusSuffix", () => {
  it("labels an offline source as a version mismatch when its message says so", () => {
    expect(connectionStatusSuffix("offline", mismatch)).toBe(" · Version mismatch");
  });

  it("labels any other offline source as offline, with or without a message", () => {
    expect(connectionStatusSuffix("offline", "Connection lost; reconnecting")).toBe(" · Offline");
    expect(connectionStatusSuffix("offline", undefined)).toBe(" · Offline");
  });

  it("adds no suffix unless the source is offline, whatever the message", () => {
    for (const state of ["connected", "connecting", undefined] as const) {
      expect(connectionStatusSuffix(state, undefined), String(state)).toBe("");
      expect(connectionStatusSuffix(state, mismatch), String(state)).toBe("");
    }
  });
});
