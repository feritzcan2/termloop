/** How much room a text takes, without a browser to ask. */

const NARROW = new Set("iljtfrI.,:;'|!()[] ");
const WIDE = new Set("mwMW@%&");

/** A cautious guess, never less than what a system font takes. */
export function textWidth(text: string, size: number): number {
  let width = 0;
  for (const char of text) {
    width += NARROW.has(char) ? .34 : WIDE.has(char) ? .93 : char >= "A" && char <= "Z" ? .69 : char <= "\u024f" ? .57 : 1.05;
  }
  return width * size;
}

/** How many lines a text gets, `most` at the most. */
export function textLines(text: string, width: number, size: number, most: number): number {
  let lines = 1;
  let taken = 0;
  for (const word of text.split(" ")) {
    const needs = textWidth(word, size);
    const before = taken ? taken + textWidth(" ", size) : 0;
    if (before + needs <= width) { taken = before + needs; continue; }
    if (taken) lines += 1;
    lines += Math.ceil(needs / width) - 1;
    taken = needs % width;
  }
  return Math.min(lines, most);
}
