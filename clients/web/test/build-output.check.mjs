// Checks the static bundle after `node build.mjs`: self-contained, offline,
// restrictive CSP, and no network primitives in the shipped code.
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const dist = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "dist");
const failures = [];
const files = (await readdir(dist)).sort();
const expected = ["dashboard.css", "dashboard.js", "index.html"];
if (JSON.stringify(files) !== JSON.stringify(expected)) failures.push(`dist holds ${files.join(", ")}; expected ${expected.join(", ")}`);

const html = await readFile(path.join(dist, "index.html"), "utf8");
const csp = /http-equiv="Content-Security-Policy" content="([^"]+)"/.exec(html)?.[1] ?? "";
for (const directive of ["default-src 'none'", "script-src 'self'", "connect-src 'none'", "font-src 'none'"]) {
  if (!csp.includes(directive)) failures.push(`CSP lacks ${directive}`);
}
if (/(?:src|href)="(?:https?:)?\/\//.test(html)) failures.push("index.html references an external asset");

const js = await readFile(path.join(dist, "dashboard.js"), "utf8");
for (const primitive of ["fetch(", "new WebSocket", "XMLHttpRequest", "sendBeacon", "EventSource", "importScripts"]) {
  if (js.includes(primitive)) failures.push(`dashboard.js contains ${primitive}`);
}
if (js.includes("dangerouslySetInnerHTML:")) failures.push("dashboard.js sets inner HTML");
const css = await readFile(path.join(dist, "dashboard.css"), "utf8");
if (/@import|url\(\s*["']?(?:https?:)?\/\//.test(css)) failures.push("dashboard.css loads an external resource");

if (failures.length) {
  console.error(failures.map((failure) => `WEB_BUILD_OUTPUT: ${failure}`).join("\n"));
  process.exit(1);
}
console.log(`WEB_BUILD_OUTPUT_OK: ${files.join(", ")}`);
