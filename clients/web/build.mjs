import { context } from "esbuild";
import { mkdir, readFile, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

// Builds the dashboard as a static, self-contained bundle: no CDN, no web
// fonts, nothing loaded from another origin.
//
// Two flavours share every view and differ only in their entry point and CSP:
// - default: the daemon build in dist/. This is what the daemon serves. It
//   signs in over the access plane of the origin that served it, so its CSP
//   allows exactly that: connect-src 'self' (which covers ws:/wss: to the same
//   host and port under CSP Level 3). Its one form elsewhere is the GitHub App
//   manifest, posted to github.com.
// - `--fixture`: the fixture build in dist-fixture/, for development and
//   tests. It plays in-memory data (`?fixture=empty|error|stale|loading`) and
//   has no network access at all (connect-src 'none').
// `--serve` rebuilds on change and serves the fixture build on 127.0.0.1;
// add `--daemon` to serve the daemon build instead.
const packageDirectory = path.dirname(fileURLToPath(import.meta.url));
const serve = process.argv.includes("--serve");
const fixture = process.argv.includes("--fixture") || (serve && !process.argv.includes("--daemon"));

const DAEMON_CSP = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; base-uri 'none'; form-action https://github.com";
const FIXTURE_CSP = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'none'; font-src 'none'; base-uri 'none'; form-action 'none'";

const flavour = fixture
  ? { outdir: "dist-fixture", entry: "src/renderer/composition/fixture-main.ts", csp: FIXTURE_CSP, label: "fixture data" }
  : { outdir: "dist", entry: "src/renderer/composition/daemon-main.tsx", csp: DAEMON_CSP, label: "daemon build; needs /pair and /control on this origin" };
const outdir = path.join(packageDirectory, flavour.outdir);

await rm(outdir, { recursive: true, force: true });
await mkdir(outdir, { recursive: true });
const template = await readFile(path.join(packageDirectory, "src/index.html"), "utf8");
if (!template.includes("%CONTENT_SECURITY_POLICY%")) throw new Error("src/index.html lost its CSP placeholder");
await writeFile(path.join(outdir, "index.html"), template.replace("%CONTENT_SECURITY_POLICY%", flavour.csp));

const ctx = await context({
  absWorkingDir: packageDirectory,
  entryPoints: { dashboard: flavour.entry },
  outdir,
  bundle: true,
  platform: "browser",
  format: "esm",
  target: ["es2022"],
  jsx: "automatic",
  minify: !serve,
  sourcemap: serve ? "inline" : false,
  legalComments: "none",
  define: { "process.env.NODE_ENV": JSON.stringify(serve ? "development" : "production") },
  loader: { ".css": "css" },
  logLevel: "info",
});

if (serve) {
  await ctx.watch();
  const { hosts, port } = await ctx.serve({ servedir: outdir, host: "127.0.0.1", port: Number(process.env.PORT ?? 4317) });
  console.log(`TermLoop Teams (${flavour.label}): http://${hosts[0] ?? "127.0.0.1"}:${port}/`);
  if (fixture) console.log("Scenarios: ?fixture=empty | error | stale | loading");
} else {
  await ctx.rebuild();
  await ctx.dispose();
}
