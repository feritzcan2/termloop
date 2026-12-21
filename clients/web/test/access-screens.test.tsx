import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { findChange } from "../src/renderer/model/board-model.js";
import type { TeamsSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { BrowserProblemScreen, FingerprintChangedScreen, PairingScreen, shortFingerprint } from "../src/renderer/ui/AccessScreens.js";
import { AccountPanel, UnavailableNotice } from "../src/renderer/ui/AccountPanel.js";
import { ChangeDetailView } from "../src/renderer/ui/ChangeDetail.js";

const NOW = Date.UTC(2026, 11, 21, 12, 0);

describe("the pairing screen", () => {
  const markup = renderToStaticMarkup(createElement(PairingScreen, { notice: "This browser was signed out.", onPair: async () => null }));

  it("asks for a name and a one-time code with labelled fields", () => {
    expect(markup).toContain("Pair this browser");
    expect(markup).toMatch(/<label for="([^"]+)">Your name<\/label><input id="\1"[^>]*autoComplete="name"/);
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

describe("the account panel", () => {
  it("shows the name, the role from the scope, and a local-only sign-out", () => {
    const markup = renderToStaticMarkup(createElement(AccountPanel, { account: { name: "Ada\u202E Lovelace", role: "viewer", onSignOut: () => undefined } }));
    expect(markup).toContain("Signed in as");
    expect(markup).toContain("Viewer");
    expect(markup).not.toContain("\u202E");
    expect(markup).toContain("Sign out on this browser");
    expect(markup).toContain("does not revoke the device on the server");
    expect(markup).toMatch(/<button type="button"/);
  });

  it("names a full-scope device an admin and escapes a hostile name", () => {
    const markup = renderToStaticMarkup(createElement(AccountPanel, { account: { name: "<b>x</b>", role: "admin", onSignOut: () => undefined } }));
    expect(markup).toContain("Admin");
    expect(markup).not.toContain("<b>");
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
