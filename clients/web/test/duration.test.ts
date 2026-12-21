import { describe, expect, it } from "vitest";
import { formatAgo, formatElapsed, formatTimestamp, formatUntil, isAging } from "../src/renderer/model/duration.js";

const M = 60_000;
const H = 60 * M;
const D = 24 * H;
const NOW = Date.UTC(2026, 11, 21, 12, 0);

describe("formatElapsed", () => {
  it.each([
    [0, "just now"],
    [59_999, "just now"],
    [M, "1m"],
    [59 * M, "59m"],
    [H, "1h"],
    [3 * H + 5 * M, "3h 5m"],
    [D, "1d"],
    [4 * D + 2 * H + 30 * M, "4d 2h"],
  ])("%d ms reads %s", (span, expected) => {
    expect(formatElapsed(NOW - span, NOW)).toBe(expected);
  });

  it("reads clock skew into the future as just now", () => {
    expect(formatElapsed(NOW + 5 * M, NOW)).toBe("just now");
  });
});

describe("formatAgo and formatUntil", () => {
  it("adds direction words", () => {
    expect(formatAgo(NOW - 5 * M, NOW)).toBe("5m ago");
    expect(formatAgo(NOW, NOW)).toBe("just now");
    expect(formatUntil(NOW + 2 * H, NOW)).toBe("in 2h");
    expect(formatUntil(NOW - M, NOW)).toBe("now");
  });
});

describe("isAging", () => {
  it("marks a day or more", () => {
    expect(isAging(NOW - D + 1, NOW)).toBe(false);
    expect(isAging(NOW - D, NOW)).toBe(true);
  });
});

describe("formatTimestamp", () => {
  it("is fixed to UTC", () => {
    expect(formatTimestamp(Date.UTC(2026, 0, 2, 3, 4))).toBe("2026-01-02 03:04 UTC");
  });
});
