import { describe, expect, it } from "vitest";
import { nativeImagePasteInput } from "../src/renderer/terminal-image-paste.js";

const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Electron/38.0.0";
const WINDOWS = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Electron/38.0.0";
const LINUX = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Electron/38.0.0";

describe("nativeImagePasteInput", () => {
  it("lets a local macOS Agent read the clipboard image itself, like Ctrl+V", () => {
    expect(nativeImagePasteInput("local", "claude", MAC)).toBe("\x16");
    expect(nativeImagePasteInput("local", "codex", MAC)).toBe("\x16");
  });

  it("sends each local Windows Agent its own image-paste chord", () => {
    expect(nativeImagePasteInput("local", "claude", WINDOWS)).toBe("\x1bv");
    expect(nativeImagePasteInput("local", "codex", WINDOWS)).toBe("\x16");
  });

  it("uploads the image for a remote Session whose host has another clipboard", () => {
    expect(nativeImagePasteInput("remote-profile", "claude", MAC)).toBeUndefined();
    expect(nativeImagePasteInput("remote-profile", "claude", WINDOWS)).toBeUndefined();
    expect(nativeImagePasteInput(undefined, "codex", MAC)).toBeUndefined();
  });

  it("uploads the image when the local Agent's Windows chord is unknown", () => {
    expect(nativeImagePasteInput("local", "other", WINDOWS)).toBeUndefined();
    expect(nativeImagePasteInput("local", undefined, WINDOWS)).toBeUndefined();
  });

  it("keeps the attachment path on Linux", () => {
    expect(nativeImagePasteInput("local", "claude", LINUX)).toBeUndefined();
  });
});
