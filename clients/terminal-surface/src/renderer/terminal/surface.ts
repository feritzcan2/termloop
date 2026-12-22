export type AppearanceTheme = "dark" | "light";

export type TerminalBufferProbe = {
  lines: number;
  cursorX: number;
  cursorY: number;
  text: string;
  bufferType: "normal" | "alternate";
  mouseTrackingMode: "none" | "x10" | "vt200" | "drag" | "any";
};

export type TerminalSurface = {
  container?(): HTMLElement | undefined;
  readText?(): Promise<string | undefined> | string;
  scrollToBottom?(): void;
  /** Pastes text with the surface's own paste semantics (bracketed paste when enabled). */
  paste?(text: string): void | Promise<void>;
  onError?(listener: () => void): () => void;
  mount(container: HTMLElement, preferWebgl: boolean): void | Promise<void>;
  unmount(): void;
  write(data: Uint8Array, callback: () => void): void;
  writeln(message: string): void;
  focus(): void;
  probe(): TerminalBufferProbe | undefined;
  diagnosticText?(): Promise<string | undefined>;
  setVisible?(visible: boolean): void;
  setAppearanceTheme?(theme: AppearanceTheme): void;
  /**
   * Renders at the PTY grid another client controls instead of fitting the pane, and
   * stops reporting the pane's size meanwhile. `undefined` resumes fitting and reports
   * the pane's grid again.
   */
  pinGrid?(grid: { rows: number; cols: number } | undefined): void;
  dispose(): void;
};

export type TerminalSurfaceFactory = (
  onInput: (data: string | Uint8Array) => void,
  onResize: (rows: number, cols: number) => void,
  onImagePaste: () => void,
  onFileDrop: (paths: string[]) => void,
) => TerminalSurface;
