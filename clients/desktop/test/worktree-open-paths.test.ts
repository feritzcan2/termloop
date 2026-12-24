import path from "node:path";
import { describe, expect, it } from "vitest";
import { worktreeFilePath, worktreeRelativeFile } from "../src/main/worktree-open.js";

const worktree = path.resolve("/work/tree");

describe("worktreeRelativeFile", () => {
  it("returns a slash-separated path for files inside the worktree", () => {
    expect(worktreeRelativeFile(worktree, path.join(worktree, "README.md"))).toBe("README.md");
    expect(worktreeRelativeFile(worktree, path.join(worktree, "src", "main", "app.ts"))).toBe("src/main/app.ts");
    expect(worktreeRelativeFile(worktree + path.sep, path.join(worktree, "README.md"))).toBe("README.md");
  });

  it.each([
    ["its parent", path.dirname(worktree)],
    ["a sibling", path.resolve("/work/other/app.ts")],
    ["a sibling sharing its name as a prefix", path.resolve("/work/tree-copy/app.ts")],
    ["a path that climbs out of it", `${worktree}${path.sep}..${path.sep}other${path.sep}app.ts`],
  ])("rejects %s", (_name, outside) => {
    expect(worktreeRelativeFile(worktree, outside)).toBeUndefined();
  });

  it("rejects the worktree itself", () => {
    expect(worktreeRelativeFile(worktree, worktree)).toBeUndefined();
    expect(worktreeRelativeFile(worktree, worktree + path.sep)).toBeUndefined();
    expect(worktreeRelativeFile(worktree, `${worktree}${path.sep}src${path.sep}..`)).toBeUndefined();
  });

  // Current behavior, likely a bug: the ".." prefix check also matches names
  // that merely begin with two dots, although these files are inside.
  it("rejects top-level names that begin with two dots, but not nested ones", () => {
    expect(worktreeRelativeFile(worktree, path.join(worktree, "..config"))).toBeUndefined();
    expect(() => worktreeFilePath(worktree, "..config")).toThrow("worktreeFileDenied");
    expect(worktreeRelativeFile(worktree, path.join(worktree, "src", "..config"))).toBe("src/..config");
  });
});

describe("worktreeFilePath", () => {
  it("resolves either separator inside the worktree", () => {
    const expected = path.join(worktree, "src", "app.ts");
    expect(worktreeFilePath(worktree, "src/app.ts")).toBe(expected);
    expect(worktreeFilePath(worktree, "src\\app.ts")).toBe(expected);
    expect(worktreeFilePath(worktree, "./src//app.ts")).toBe(expected);
  });

  it.each(["..", "../app.ts", "..\\app.ts", "src/../../app.ts", "src/../app.ts", "src\\..\\app.ts"])(
    "denies the parent segment in %j, even when it stays inside",
    (relativePath) => {
      expect(() => worktreeFilePath(worktree, relativePath)).toThrow("worktreeFileDenied");
    },
  );

  it("denies absolute paths, including ones inside the worktree", () => {
    for (const absolute of [path.resolve("/etc/passwd"), worktree, path.join(worktree, "app.ts")]) {
      expect(() => worktreeFilePath(worktree, absolute)).toThrow("worktreeFileDenied");
    }
  });

  it.each([".", "./", "./."])("denies %j, which names the worktree itself", (relativePath) => {
    expect(() => worktreeFilePath(worktree, relativePath)).toThrow("worktreeFileDenied");
  });

  it.each([[undefined], [null], [42], [{}], [["app.ts"]], [""]])("denies the invalid value %j", (value) => {
    expect(() => worktreeFilePath(worktree, value)).toThrow("worktreeFileDenied");
  });

  it("accepts 1024 characters and denies one more", () => {
    const longest = "a".repeat(1024);
    expect(worktreeFilePath(worktree, longest)).toBe(path.join(worktree, longest));
    expect(() => worktreeFilePath(worktree, `${longest}a`)).toThrow("worktreeFileDenied");
  });
});
