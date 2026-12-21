import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { findChange } from "../src/renderer/model/board-model.js";
import type { TeamsSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { BrowserProblemScreen, FingerprintChangedScreen, PairingScreen, shortFingerprint } from "../src/renderer/ui/AccessScreens.js";
import type { IdentityState } from "../src/renderer/state/decision.js";
import { AccountPanel, accountDisplay, UnavailableNotice } from "../src/renderer/ui/AccountPanel.js";
import { ChangeDetailView } from "../src/renderer/ui/ChangeDetail.js";

const NOW = Date.UTC(2026, 11, 21, 12, 0);

describe("the pairing screen", () => {
  const markup = renderToStaticMarkup(createElement(PairingScreen, { notice: "This browser was signed out.", onPair: async () => null }));

  it("asks only for the one-time code, with a labelled field", () => {
    expect(markup).toContain("Pair this browser");
    // The name comes from the server (the one its owner gave the code).
    expect(markup).not.toContain("Your name");
    expect(markup).not.toContain('autoComplete="name"');
    expect(markup).toContain("the name the server&#x27;s owner gave this code");
    expect(markup).toMatch(/<label for="([^"]+)">Pairing code<\/label><input id="\1"[^>]*autoComplete="one-time-code"/);
    expect(markup).toContain('type="submit"');
    expect(markup).toContain('role="status"');
  });

  it("renders a notice as text", () => {
    const hostile = renderToStaticMarkup(createElement(PairingScreen, { notice: "<img src=x onerror=alert(1)>", onPair: async () => null }));
    expect(hostile).not.toMatch(/<img/);
    expect(hostile).toContain("&lt;img");
  });
});

describe("the browser and server problem screens", () => {
  it("explains an insecure context and a missing Ed25519", () => {
    expect(renderToStaticMarkup(createElement(BrowserProblemScreen, { problem: "insecureContext" }))).toContain("https://");
    expect(renderToStaticMarkup(createElement(BrowserProblemScreen, { problem: "noEd25519" }))).toContain("Ed25519");
  });

  it("refuses a changed server and offers only an explicit way out", () => {
    const fingerprint = `sha256:${"12345678".repeat(8)}`;
    const markup = renderToStaticMarkup(createElement(FingerprintChangedScreen, { pairedFingerprint: fingerprint, onForget: () => undefined }));
    expect(markup).toContain("identity changed");
    expect(markup).toContain(shortFingerprint(fingerprint));
    expect(markup).toContain("did not sign in");
    // The destructive choice is behind a confirm step.
    expect(markup).not.toContain("Forget the old server");
  });
});

const reported = (deviceName: string, scope: "full" | "readOnly"): IdentityState => ({
  kind: "reported",
  identity: { origin: "device", scope, device: { deviceId: "d".repeat(32), deviceName } },
});

describe("the account panel", () => {
  it("shows the name and role the server reported, and a local-only sign-out", () => {
    const markup = renderToStaticMarkup(createElement(AccountPanel, { account: { role: "viewer", onSignOut: () => undefined }, identity: reported("Ada\u202E Lovelace", "readOnly") }));
    expect(markup).toContain("Signed in as");
    expect(markup).toContain("Ada Lovelace");
    expect(markup).toContain("Viewer");
    expect(markup).not.toContain("\u202E");
    expect(markup).toContain("Sign out on this browser");
    expect(markup).toContain("does not revoke the device on the server");
    expect(markup).toMatch(/<button type="button"/);
  });

  it("names a full-scope device an admin and escapes a hostile name", () => {
    const markup = renderToStaticMarkup(createElement(AccountPanel, { account: { role: "admin", onSignOut: () => undefined }, identity: reported("<b>x</b>", "full") }));
    expect(markup).toContain("Admin");
    expect(markup).not.toContain("<b>");
    expect(markup).toContain("&lt;b&gt;x&lt;/b&gt;");
  });

  it("takes the role from the server's identity over the sign-in scope", () => {
    // The identity is the later, per-connection report.
    expect(accountDisplay(reported("Ada", "readOnly"), "admin")).toEqual({ name: "Ada", role: "viewer", note: null });
  });

  it("never shows a locally kept name, and says when the server reports none", () => {
    expect(accountDisplay({ kind: "pending" }, "viewer")).toEqual({ name: "Signing in…", role: "viewer", note: null });
    const unreported = accountDisplay({ kind: "unreported" }, "admin");
    expect(unreported.name).toBe("This browser");
    expect(unreported.note).toMatch(/does not report the name/);
    expect(accountDisplay({ kind: "reported", identity: { origin: "local", scope: "full" } }, null)).toEqual({ name: "This server's own connection", role: "admin", note: null });
  });
});

describe("partial access", () => {
  it("names the parts the server refused", () => {
    const markup = renderToStaticMarkup(createElement(UnavailableNotice, { parts: [{ method: "playbook.runtime", projectIds: ["p"] }] }));
    expect(markup).toContain("Playbook progress");
    expect(markup).toContain('role="status"');
    expect(renderToStaticMarkup(createElement(UnavailableNotice, { parts: undefined }))).toBe("");
  });
});

describe("a change without a reported head commit", () => {
  it("labels the reviewed commit as such instead of calling it the head", () => {
    const snapshot = demoSnapshot(NOW);
    const withoutFacts: TeamsSnapshot = { ...snapshot, projects: snapshot.projects.map(({ changeFacts: _facts, ...project }) => project) };
    const change = findChange(withoutFacts, "proj-payments", "task-refunds")!;
    expect(change.headCommitReported).toBe(false);
    const markup = renderToStaticMarkup(createElement(ChangeDetailView, { change, now: NOW }));
    if (change.headCommit) expect(markup).toContain("Last reviewed commit");
    else expect(markup).toContain("not reported");
    expect(markup).not.toContain("<dt>Head commit</dt><dd class=\"mono\"");
  });

  it("calls it the head commit when the daemon reports one", () => {
    const snapshot = demoSnapshot(NOW);
    const change = findChange(snapshot, "proj-payments", "task-refunds")!;
    expect(change.headCommitReported).toBe(true);
    expect(renderToStaticMarkup(createElement(ChangeDetailView, { change, now: NOW }))).toContain("<dt>Head commit</dt>");
  });
});
