import { cp, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { spawnSync } from "node:child_process";
import os from "node:os";
import path from "node:path";

// Each case breaks one thing in a copy of the real files; the real checker
// must name it.
const inputs = ["deploy/teams", "apps/server/src/app/access_plane.rs", "rust-toolchain.toml", "package.json"];
const dockerfile = "deploy/teams/Dockerfile";
const compose = "deploy/teams/compose.yaml";
const cases = [
  [dockerfile, /node:24\.\S+/, "node:latest", "CONTAINER_IMAGE_UNPINNED"],
  [dockerfile, /node:24\.\S+/, "node:24-trixie-slim", "CONTAINER_IMAGE_UNPINNED"],
  [dockerfile, /^USER .*$/m, "USER root", "CONTAINER_ROOT_USER"],
  [dockerfile, /^USER .*$/m, "", "CONTAINER_ROOT_USER"],
  [dockerfile, /ADD --checksum=\S+/, "ADD", "CONTAINER_DOWNLOAD_UNCHECKED"],
  [dockerfile, /^HEALTHCHECK/m, "LABEL", "CONTAINER_SHAPE"],
  [dockerfile, "TERMLOOP_PRODUCT=teams", "TERMLOOP_PRODUCT=desktop", "CONTAINER_PRODUCT"],
  [dockerfile, "ENV TERMLOOP_PRODUCT=teams \\\n    HOME", "ENV HOME", "CONTAINER_PRODUCT"],
  ["rust-toolchain.toml", /channel = "[^"]+"/, 'channel = "9.9.9"', "CONTAINER_DRIFT"],
  ["package.json", /pnpm@\d+\.\d+\.\d+/, "pnpm@9.9.9", "CONTAINER_DRIFT"],
  ["apps/server/src/app/access_plane.rs", /DEFAULT_ACCESS_PORT: u16 = [\d_]+/, "DEFAULT_ACCESS_PORT: u16 = 50_000", "CONTAINER_DRIFT"],
  [compose, /caddy:\S+/, "caddy:latest", "CONTAINER_IMAGE_UNPINNED"],
  [compose, /TERMLOOP_BIND:-127\.0\.0\.1/, "TERMLOOP_BIND:-0.0.0.0", "CONTAINER_PUBLISH"],
  [compose, "    network_mode: service:proxy\n", '    ports: ["43717:43717"]\n', "CONTAINER_PUBLISH"],
  [compose, "- data:/data\n", "- data:/data\n      - /var/run/docker.sock:/var/run/docker.sock\n", "CONTAINER_HOST_CONTROL"],
  ["deploy/teams/Dockerfile.dockerignore", "**/.claude\n", "", "CONTAINER_CONTEXT"],
  ["deploy/teams/entrypoint.sh", null, null, "CONTAINER_FILE_MISSING"],
];

const temporary = await mkdtemp(path.join(os.tmpdir(), "termloop-container-fixtures-"));
try {
  const check = (root) => spawnSync(process.execPath, [path.resolve("tools/ci/check-container-image.mjs"), "--root", root], { encoding: "utf8" });
  for (const [index, [file, from, to, expected]] of [[null, null, null, null], ...cases].entries()) {
    const root = path.join(temporary, String(index));
    for (const input of inputs) {
      await mkdir(path.dirname(path.join(root, input)), { recursive: true });
      await cp(input, path.join(root, input), { recursive: true });
    }
    if (file && from === null) {
      await rm(path.join(root, file));
    } else if (file) {
      const original = await readFile(path.join(root, file), "utf8");
      const changed = original.replace(from, () => to);
      if (changed === original) throw new Error(`fixture ${index} changes nothing in ${file}`);
      await writeFile(path.join(root, file), changed);
    }
    const result = check(root);
    if (expected ? result.status === 0 || !result.stderr.includes(`${expected}:`) : result.status !== 0) {
      throw new Error(`fixture ${index} (${file}) expected ${expected ?? "success"}: ${result.stdout}${result.stderr}`);
    }
  }
  console.log(`CONTAINER_FIXTURES_OK: ${cases.length} deliberate failures through real checker`);
} finally { await rm(temporary, { recursive: true, force: true }); }
