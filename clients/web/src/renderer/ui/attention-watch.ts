import type { PackageRegistryStatusDto } from "@termloop/contract/current";
import { environmentNote, requestNeed, slackNeed, type AttentionNotes } from "../model/attention.js";
import type { ProjectionSource } from "./hooks.js";
import { githubCheck, type SetupReadiness } from "../state/server-readiness.js";

/** A page that follows the server reads this often at most. */
const SOON_MS = 15_000;
/** What goes on changes often. */
const NOW_MS = 2_000;
/** Reading an environment has the server ask Docker, so what no page shows is
    read rarely. */
const LATER_MS = 5 * 60_000;

type Answer<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

/** Remembers what the pages were told about what goes on and what somebody has
    to act on, so that the menu can say it on every page. `look` is called when
    the server reports a change. What was read just before is read once more a
    little later, and never by the clock alone. */
export class AttentionWatch {
  #notes: AttentionNotes = { environments: new Map(), requests: new Map(), runs: [], registries: null, slack: null, readiness: null };
  readonly #listeners = new Set<() => void>();
  readonly #askedAt = new Map<string, number>();
  #others: readonly string[] = [];
  #looking = false;
  /** What changed since it was read, as far as anybody knows. */
  readonly #wanted = new Map<string, Readonly<{ everyMs: number; read: () => unknown }>>();
  #timer: ReturnType<typeof setTimeout> | undefined;

  /** The same source, whose answers are noted here. */
  readonly source: ProjectionSource;

  constructor(source: ProjectionSource, private readonly now: () => number = Date.now) {
    const { runEnvironment, requests, runs, registries, slack, setup, github, team } = source;
    const status = (value: PackageRegistryStatusDto) => this.#note({ registries: value });
    this.source = {
      ...source,
      runEnvironment: runEnvironment && { ...runEnvironment, read: (id) => this.#ask(`environment ${id}`, runEnvironment.read(id), (value) => this.#noteProject("environments", id, environmentNote(value))) },
      requests: requests && { ...requests, list: (id) => this.#ask(`requests ${id}`, requests.list(id), (value) => this.#noteProject("requests", id, requestNeed(value))) },
      runs: runs && {
        ...runs,
        // Only the first page of all of them says what goes on.
        list: (filter, page) => page.cursor === undefined && !Object.keys(filter).length ? this.#ask("runs", runs.list(filter, page), ({ current }) => this.#note({ runs: current })) : runs.list(filter, page),
      },
      registries: registries && {
        list: () => this.#ask("registries", registries.list(), status),
        give: (password) => this.#ask("registries", registries.give(password), (value) => status(value.status)),
        replace: (password) => this.#ask("registries", registries.replace(password), (value) => status(value.status)),
        remove: (host) => this.#ask("registries", registries.remove(host), (value) => status(value.status)),
      },
      slack: slack && {
        ...slack,
        status: () => this.#ask("slack", slack.status(), (value) => this.#note({ slack: slackNeed(value) })),
        connect: (bot, app) => this.#ask("slack", slack.connect(bot, app), (value) => this.#note({ slack: slackNeed(value) })),
        disconnect: () => this.#ask("slack", slack.disconnect(), (value) => this.#note({ slack: slackNeed(value) })),
      },
      setup: setup && { ...setup, readiness: (cached) => this.#ask("readiness", setup.readiness(cached), (value) => this.#note({ readiness: value })) },
      github: github && { ...github, status: () => this.#ask("github", github.status(), (githubStatus) => {
        const known = githubCheck(null, githubStatus);
        this.#noteReadiness({ githubStatus, ...(known.ok ? { github: known } : {}) });
      }) },
      team: team && { ...team, runtimes: () => this.#ask("runtimes", team.runtimes(), ({ agents, signInKnown }) => { if (signInKnown) this.#noteReadiness({ agents }); }) },
    };
  }

  readonly getNotes = (): AttentionNotes => this.#notes;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => { this.#listeners.delete(listener); };
  };

  /** Reads what the menu says: about the chosen Project soon, and about the
      others one after another. A viewer is told only what goes on. */
  look(projectIds: readonly string[], chosen: string | null, admin: boolean): void {
    this.rest();
    const { runEnvironment, requests, runs, registries, slack, setup } = this.source;
    this.#wanted.set("runs", { everyMs: NOW_MS, read: () => runs?.list({}, { limit: 1 }) });
    if (chosen !== null) this.#wanted.set(`environment ${chosen}`, { everyMs: SOON_MS, read: () => runEnvironment?.read(chosen) });
    if (admin) {
      if (chosen !== null) this.#wanted.set(`requests ${chosen}`, { everyMs: SOON_MS, read: () => requests?.list(chosen) });
      this.#wanted.set("registries", { everyMs: SOON_MS, read: () => registries?.list() });
      if (this.#due("slack", LATER_MS)) void slack?.status();
      // The page of a server without a Project, and the banners, read it too.
      if (this.#due("readiness", LATER_MS)) void setup?.readiness(true);
      this.#others = projectIds.filter((id) => id !== chosen);
    }
    this.#readWanted();
    void this.#lookAtOthers();
  }

  /** Reads nothing further until `look`. */
  rest(): void {
    this.#others = [];
    this.#wanted.clear();
    clearTimeout(this.#timer);
  }

  #readWanted(): void {
    for (const [what, { everyMs, read }] of [...this.#wanted]) if (this.#due(what, everyMs)) { this.#wanted.delete(what); void read(); }
    const waits = [...this.#wanted].map(([what, { everyMs }]) => this.#askedAt.get(what)! + everyMs - this.now());
    clearTimeout(this.#timer);
    if (waits.length) this.#timer = setTimeout(() => this.#readWanted(), Math.max(50, Math.min(...waits)));
  }

  async #lookAtOthers(): Promise<void> {
    if (this.#looking) return;
    this.#looking = true;
    const seen = new Set<string>();
    for (;;) {
      const next = this.#others.find((id) => !seen.has(id));
      if (next === undefined) break;
      seen.add(next);
      await this.#lookAt(next);
    }
    this.#looking = false;
  }

  async #lookAt(projectId: string): Promise<void> {
    const { runEnvironment, requests } = this.source;
    await Promise.all([
      this.#due(`environment ${projectId}`, LATER_MS) ? runEnvironment?.read(projectId) : null,
      this.#due(`requests ${projectId}`, LATER_MS) ? requests?.list(projectId) : null,
    ]);
  }

  #due(what: string, everyMs: number): boolean {
    const at = this.#askedAt.get(what);
    return at === undefined || this.now() - at >= everyMs;
  }

  async #ask<A extends Answer<unknown>>(what: string, asked: Promise<A>, note: (value: Extract<A, { ok: true }>["value"]) => void): Promise<A> {
    const at = this.now();
    this.#askedAt.set(what, at);
    this.#wanted.delete(what);
    const answer = await asked;
    // One that was asked for before a newer one is old.
    if (answer.ok && this.#askedAt.get(what) === at) note(answer.value as Extract<A, { ok: true }>["value"]);
    return answer;
  }

  #noteProject<K extends "environments" | "requests">(kind: K, projectId: string, value: AttentionNotes[K] extends ReadonlyMap<string, infer V> ? V : never): void {
    const known = this.#notes[kind] as ReadonlyMap<string, unknown>;
    if (JSON.stringify(known.get(projectId)) === JSON.stringify(value)) return;
    this.#note({ [kind]: new Map(known).set(projectId, value) });
  }

  /** What the page about it was told, on top of the last look at all of it. */
  #noteReadiness(part: Partial<SetupReadiness>): void {
    const { readiness } = this.#notes;
    if (readiness) this.#note({ readiness: { ...readiness, ...part } });
  }

  #note(change: Partial<AttentionNotes>): void {
    const same = Object.entries(change).every(([key, value]) => !(value instanceof Map) && JSON.stringify(value) === JSON.stringify(this.#notes[key as keyof AttentionNotes]));
    if (same) return;
    this.#notes = { ...this.#notes, ...change };
    for (const listener of this.#listeners) listener();
  }
}
