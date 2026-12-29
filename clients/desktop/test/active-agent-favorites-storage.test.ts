import { afterEach, describe, expect, it, vi } from "vitest";
import {
  persistActiveAgentFavoriteToggle,
  readActiveAgentFavorites,
  toggleActiveAgentFavorite,
  writeActiveAgentFavorites,
} from "../src/renderer/active-agent-favorites.js";

const KEY = "termloop.activeAgentFavorites.v1";

function memoryStorage(initial: string | null = null) {
  const values = new Map<string, string>(initial === null ? [] : [[KEY, initial]]);
  return {
    get value() { return values.get(KEY) ?? null; },
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, next: string) => { values.set(key, next); },
  };
}

const blockedStorage = {
  getItem: (): string | null => { throw new Error("blocked"); },
  setItem: (): void => { throw new Error("quota exceeded"); },
};

describe("active Agent favorites storage", () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it.each([
    ["nothing stored", null],
    ["an empty string", ""],
    ["an empty object", "{}"],
    ["stored null", "null"],
  ])("reads no favorites from %s", (_label, stored) => {
    expect(readActiveAgentFavorites(memoryStorage(stored))).toEqual({});
  });

  it.each([
    ["malformed JSON", "not-json"],
    ["truncated JSON", '{"project-1":["a"'],
    ["an array", '["a"]'],
    ["a string", '"a"'],
    ["a number", "1"],
  ])("reads no favorites from %s", (_label, stored) => {
    expect(readActiveAgentFavorites(memoryStorage(stored))).toEqual({});
  });

  it("keeps the valid entries of a partly corrupt record", () => {
    const stored = JSON.stringify({
      "project-1": ["b", "", 1, null, "a", "b"],
      "project-2": "a",
      "project-3": null,
      "project-4": [],
      "project-5": ["", 1],
      "": ["a"],
    });

    expect(readActiveAgentFavorites(memoryStorage(stored))).toEqual({ "project-1": ["b", "a"] });
  });

  it("tolerates storage that throws and still returns the toggled favorites", () => {
    expect(readActiveAgentFavorites(blockedStorage)).toEqual({});
    expect(() => writeActiveAgentFavorites({ "project-1": ["a"] }, blockedStorage)).not.toThrow();
    expect(persistActiveAgentFavoriteToggle({}, "project-1", "a", blockedStorage)).toEqual({ "project-1": ["a"] });
  });

  it("tolerates a missing window", () => {
    vi.stubGlobal("window", undefined);

    expect(readActiveAgentFavorites()).toEqual({});
    expect(persistActiveAgentFavoriteToggle({}, "project-1", "a")).toEqual({ "project-1": ["a"] });
  });

  it("tolerates a window whose localStorage getter throws", () => {
    vi.stubGlobal("window", { get localStorage(): Storage { throw new Error("denied"); } });

    expect(readActiveAgentFavorites()).toEqual({});
    expect(persistActiveAgentFavoriteToggle({}, "project-1", "a")).toEqual({ "project-1": ["a"] });
  });

  it("uses window.localStorage when no storage is passed", () => {
    const localStorage = memoryStorage();
    vi.stubGlobal("window", { localStorage });

    writeActiveAgentFavorites({ "project-1": ["a"] });

    expect(localStorage.value).toBe('{"project-1":["a"]}');
    expect(readActiveAgentFavorites()).toEqual({ "project-1": ["a"] });
  });

  it("stores the first toggle and removes the emptied Project on the second", () => {
    const storage = memoryStorage();
    const once = persistActiveAgentFavoriteToggle({}, "project-1", "a", storage);

    expect(once).toEqual({ "project-1": ["a"] });
    expect(readActiveAgentFavorites(storage)).toEqual(once);

    const twice = persistActiveAgentFavoriteToggle(once, "project-1", "a", storage);

    expect(twice).toEqual({});
    expect(storage.value).toBe("{}");
    expect(readActiveAgentFavorites(storage)).toEqual({});
  });

  it("moves a favorite to the end when toggled twice and leaves the input and other Projects alone", () => {
    const favorites = { "project-1": ["a", "b"], "project-2": ["a"] };
    const once = toggleActiveAgentFavorite(favorites, "project-1", "a");
    const twice = toggleActiveAgentFavorite(once, "project-1", "a");

    expect(once).toEqual({ "project-1": ["b"], "project-2": ["a"] });
    expect(twice).toEqual({ "project-1": ["b", "a"], "project-2": ["a"] });
    expect(favorites).toEqual({ "project-1": ["a", "b"], "project-2": ["a"] });
  });
});
