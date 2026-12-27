const decoder = new TextDecoder();
// Startup probes are far shorter; anything longer counts as output.
const PROBE_LIMIT = 4096;
const CONTROL = new RegExp([
  "\\x1b[\\]PX^_][\\s\\S]*?(?:\\x07|\\x1b\\\\)", // OSC, DCS, SOS, PM and APC strings
  "\\x1b\\[[0-?]*[ -/]*[@-~]", // CSI
  "\\x1b(?![PX^_])[ -/]*[0-Z\\\\^-~]", // other escapes
  "\\x1b[\\s\\S]*$", // a sequence still arriving
  "[\\x00-\\x20\\x7f]",
].join("|"), "g");

/// TUIs query the terminal before their first frame, so bytes alone do not
/// mean the user can see anything.
export function hasVisibleOutput(bytes: Uint8Array): boolean {
  return bytes.length > PROBE_LIMIT || decoder.decode(bytes).replace(CONTROL, "") !== "";
}
