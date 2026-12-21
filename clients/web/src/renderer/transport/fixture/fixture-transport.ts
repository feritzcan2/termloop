import type { TeamsTransport, TeamsTransportListener } from "../teams-transport.js";
import { demoAdvance, demoSnapshot, emptySnapshot } from "./fixture-data.js";

/** Which canned situation the fixture plays, chosen with `?fixture=` when
    opening the bundle locally:
    - `demo` (default): realistic data, plus one scripted update.
    - `empty`: a server with no Projects.
    - `error`: the source fails before any snapshot.
    - `stale`: data arrives, then the source drops (stale banner).
    - `loading`: never delivers a snapshot. */
export type FixtureScenario = "demo" | "empty" | "error" | "stale" | "loading";

export function parseFixtureScenario(value: string | null): FixtureScenario {
  return value === "empty" || value === "error" || value === "stale" || value === "loading" ? value : "demo";
}

export type FixtureTransportOptions = Readonly<{
  scenario?: FixtureScenario;
  /** Injected clock and timers so tests run instantly and deterministically. */
  now?: () => number;
  setTimer?: (callback: () => void, delayMs: number) => unknown;
  clearTimer?: (handle: unknown) => void;
  /** Delay before the first snapshot, to make the loading state visible. */
  latencyMs?: number;
  /** Delay before the scripted demo update; null disables it. */
  advanceAfterMs?: number | null;
}>;

/** An in-memory transport that plays fixture data through the same
    `TeamsTransport` seam the daemon transport will implement. */
export function createFixtureTransport(options: FixtureTransportOptions = {}): TeamsTransport {
  const scenario = options.scenario ?? "demo";
  const now = options.now ?? Date.now;
  const setTimer = options.setTimer ?? ((callback: () => void, delayMs: number) => setTimeout(callback, delayMs));
  const clearTimer = options.clearTimer ?? ((handle: unknown) => clearTimeout(handle as ReturnType<typeof setTimeout>));
  const latencyMs = options.latencyMs ?? 350;
  const advanceAfterMs = options.advanceAfterMs === undefined ? 20_000 : options.advanceAfterMs;

  return {
    subscribe(listener: TeamsTransportListener) {
      let active = true;
      const timers: unknown[] = [];
      const later = (delayMs: number, run: () => void) => {
        timers.push(setTimer(() => { if (active) run(); }, delayMs));
      };
      later(0, () => listener({ kind: "connecting" }));
      switch (scenario) {
        case "loading":
          break;
        case "error":
          later(latencyMs, () => listener({ kind: "unavailable", message: "The fixture source refused the connection.", retrying: true }));
          break;
        case "empty":
          later(latencyMs, () => listener({ kind: "snapshot", snapshot: emptySnapshot(now()) }));
          break;
        case "stale":
          later(latencyMs, () => listener({ kind: "snapshot", snapshot: demoSnapshot(now()) }));
          later(latencyMs * 2, () => listener({ kind: "unavailable", message: "Lost the connection to the server.", retrying: true }));
          break;
        case "demo": {
          const startedAt = now();
          later(latencyMs, () => listener({ kind: "snapshot", snapshot: demoSnapshot(startedAt) }));
          if (advanceAfterMs !== null) {
            later(latencyMs + advanceAfterMs, () => {
              const at = now();
              listener({ kind: "projectChanged", observedAtEpochMs: at, project: demoAdvance(at, startedAt) });
            });
          }
          break;
        }
      }
      return () => {
        active = false;
        for (const timer of timers) clearTimer(timer);
      };
    },
  };
}
