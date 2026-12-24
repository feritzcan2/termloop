// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { READ_ONLY_METHODS, TermLoopControlError } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { approversOf, channelLabel, slackProblem, slackStanding, slackUrl } from "../src/renderer/model/slack-model.js";
import type { ConnectionIdentity } from "../src/renderer/state/decision.js";
import { slackKeysProblem, type SlackPort, type SlackStatus } from "../src/renderer/state/slack.js";
import { daemonSlack, SLACK_ADMIN_METHODS, SLACK_READ_METHODS, slackAllowed } from "../src/renderer/transport/daemon/slack.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { FIXTURE_SLACK, fixtureSlack } from "../src/renderer/transport/fixture/fixture-slack.js";
import { SlackView } from "../src/renderer/ui/Slack.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const PROJECTS = demoSnapshot(NOW).projects;
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Dana" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };
const [BOT, APP] = ["xoxb-invented-bot", "xapp-invented-app"];
const NONE: SlackStatus = { state: "notConnected", createAppUrl: FIXTURE_SLACK.createAppUrl, links: [] };

describe("the Slack methods", () => {
  it("let a viewer read and only a full-scope connection write", () => {
    for (const method of SLACK_READ_METHODS) {
      expect(READ_ONLY_METHODS as readonly string[]).toContain(method);
      expect(slackAllowed(method, "readOnly", VIEWER)).toBe(true);
    }
    for (const method of SLACK_ADMIN_METHODS) {
      expect(READ_ONLY_METHODS as readonly string[]).not.toContain(method);
      expect(slackAllowed(method, "full", ADMIN)).toBe(true);
      for (const [scope, identity] of [["readOnly", ADMIN], ["full", VIEWER], ["full", null]] as const) expect(slackAllowed(method, scope, identity)).toBe(false);
    }
    expect(slackAllowed("request.decide", "full", ADMIN)).toBe(false);
  });

  it("send what the contract names and say what went wrong", async () => {
    const call = vi.fn(async (method: string): Promise<unknown> => method === "slack.status" ? NONE : { status: NONE });
    const slack = daemonSlack(() => ({ connection: { scope: "full", call } as unknown as ControlConnection, identity: ADMIN }));
    expect(await slack.connect(` ${BOT} `, APP)).toEqual({ ok: true, value: NONE });
    expect(call).toHaveBeenLastCalledWith("slack.connect", { botToken: BOT, appToken: APP });
    await slack.putLink("p1", "C1", ["U1"]);
    expect(call).toHaveBeenLastCalledWith("slack.linkPut", { projectId: "p1", channelId: "C1", approverIds: ["U1"] });
    await slack.channels(" ");
    expect(call).toHaveBeenLastCalledWith("slack.channels", {});
    call.mockRejectedValue(new TermLoopControlError("no such method", "methodNotFound", undefined));
    expect(await slack.status()).toEqual({ ok: false, message: "This server runs an older version without Slack." });
    call.mockRejectedValue(new TermLoopControlError("Slack does not accept the bot token", "operationFailed", undefined));
    expect(await slack.connect(BOT, APP)).toEqual({ ok: false, message: "Connecting Slack failed: Slack does not accept the bot token" });
    expect(await daemonSlack(() => null).status()).toEqual({ ok: false, message: "Not connected to the TermLoop server." });
  });
});

describe("what Slack says", () => {
  it("is linked only on slack.com over https", () => {
    for (const url of ["https://acme.slack.com/archives/C1/p1", "https://slack.com/x", "https://api.slack.com/apps?new_app=1"]) expect(slackUrl(url)).toBe(url);
    for (const url of ["http://acme.slack.com/x", "https://slack.com.evil.example/x", "https://evilslack.com/x", "https://a@slack.com/x", "https://slack.com:8443/x", "javascript:alert(1)", "", undefined]) expect(slackUrl(url)).toBeNull();
  });

  it("checks the keys without repeating them", () => {
    expect(slackKeysProblem(BOT, APP)).toBeNull();
    expect(slackKeysProblem(APP, BOT)).toBe("The two keys are swapped.");
    for (const [bot, app] of [["", APP], ["secret", APP], [BOT, "secret"], ["xoxb-a b", APP]] as const) expect(slackKeysProblem(bot, app)).not.toMatch(/secret|a b/);
  });

  it("names a state or a reason it does not know without breaking", () => {
    const odd = { ...NONE, state: "asleep", reason: "moonPhase" } as unknown as SlackStatus;
    expect(slackStanding(odd).label).toBe("Unknown");
    expect(slackProblem(odd)).toEqual({ text: expect.any(String), needsKeys: false });
    expect(slackProblem({ ...FIXTURE_SLACK, state: "disconnected", reason: "scopeMissing", missingScopes: ["users:read"] })).toEqual({ text: expect.stringContaining("users:read"), needsKeys: true });
    expect(slackProblem(FIXTURE_SLACK)).toBeNull();
  });

  it("finds who approves in a channel", () => {
    expect(approversOf(FIXTURE_SLACK, "proj-payments", "C0IDEAS")?.map((person) => person.name)).toEqual(["Mira Okafor", "Sam Ortiz"]);
    expect(approversOf(FIXTURE_SLACK, "proj-storefront", "C0IDEAS")).toBeNull();
    expect(approversOf(FIXTURE_SLACK, "proj-payments", undefined)).toBeNull();
    expect(channelLabel("a\u202Eb\nc")).toBe("#ab c");
  });
});

describe("the Slack page", () => {
  let host: HTMLElement;
  let root: Root;
  beforeEach(() => {
    vi.useFakeTimers();
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
    vi.useRealTimers();
  });

  const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(700); });
  const show = async (status: SlackStatus, more: Readonly<{ admin?: boolean; port?: Partial<SlackPort> }> = {}) => {
    const admin = more.admin ?? true;
    const port = { ...fixtureSlack(admin, () => NOW, status), ...more.port };
    await act(async () => root.render(createElement(SlackView, { access: { port, admin, connected: true }, projects: PROJECTS })));
    await settle();
    return port;
  };
  const buttons = () => [...host.querySelectorAll("button")];
  const click = async (text: string, at = 0) => { await act(async () => buttons().filter((entry) => entry.textContent === text)[at]!.click()); await settle(); };
  const fields = () => [...host.querySelectorAll<HTMLInputElement>("input[type=password]")];
  const paste = async (bot: string, app: string) => {
    const [first, second] = fields();
    first!.value = bot;
    second!.value = app;
    await act(async () => first!.form!.requestSubmit());
  };

  it("sends both keys once and keeps them nowhere", async () => {
    let answer: (value: Awaited<ReturnType<SlackPort["connect"]>>) => void = () => {};
    const connect = vi.fn((_bot: string, _app: string) => new Promise<Awaited<ReturnType<SlackPort["connect"]>>>((resolve) => { answer = resolve; }));
    await show(NONE, { port: { connect } });
    expect(host.querySelector("a[href^='https://api.slack.com/']")).not.toBeNull();
    expect(host.textContent).not.toContain("Channels");
    await paste(BOT, APP);
    expect(connect).toHaveBeenCalledExactlyOnceWith(BOT, APP);
    expect(fields().map((field) => field.value)).toEqual(["", ""]);
    await act(async () => answer({ ok: false, message: "Slack does not accept the bot token." }));
    expect(host.textContent).toContain("Slack does not accept the bot token.");
    await paste(BOT, APP);
    await act(async () => answer({ ok: true, value: FIXTURE_SLACK }));
    expect(host.textContent).toContain("Acme as @termloop");
    expect(document.documentElement.outerHTML + window.location.href).not.toContain("invented");
    expect(localStorage.length + sessionStorage.length).toBe(0);
  });

  it("offers a viewer nothing to change", async () => {
    await show(FIXTURE_SLACK, { admin: false });
    expect(buttons().map((entry) => entry.textContent)).toEqual(["Check again"]);
    expect(host.textContent).toContain("#payments-ideas");
    await act(async () => root.unmount());
    root = createRoot(host);
    await show(NONE, { admin: false });
    expect(fields()).toHaveLength(0);
    expect(host.textContent).toContain("Only an admin can connect it.");
  });

  it("asks for new keys only when only they help", async () => {
    await show({ ...FIXTURE_SLACK, state: "disconnected", reason: "tokenRejected" });
    expect(fields()).toHaveLength(2);
    await act(async () => root.unmount());
    root = createRoot(host);
    await show({ ...FIXTURE_SLACK, state: "disconnected", reason: "unreachable" });
    expect(fields()).toHaveLength(0);
    expect(host.textContent).toContain("cannot reach Slack");
  });

  it("links a channel with the approvers chosen from its people", async () => {
    const port = await show(FIXTURE_SLACK);
    const putLink = vi.spyOn(port, "putLink");
    await click("Add a channel");
    const select = host.querySelector("select")!;
    expect([...select.options].map((option) => [option.text, option.disabled])).toContainEqual(["#storefront (linked to Web Storefront)", true]);
    await act(async () => { select.value = "C0PRODUCT"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    await settle();
    await act(async () => host.querySelectorAll<HTMLInputElement>(".slack-people input")[1]!.click());
    await click("Save");
    expect(putLink).toHaveBeenCalledExactlyOnceWith("proj-payments", "C0PRODUCT", ["U0SAM"]);
    expect(host.textContent).toContain("#productSam Ortiz and admins approve");
  });

  it("keeps an approver who left the channel until somebody takes them out", async () => {
    const gone = { id: "U0GONE", name: "Gone Person" };
    const port = await show({ ...FIXTURE_SLACK, links: [{ ...FIXTURE_SLACK.links[0]!, approvers: [gone] }] });
    const putLink = vi.spyOn(port, "putLink");
    await click("Approvers");
    await click("Save");
    expect(putLink).toHaveBeenCalledExactlyOnceWith("proj-payments", "C0IDEAS", ["U0GONE"]);
  });

  it("says how to invite the bot only while it is in no channel", async () => {
    const channels = vi.fn(async () => ({ ok: true as const, value: { channels: [], truncated: false } }));
    await show(FIXTURE_SLACK, { port: { channels } });
    expect(host.textContent).not.toContain("/invite");
    await click("Add a channel");
    expect(host.textContent).toContain("/invite @termloop");
    await click("Look again");
    expect(channels).toHaveBeenCalledTimes(2);
  });

  it("removes a channel and disconnects only after a second yes", async () => {
    const port = await show(FIXTURE_SLACK);
    const [removeLink, disconnect] = [vi.spyOn(port, "removeLink"), vi.spyOn(port, "disconnect")];
    await click("Remove");
    expect(removeLink).not.toHaveBeenCalled();
    await click("Yes, remove it");
    expect(removeLink).toHaveBeenCalledExactlyOnceWith("C0IDEAS");
    expect(host.textContent).not.toContain("#payments-ideas");
    await click("Disconnect");
    expect(disconnect).not.toHaveBeenCalled();
    await click("Yes, disconnect");
    expect(host.textContent).toContain("Connect Slack");
    expect(host.textContent).toContain("#payments-leads");
  });

  it("says that an older server cannot do it", async () => {
    await show(NONE, { port: { status: async () => ({ ok: false, message: "This server runs an older version without Slack." }) } });
    expect(host.querySelector("[role=alert]")!.textContent).toBe("This server runs an older version without Slack.");
    expect(fields()).toHaveLength(0);
  });
});
