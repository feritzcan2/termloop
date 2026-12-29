import { afterEach, describe, expect, it, vi } from "vitest";
import { readSourceControlAutoPull, writeSourceControlAutoPull } from "../src/renderer/source-control-auto-pull-preference.js";

const AUTO_PULL_KEY = "termloop.sourceControl.autoPull.v1";

function fakeStorage(initial: string | null = null) {
  let value = initial;
  return {
    getItem: vi.fn((_key: string) => value),
    setItem: vi.fn((_key: string, next: string) => { value = next; }),
  };
}

afterEach(() => vi.unstubAllGlobals());

describe("Source Control Auto Pull storage", () => {
  it("is off when nothing is stored and round-trips both choices under its key", () => {
    const storage = fakeStorage();
    expect(readSourceControlAutoPull(storage)).toBe(false);
    expect(storage.getItem).toHaveBeenCalledWith(AUTO_PULL_KEY);
    writeSourceControlAutoPull(true, storage);
    expect(storage.setItem).toHaveBeenLastCalledWith(AUTO_PULL_KEY, "true");
    expect(readSourceControlAutoPull(storage)).toBe(true);
    writeSourceControlAutoPull(false, storage);
    expect(storage.setItem).toHaveBeenLastCalledWith(AUTO_PULL_KEY, "false");
    expect(readSourceControlAutoPull(storage)).toBe(false);
  });

  it.each(["", "1", "yes", "TRUE", " true ", "\"true\"", "null", "{\"enabled\":true}"])("reads the unknown value %j as off", (value) => {
    expect(readSourceControlAutoPull(fakeStorage(value))).toBe(false);
  });

  it("survives a store that throws on read or write", () => {
    const getItem = vi.fn(() => { throw new Error("blocked"); });
    const setItem = vi.fn(() => { throw new Error("full"); });
    expect(readSourceControlAutoPull({ getItem })).toBe(false);
    expect(() => writeSourceControlAutoPull(true, { setItem })).not.toThrow();
    expect(getItem).toHaveBeenCalledOnce();
    expect(setItem).toHaveBeenCalledOnce();
  });

  it("uses the window's store when none is passed", () => {
    const localStorage = fakeStorage();
    vi.stubGlobal("window", { localStorage });
    writeSourceControlAutoPull(true);
    expect(localStorage.setItem).toHaveBeenCalledWith(AUTO_PULL_KEY, "true");
    expect(readSourceControlAutoPull()).toBe(true);
  });

  it("is off and ignores writes without a window or without its store", () => {
    vi.stubGlobal("window", undefined);
    expect(readSourceControlAutoPull()).toBe(false);
    expect(() => writeSourceControlAutoPull(true)).not.toThrow();
    vi.stubGlobal("window", {});
    expect(readSourceControlAutoPull()).toBe(false);
    expect(() => writeSourceControlAutoPull(true)).not.toThrow();
  });

  it("survives a window that denies access to its store", () => {
    const denied = vi.fn(() => { throw new Error("denied"); });
    vi.stubGlobal("window", { get localStorage() { return denied(); } });
    expect(readSourceControlAutoPull()).toBe(false);
    expect(() => writeSourceControlAutoPull(true)).not.toThrow();
    expect(denied).toHaveBeenCalledTimes(2);
  });
});
