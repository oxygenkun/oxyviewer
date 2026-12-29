import { beforeEach, describe, expect, it, vi } from "vitest";
import { releaseMediaResource } from "@/lib/api";
import { lastMediaRelease, mediaResourceOwners, releaseUnretainedMediaResource, retainMediaResource } from "./mediaResourceLease";

vi.mock("@/lib/api", () => ({ releaseMediaResource: vi.fn(async () => {}) }));

beforeEach(() => {
  vi.mocked(releaseMediaResource).mockClear();
});

describe("shared media resource ownership", () => {
  it("releases only after both thumbnail and loupe relinquish their leases", async () => {
    const thumbnail = retainMediaResource("shared");
    const loupe = retainMediaResource("shared");
    thumbnail();
    thumbnail(); // Cleanup is idempotent.
    releaseUnretainedMediaResource("shared"); // A late result is not an owner.
    await Promise.resolve();
    expect(releaseMediaResource).not.toHaveBeenCalled();
    loupe();
    await Promise.resolve();
    expect(releaseMediaResource).toHaveBeenCalledExactlyOnceWith("shared");
  });

  it("does not release between StrictMode cleanup and reacquisition", async () => {
    retainMediaResource("strict")();
    const next = retainMediaResource("strict");
    await Promise.resolve();
    expect(releaseMediaResource).not.toHaveBeenCalled();
    expect(lastMediaRelease("strict")).toBeUndefined();
    next();
    await Promise.resolve();
    expect(releaseMediaResource).toHaveBeenCalledExactlyOnceWith("strict");
  });

  it("distinguishes repeat releases and forgets old handoffs", async () => {
    retainMediaResource("repeat")();
    await Promise.resolve();
    const first = lastMediaRelease("repeat");
    expect(first).toBeDefined();
    retainMediaResource("repeat")();
    await Promise.resolve();
    expect(lastMediaRelease("repeat")).not.toBe(first);
    for (let i = 0; i < 128; i++) releaseUnretainedMediaResource("older-" + i);
    await Promise.resolve();
    expect(lastMediaRelease("repeat")).toBeUndefined();
    expect(lastMediaRelease("older-127")).toBeDefined();
  });

  it("keeps the original group at zero when a released descriptor is remounted", async () => {
    const preload = retainMediaResource("neighbor");
    const group = mediaResourceOwners("neighbor");
    const pixels = retainMediaResource("neighbor");
    preload();
    expect(group?.count).toBe(1);
    pixels();
    await Promise.resolve();
    expect(releaseMediaResource).toHaveBeenCalledExactlyOnceWith("neighbor");
    const selected = retainMediaResource("neighbor");
    expect(group?.count).toBe(0);
    expect(mediaResourceOwners("neighbor")?.count).toBe(1);
    selected();
    await Promise.resolve();
  });

  it("coalesces late unclaimed results and tolerates failed teardown IPC", async () => {
    vi.mocked(releaseMediaResource).mockRejectedValueOnce(new Error("app shutdown"));
    releaseUnretainedMediaResource("late");
    releaseUnretainedMediaResource("late");
    await Promise.resolve();
    expect(releaseMediaResource).toHaveBeenCalledExactlyOnceWith("late");
  });
});
