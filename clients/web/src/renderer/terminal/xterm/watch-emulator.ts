import { Terminal, type IBufferCell } from "@xterm/xterm";

/** A terminal emulator for watching, never for typing.

    It is xterm.js's own parser and buffer (the same version the desktop
    client uses) driven without `open()`: xterm never builds its DOM, so none
    of its renderers, link providers, clipboard, mouse or keyboard handling
    exist, and nothing it would do needs a looser Content-Security-Policy.
    The dashboard draws the buffer itself (`dom-screen.ts`) as plain text.

    Terminal output is hostile input. What it could try, and what happens:
    - Replies (device attributes, cursor position, status reports, colour
      queries, window reports): `disableStdin` makes xterm's core drop every
      reply before its data event fires. Should one ever reach `onData` or
      `onBinary`, this class counts and drops it; it holds no reference to
      any socket, so a reply has nowhere to go. Window reports are also
      disabled (`windowOptions`).
    - Hyperlinks (OSC 8): swallowed by a handler, so the link text stays plain
      text and no URL is kept anywhere.
    - Clipboard (OSC 52): swallowed; xterm core has no clipboard either.
    - Title and icon name (OSC 0/1/2): swallowed; the page title never changes.
    - Palette and colour changes or queries (OSC 4, 5, 10–19, 104–119):
      swallowed; colours come only from this dashboard's fixed palette.
    - Notifications (OSC 9, 777) and iTerm2/kitty sequences (OSC 1337, APC):
      swallowed or ignored; there is no notification or image support.
    - Images (Sixel DCS, iTerm2, kitty): no image addon is loaded; ignored.
    - Bell: no listener; nothing happens.
    - Bracketed paste, focus and mouse reporting: modes are tracked by the
      parser but there is no input path, so they can make nothing send.
    The scrollback is bounded. */

export const WATCH_SCROLLBACK_LINES = 1_000;

/** OSC numbers whose handlers swallow the sequence before xterm acts on it. */
export const SWALLOWED_OSC = Object.freeze([
  0, 1, 2, // titles
  4, 5, // palette set and query
  7, // working directory report
  8, // hyperlinks
  9, // notifications
  10, 11, 12, 13, 14, 15, 16, 17, 18, 19, // dynamic colours and queries
  52, // clipboard
  104, 105, 110, 111, 112, 113, 114, 115, 116, 117, 118, 119, // colour resets
  133, 633, // shell integration
  777, // notifications
  1337, // iTerm2 (images, files, marks)
]);

export type ScreenRun = Readonly<{
  text: string;
  fg: string | null;
  bg: string | null;
  bold: boolean;
  italic: boolean;
  underline: boolean;
  dim: boolean;
  strike: boolean;
}>;

export type ScreenModel = Readonly<{
  rows: number;
  cols: number;
  /** One entry per visible row: runs of cells sharing their attributes. */
  lines: readonly (readonly ScreenRun[])[];
  /** Lines of scrollback above the visible rows. */
  scrollback: number;
  /** How many lines the view is scrolled up from the live bottom. */
  scrolledBack: number;
}>;

// The sixteen named colours (Ghostty's defaults, as the desktop renders).
const NAMED: readonly string[] = [
  "#1d1f21", "#cc6666", "#b5bd68", "#f0c674", "#81a2be", "#b294bb", "#8abeb7", "#c5c8c6",
  "#666666", "#d54e53", "#b9ca4a", "#e7c547", "#7aa6da", "#c397d8", "#70c0b1", "#eaeaea",
];
// Controls and bidirectional overrides that could reorder or disguise the
// text of a row; a cell holding one is drawn as a blank.
const DISGUISING = /[\u0000-\u001F\u007F-\u009F\u061C\u200E\u200F\u202A-\u202E\u2066-\u2069\uFEFF]/g;

export const DEFAULT_FOREGROUND = "#d8dce3";
export const DEFAULT_BACKGROUND = "#282c34";

function hex(value: number): string {
  return `#${(value & 0xffffff).toString(16).padStart(6, "0")}`;
}

/** The xterm 256-colour palette as CSS colours. */
export function paletteColor(index: number): string {
  if (index < 16) return NAMED[index] ?? DEFAULT_FOREGROUND;
  if (index < 232) {
    const value = index - 16;
    const level = (step: number) => (step === 0 ? 0 : 55 + step * 40);
    const red = level(Math.floor(value / 36)), green = level(Math.floor(value / 6) % 6), blue = level(value % 6);
    return hex((red << 16) | (green << 8) | blue);
  }
  const grey = 8 + (index - 232) * 10;
  return hex((grey << 16) | (grey << 8) | grey);
}

function foreground(cell: IBufferCell): string | null {
  if (cell.isFgDefault()) return null;
  if (cell.isFgRGB()) return hex(cell.getFgColor());
  const index = cell.getFgColor();
  // Bold brightens the eight base colours, as xterm does by default.
  return paletteColor(cell.isBold() && index < 8 ? index + 8 : index);
}

function background(cell: IBufferCell): string | null {
  if (cell.isBgDefault()) return null;
  return cell.isBgRGB() ? hex(cell.getBgColor()) : paletteColor(cell.getBgColor());
}

export class WatchEmulator {
  readonly #terminal: Terminal;
  #discardedReplyBytes = 0;
  #disposed = false;

  constructor(rows = 24, cols = 80) {
    this.#terminal = new Terminal({
      rows,
      cols,
      scrollback: WATCH_SCROLLBACK_LINES,
      disableStdin: true,
      allowProposedApi: false,
      allowTransparency: false,
      convertEol: false,
      cursorBlink: false,
      screenReaderMode: false,
      // Every window manipulation and report stays off (the default, stated).
      windowOptions: {},
      linkHandler: null,
    });
    // Replies are counted and dropped; see the class comment.
    this.#terminal.onData((data) => { this.#discardedReplyBytes += data.length; });
    this.#terminal.onBinary((data) => { this.#discardedReplyBytes += data.length; });
    for (const code of SWALLOWED_OSC) this.#terminal.parser.registerOscHandler(code, () => true);
  }

  /** Reply characters that reached the data events (none while stdin is
      disabled), all dropped. */
  get discardedReplyBytes(): number {
    return this.#discardedReplyBytes;
  }

  get rows(): number { return this.#terminal.rows; }
  get cols(): number { return this.#terminal.cols; }

  write(bytes: Uint8Array, done?: () => void): void {
    if (this.#disposed) return;
    this.#terminal.write(bytes, done);
  }

  /** Empties screen and scrollback before a fresh replay. */
  reset(): void {
    if (!this.#disposed) this.#terminal.reset();
  }

  /** Lays the emulator out at the PTY's own grid. Local only: this never
      reaches the session. */
  resize(rows: number, cols: number): void {
    if (this.#disposed || rows < 1 || cols < 1 || rows > 1000 || cols > 2000) return;
    if (rows !== this.#terminal.rows || cols !== this.#terminal.cols) this.#terminal.resize(cols, rows);
  }

  /** Moves the local view through the scrollback (negative = up). */
  scrollLines(amount: number): void {
    if (!this.#disposed) this.#terminal.scrollLines(amount);
  }

  scrollToBottom(): void {
    if (!this.#disposed) this.#terminal.scrollToBottom();
  }

  /** The visible rows at the current scroll position. */
  screen(): ScreenModel {
    const buffer = this.#terminal.buffer.active;
    const rows = this.#terminal.rows;
    const cols = this.#terminal.cols;
    const lines: ScreenRun[][] = [];
    const cell = buffer.getNullCell();
    for (let row = 0; row < rows; row += 1) {
      const line = buffer.getLine(buffer.viewportY + row);
      const runs: ScreenRun[] = [];
      let current: (ScreenRun & { text: string }) | null = null;
      for (let col = 0; line && col < cols; col += 1) {
        line.getCell(col, cell);
        if (cell.getWidth() === 0) continue; // the second half of a wide character
        const inverse = cell.isInverse() !== 0;
        let fg = foreground(cell);
        let bg = background(cell);
        if (inverse) [fg, bg] = [bg ?? DEFAULT_BACKGROUND, fg ?? DEFAULT_FOREGROUND];
        const chars = cell.isInvisible() ? " ".repeat(cell.getWidth()) : cell.getChars().replace(DISGUISING, "") || " ";
        const attributes = {
          fg,
          bg,
          bold: cell.isBold() !== 0,
          italic: cell.isItalic() !== 0,
          underline: cell.isUnderline() !== 0,
          dim: cell.isDim() !== 0,
          strike: cell.isStrikethrough() !== 0,
        };
        if (current && current.fg === attributes.fg && current.bg === attributes.bg && current.bold === attributes.bold
          && current.italic === attributes.italic && current.underline === attributes.underline
          && current.dim === attributes.dim && current.strike === attributes.strike) {
          current.text += chars;
        } else {
          current = { text: chars, ...attributes };
          runs.push(current);
        }
      }
      // Trailing default-styled blanks carry nothing.
      const last = runs.at(-1);
      if (last && last.bg === null && !last.underline && !last.strike) {
        const trimmed = last.text.replace(/ +$/, "");
        if (trimmed) runs[runs.length - 1] = { ...last, text: trimmed };
        else runs.pop();
      }
      lines.push(runs);
    }
    return { rows, cols, lines, scrollback: buffer.baseY, scrolledBack: buffer.baseY - buffer.viewportY };
  }

  /** The whole buffer as plain text, for tests and diagnostics. */
  text(): string {
    const buffer = this.#terminal.buffer.active;
    const lines: string[] = [];
    for (let index = 0; index < buffer.length; index += 1) lines.push(buffer.getLine(index)?.translateToString(true) ?? "");
    return lines.join("\n").replace(/\n+$/, "");
  }

  dispose(): void {
    if (this.#disposed) return;
    this.#disposed = true;
    this.#terminal.dispose();
  }
}
