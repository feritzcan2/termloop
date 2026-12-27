export type TerminalPresentation = {
  phase: "connecting" | "replaying" | "live" | "reconnecting" | "exited" | "failed";
  progress?: number | undefined;
  notice?: string | undefined;
  input?: "sending" | "confirmed" | "uncertain" | undefined;
  reading?: string | undefined;
  unread?: boolean | undefined;
  /** The attached program has not printed anything visible since it started. */
  blank?: boolean | undefined;
};
export type TerminalPresentationPort = {
  subscribe(listener: () => void): () => void;
  snapshot(sessionId: string): TerminalPresentation | undefined;
  read(sessionId: string, enabled: boolean): void;
  recover(sessionId: string): void;
  cover?(sessionId: string, covered: boolean): void;
};
