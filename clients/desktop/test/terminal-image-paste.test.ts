import { describe, expect, it } from "vitest";
import { NATIVE_IMAGE_PASTE_INPUT, terminalImagePasteRoute } from "../src/renderer/terminal-image-paste.js";

const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Electron/38.0.0";
const WINDOWS = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Electron/38.0.0";

describe("terminalImagePasteRoute", () => {
  it("lets a local macOS Agent read the clipboard image itself, like Ctrl+V", () => {
    expect(terminalImagePasteRoute("local", MAC)).toBe("nativeClipboard");
    expect(NATIVE_IMAGE_PASTE_INPUT).toBe("\x16");
  });

  it("uploads the image for a remote Session whose host has another clipboard", () => {
    expect(terminalImagePasteRoute("remote-profile", MAC)).toBe("attachment");
    expect(terminalImagePasteRoute(undefined, MAC)).toBe("attachment");
  });

  it("keeps the attachment path off macOS", () => {
    expect(terminalImagePasteRoute("local", WINDOWS)).toBe("attachment");
  });
});
