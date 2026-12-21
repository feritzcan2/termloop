/** The terminal data plane (`/terminal`) as a watch-only dashboard speaks it.

    The layout is the daemon's (`modules/terminal-wire`): a 41-byte header,
    then the payload.

      0..4   magic "TL01"
      4..20  Session id (16 UUID bytes)
      20..28 runtime epoch (u64, big endian)
      28..36 sequence (u64, big endian)
      36     kind (u8)
      37..41 payload length (u32, big endian)

    Watch-only is structural here: this module can encode exactly two frame
    kinds, Attach and Detach, and nothing else. There is no encoder for Input,
    Resize, Focus, EnableInputAck or any other kind the server would act on,
    and `encodeWatchFrame` refuses every kind outside `WATCH_CLIENT_KINDS`. */

export const FRAME_MAGIC = "TL01";
export const HEADER_BYTES = 41;

/** Kinds the server sends. */
export const KIND_OUTPUT = 2;
export const KIND_RESIZE = 3;
export const KIND_GAP = 4;
export const KIND_EOF = 5;
export const KIND_REPLAY_OUTPUT = 6;
export const KIND_ACK = 11;
export const KIND_ERROR = 12;
export const KIND_RESIZE_OWNERSHIP = 14;

/** The only kinds this dashboard ever sends. */
export const KIND_ATTACH = 10;
export const KIND_DETACH = 15;
export const WATCH_CLIENT_KINDS: readonly number[] = Object.freeze([KIND_ATTACH, KIND_DETACH]);

/** The daemon answers the post-handshake token frame with one of these. */
export const TERMINAL_AUTH_OK = "TLOK";
export const TERMINAL_AUTH_REFUSED = "TLAUTH";

/** Replay chunks can be larger than a live chunk (the daemon caps a replay
    chunk at 256 KiB); anything past this is refused as malformed. */
export const MAX_SERVER_PAYLOAD = 1024 * 1024;

const REPLAY_MAX_BYTES = 1024 * 1024;
const REPLAY_CHUNK_BYTES = 64 * 1024;
/** Asks the daemon to report the PTY grid as Resize frames: once ahead of
    the replay, then every change in order with the output. A client that
    renders without resizing the PTY needs exactly this. */
const REPLAY_GRID_EVENTS_FLAG = 0x40000000;

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const CONNECTION_TOKEN = /^[0-9a-f]{64}$/;

export function isSessionId(value: string): boolean {
  return UUID.test(value);
}

function uuidBytes(id: string): Uint8Array {
  if (!isSessionId(id)) throw new Error("not a Session id");
  const hex = id.replaceAll("-", "");
  const bytes = new Uint8Array(16);
  for (let index = 0; index < 16; index += 1) bytes[index] = Number.parseInt(hex.slice(index * 2, index * 2 + 2), 16);
  return bytes;
}

function uuidString(bytes: Uint8Array): string {
  const hex = Array.from(bytes, (value) => value.toString(16).padStart(2, "0")).join("");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

/** The payload of an Attach: replay up to 1 MiB in 64 KiB chunks, with grid
    events. Mouse-mode replay is not requested: nothing here forwards mouse. */
export function watchReplayRequest(): Uint8Array<ArrayBuffer> {
  const payload = new Uint8Array(12);
  payload.set(new TextEncoder().encode("TLRQ"));
  const view = new DataView(payload.buffer);
  view.setUint32(4, REPLAY_MAX_BYTES);
  view.setUint32(8, REPLAY_CHUNK_BYTES | REPLAY_GRID_EVENTS_FLAG);
  return payload;
}

/** Encodes one client frame. Only Attach (with the watch replay request)
    and Detach (empty) exist; any other kind throws. */
export function encodeWatchFrame(kind: number, sessionId: string, epoch: number, sequence: number): Uint8Array<ArrayBuffer> {
  if (!WATCH_CLIENT_KINDS.includes(kind)) throw new Error("the dashboard only sends Attach and Detach");
  if (!Number.isSafeInteger(epoch) || epoch < 0 || !Number.isSafeInteger(sequence) || sequence < 0) throw new Error("invalid frame header");
  const payload = kind === KIND_ATTACH ? watchReplayRequest() : new Uint8Array(0);
  const bytes = new Uint8Array(HEADER_BYTES + payload.byteLength);
  const view = new DataView(bytes.buffer);
  bytes.set(new TextEncoder().encode(FRAME_MAGIC));
  bytes.set(uuidBytes(sessionId), 4);
  view.setBigUint64(20, BigInt(epoch));
  view.setBigUint64(28, BigInt(sequence));
  bytes[36] = kind;
  view.setUint32(37, payload.byteLength);
  bytes.set(payload, HEADER_BYTES);
  return bytes;
}

/** The first binary message after the access handshake: the magic followed
    by the per-connection token the server just issued. It is not a frame and
    changes nothing; it binds this socket to the authenticated device. */
export function encodeTerminalToken(connectionToken: string): Uint8Array<ArrayBuffer> {
  if (!CONNECTION_TOKEN.test(connectionToken)) throw new Error("invalid connection token");
  return new TextEncoder().encode(`${FRAME_MAGIC}${connectionToken}`) as Uint8Array<ArrayBuffer>;
}

export type ServerFrame = Readonly<{
  sessionId: string;
  epoch: number;
  sequence: bigint;
  kind: number;
  payload: Uint8Array;
}>;

/** Decodes one server frame, or returns null for anything malformed. */
export function decodeServerFrame(bytes: Uint8Array): ServerFrame | null {
  if (bytes.byteLength < HEADER_BYTES) return null;
  if (bytes[0] !== 0x54 || bytes[1] !== 0x4c || bytes[2] !== 0x30 || bytes[3] !== 0x31) return null;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const length = view.getUint32(37);
  if (length > MAX_SERVER_PAYLOAD || bytes.byteLength !== HEADER_BYTES + length) return null;
  const epoch = view.getBigUint64(20);
  if (epoch > BigInt(Number.MAX_SAFE_INTEGER)) return null;
  return {
    sessionId: uuidString(bytes.subarray(4, 20)),
    epoch: Number(epoch),
    sequence: view.getBigUint64(28),
    kind: bytes[36]!,
    payload: bytes.subarray(HEADER_BYTES),
  };
}

/** The PTY grid a Resize frame from the server reports, or null. */
export function decodeGrid(payload: Uint8Array): Readonly<{ rows: number; cols: number }> | null {
  if (payload.byteLength !== 4) return null;
  const view = new DataView(payload.buffer, payload.byteOffset, 4);
  const rows = view.getUint16(0);
  const cols = view.getUint16(2);
  return rows > 0 && cols > 0 ? { rows, cols } : null;
}

/** Whether a binary message equals an ASCII marker (`TLOK`, `TLAUTH`). */
export function isMarker(bytes: Uint8Array, marker: string): boolean {
  if (bytes.byteLength !== marker.length) return false;
  for (let index = 0; index < marker.length; index += 1) if (bytes[index] !== marker.charCodeAt(index)) return false;
  return true;
}
