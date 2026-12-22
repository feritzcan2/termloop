// Checks both static bundles after `node build.mjs` and `node build.mjs
// --fixture`: self-contained, strict CSP, and only the network access each
// flavour needs.
// - dist/ (what the daemon serves): connect-src 'self' and nothing looser; a
//   WebSocket to its own origin is the only network primitive; no fixture data
//   and no way to export the device key.
// - dist-fixture/: no network access at all, as before.
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const failures = [];
const EXPECTED_FILES = ["dashboard.css", "dashboard.js", "index.html"];
// `importScripts` is matched as a call: xterm.js (the terminal emulator)
// probes `typeof globalThis.importScripts` to detect a worker, which loads
// nothing; any call, and workers themselves (default-src 'none'), stay out.
const ALWAYS_FORBIDDEN = ["fetch(", "XMLHttpRequest", "sendBeacon", "EventSource", "importScripts(", "new Worker", "new SharedWorker"];

function policy(html) {
  const csp = /http-equiv="Content-Security-Policy" content="([^"]+)"/.exec(html)?.[1] ?? "";
  return new Map(csp.split(";").map((part) => part.trim()).filter(Boolean).map((part) => {
    const [name, ...sources] = part.split(/\s+/);
    return [name, sources.join(" ")];
  }));
}

async function checkBundle(name, expectations) {
  const dist = path.join(root, name);
  const fail = (message) => failures.push(`${name}: ${message}`);
  const files = (await readdir(dist)).sort();
  if (JSON.stringify(files) !== JSON.stringify(EXPECTED_FILES)) fail(`holds ${files.join(", ")}; expected ${EXPECTED_FILES.join(", ")}`);
  const html = await readFile(path.join(dist, "index.html"), "utf8");
  const directives = policy(html);
  for (const [directive, sources] of Object.entries(expectations.csp)) {
    if (directives.get(directive) !== sources) fail(`CSP ${directive} is "${directives.get(directive) ?? "(absent)"}"; expected "${sources}"`);
  }
  for (const directive of directives.keys()) {
    if (!(directive in expectations.csp)) fail(`CSP has unexpected directive ${directive}`);
  }
  if (html.includes("%CONTENT_SECURITY_POLICY%")) fail("index.html kept the CSP placeholder");
  if (/(?:src|href)="(?:https?:)?\/\//.test(html)) fail("index.html references an external asset");
  const js = await readFile(path.join(dist, "dashboard.js"), "utf8");
  for (const primitive of [...ALWAYS_FORBIDDEN, ...expectations.forbidden]) {
    if (js.includes(primitive)) fail(`dashboard.js contains ${primitive}`);
  }
  for (const required of expectations.required) {
    if (!js.includes(required)) fail(`dashboard.js lacks ${required}`);
  }
  if (js.includes("dangerouslySetInnerHTML:")) fail("dashboard.js sets inner HTML");
  const css = await readFile(path.join(dist, "dashboard.css"), "utf8");
  if (/@import|url\(/.test(css)) fail("dashboard.css loads a resource");
}

await checkBundle("dist", {
  csp: {
    "default-src": "'none'",
    "script-src": "'self'",
    "style-src": "'self'",
    "connect-src": "'self'",
    "base-uri": "'none'",
    "form-action": "https://github.com",
  },
  required: ["new WebSocket", "tl-access-v1|"],
  // Fixture data must not ship, and the device key must never be exported
  // in a form that reveals the private key.
  forbidden: ["proj-storefront", "?fixture", "\"pkcs8\"", "\"jwk\"", "ws://127.0.0.1", "wss://"],
});

await checkBundle("dist-fixture", {
  csp: {
    "default-src": "'none'",
    "script-src": "'self'",
    "style-src": "'self' 'unsafe-inline'",
    "img-src": "'self' data:",
    "connect-src": "'none'",
    "font-src": "'none'",
    "base-uri": "'none'",
    "form-action": "'none'",
  },
  required: ["proj-storefront"],
  forbidden: ["new WebSocket", "indexedDB", "tl-access-v1|", "Pair this browser"],
});

if (failures.length) {
  console.error(failures.map((failure) => `WEB_BUILD_OUTPUT: ${failure}`).join("\n"));
  process.exit(1);
}
console.log(`WEB_BUILD_OUTPUT_OK: dist and dist-fixture hold ${EXPECTED_FILES.join(", ")}`);
