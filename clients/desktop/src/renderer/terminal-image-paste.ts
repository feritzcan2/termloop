// Chooses how a clipboard image pasted onto an Agent terminal reaches the
// Agent. Agent TUIs (Claude Code, Codex) read the system clipboard themselves
// on their image-paste chord, which attaches the image natively instead of
// typing a staged file path. That only works when the Agent runs on this
// computer: a remote daemon's host has a different clipboard, so remote
// Sessions keep the uploaded-attachment path.

/// The bytes a terminal sends for Ctrl+V and Alt+V.
const CTRL_V = "\u0016";
const ALT_V = "\u001bv";

/// The terminal input that makes the local Agent paste the clipboard image
/// itself, or undefined when the image must go through the attachment path.
export function nativeImagePasteInput(connectionProfileId: string | undefined, agentId: string | undefined, userAgent: string): string | undefined {
  if (connectionProfileId !== "local") return undefined;
  // macOS Cmd+V is intercepted by TermLoop while Ctrl+V already passes ^V
  // through, and both Agents paste images on Ctrl+V there.
  if (/Macintosh|Mac OS X/i.test(userAgent)) return CTRL_V;
  // On Windows Claude Code binds image paste to Alt+V while Codex keeps
  // Ctrl+V; both chords survive ConPTY as key events.
  if (/Windows/i.test(userAgent)) {
    if (agentId === "claude") return ALT_V;
    if (agentId === "codex") return CTRL_V;
  }
  return undefined;
}
