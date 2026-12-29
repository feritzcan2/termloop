import { describe, expect, it, vi } from "vitest";
import { createUpdateDeviceRefReader } from "../src/platform/update-device-ref";

describe("update device reference", () => {
  it("persists one reference across simultaneous reads and later launches", async () => {
    let saved: string | null = null;
    const storage = { read: async () => saved, write: async (value: string) => { saved = value; } };
    const generate = vi.fn(() => "phone-example");
    const read = createUpdateDeviceRefReader(storage, generate);
    expect(await Promise.all([read(), read()])).toEqual(["phone-example", "phone-example"]);
    expect(await createUpdateDeviceRefReader(storage, generate)()).toBe("phone-example");
    expect(generate).toHaveBeenCalledTimes(1);
  });

  it("retries failed storage instead of caching an unpersisted reference", async () => {
    const write = vi.fn().mockRejectedValueOnce(new Error("locked")).mockResolvedValue(undefined);
    const read = createUpdateDeviceRefReader({ read: async () => null, write }, () => "phone-example");
    await expect(read()).rejects.toThrow("locked");
    await expect(read()).resolves.toBe("phone-example");
    expect(write).toHaveBeenCalledTimes(2);
  });
});
