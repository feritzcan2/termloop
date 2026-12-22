import { decodeReplayAck } from "@termloop/terminal-wire";

export type TerminalGrid = { rows: number; cols: number };
/** A PTY grid change and the replay byte offset it took effect at. */
export type ReplayGrid = { offset: number; grid: TerminalGrid };

export class TerminalReplayBuffer {
  private chunks: Uint8Array[] = [];
  private grids: ReplayGrid[] = [];
  private received = 0;
  private remaining: number | undefined;
  private total = 0;
  private mouseModes: number | undefined;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private active = false;
  constructor(private readonly complete: (bytes: Uint8Array, complete: boolean, mouseModes: number | undefined, grids: ReplayGrid[]) => void, private readonly progress: (percent: number | undefined) => void) {}
  begin(payload: Uint8Array): void {
    this.cancel();
    const metadata = decodeReplayAck(payload);
    this.active = true;
    this.remaining = metadata?.frames;
    this.total = metadata?.bytes ?? 0;
    this.mouseModes = metadata?.mouseModes;
    this.progress(this.total ? 0 : undefined);
    if (this.remaining === 0) this.flush();
    else this.timer = setTimeout(() => this.flush(), metadata ? 5_000 : 1_000);
  }
  accept(bytes?: Uint8Array): boolean {
    if (!this.active) return false;
    if (bytes) {
      if (this.received + bytes.length > 1024 * 1024) { this.flush(); return false; }
      this.chunks.push(bytes);
      this.received += bytes.length;
    }
    if (this.remaining !== undefined) this.remaining--;
    this.progress(this.total ? Math.min(100, Math.floor(this.received * 100 / this.total)) : undefined);
    if (this.remaining === 0) this.flush();
    return true;
  }
  /** Stages a grid change between the replay bytes around it. */
  acceptGrid(grid: TerminalGrid): boolean {
    if (!this.active) return false;
    this.grids.push({ offset: this.received, grid });
    return this.accept();
  }
  flush(): void {
    if (!this.active) return;
    const bytes = new Uint8Array(this.received);
    let offset = 0;
    for (const chunk of this.chunks) { bytes.set(chunk, offset); offset += chunk.length; }
    const complete = this.remaining === undefined || (this.remaining === 0 && this.received === this.total);
    const mouseModes = this.mouseModes;
    const grids = this.grids;
    this.cancel();
    this.complete(bytes, complete, mouseModes, grids);
  }
  cancel(): void {
    if (this.timer !== undefined) clearTimeout(this.timer);
    this.timer = undefined;
    this.active = false;
    this.chunks = [];
    this.grids = [];
    this.received = 0;
    this.remaining = undefined;
    this.mouseModes = undefined;
  }
}
