import { describe, expect, it } from "vitest";
import { INITIAL_PROJECTION, ProjectionStore, reduceProjection } from "../src/renderer/state/projection-store.js";
import type { TeamsTransportEvent } from "../src/renderer/transport/teams-transport.js";
import { createFixtureTransport, parseFixtureScenario } from "../src/renderer/transport/fixture/fixture-transport.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";

const NOW = Date.UTC(2026, 11, 21, 12, 0);

/** Manual timers: run() fires everything due by the given time. */
function manualClock() {
  let time = NOW;
  let pending: { at: number; run: () => void; id: number }[] = [];
  let nextId = 0;
  return {
    now: () => time,
    setTimer: (run: () => void, delay: number) => { const id = nextId++; pending.push({ at: time + delay, run, id }); return id; },
    clearTimer: (id: unknown) => { pending = pending.filter((timer) => timer.id !== id); },
    advance(ms: number) {
      time += ms;
      for (;;) {
        const due = pending.filter((timer) => timer.at <= time).sort((a, b) => a.at - b.at)[0];
        if (!due) break;
        pending = pending.filter((timer) => timer !== due);
        due.run();
      }
    },
    get pendingCount() { return pending.length; },
  };
}

function collect(scenario: Parameters<typeof parseFixtureScenario>[0]) {
  const clock = manualClock();
  const events: TeamsTransportEvent[] = [];
  const transport = createFixtureTransport({ scenario: parseFixtureScenario(scenario), ...clock, latencyMs: 100, advanceAfterMs: 1000 });
  const stop = transport.subscribe((event) => events.push(event));
  return { clock, events, stop };
}

describe("reduceProjection", () => {
  const snapshot = demoSnapshot(NOW);

  it("goes live on a snapshot and keeps it when the source drops", () => {
    const live = reduceProjection(INITIAL_PROJECTION, { kind: "snapshot", snapshot });
    expect(live.phase).toBe("live");
    const stale = reduceProjection(live, { kind: "unavailable", message: "gone", retrying: true });
    expect(stale).toMatchObject({ phase: "unavailable", message: "gone", retrying: true });
    expect(stale.snapshot).toBe(snapshot);
  });

  it("replaces, adds and removes single Projects", () => {
    const live = reduceProjection(INITIAL_PROJECTION, { kind: "snapshot", snapshot });
    const first = snapshot.projects[0]!;
    const renamed = { ...first, project: { ...first.project, name: "Renamed" } };
    const replaced = reduceProjection(live, { kind: "projectChanged", observedAtEpochMs: NOW + 1, project: renamed });
    expect(replaced.snapshot?.projects[0]?.project.name).toBe("Renamed");
    expect(replaced.snapshot?.projects).toHaveLength(snapshot.projects.length);
    const added = reduceProjection(live, { kind: "projectChanged", observedAtEpochMs: NOW + 1, project: { ...first, project: { ...first.project, id: "new" } } });
    expect(added.snapshot?.projects).toHaveLength(snapshot.projects.length + 1);
    const removed = reduceProjection(live, { kind: "projectRemoved", observedAtEpochMs: NOW + 1, projectId: first.project.id });
    expect(removed.snapshot?.projects.some((value) => value.project.id === first.project.id)).toBe(false);
  });

  it("ignores incremental events before the first snapshot", () => {
    expect(reduceProjection(INITIAL_PROJECTION, { kind: "projectRemoved", observedAtEpochMs: NOW, projectId: "x" })).toBe(INITIAL_PROJECTION);
  });
});

describe("fixture transport", () => {
  it("never delivers during subscribe", () => {
    const { events } = collect("demo");
    expect(events).toEqual([]);
  });

  it("plays connecting, a snapshot, then one scripted update", () => {
    const { clock, events } = collect("demo");
    clock.advance(100);
    expect(events.map((event) => event.kind)).toEqual(["connecting", "snapshot"]);
    clock.advance(1000);
    expect(events.map((event) => event.kind)).toEqual(["connecting", "snapshot", "projectChanged"]);
  });

  it.each([
    ["empty", ["connecting", "snapshot"]],
    ["error", ["connecting", "unavailable"]],
    ["stale", ["connecting", "snapshot", "unavailable"]],
    ["loading", ["connecting"]],
  ])("plays the %s scenario", (scenario, kinds) => {
    const { clock, events } = collect(scenario);
    clock.advance(5000);
    expect(events.map((event) => event.kind)).toEqual(kinds);
  });

  it("stops delivering and clears its timers after unsubscribe", () => {
    const { clock, events, stop } = collect("demo");
    stop();
    expect(clock.pendingCount).toBe(0);
    clock.advance(5000);
    expect(events).toEqual([]);
  });

  it("feeds a ProjectionStore that notifies subscribers", () => {
    const clock = manualClock();
    const store = new ProjectionStore(createFixtureTransport({ ...clock, latencyMs: 10, advanceAfterMs: null }));
    let notifications = 0;
    store.subscribe(() => { notifications += 1; });
    store.start();
    clock.advance(10);
    expect(store.getState().phase).toBe("live");
    expect(store.getState().snapshot?.projects.length).toBeGreaterThan(0);
    expect(notifications).toBeGreaterThanOrEqual(1);
    store.stop();
  });

  it("treats unknown scenario names as the demo", () => {
    expect(parseFixtureScenario("nonsense")).toBe("demo");
    expect(parseFixtureScenario(null)).toBe("demo");
  });
});
