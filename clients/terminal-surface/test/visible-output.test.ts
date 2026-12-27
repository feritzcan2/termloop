import { expect, it } from "vitest";
import { hasVisibleOutput } from "../src/renderer/terminal/visible-output.js";

const visible = (text: string) => hasVisibleOutput(new TextEncoder().encode(text));

it.each([
  "", "\r\n  ", "\x1b[?2004h\x1b[?25l\x1b[c\x1b[>0q\x1b[2 q", "\x1b]0;claude\x07", "\x1b]11;?\x1b\\",
  "\x1bP+q544e\x1b\\", "\x1b_Gi=31;AAAA\x1b\\", "\x1b7\x1b8\x1b(B\x1b=", "\x1b[?20", "\x1b]0;clau", "\x1bP+q54", "\x1b_Gi=31",
])("ignores terminal setup: %j", (text) => { expect(visible(text)).toBe(false); });

it.each(["$ ", "\x1b[?25l\x1b[1mWelcome", "\x1b]0;claude\x07│", "\x1b[31m✻"])("sees printed text: %j", (text) => {
  expect(visible(text)).toBe(true);
});
