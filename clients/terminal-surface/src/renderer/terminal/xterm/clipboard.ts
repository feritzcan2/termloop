// Explicit clipboard chords for the xterm renderer, following the standard
// terminal-emulator convention on Windows/Linux: Ctrl+Shift+V pastes clipboard
// text and Ctrl+Shift+C copies the current selection. Everything else —
// including plain Ctrl+V and Ctrl+C — is left to xterm so terminal
// applications still receive the control bytes they expect (^V, ^C).
// Alt/AltGr and Meta combinations never match, which keeps AltGr layouts and
// the macOS Cmd shortcuts untouched.

export type ClipboardKeyAction = "paste" | "copy";

export interface ClipboardKeyEventLike {
  readonly type: string;
  readonly key: string;
  readonly code: string;
  readonly ctrlKey: boolean;
  readonly shiftKey: boolean;
  readonly altKey: boolean;
  readonly metaKey: boolean;
}

export interface ClipboardKeyDecision {
  /** True when xterm must not process this event (all phases of the chord). */
  readonly handled: boolean;
  /** Clipboard action to perform, set only on the chord's keydown. */
  readonly action: ClipboardKeyAction | null;
}

const passthrough: ClipboardKeyDecision = { handled: false, action: null };

export function clipboardKeyDecision(
  event: ClipboardKeyEventLike,
  hasSelection: boolean,
): ClipboardKeyDecision {
  if (!event.ctrlKey || !event.shiftKey || event.altKey || event.metaKey) {
    return passthrough;
  }
  // Prefer the layout-resolved key; fall back to the physical key only when
  // the layout yields no plain letter (dead keys, "Process" during IME).
  const letter = event.key.length === 1 ? event.key.toLowerCase() : "";
  const isPaste = letter === "v" || (letter === "" && event.code === "KeyV");
  const isCopy = letter === "c" || (letter === "" && event.code === "KeyC");
  if (isPaste) {
    return { handled: true, action: event.type === "keydown" ? "paste" : null };
  }
  if (isCopy && hasSelection) {
    // Without a selection the chord falls through, matching common terminal
    // emulators where Ctrl+Shift+C is inert until something is selected.
    return { handled: true, action: event.type === "keydown" ? "copy" : null };
  }
  return passthrough;
}

// OSC 52 clipboard writes (`ESC ] 52 ; Pc ; Pd BEL`). Full-screen TUIs that
// track the mouse — Claude Code among them — run their own drag selection and
// hand the copied text to the terminal this way, so without it their copies
// vanish. Every selection target maps to the one system clipboard. Reads
// (`Pd` of `?`) are refused so a program can never pull clipboard contents
// back over the PTY, and an empty payload never clears the clipboard.
export function osc52ClipboardText(data: string): string | null {
  const separator = data.indexOf(";");
  if (separator < 0) return null;
  const payload = data.slice(separator + 1);
  if (payload.length === 0 || payload === "?") return null;
  try {
    const bytes = Uint8Array.from(atob(payload), (char) => char.charCodeAt(0));
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
}
