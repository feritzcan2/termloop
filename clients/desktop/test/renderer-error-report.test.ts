import { describe, expect, it } from "vitest";

import {
  parseRendererErrorReport,
  rendererErrorKey,
  rendererErrorReport,
  type RendererErrorReport,
} from "../src/renderer-error-report.js";
import { installRendererErrorReporting } from "../src/renderer/transport/renderer-errors.js";

function dispatched(type: string, fields: Record<string, unknown>): Event {
  return Object.assign(new Event(type), fields);
}

describe("renderer error reports", () => {
  it("describes thrown errors and non-error values", () => {
    const error = new TypeError("boom");
    expect(rendererErrorReport("error", error)).toEqual({
      kind: "error",
      name: "TypeError",
      message: "boom",
      stack: error.stack,
    });
    expect(rendererErrorReport("unhandledRejection", "plain")).toEqual({
      kind: "unhandledRejection",
      name: "NonError",
      message: "plain",
    });
    expect(rendererErrorReport("unhandledRejection", { code: 7 }).message).toBe('{"code":7}');
    expect(rendererErrorReport("error", undefined, "Script error.").message).toBe("Script error.");
  });

  it("accepts only well-formed reports and bounds their size", () => {
    expect(parseRendererErrorReport(null)).toBeUndefined();
    expect(parseRendererErrorReport({ kind: "crash", name: "E", message: "m" })).toBeUndefined();
    expect(parseRendererErrorReport({ kind: "error", name: 1, message: "m" })).toBeUndefined();
    expect(parseRendererErrorReport({ kind: "error", name: "E", message: "m", stack: 3 })).toBeUndefined();
    const parsed = parseRendererErrorReport({ kind: "error", name: "", message: "x".repeat(5_000), extra: "dropped" });
    expect(parsed).toEqual({ kind: "error", name: "Error", message: "x".repeat(2_000) });
  });

  it("treats the same error from the same place as one error", () => {
    const report = (message: string, frame: string): RendererErrorReport => ({
      kind: "error",
      name: "Error",
      message,
      stack: `Error: ${message}\n    at ${frame}\n    at caller (app.js:9:9)`,
    });
    expect(rendererErrorKey(report("a", "f (app.js:1:1)"))).toBe(rendererErrorKey(report("a", "f (app.js:1:1)")));
    expect(rendererErrorKey(report("a", "f (app.js:1:1)"))).not.toBe(rendererErrorKey(report("a", "g (app.js:2:2)")));
    expect(rendererErrorKey(report("a", "f (app.js:1:1)"))).not.toBe(rendererErrorKey(report("b", "f (app.js:1:1)")));
  });

  it("relays uncaught errors and rejections until uninstalled", () => {
    const target = new EventTarget();
    const sent: RendererErrorReport[] = [];
    const uninstall = installRendererErrorReporting(target as unknown as Window, async (report) => {
      sent.push(report);
    });
    target.dispatchEvent(dispatched("error", { error: new RangeError("render"), message: "Uncaught RangeError: render" }));
    target.dispatchEvent(dispatched("unhandledrejection", { reason: "lost" }));
    uninstall();
    target.dispatchEvent(dispatched("error", { error: new Error("after"), message: "after" }));
    expect(sent.map(({ kind, name, message }) => ({ kind, name, message }))).toEqual([
      { kind: "error", name: "RangeError", message: "render" },
      { kind: "unhandledRejection", name: "NonError", message: "lost" },
    ]);
  });

  it("never raises when sending fails", () => {
    const target = new EventTarget();
    installRendererErrorReporting(target as unknown as Window, () => {
      throw new Error("bridge missing");
    });
    expect(() => target.dispatchEvent(dispatched("error", { error: new Error("x"), message: "x" }))).not.toThrow();
  });
});
