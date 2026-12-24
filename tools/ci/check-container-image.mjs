import { readFile } from "node:fs/promises";
import path from "node:path";

// Checks the static shape of the TermLoop Teams container packaging, and that
// what it repeats from elsewhere (tool versions, the access port, the
// dashboard files' home) still agrees with its source. It never builds.
const rootArgument = process.argv.indexOf("--root");
const root = rootArgument >= 0 ? path.resolve(process.argv[rootArgument + 1]) : process.cwd();
const errors = [];
const fail = (id, message) => errors.push(`${id}: ${message}`);

async function read(file) {
  try {
    return await readFile(path.join(root, file), "utf8");
  } catch {
    fail("CONTAINER_FILE_MISSING", file);
    return "";
  }
}

const directory = "deploy/teams";
const composeFiles = ["compose.yaml", "compose.tls.yaml", "compose.codex.yaml"];
const [dockerfile, ignore, ...composeContents] = await Promise.all(
  ["Dockerfile", "Dockerfile.dockerignore", ...composeFiles].map((file) => read(`${directory}/${file}`)),
);
const compose = composeContents[0];
await Promise.all(["entrypoint.sh", "README.md"].map((file) => read(`${directory}/${file}`)));
const accessPlane = await read("apps/server/src/app/access_plane.rs");
const toolchain = await read("rust-toolchain.toml");
const manifest = JSON.parse((await read("package.json")) || "{}");

const pinned = /^[^\s:@]+:v?\d+\.\d+\.\d+([.-][\w.-]+)?(@sha256:[0-9a-f]{64})?$/;
const instructions = dockerfile.replace(/\\\n/g, " ").split("\n").map((line) => line.trim()).filter((line) => line && !line.startsWith("#"));

// Base images: an exact version, or an earlier stage.
const stages = new Set(["scratch"]);
for (const line of instructions) {
  const from = line.match(/^FROM\s+(?:--platform=\S+\s+)?(\S+)(?:\s+AS\s+(\S+))?$/i);
  if (from) {
    const [, image, stage] = from;
    const local = stages.has(image) || (image.endsWith("${TARGETARCH}") && ["amd64", "arm64"].every((arch) => stages.has(image.replace("${TARGETARCH}", arch))));
    if (!local && !pinned.test(image)) fail("CONTAINER_IMAGE_UNPINNED", `${directory}/Dockerfile: ${image}`);
    if (stage) stages.add(stage);
  } else if (/^FROM\b/i.test(line)) {
    fail("CONTAINER_IMAGE_UNPINNED", `${directory}/Dockerfile: unreadable "${line}"`);
  }
  const copied = line.match(/^COPY\s.*--from=(\S+)/i)?.[1];
  if (copied && !stages.has(copied) && !pinned.test(copied)) fail("CONTAINER_IMAGE_UNPINNED", `${directory}/Dockerfile: COPY --from=${copied}`);
  if (/^ADD\s+.*https?:/i.test(line) && !/--checksum=sha256:[0-9a-f]{64}\s/.test(line)) fail("CONTAINER_DOWNLOAD_UNCHECKED", line);
}

// The final stage runs as a fixed, numeric, non-root user.
const finalStage = instructions.slice(instructions.findLastIndex((line) => /^FROM\b/i.test(line)));
const user = finalStage.findLast((line) => /^USER\b/i.test(line))?.split(/\s+/)[1];
if (!user || !/^[1-9]\d*(:[1-9]\d*)?$/.test(user)) fail("CONTAINER_ROOT_USER", `the final stage must end with a numeric non-root USER, not ${user ?? "none"}`);
for (const required of ["HEALTHCHECK", "ENTRYPOINT", "VOLUME"]) {
  if (!finalStage.some((line) => line.startsWith(`${required} `))) fail("CONTAINER_SHAPE", `the final stage has no ${required}`);
}

// Versions and paths that have their source elsewhere.
const agree = (what, actual, expected) => {
  if (!actual || actual !== expected) fail("CONTAINER_DRIFT", `${what} is ${actual ?? "missing"}, its source says ${expected ?? "missing"}`);
};
const environment = (name) => finalStage.find((line) => line.startsWith("ENV "))?.match(new RegExp(`\\b${name}=(\\S+)`))?.[1];
const accessPort = accessPlane.match(/DEFAULT_ACCESS_PORT: u16 = ([\d_]+);/)?.[1].replaceAll("_", "");
agree("the Rust image version", dockerfile.match(/^FROM rust:(\d+\.\d+\.\d+)/m)?.[1], toolchain.match(/^channel = "([^"]+)"/m)?.[1]);
agree("the pnpm version", dockerfile.match(/\b(pnpm@\d+\.\d+\.\d+)/)?.[1], manifest.packageManager);
// Without it the daemon in the image would be a Desktop one.
if (environment("TERMLOOP_PRODUCT") !== "teams") fail("CONTAINER_PRODUCT", `the final stage must set TERMLOOP_PRODUCT=teams, not ${environment("TERMLOOP_PRODUCT") ?? "nothing"}`);
agree("TERMLOOP_ACCESS_PORT", environment("TERMLOOP_ACCESS_PORT"), accessPort);
agree("the dashboard's destination", finalStage.find((line) => /^COPY\s.*\s\/out\/web\s/.test(line))?.split(/\s+/).at(-1), environment("TERMLOOP_WEB_ROOT"));
for (const [index, file] of composeFiles.entries()) {
  const content = composeContents[index];
  for (const [, image] of content.matchAll(/^\s+image:\s*(\S+)/gm)) {
    if (!image.startsWith("termloop-teams:") && !pinned.test(image)) fail("CONTAINER_IMAGE_UNPINNED", `${file}: ${image}`);
  }
  for (const [, upstream] of content.matchAll(/--to\n\s+- (\S+)/g)) agree(`${file}: the proxy's upstream`, upstream, `127.0.0.1:${accessPort}`);
  if (/docker\.sock|podman\.sock|privileged:\s*true|network_mode:\s*["']?host/.test(content)) fail("CONTAINER_HOST_CONTROL", `${file} gives a container control of its host`);
}
if (!/--to\n/.test(compose)) fail("CONTAINER_SHAPE", "compose.yaml: the proxy has no upstream");

// Compose: only the proxy is published, on loopback by default.
const service = (name) => compose.match(new RegExp(`^  ${name}:\\n((?:(?: {4}.*)?\\n)+)`, "m"))?.[1] ?? "";
if (/:-?latest\b/.test(compose + dockerfile)) fail("CONTAINER_IMAGE_UNPINNED", "latest is never used");
if (!service("proxy").includes('"${TERMLOOP_BIND:-127.0.0.1}:')) fail("CONTAINER_PUBLISH", "compose.yaml: the proxy must publish on 127.0.0.1 by default");
if (!service("termloop").includes("network_mode: service:proxy")) fail("CONTAINER_PUBLISH", "compose.yaml: the daemon must share the proxy's network namespace");
if (/^ {4}ports:/m.test(service("termloop"))) fail("CONTAINER_PUBLISH", "compose.yaml: the daemon must not publish a port");

// The build context is an allow list, so private and heavy paths stay out.
const patterns = ignore.split("\n").filter((line) => line && !line.startsWith("#"));
if (patterns[0] !== "*") fail("CONTAINER_CONTEXT", "Dockerfile.dockerignore must start by excluding everything");
for (const pattern of ["**/node_modules", "**/target", "**/dist", "**/.claude", "**/.termloop-runtime", "**/.git", "**/.env"]) {
  if (!patterns.includes(pattern)) fail("CONTAINER_CONTEXT", `Dockerfile.dockerignore must exclude ${pattern}`);
}

if (errors.length) { console.error(errors.join("\n")); process.exit(1); }
console.log("CONTAINER_IMAGE_OK");
