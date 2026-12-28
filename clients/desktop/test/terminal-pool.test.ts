import { describe, expect, it, vi } from "vitest";
import type { Session } from "../src/renderer/model.js";
import type { AttachmentEvent } from "../src/renderer/transport/terminal-port.js";
import {
  TerminalPool,
  type TerminalAttachmentLike,
} from "../src/renderer/terminal/terminal-pool.js";
import type {
  TerminalBufferProbe,
  TerminalSurface,
} from "@termloop/terminal-surface/surface";
import { KIND_EOF, KIND_OUTPUT, KIND_REPLAY_OUTPUT, KIND_RESIZE } from "../src/utility/terminal-frame.js";

class FakeSurface implements TerminalSurface {
  mounted = false;
  disposed = false;
  markers: string[] = [];
  visibility: boolean[] = [];
  appearanceThemes: Array<"dark" | "light"> = [];
  probeValue: TerminalBufferProbe = { lines: 1, cursorX: 0, cursorY: 0, text: "", bufferType: "normal", mouseTrackingMode: "none" };
  constructor(private readonly initialResize?: { callback(rows: number, cols: number): void; rows: number; cols: number }) {}
  mount(): void {
    this.mounted = true;
    this.initialResize?.callback(this.initialResize.rows, this.initialResize.cols);
  }
  unmount(): void { this.mounted = false; }
  write(data: Uint8Array, callback: () => void): void {
    this.probeValue.lines += new TextDecoder().decode(data).split("\n").length - 1;
    this.probeValue.cursorX += data.byteLength;
    this.probeValue.text += new TextDecoder().decode(data);
    callback();
  }
  writeln(message: string): void { this.markers.push(message); this.probeValue.lines += 1; this.probeValue.text += `${message}\n`; }
  focus(): void {}
  setVisible(visible: boolean): void { this.visibility.push(visible); }
  setAppearanceTheme(theme: "dark" | "light"): void { this.appearanceThemes.push(theme); }
  probe(): TerminalBufferProbe { return { ...this.probeValue }; }
  dispose(): void { this.disposed = true; this.mounted = false; }
}

class FakeAttachment implements TerminalAttachmentLike {
  listener: ((event: AttachmentEvent) => void) | undefined;
  disposed = false;
  acknowledged = 0;
  replayAcknowledged = 0;
  resizes: Array<{ rows: number; cols: number }> = [];
  focuses = 0;
  inputs: string[] = [];
  acceptInput = true;
  operations: string[] = [];
  onEvent(listener: (event: AttachmentEvent) => void): () => void {
    this.operations.push("listen");
    this.listener = listener;
    return () => { this.listener = undefined; };
  }
  input(data: string): boolean {
    if (!this.acceptInput) return false;
    this.inputs.push(data);
    return true;
  }
  resize(rows: number, cols: number): void {
    this.operations.push("resize");
    this.resizes.push({ rows, cols });
  }
  focus(): void { this.operations.push("focus"); this.focuses += 1; }
  acknowledge(bytes: number, startupReplay: boolean): void {
    this.acknowledged += bytes;
    if (startupReplay) this.replayAcknowledged += bytes;
  }
  dispose(): void { this.disposed = true; this.listener = undefined; }
  emit(event: AttachmentEvent): void { this.listener?.(event); }
}

function session(id: string, projectId = "project-a"): Session {
  return {
    id,
    project_id: projectId,
    name: null,
    kind: "Terminal",
    lifecycle_state: "running",
    runtime_epoch: 1,
    archived_at_epoch_ms: null,
    resume_failure_reason: null,
    retryable: false,
    closable: false,
    forkable: false,
    ask_to_source_session_id: null,
    run_configuration_id: null,
    process: {
      program: "/bin/sh",
      args: [],
      cwd: `/tmp/${projectId}`,
      agent_id: null,
      template_ref: null,
      template_version: null,
    },
  };
}

function agentSession(id: string, projectId = "project-a"): Session {
  return {
    ...session(id, projectId),
    kind: "Agent",
    process: {
      program: "claude",
      args: [],
      cwd: `/tmp/${projectId}`,
      agent_id: "claude",
      template_ref: "builtin.agent.interactive",
      template_version: 4,
    },
  };
}

describe("TerminalPool", () => {
  it("retains focus until an asynchronous attachment can claim the measured grid", async () => {
    let finishAttach!: (attachment: FakeAttachment) => void;
    const attachment = new FakeAttachment();
    const pool = new TerminalPool(
      (_input, resize) => new FakeSurface({ callback: resize, rows: 35, cols: 90 }),
      () => new Promise<FakeAttachment>((resolve) => { finishAttach = resolve; }),
    );
    const value = session("pending-focus");
    pool.reconcile([value]);
    const mounting = pool.mount(value.id, {} as HTMLElement);
    pool.focus(value.id);
    finishAttach(attachment);
    await mounting;
    expect(attachment.resizes).toEqual([{ rows: 35, cols: 90 }]);
    expect(attachment.operations).toEqual(["resize", "focus", "listen"]);
    pool.dispose();
  });

  it("does not let a late attachment reclaim focus from the newly selected pane", async () => {
    const pending: Array<(attachment: FakeAttachment) => void> = [];
    const pool = new TerminalPool(() => new FakeSurface(),
      () => new Promise<FakeAttachment>((resolve) => { pending.push(resolve); }));
    pool.reconcile([session("first"), session("second")]);
    const firstMount = pool.mount("first", {} as HTMLElement);
    pool.focus("first");
    const secondMount = pool.mount("second", {} as HTMLElement);
    pool.focus("second");
    const first = new FakeAttachment(), second = new FakeAttachment();
    pending[1]!(second);
    await secondMount;
    pending[0]!(first);
    await firstMount;
    expect(first.focuses).toBe(0);
    expect(second.focuses).toBe(1);
    pool.dispose();
  });

  it("forgets pending focus when the pane unmounts before its attachment is ready", async () => {
    let finishAttach!: (attachment: FakeAttachment) => void;
    const attachment = new FakeAttachment();
    const pool = new TerminalPool(() => new FakeSurface(),
      () => new Promise<FakeAttachment>((resolve) => { finishAttach = resolve; }));
    pool.reconcile([session("closed-pane")]);
    const mounting = pool.mount("closed-pane", {} as HTMLElement);
    pool.focus("closed-pane");
    pool.unmount("closed-pane");
    finishAttach(attachment);
    await mounting;
    expect(attachment.focuses).toBe(0);
    await pool.mount("closed-pane", {} as HTMLElement);
    expect(attachment.focuses).toBe(0);
    pool.dispose();
  });

  it("keeps a covered native surface hidden across remount and global visibility changes", async () => {
    const surface = new FakeSurface(), attachment = new FakeAttachment();
    surface.focus = vi.fn();
    const pool = new TerminalPool(() => surface, async () => attachment);
    pool.reconcile([session("covered")]); await pool.mount("covered", {} as HTMLElement);
    pool.presentationPort.cover?.("covered", true);
    pool.setVisible(false); pool.setVisible(true);
    pool.unmount("covered"); await pool.mount("covered", {} as HTMLElement);
    pool.focus("covered");
    expect(surface.focus).not.toHaveBeenCalled();
    expect(surface.visibility.at(-1)).toBe(false);
    attachment.emit({ type: "frame", kind: KIND_OUTPUT, data: new TextEncoder().encode("still live").buffer });
    expect(surface.probeValue.text).toBe("still live");
    pool.presentationPort.cover?.("covered", false);
    pool.focus("covered");
    expect(surface.focus).toHaveBeenCalledTimes(1);
    expect(surface.visibility.at(-1)).toBe(true);
    expect(attachment.disposed).toBe(false);
    pool.dispose();
  });
  it("waits for native geometry before attaching when Session projections refresh during mount", async () => {
    let finishMount!: () => void;
    const attachment = new FakeAttachment();
    const attach = vi.fn(async () => attachment);
    const pool = new TerminalPool((_input, resize) => {
      const surface = new FakeSurface();
      surface.mount = () => new Promise<void>((resolve) => {
        finishMount = () => { resize(48, 160); resolve(); };
      });
      return surface;
    }, attach);
    const value = session("native-startup");
    pool.reconcile([value]);
    const mounting = pool.mount(value.id, {} as HTMLElement);

    pool.reconcile([{ ...value, name: "Updated Session" }]);
    pool.reconnectAttachments();
    await Promise.resolve();
    expect(attach).not.toHaveBeenCalled();

    await expect(pool.submitInput(value.id, "early input")).rejects.toThrow("target Session is still mounting");

    finishMount();
    await mounting;
    expect(attach).toHaveBeenCalledTimes(1);
    expect(attachment.resizes).toEqual([{ rows: 48, cols: 160 }]);
    expect(attachment.operations).toEqual(["resize", "listen"]);
    pool.dispose();
  });

  it("does not reconnect an unmounted surface until fresh mount geometry is ready", async () => {
    const attach = vi.fn(async () => new FakeAttachment());
    const pool = new TerminalPool(() => new FakeSurface(), attach);
    const value = session("unmounted-reconnect");
    pool.reconcile([value]);
    await pool.mount(value.id, {} as HTMLElement);
    expect(attach).toHaveBeenCalledTimes(1);

    pool.unmount(value.id);
    pool.reconnectAttachments();
    pool.reconcile([{ ...value }]);
    await Promise.resolve();
    expect(attach).toHaveBeenCalledTimes(1);

    await pool.mount(value.id, {} as HTMLElement);
    expect(attach).toHaveBeenCalledTimes(2);
    pool.dispose();
  });

  it("applies appearance changes to existing and newly created surfaces", async () => {
    const surfaces: FakeSurface[] = [];
    const pool = new TerminalPool(() => {
      const surface = new FakeSurface();
      surfaces.push(surface);
      return surface;
    }, async () => new FakeAttachment());
    pool.reconcile([session("one"), session("two")]);
    pool.setAppearanceTheme("light");

    await pool.mount("one", {} as HTMLElement);
    expect(surfaces[0]?.appearanceThemes).toEqual(["light"]);

    pool.setAppearanceTheme("dark");
    expect(surfaces[0]?.appearanceThemes).toEqual(["light", "dark"]);
    await pool.mount("two", {} as HTMLElement);
    expect(surfaces[1]?.appearanceThemes).toEqual(["dark"]);
  });

  it("discards a superseded attachment even when its promise resolves last", async () => {
    const pending: Array<{ attachment: FakeAttachment; resolve(value: FakeAttachment): void }> = [];
    const value = session("003e4567-e89b-12d3-a456-426614174000");
    const pool = new TerminalPool(
      () => new FakeSurface(),
      () => new Promise<FakeAttachment>((resolve) => {
        pending.push({ attachment: new FakeAttachment(), resolve });
      }),
    );
    pool.reconcile([value]);

    const firstMount = pool.mount(value.id, {} as HTMLElement);
    expect(pending).toHaveLength(1);
    pool.reconnectAttachments();
    expect(pending).toHaveLength(2);

    pending[1]!.resolve(pending[1]!.attachment);
    await new Promise((resolve) => setTimeout(resolve, 0));
    pending[0]!.resolve(pending[0]!.attachment);
    await firstMount;
    await pool.submitInput(value.id, "new attachment");

    expect(pending[0]!.attachment.disposed).toBe(true);
    expect(pending[0]!.attachment.inputs).toEqual([]);
    expect(pending[1]!.attachment.disposed).toBe(false);
    expect(pending[1]!.attachment.inputs).toEqual(["new attachment"]);
  });

  it("claims resize ownership on focus and publishes ownership changes", async () => {
    const attachment = new FakeAttachment();
    const value = session("013e4567-e89b-12d3-a456-426614174000");
    const pool = new TerminalPool(() => new FakeSurface(), async () => attachment);
    pool.reconcile([value]);
    await pool.mount(value.id, {} as HTMLElement);

    const revisions: number[] = [];
    const unsubscribe = pool.subscribeResizeOwnership(() => revisions.push(pool.resizeOwnershipRevision()));
    attachment.emit({ type: "resizeOwnership", active: false });
    expect(pool.resizeOwnership(value.id)).toBe(false);
    pool.focus(value.id);
    expect(attachment.focuses).toBe(1);
    attachment.emit({ type: "resizeOwnership", active: true });
    expect(pool.resizeOwnership(value.id)).toBe(true);
    expect(revisions).toEqual([1, 2]);
    unsubscribe();
  });

  const typingPool = (attachment: FakeAttachment) => {
    let type!: (data: string | Uint8Array) => void;
    const pool = new TerminalPool((onInput) => { type = onInput; return new FakeSurface(); }, async () => attachment);
    return { pool, type: (data: string | Uint8Array) => type(data) };
  };

  it("takes the size back from another client before delivering what the user types", async () => {
    const attachment = new FakeAttachment();
    const { pool, type } = typingPool(attachment);
    pool.reconcile([session("typed")]);
    await pool.mount("typed", {} as HTMLElement);
    const input = vi.spyOn(attachment, "input").mockImplementation(() => { attachment.operations.push("input"); return true; });
    type("a");
    expect(attachment.focuses).toBe(0);
    attachment.emit({ type: "resizeOwnership", active: false });
    attachment.operations = [];
    type(new TextEncoder().encode("b"));
    type("\x1b[200~pasted\x1b[201~");
    expect(attachment.operations).toEqual(["focus", "input", "focus", "input"]);
    attachment.emit({ type: "resizeOwnership", active: true });
    type("c");
    expect(attachment.focuses).toBe(2);
    expect(input).toHaveBeenCalledTimes(4);
    pool.dispose();
  });

  it("does not take the size for replies and reports the terminal sends by itself", async () => {
    const attachment = new FakeAttachment();
    const { pool, type } = typingPool(attachment);
    pool.reconcile([session("replies")]);
    await pool.mount("replies", {} as HTMLElement);
    attachment.emit({ type: "resizeOwnership", active: false });
    const replies = ["\x1b[12;1R", "\x1b[?62;22c", "\x1b]11;rgb:28/2c/34\x07", "\x1b[I", "\x1b[<35;4;5M"];
    for (const reply of replies) { type(reply); type(new TextEncoder().encode(reply)); }
    type("");
    expect(attachment.focuses).toBe(0);
    expect(attachment.inputs).toHaveLength(replies.length * 2 + 1);
    pool.dispose();
  });

  it("takes the size of every shown pane, the focused one last, when its window becomes active", async () => {
    const claims: string[] = [];
    const attachments = new Map<string, FakeAttachment>();
    const pool = new TerminalPool(() => new FakeSurface(), async (value) => {
      const attachment = new FakeAttachment();
      attachment.focus = () => { claims.push(value.id); };
      attachments.set(value.id, attachment);
      return attachment;
    });
    const ids = ["focused", "split", "owned", "hidden"];
    pool.reconcile(ids.map((id) => session(id)));
    for (const id of ids) await pool.mount(id, {} as HTMLElement);
    pool.focus("focused");
    pool.unmount("hidden");
    for (const id of ids) attachments.get(id)!.emit({ type: "resizeOwnership", active: id === "owned" });
    claims.length = 0;

    pool.setWindowActive(true);
    expect(claims).toEqual(["split", "focused"]);
    pool.setWindowActive(true);
    pool.setWindowActive(false);
    expect(claims).toEqual(["split", "focused"]);
    pool.dispose();
  });

  it("takes the size of a pane opened in the active window only", async () => {
    const active = new FakeAttachment(), background = new FakeAttachment();
    const pool = new TerminalPool(() => new FakeSurface(), async (value) => value.id === "active" ? active : background);
    pool.reconcile([session("background"), session("active")]);
    await pool.mount("background", {} as HTMLElement);
    pool.setWindowActive(true);
    await pool.mount("active", {} as HTMLElement);
    expect(background.focuses).toBe(0);
    expect(active.focuses).toBe(1);
    pool.dispose();
  });

  it("binds an image paste intent to the exact mounted Session", async () => {
    const value = agentSession("013e4567-e89b-42d3-a456-426614174001");
    const pasted: string[] = [];
    let triggerImagePaste!: () => void;
    const pool = new TerminalPool(
      (_onInput, _onResize, onImagePaste) => {
        triggerImagePaste = onImagePaste;
        return new FakeSurface();
      },
      async () => new FakeAttachment(),
      false,
      (sessionId) => pasted.push(sessionId),
    );
    pool.reconcile([value]);
    await pool.mount(value.id, {} as HTMLElement);

    triggerImagePaste();

    expect(pasted).toEqual([value.id]);
  });

  it("forwards a fit that occurs before the asynchronous attachment is ready", async () => {
    const attachment = new FakeAttachment();
    const value = session("023e4567-e89b-12d3-a456-426614174000");
    const pool = new TerminalPool(
      (_onInput, onResize) => new FakeSurface({ callback: onResize, rows: 61, cols: 154 }),
      async () => attachment,
    );
    pool.reconcile([value]);

    await pool.mount(value.id, {} as HTMLElement);

    expect(attachment.resizes).toEqual([{ rows: 61, cols: 154 }]);
    expect(attachment.operations.slice(0, 2)).toEqual(["resize", "listen"]);
  });

  it("waits for an asynchronous initial surface measurement before attaching", async () => {
    const attachment = new FakeAttachment();
    const value = session("023e4567-e89b-12d3-a456-426614174010");
    let finishMount!: () => void;
    let attachCalls = 0;
    const pool = new TerminalPool(
      (_onInput, onResize) => ({
        mount: () => new Promise<void>((resolve) => {
          finishMount = () => {
            onResize(47, 132);
            resolve();
          };
        }),
        unmount: () => {},
        write: (_data, callback) => callback(),
        writeln: () => {},
        focus: () => {},
        probe: () => undefined,
        dispose: () => {},
      }),
      async () => {
        attachCalls += 1;
        return attachment;
      },
    );
    pool.reconcile([value]);

    const mounted = pool.mount(value.id, {} as HTMLElement);
    await Promise.resolve();
    expect(attachCalls).toBe(0);

    finishMount();
    await mounted;

    expect(attachCalls).toBe(1);
    expect(attachment.resizes).toEqual([{ rows: 47, cols: 132 }]);
    expect(attachment.operations.slice(0, 2)).toEqual(["resize", "listen"]);
  });

  it("does not attach after an asynchronous mount was superseded", async () => {
    const value = session("023e4567-e89b-12d3-a456-426614174011");
    let finishMount!: () => void;
    let attachCalls = 0;
    const pool = new TerminalPool(
      () => ({
        mount: () => new Promise<void>((resolve) => { finishMount = resolve; }),
        unmount: () => {},
        write: (_data, callback) => callback(),
        writeln: () => {},
        focus: () => {},
        probe: () => undefined,
        dispose: () => {},
      }),
      async () => {
        attachCalls += 1;
        return new FakeAttachment();
      },
    );
    pool.reconcile([value]);

    const mounted = pool.mount(value.id, {} as HTMLElement);
    await Promise.resolve();
    pool.unmount(value.id);
    finishMount();
    await mounted;

    expect(attachCalls).toBe(0);
  });

  it("submits bounded programmatic input only to a mounted running Session", async () => {
    const attachment = new FakeAttachment();
    const value = session("023e4567-e89b-12d3-a456-426614174001");
    const pool = new TerminalPool(() => new FakeSurface(), async () => attachment);
    pool.reconcile([value]);

    await expect(pool.submitInput(value.id, "review")).rejects.toThrow("not mounted");
    await pool.mount(value.id, {} as HTMLElement);
    await pool.submitInput(value.id, "review");

    expect(attachment.inputs).toEqual(["review"]);
  });

  it("routes surface file drops by Session and pastes only into a mounted running Session", async () => {
    const pasted: string[] = [];
    const drops: Array<{ sessionId: string; paths: string[] }> = [];
    let dropFromSurface: ((paths: string[]) => void) | undefined;
    const value = session("023e4567-e89b-12d3-a456-426614174003");
    const pool = new TerminalPool(
      (_onInput, _onResize, _onImagePaste, onFileDrop) => {
        dropFromSurface = onFileDrop;
        const surface = new FakeSurface();
        return Object.assign(surface, { paste: (text: string) => { pasted.push(text); } });
      },
      async () => new FakeAttachment(),
      false,
      () => {},
      (sessionId, paths) => drops.push({ sessionId, paths }),
    );
    pool.reconcile([value]);

    await expect(pool.paste(value.id, "/a.png ")).rejects.toThrow("not ready for paste");
    await pool.mount(value.id, {} as HTMLElement);
    dropFromSurface?.(["/a.png"]);
    await pool.paste(value.id, "/a.png ");

    expect(drops).toEqual([{ sessionId: value.id, paths: ["/a.png"] }]);
    expect(pasted).toEqual(["/a.png "]);
    pool.reconcile([{ ...value, lifecycle_state: "exited" }]);
    await expect(pool.paste(value.id, "late")).rejects.toThrow();
    expect(pasted).toEqual(["/a.png "]);
  });

  it("sends no bytes after a runtime change or bounded input rejection", async () => {
    const firstAttachment = new FakeAttachment();
    const secondAttachment = new FakeAttachment();
    secondAttachment.acceptInput = false;
    const value = session("023e4567-e89b-12d3-a456-426614174002");
    let attachment = firstAttachment;
    const pool = new TerminalPool(() => new FakeSurface(), async () => attachment);
    pool.reconcile([value]);
    await pool.mount(value.id, {} as HTMLElement);

    pool.reconcile([{ ...value, runtime_epoch: 2 }]);
    await expect(pool.submitInput(value.id, "stale")).rejects.toThrow("not mounted");
    expect(firstAttachment.inputs).toEqual([]);

    attachment = secondAttachment;
    await pool.mount(value.id, {} as HTMLElement);
    await expect(pool.submitInput(value.id, "too much")).rejects.toThrow("queue rejected");
    expect(secondAttachment.inputs).toEqual([]);
  });

  it("reconciles incrementally and preserves a warm terminal across Project switches", async () => {
    const surfaces = new Map<string, FakeSurface>();
    const attachments = new Map<string, FakeAttachment>();
    let activeId = "";
    const pool = new TerminalPool(
      () => {
        const surface = new FakeSurface();
        surfaces.set(activeId, surface);
        return surface;
      },
      async (value) => {
        const attachment = new FakeAttachment();
        attachments.set(value.id, attachment);
        return attachment;
      },
    );
    const first = session("123e4567-e89b-12d3-a456-426614174000", "project-a");
    const second = session("223e4567-e89b-12d3-a456-426614174000", "project-b");
    pool.reconcile([first, second]);
    activeId = first.id;
    await pool.mount(first.id, {} as HTMLElement);
    const output = new TextEncoder().encode("one\ntwo\n");
    attachments.get(first.id)!.emit({ type: "frame", kind: KIND_OUTPUT, data: output.buffer });
    const before = pool.probe(first.id);
    pool.unmount(first.id);
    activeId = second.id;
    await pool.mount(second.id, {} as HTMLElement);
    pool.unmount(second.id);
    activeId = first.id;
    await pool.mount(first.id, {} as HTMLElement);

    expect(pool.probe(first.id)).toEqual(before);
    expect(pool.state(first.id)).toBe("live");
    expect(surfaces.size).toBe(2);
    expect(attachments.get(first.id)!.acknowledged).toBe(output.byteLength);
    expect(attachments.get(first.id)!.replayAcknowledged).toBe(0);

    attachments.get(first.id)!.emit({ type: "frame", kind: KIND_REPLAY_OUTPUT, data: output.buffer });
    await vi.waitFor(() => expect(attachments.get(first.id)!.replayAcknowledged).toBe(output.byteLength));
  });

  it("reconnects attachments only for the gateway source that changed", async () => {
    const attachments = new Map<string, FakeAttachment[]>();
    const pool = new TerminalPool(
      () => new FakeSurface(),
      async (value) => {
        const attachment = new FakeAttachment();
        attachments.set(value.id, [...attachments.get(value.id) ?? [], attachment]);
        return attachment;
      },
    );
    const local = { ...session("local-session"), connectionProfileId: "local" };
    const remoteProfileId = "123e4567-e89b-42d3-a456-426614174000";
    const remote = { ...session("remote-session"), connectionProfileId: remoteProfileId };
    pool.reconcile([local, remote]);
    await Promise.all([
      pool.mount(local.id, {} as HTMLElement),
      pool.mount(remote.id, {} as HTMLElement),
    ]);

    pool.reconnectAttachments(remoteProfileId);
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(attachments.get(local.id)).toHaveLength(1);
    expect(attachments.get(local.id)?.[0]?.disposed).toBe(false);
    expect(attachments.get(remote.id)).toHaveLength(2);
    expect(attachments.get(remote.id)?.[0]?.disposed).toBe(true);
    expect(attachments.get(remote.id)?.[1]?.disposed).toBe(false);
  });

  it("keeps transport reconnect attempts out of terminal scrollback", async () => {
    const surface = new FakeSurface();
    const attachment = new FakeAttachment();
    const value = session("223e4567-e89b-12d3-a456-426614174099");
    const pool = new TerminalPool(() => surface, async () => attachment);
    pool.reconcile([value]);
    await pool.mount(value.id, {} as HTMLElement);

    attachment.emit({ type: "state", state: "connected" });
    for (let attempt = 0; attempt < 5; attempt += 1) {
      attachment.emit({ type: "state", state: "connecting" });
      attachment.emit({ type: "state", state: "connectionLost" });
    }
    attachment.emit({ type: "state", state: "gatewayProcessLost" });

    expect(surface.markers).toEqual([]);
    expect(surface.probeValue.text).toBe("");
  });

  it("keeps an opened Agent surface visible across resume failure without attaching a missing runtime", async () => {
    const surfaces: FakeSurface[] = [];
    const attachments: FakeAttachment[] = [];
    const pool = new TerminalPool(
      () => {
        const surface = new FakeSurface();
        surfaces.push(surface);
        return surface;
      },
      async () => {
        const attachment = new FakeAttachment();
        attachments.push(attachment);
        return attachment;
      },
    );
    const running = agentSession("323e4567-e89b-12d3-a456-426614174099");
    pool.reconcile([running]);
    await pool.mount(running.id, {} as HTMLElement);
    const output = new TextEncoder().encode("last visible agent output\n");
    attachments[0]!.emit({ type: "frame", kind: KIND_OUTPUT, data: output.buffer });

    pool.reconcile([{
      ...running,
      lifecycle_state: "resumeFailed",
      resume_failure_reason: "startupTimedOut",
      retryable: true,
      closable: true,
    }]);

    expect(pool.state(running.id)).toBe("live");
    expect(pool.probe(running.id)?.text).toContain("last visible agent output");
    expect(surfaces).toHaveLength(1);
    expect(surfaces[0]!.disposed).toBe(false);
    expect(surfaces[0]!.visibility.at(-1)).toBe(true);
    expect(attachments[0]!.disposed).toBe(true);
    expect(attachments).toHaveLength(1);

    pool.reconcile([{ ...running, runtime_epoch: 2 }]);
    await pool.mount(running.id, {} as HTMLElement);

    expect(surfaces).toHaveLength(1);
    expect(pool.probe(running.id)?.text).toContain("last visible agent output");
    expect(attachments).toHaveLength(2);
    expect(surfaces[0]!.visibility.at(-1)).toBe(true);
  });

  it("attaches the provisional Agent runtime so a resume startup prompt stays visible and interactive", async () => {
    const attachments: FakeAttachment[] = [];
    let sendInput: ((data: string | Uint8Array) => void) | undefined;
    const pool = new TerminalPool(
      (onInput) => {
        sendInput = onInput;
        return new FakeSurface();
      },
      async () => {
        const attachment = new FakeAttachment();
        attachments.push(attachment);
        return attachment;
      },
    );
    const failed = {
      ...agentSession("383e4567-e89b-12d3-a456-426614174099"),
      lifecycle_state: "resumeFailed" as const,
      resume_failure_reason: "startupTimedOut" as const,
      retryable: true,
      closable: true,
    };
    pool.reconcile([failed]);
    await pool.mount(failed.id, {} as HTMLElement);
    expect(attachments).toHaveLength(0);

    const resuming = {
      ...failed,
      lifecycle_state: "resuming" as const,
      runtime_epoch: 2,
      resume_failure_reason: null,
      retryable: false,
      closable: false,
    };
    pool.reconcile([resuming]);
    await pool.mount(resuming.id, {} as HTMLElement);

    const prompt = new TextEncoder().encode("Trust this worktree? [y/N]");
    attachments[0]!.emit({ type: "frame", kind: KIND_OUTPUT, data: prompt.buffer });
    sendInput?.("y\r");

    expect(pool.probe(resuming.id)?.text).toContain("Trust this worktree?");
    expect(attachments).toHaveLength(1);
    expect(attachments[0]!.inputs).toEqual(["y\r"]);
  });

  it("keeps a newly mounted stopped Agent attached as a real terminal", async () => {
    const surface = new FakeSurface();
    const attachment = new FakeAttachment();
    let sendInput: ((data: string | Uint8Array) => void) | undefined;
    const pool = new TerminalPool((onInput) => {
      sendInput = onInput;
      return surface;
    }, async () => attachment);
    const stopped = {
      ...agentSession("423e4567-e89b-12d3-a456-426614174099"),
      lifecycle_state: "exited" as const,
      retryable: true,
      closable: true,
    };
    pool.reconcile([stopped]);

    await pool.mount(stopped.id, {} as HTMLElement);

    expect(pool.state(stopped.id)).toBe("live");
    expect(surface.mounted).toBe(true);
    expect(surface.visibility).toEqual([true]);
    expect(attachment.disposed).toBe(false);
    sendInput?.("echo still-interactive\n");
    expect(attachment.inputs).toEqual(["echo still-interactive\n"]);
  });

  it("keeps every opened terminal warm until its descriptor is explicitly removed", async () => {
    const surfaces: FakeSurface[] = [];
    const pool = new TerminalPool(
      () => {
        const surface = new FakeSurface();
        surfaces.push(surface);
        return surface;
      },
      async () => new FakeAttachment(),
    );
    const sessions = Array.from({ length: 6 }, (_, index) =>
      session(`${String(index + 1).padStart(8, "0")}-e89b-12d3-a456-426614174000`),
    );
    pool.reconcile(sessions);
    for (const value of sessions) {
      await pool.mount(value.id, {} as HTMLElement);
      pool.unmount(value.id);
    }
    expect(pool.state(sessions[0]!.id)).toBe("warm");
    await pool.mount(sessions[0]!.id, {} as HTMLElement);
    expect(surfaces).toHaveLength(sessions.length);
    expect(surfaces[0]!.disposed).toBe(false);
  });

  it("preserves an ordinary terminal and its scrollback when the process exits", async () => {
    const surface = new FakeSurface();
    const attachment = new FakeAttachment();
    const pool = new TerminalPool(() => surface, async () => attachment);
    const running = session("523e4567-e89b-12d3-a456-426614174099");
    pool.reconcile([running]);
    await pool.mount(running.id, {} as HTMLElement);
    const output = new TextEncoder().encode("dev server ready\n");
    attachment.emit({ type: "frame", kind: KIND_OUTPUT, data: output.buffer });

    pool.reconcile([{
      ...running,
      lifecycle_state: "exited",
      closable: true,
    }]);

    expect(pool.state(running.id)).toBe("live");
    expect(pool.probe(running.id)?.text).toContain("dev server ready");
    expect(surface.disposed).toBe(false);
    expect(attachment.disposed).toBe(true);

    pool.reconcile([]);
    expect(pool.state(running.id)).toBeUndefined();
    expect(surface.disposed).toBe(true);
  });

  /// A run whose command fails exits within milliseconds of launching, so the
  /// attach it triggered is validated after the process is already gone. That
  /// is the run reporting its own outcome — its Session row states the exit —
  /// and painting a red transport error over it hides what actually happened.
  it("stays quiet when the process exits before its attach is validated", async () => {
    const surface = new FakeSurface();
    const value = session("023e4567-e89b-12d3-a456-42661417400a");
    const pool = new TerminalPool(
      () => surface,
      async () => { throw new Error("Error invoking remote method 'termloop:terminal-attach': Error: sessionNotRunning"); },
    );
    pool.reconcile([value]);
    await pool.mount(value.id, {} as HTMLElement);
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(surface.probeValue.text).not.toContain("terminal connection failed");
    expect(pool.presentationPort.snapshot(value.id)?.phase).toBe("exited");
  });

  it("still reports a genuine transport failure", async () => {
    const surface = new FakeSurface();
    const value = session("023e4567-e89b-12d3-a456-42661417400b");
    const pool = new TerminalPool(
      () => surface,
      async () => { throw new Error("socket closed"); },
    );
    pool.reconcile([value]);
    await pool.mount(value.id, {} as HTMLElement);
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(surface.probeValue.text).toBe("");
    expect(pool.presentationPort.snapshot(value.id)?.phase).toBe("failed");
    expect(pool.presentationPort.snapshot(value.id)?.notice).toContain("socket closed");
  });

  it("hides mounted native-capable surfaces while chrome overlays are open", async () => {
    const surfaces: FakeSurface[] = [];
    const pool = new TerminalPool(() => {
      const surface = new FakeSurface();
      surfaces.push(surface);
      return surface;
    }, async () => new FakeAttachment());
    const value = session("323e4567-e89b-12d3-a456-426614174000");
    pool.reconcile([value]);
    await pool.mount(value.id, {} as HTMLElement);
    pool.setVisible(false);
    pool.setVisible(true);
    expect(surfaces[0]!.visibility).toEqual([true, false, true]);
  });
});

describe("TerminalPool stream presentation", () => {
  const ack = (frames: number, bytes: number, mouseModes?: number) => {
    const data = new Uint8Array(mouseModes === undefined ? 12 : 16); data.set(new TextEncoder().encode("TLRA"));
    const view = new DataView(data.buffer); view.setUint32(4, frames); view.setUint32(8, bytes);
    if (mouseModes !== undefined) view.setUint32(12, mouseModes);
    return { type: "frame" as const, kind: 11, data: data.buffer };
  };
  it("restores late-attach wheel tracking without duplicating output on the next reconnect", async () => {
    vi.useFakeTimers();
    const surface = new FakeSurface(), attachment = new FakeAttachment();
    const pool = new TerminalPool(() => surface, async () => attachment);
    try {
      pool.reconcile([session("mouse")]); await pool.mount("mouse", {} as HTMLElement);
      const bytes = new TextEncoder().encode("\x1b[1;1HOnly the latest frame remains");
      attachment.emit(ack(1, bytes.length, 0x104));
      attachment.emit({ type: "frame", kind: KIND_REPLAY_OUTPUT, data: bytes.buffer });
      await vi.advanceTimersByTimeAsync(10);
      const restored = "\x1b[?9;1000;1002;1003;1006l\x1b[?1003h\x1b[?1006h";
      expect(surface.probeValue.text).toBe(new TextDecoder().decode(bytes) + restored);
      attachment.emit({ type: "state", state: "connectionLost" });
      attachment.emit(ack(1, bytes.length, 0));
      attachment.emit({ type: "frame", kind: KIND_REPLAY_OUTPUT, data: bytes.buffer });
      await vi.advanceTimersByTimeAsync(10);
      expect(surface.probeValue.text).toBe(new TextDecoder().decode(bytes) + restored + "\x1b[?9;1000;1002;1003;1006l");
      expect(surface.probeValue.text).not.toContain("\x1bc");
      expect(pool.presentationPort.snapshot("mouse")?.phase).toBe("live");
    } finally { pool.dispose(); vi.useRealTimers(); }
  });
  const grid = (rows: number, cols: number) => {
    const data = new Uint8Array(4); const view = new DataView(data.buffer);
    view.setUint16(0, rows); view.setUint16(2, cols);
    return { type: "frame" as const, kind: KIND_RESIZE, data: data.buffer };
  };
  const output = (text: string) => ({ type: "frame" as const, kind: KIND_OUTPUT, data: new TextEncoder().encode(text).buffer });
  const pinnable = () => {
    const log: string[] = [];
    const surface = Object.assign(new FakeSurface(), {
      pinGrid(value: { rows: number; cols: number } | undefined) { log.push(value ? `pin ${value.rows}x${value.cols}` : "fit"); },
    });
    const write = surface.write.bind(surface);
    surface.write = (data, done) => { if (data.length) log.push(new TextDecoder().decode(data)); write(data, done); };
    return { surface, log };
  };
  it("renders at the daemon's grid, in order with output, only while another client sizes the PTY", async () => {
    vi.useFakeTimers();
    const { surface, log } = pinnable(), attachment = new FakeAttachment();
    const pool = new TerminalPool(() => surface, async () => attachment);
    try {
      pool.reconcile([session("viewer")]); await pool.mount("viewer", {} as HTMLElement);
      attachment.emit(grid(30, 100));
      attachment.emit({ type: "resizeOwnership", active: false });
      attachment.emit(output("before"));
      attachment.emit(grid(40, 120));
      attachment.emit(output("after"));
      attachment.emit({ type: "resizeOwnership", active: true });
      attachment.emit(grid(50, 90));
      await vi.advanceTimersByTimeAsync(10);
      expect(log).toEqual(["pin 30x100", "before", "pin 40x120", "after", "fit"]);
      expect(attachment.acknowledged).toBe(4 * 3 + "beforeafter".length);
      expect(attachment.replayAcknowledged).toBe(0);
    } finally { pool.dispose(); vi.useRealTimers(); }
  });
  it("places replayed grid changes between the replay bytes laid out around them", async () => {
    vi.useFakeTimers();
    const { surface, log } = pinnable(), attachment = new FakeAttachment();
    const pool = new TerminalPool(() => surface, async () => attachment);
    try {
      pool.reconcile([session("replayed-grid")]); await pool.mount("replayed-grid", {} as HTMLElement);
      attachment.emit({ type: "resizeOwnership", active: false });
      attachment.emit(ack(4, 6));
      attachment.emit(grid(24, 80));
      attachment.emit({ type: "frame", kind: KIND_REPLAY_OUTPUT, data: new TextEncoder().encode("old").buffer });
      attachment.emit(grid(40, 120));
      attachment.emit({ type: "frame", kind: KIND_REPLAY_OUTPUT, data: new TextEncoder().encode("new").buffer });
      await vi.advanceTimersByTimeAsync(10);
      expect(log).toEqual(["pin 24x80", "old", "pin 40x120", "new"]);
      expect(pool.presentationPort.snapshot("replayed-grid")?.phase).toBe("live");
    } finally { pool.dispose(); vi.useRealTimers(); }
  });
  it("does not revive an exited terminal when a replay write completes later", async () => {
    const surface = new FakeSurface(), attachment = new FakeAttachment();
    const consumed: (() => void)[] = [];
    surface.write = (_bytes, done) => { consumed.push(done); };
    const pool = new TerminalPool(() => surface, async () => attachment);
    pool.reconcile([session("exiting")]); await pool.mount("exiting", {} as HTMLElement);
    attachment.emit(ack(1, 1));
    attachment.emit({ type: "frame", kind: KIND_REPLAY_OUTPUT, data: new Uint8Array([65]).buffer });
    attachment.emit({ type: "frame", kind: KIND_EOF, data: new ArrayBuffer(0) });
    consumed.forEach((done) => done());
    expect(pool.presentationPort.snapshot("exiting")?.phase).toBe("exited");
    pool.dispose();
  });
  it("keeps renderer failure visible while transport events continue", async () => {
    let fail: (() => void) | undefined;
    const surface = Object.assign(new FakeSurface(), {
      onError(listener: () => void) { fail = listener; return () => { fail = undefined; }; },
    });
    const attachment = new FakeAttachment();
    const pool = new TerminalPool(() => surface, async () => attachment);
    pool.reconcile([session("failed")]); await pool.mount("failed", {} as HTMLElement);
    fail?.();
    attachment.emit({ type: "state", state: "connected" });
    attachment.emit({ type: "frame", kind: KIND_OUTPUT, data: new Uint8Array([65]).buffer });
    expect(pool.presentationPort.snapshot("failed")?.phase).toBe("failed");
    expect(pool.presentationPort.snapshot("failed")?.notice).toContain("Reopen");
    pool.dispose();
  });
  it("preserves the screen across reconnect and does not append the same replay twice", async () => {
    const surface = new FakeSurface(), attachment = new FakeAttachment();
    const value = session("stream");
    const pool = new TerminalPool(() => surface, async () => attachment);
    pool.reconcile([value]); await pool.mount(value.id, {} as HTMLElement);
    const bytes = new TextEncoder().encode("a complete retained output boundary\n");
    attachment.emit({ type: "frame", kind: KIND_OUTPUT, data: bytes.buffer });
    attachment.emit({ type: "state", state: "connectionLost" });
    expect(pool.presentationPort.snapshot(value.id)?.phase).toBe("reconnecting");
    expect(surface.probeValue.text).toBe(new TextDecoder().decode(bytes));
    attachment.emit(ack(1, bytes.length));
    attachment.emit({ type: "frame", kind: KIND_REPLAY_OUTPUT, data: bytes.buffer });
    expect(surface.probeValue.text).toBe(new TextDecoder().decode(bytes));
    expect(pool.presentationPort.snapshot(value.id)?.phase).toBe("live");
    pool.dispose();
  });
  it("stages a replay larger than output credit without waiting for the entire screen to render", async () => {
    const surface = new FakeSurface(), attachment = new FakeAttachment();
    const pool = new TerminalPool(() => surface, async () => attachment);
    pool.reconcile([session("large")]); await pool.mount("large", {} as HTMLElement);
    attachment.emit(ack(16, 1024 * 1024));
    for (let index = 0; index < 16; index++) {
      attachment.emit({ type: "frame", kind: KIND_REPLAY_OUTPUT, data: new Uint8Array(64 * 1024).fill(120).buffer });
      expect(attachment.replayAcknowledged).toBe((index + 1) * 64 * 1024);
    }
    expect(surface.probeValue.text.length).toBe(1024 * 1024);
    expect(pool.presentationPort.snapshot("large")?.phase).toBe("live");
    pool.dispose();
  });
  it("keeps a reading snapshot stable while live output continues and reports gaps outside the PTY", async () => {
    const surface = new FakeSurface(), attachment = new FakeAttachment();
    const pool = new TerminalPool(() => surface, async () => attachment);
    pool.reconcile([session("read")]); await pool.mount("read", {} as HTMLElement);
    attachment.emit({ type: "frame", kind: KIND_OUTPUT, data: new TextEncoder().encode("first").buffer });
    pool.presentationPort.read("read", true);
    await vi.waitFor(() => expect(pool.presentationPort.snapshot("read")?.reading).toBe("first"));
    attachment.emit({ type: "frame", kind: KIND_OUTPUT, data: new TextEncoder().encode("second").buffer });
    attachment.emit({ type: "gap" });
    expect(pool.presentationPort.snapshot("read")).toMatchObject({ reading: "first", unread: true });
    expect(surface.markers).toEqual([]);
    expect(pool.presentationPort.snapshot("read")?.notice).toContain("skipped");
    pool.presentationPort.read("read", false);
    expect(pool.presentationPort.snapshot("read")?.reading).toBeUndefined();
    expect(surface.visibility.at(-1)).toBe(true);
    pool.dispose();
  });
  it("retires a notice once input is confirmed and leaves none after a runtime change", async () => {
    const attachment = new FakeAttachment();
    const pool = new TerminalPool(() => new FakeSurface(), async () => attachment);
    const value = session("notice");
    pool.reconcile([value]); await pool.mount("notice", {} as HTMLElement);
    attachment.emit({ type: "gap" });
    expect(pool.presentationPort.snapshot("notice")?.notice).toContain("skipped");
    attachment.emit({ type: "inputDelivery", state: "confirmed" });
    expect(pool.presentationPort.snapshot("notice")).toMatchObject({ input: "confirmed", notice: undefined });
    pool.reconcile([{ ...value, runtime_epoch: 2 }]);
    expect(pool.presentationPort.snapshot("notice")).toMatchObject({ phase: "connecting", input: undefined, notice: undefined });
    pool.dispose();
  });
  it("reports a blank terminal until the program prints something visible, and again after a restart", async () => {
    const attachment = new FakeAttachment();
    const pool = new TerminalPool(() => new FakeSurface(), async () => attachment);
    const value = agentSession("blank");
    const output = (text: string) => attachment.emit({ type: "frame", kind: KIND_OUTPUT, data: new TextEncoder().encode(text).buffer });
    pool.reconcile([value]); await pool.mount("blank", {} as HTMLElement);
    output("\x1b[?2004h\x1b[");
    expect(pool.presentationPort.snapshot("blank")).toMatchObject({ phase: "live", blank: true });
    output("?25lWelcome");
    expect(pool.presentationPort.snapshot("blank")?.blank).toBeUndefined();
    pool.reconcile([{ ...value, runtime_epoch: 2 }]);
    expect(pool.presentationPort.snapshot("blank")?.blank).toBe(true);
    pool.dispose();
  });
});
