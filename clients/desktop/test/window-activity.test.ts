import { afterEach, expect, it, vi } from "vitest";
import { onWindowActiveChanged } from "../src/renderer/transport/window-activity.js";

afterEach(() => { vi.unstubAllGlobals(); });

it("reports only the main process's window activity messages until unsubscribed", () => {
  const target = new EventTarget();
  vi.stubGlobal("window", target);
  const post = (data: unknown, source: unknown = target) =>
    target.dispatchEvent(Object.assign(new Event("message"), { data, source }));
  const seen: boolean[] = [];
  const unsubscribe = onWindowActiveChanged((active) => seen.push(active));
  post({ source: "termloop", type: "window-active", payload: true });
  post({ source: "termloop", type: "window-active", payload: false });
  post({ source: "termloop", type: "window-active", payload: "yes" });
  post({ source: "termloop", type: "update-status", payload: true });
  post({ source: "termloop", type: "window-active", payload: true }, {});
  post(null);
  unsubscribe();
  post({ source: "termloop", type: "window-active", payload: true });
  expect(seen).toEqual([true, false]);
});
