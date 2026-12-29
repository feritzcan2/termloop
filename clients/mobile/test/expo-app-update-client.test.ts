import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  fetch: vi.fn(), reload: vi.fn(), flush: vi.fn(), log: vi.fn(),
}));
vi.mock("expo-updates", () => ({ isEnabled: true, fetchUpdateAsync: mocks.fetch, reloadAsync: mocks.reload }));
vi.mock("@sentry/react-native", () => ({ flush: mocks.flush }));
vi.mock("../src/platform/mobile-sentry", () => ({ logMobileAppUpdate: mocks.log }));
import { expoAppUpdateClient } from "../src/platform/expo-app-update-client";
import { forceLatestAppUpdate } from "../src/platform/app-update";

beforeEach(() => {
  vi.resetAllMocks();
  mocks.flush.mockResolvedValue(true);
});

describe("OTA download receipt", () => {
  it("records the downloaded update and flushes before reloading", async () => {
    const order: string[] = [];
    mocks.fetch.mockResolvedValue({ isNew: true, isRollBackToEmbedded: false, manifest: { id: "next-update" } });
    mocks.log.mockImplementation(async () => { order.push("receipt"); });
    mocks.flush.mockImplementation(async () => { order.push("flush"); return true; });
    mocks.reload.mockImplementation(async () => { order.push("reload"); });
    await forceLatestAppUpdate({ client: expoAppUpdateClient });
    expect(mocks.log).toHaveBeenCalledWith("download_completed", { downloadedUpdateId: "next-update" });
    expect(order).toEqual(["receipt", "flush", "reload"]);
  });

  it("does not claim a download when already current", async () => {
    mocks.fetch.mockResolvedValue({ isNew: false, isRollBackToEmbedded: false });
    expect(await forceLatestAppUpdate({ client: expoAppUpdateClient })).toBe("current");
    expect(mocks.log).not.toHaveBeenCalled();
    expect(mocks.reload).not.toHaveBeenCalled();
  });

  it("still applies the update if telemetry flush fails", async () => {
    mocks.fetch.mockResolvedValue({ isNew: true, isRollBackToEmbedded: false, manifest: { id: "next-update" } });
    mocks.flush.mockRejectedValue(new Error("offline"));
    expect(await forceLatestAppUpdate({ client: expoAppUpdateClient })).toBe("reloading");
    expect(mocks.reload).toHaveBeenCalledOnce();
  });
});
