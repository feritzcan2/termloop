import { describe, expect, it } from "vitest";
import { strongerTone, type RowTone } from "../src/renderer/row-tone.js";

const ascendingUrgency: readonly RowTone[] = [
  "quiet",
  "done",
  "working",
  "interrupted",
  "review",
  "busy",
  "attention",
  "blocked",
];

const pairs = ascendingUrgency.flatMap((weaker, index) =>
  ascendingUrgency.slice(index + 1).map((stronger) => ({ weaker, stronger })));

describe("row tone urgency", () => {
  it.each(pairs)("lets $stronger win over $weaker on either side", ({ weaker, stronger }) => {
    expect(strongerTone(weaker, stronger)).toBe(stronger);
    expect(strongerTone(stronger, weaker)).toBe(stronger);
  });

  it.each(ascendingUrgency)("keeps %s when both tones are equal", (tone) => {
    expect(strongerTone(tone, tone)).toBe(tone);
  });
});
