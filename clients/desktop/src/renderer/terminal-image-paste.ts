// Chooses how a clipboard image pasted onto an Agent terminal reaches the
// Agent. Agent TUIs (Claude Code, Codex) read the system clipboard themselves
// when they receive ^V, which attaches the image natively instead of typing
// a staged file path. That only works when the Agent runs on this computer:
// a remote daemon's host has a different clipboard, so remote Sessions keep
// the uploaded-attachment path.

export type TerminalImagePasteRoute = "nativeClipboard" | "attachment";

/// The byte a terminal sends for Ctrl+V; Agent TUIs treat it as image paste.
export const NATIVE_IMAGE_PASTE_INPUT = "\u0016";

export function terminalImagePasteRoute(connectionProfileId: string | undefined, userAgent: string): TerminalImagePasteRoute {
  // macOS Cmd+V is the only image paste TermLoop intercepts while Ctrl+V
  // already passes ^V through. Windows agents read clipboard images on
  // different chords, so non-mac hosts keep the attachment path.
  return connectionProfileId === "local" && /Macintosh|Mac OS X/i.test(userAgent)
    ? "nativeClipboard"
    : "attachment";
}
