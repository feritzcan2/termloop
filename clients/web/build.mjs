import { context } from "esbuild";
import { copyFile, mkdir, rm } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

// Builds the dashboard as a static, self-contained bundle in dist/: no CDN,
// no web fonts, no runtime network access. The daemon can serve dist/ as-is
// later. `--serve` rebuilds on change and serves dist/ on 127.0.0.1 only.
const packageDirectory = path.dirname(fileURLToPath(import.meta.url));
const outdir = path.join(packageDirectory, "dist");
const serve = process.argv.includes("--serve");

await rm(outdir, { recursive: true, force: true });
await mkdir(outdir, { recursive: true });
await copyFile(path.join(packageDirectory, "src/index.html"), path.join(outdir, "index.html"));

const ctx = await context({
  absWorkingDir: packageDirectory,
  entryPoints: { dashboard: "src/renderer/composition/fixture-main.ts" },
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
  console.log(`TermLoop Teams (fixture data): http://${hosts[0] ?? "127.0.0.1"}:${port}/`);
  console.log("Scenarios: ?fixture=empty | error | stale | loading");
} else {
  await ctx.rebuild();
  await ctx.dispose();
}
