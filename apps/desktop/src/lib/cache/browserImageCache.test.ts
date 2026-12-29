import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  BROWSER_IMAGE_RESOURCE_LIMITS,
  browserImageSourceWhenEnabled,
  clearBrowserImageResources,
  discardBrowserImageResource,
  getBrowserImageDrawable,
  getBrowserImageSize,
  getBrowserImageStats,
  isBrowserImageReady,
  isBrowserImagePreloading,
  firstReadyBrowserImage,
  markBrowserImageReady,
  protectBrowserImages,
  touchBrowserImage,
  setBrowserImageResourceScope,
} from "./browserImageCache";

const leaseMocks = vi.hoisted(() => ({ release: vi.fn() }));
vi.mock("./mediaResourceLease", () => ({
  retainMediaResource: (id: string) => () => leaseMocks.release(id),
}));

describe("browser image resource gating", () => {
  beforeEach(() => clearBrowserImageResources());

  it("does not start an uncached image while resource loading is paused", () => {
    expect(browserImageSourceWhenEnabled("asset://moving.jpg", false)).toBeUndefined();
    expect(browserImageSourceWhenEnabled("asset://moving.jpg", true)).toBe("asset://moving.jpg");
  });

  it("keeps an already decoded image paintable while loading is paused", () => {
    markBrowserImageReady("asset://cached.jpg", { width: 320, height: 240 });

    expect(browserImageSourceWhenEnabled("asset://cached.jpg", false)).toBe(
      "asset://cached.jpg",
    );
  });

  it("retains every resource loaded by the page until an explicit update", () => {
    for (let index = 0; index < 600; index += 1) {
      markBrowserImageReady(`asset://page-${index}.jpg`, { width: 320, height: 240 });
    }

    expect(isBrowserImageReady("asset://page-0.jpg")).toBe(true);
    expect(isBrowserImageReady("asset://page-599.jpg")).toBe(true);

    clearBrowserImageResources();
    expect(isBrowserImageReady("asset://page-0.jpg")).toBe(false);
    expect(isBrowserImageReady("asset://page-599.jpg")).toBe(false);
  });

  it("evicts by acquisition order when the entry limit is exceeded", () => {
    for (let index = 0; index <= BROWSER_IMAGE_RESOURCE_LIMITS.maxEntries; index += 1) {
      markBrowserImageReady(`asset://entry-${index}.jpg`, { width: 1, height: 1 });
    }

    expect(isBrowserImageReady("asset://entry-0.jpg")).toBe(false);
    expect(isBrowserImageReady("asset://entry-1.jpg")).toBe(true);
    expect(isBrowserImageReady(`asset://entry-${BROWSER_IMAGE_RESOURCE_LIMITS.maxEntries}.jpg`)).toBe(true);
  });

  it("charges replacements once and drops evicted and discarded bytes from diagnostics", () => {
    markBrowserImageReady("first", { width: 1, height: 2 });
    markBrowserImageReady("first", { width: 8192, height: 8192 });
    markBrowserImageReady("second", { width: 8192, height: 8192 });
    expect(getBrowserImageStats()).toEqual({ count: 2, decodedBytes: 512 * 1024 * 1024 });
    markBrowserImageReady("third", { width: 2, height: 3 });
    expect(getBrowserImageStats()).toEqual({ count: 2, decodedBytes: 256 * 1024 * 1024 + 24 });
    discardBrowserImageResource("second");
    expect(getBrowserImageStats()).toEqual({ count: 1, decodedBytes: 24 });
    clearBrowserImageResources();
    expect(getBrowserImageStats()).toEqual({ count: 0, decodedBytes: 0 });
  });

  it("evicts by acquisition order when the decoded-size limit is exceeded", () => {
    markBrowserImageReady("asset://first-large.jpg", { width: 8_192, height: 8_192 });
    markBrowserImageReady("asset://second-large.jpg", { width: 8_192, height: 8_192 });
    markBrowserImageReady("asset://newest.jpg", { width: 1, height: 1 });

    expect(isBrowserImageReady("asset://first-large.jpg")).toBe(false);
    expect(isBrowserImageReady("asset://second-large.jpg")).toBe(true);
    expect(isBrowserImageReady("asset://newest.jpg")).toBe(true);
  });

  it("promotes a repeated resource to most recently used", () => {
    markBrowserImageReady("asset://first.jpg", { width: 1, height: 1 });
    markBrowserImageReady("asset://second.jpg", { width: 1, height: 1 });
    markBrowserImageReady("asset://first.jpg", { width: 1, height: 1 });
    for (let index = 2; index <= BROWSER_IMAGE_RESOURCE_LIMITS.maxEntries; index += 1) {
      markBrowserImageReady(`asset://entry-${index}.jpg`, { width: 1, height: 1 });
    }

    expect(isBrowserImageReady("asset://first.jpg")).toBe(true);
    expect(isBrowserImageReady("asset://second.jpg")).toBe(false);
  });

  it("releases retained resources when the asset browser changes", () => {
    setBrowserImageResourceScope("folder-a");
    markBrowserImageReady("asset://folder-a.jpg", { width: 320, height: 240 });

    setBrowserImageResourceScope("folder-a");
    expect(isBrowserImageReady("asset://folder-a.jpg")).toBe(true);

    setBrowserImageResourceScope("folder-b");
    expect(isBrowserImageReady("asset://folder-a.jpg")).toBe(false);
  });
});

describe("loupe cache retention", () => {
  beforeEach(() => clearBrowserImageResources());

  it("passes stable dimensions to React without retaining an evicted drawable or its lease", () => {
    const image = {} as HTMLImageElement;
    markBrowserImageReady("cached", { width: 640, height: 480 }, image, "id");
    const size = getBrowserImageSize("cached");
    expect(getBrowserImageDrawable("cached")).toBe(image);
    expect(getBrowserImageSize("cached")).toBe(size);
    discardBrowserImageResource("cached");
    expect(size).toStrictEqual({ width: 640, height: 480 });
    expect(getBrowserImageSize("cached")).toBeUndefined();
  });

  it("keeps native lease order across touches, replacements, repins and discards", () => {
    leaseMocks.release.mockClear();
    const mark = (index: number, id = String(index)) =>
      markBrowserImageReady(String(index), { width: 1, height: 1 }, undefined, id);
    const limit = BROWSER_IMAGE_RESOURCE_LIMITS.maxResourceLeases;
    protectBrowserImages(["0"]);
    for (let i = 0; i < limit; i++) mark(i);
    touchBrowserImage("1");
    mark(2);
    mark(limit);
    expect(leaseMocks.release.mock.calls).toEqual([["3"]]);
    expect(isBrowserImageReady("3")).toBe(true);
    mark(3);
    mark(5, "replacement");
    discardBrowserImageResource("6");
    mark(limit + 1);
    expect(leaseMocks.release.mock.calls).toEqual([["3"], ["4"], ["5"], ["6"]]);
    clearBrowserImageResources();
    expect(leaseMocks.release).toHaveBeenCalledTimes(limit + 4);
    expect(leaseMocks.release).toHaveBeenCalledWith("replacement");
  });

  it("enforces the lease cap even when every URL is protected", () => {
    leaseMocks.release.mockClear();
    const urls = Array.from({ length: BROWSER_IMAGE_RESOURCE_LIMITS.maxResourceLeases + 1 }, (_, i) => String(i));
    protectBrowserImages(urls);
    for (const url of urls) markBrowserImageReady(url, { width: 1, height: 1 }, undefined, url);
    expect(leaseMocks.release.mock.calls).toEqual([["0"]]);
    expect(isBrowserImageReady("0")).toBe(true);
  });

  it("keeps recently displayed images ahead of untouched resources", () => {
    markBrowserImageReady("a", { width: 8192, height: 8192 });
    markBrowserImageReady("b", { width: 8192, height: 8192 });
    touchBrowserImage("a");
    markBrowserImageReady("c", { width: 1, height: 1 });
    expect(isBrowserImageReady("a")).toBe(true);
    expect(isBrowserImageReady("b")).toBe(false);
  });

  it("keeps other pixels and leases when the selected image alone exceeds the budget", () => {
    leaseMocks.release.mockClear();
    protectBrowserImages(["recent", "selected"]);
    const half = { width: 8192, height: 8192 };
    markBrowserImageReady("recent", half, undefined, "recent");
    markBrowserImageReady("background", half, undefined, "background");
    markBrowserImageReady("selected", { width: 16384, height: 8193 }, undefined, "oversized");
    expect(isBrowserImageReady("selected")).toBe(false);
    expect(isBrowserImageReady("recent")).toBe(true);
    expect(isBrowserImageReady("background")).toBe(true);
    expect(getBrowserImageStats()).toEqual({ count: 2, decodedBytes: BROWSER_IMAGE_RESOURCE_LIMITS.maxDecodedBytes });
    expect(leaseMocks.release).not.toHaveBeenCalled();
  });

  it.each(["old", "new"])("discards only the stale entry on an oversized replacement with id %s", (id) => {
    leaseMocks.release.mockClear();
    const small = { width: 1, height: 1 };
    markBrowserImageReady("other", small, undefined, "other");
    markBrowserImageReady("selected", small, undefined, "old");
    markBrowserImageReady("selected", { width: 16384, height: 8193 }, undefined, id);
    expect(getBrowserImageSize("selected")).toBeUndefined();
    expect(getBrowserImageStats()).toEqual({ count: 1, decodedBytes: 4 });
    expect(leaseMocks.release.mock.calls).toEqual([["old"]]);
    clearBrowserImageResources();
    expect(leaseMocks.release.mock.calls).toEqual([["old"], ["other"]]);
  });

  it("retains an image and its lease at exactly the decoded byte limit", () => {
    leaseMocks.release.mockClear();
    markBrowserImageReady("exact", { width: 16384, height: 8192 }, undefined, "exact");
    expect(getBrowserImageStats()).toEqual({ count: 1, decodedBytes: BROWSER_IMAGE_RESOURCE_LIMITS.maxDecodedBytes });
    expect(leaseMocks.release).not.toHaveBeenCalled();
    discardBrowserImageResource("exact");
    expect(leaseMocks.release.mock.calls).toEqual([["exact"]]);
  });

  it("protects neighbors but still enforces the decoded memory budget", () => {
    protectBrowserImages(["a", "b", "c"]);
    markBrowserImageReady("a", { width: 8192, height: 8192 });
    markBrowserImageReady("background", { width: 8192, height: 8192 });
    markBrowserImageReady("b", { width: 8192, height: 8192 });
    expect(isBrowserImageReady("background")).toBe(false);
    expect(isBrowserImageReady("a")).toBe(true);
    markBrowserImageReady("c", { width: 8192, height: 8192 });
    expect(isBrowserImageReady("a")).toBe(false);
    expect(isBrowserImageReady("b")).toBe(true);
    expect(isBrowserImageReady("c")).toBe(true);
  });
});

describe("immediate progressive source", () => {
  beforeEach(() => clearBrowserImageResources());

  it("uses a decoded thumbnail until preview or full pixels are available", () => {
    const sources = ["full", "preview", "thumbnail"];
    expect(firstReadyBrowserImage(sources)).toBeUndefined();
    markBrowserImageReady("thumbnail", { width: 160, height: 120 });
    expect(firstReadyBrowserImage(sources)).toBe("thumbnail");
    markBrowserImageReady("preview", { width: 1024, height: 768 });
    expect(firstReadyBrowserImage(sources)).toBe("preview");
    markBrowserImageReady("full", { width: 2048, height: 1536 });
    expect(firstReadyBrowserImage(sources)).toBe("full");
    expect(firstReadyBrowserImage([undefined, "missing", "thumbnail"])).toBe("thumbnail");
  });
});

it("retains tiny decoded thumbnails without exhausting native artifact slots", () => {
  clearBrowserImageResources();
  leaseMocks.release.mockClear();
  const count = BROWSER_IMAGE_RESOURCE_LIMITS.maxResourceLeases + 20;
  for (let index = 0; index < count; index += 1) {
    markBrowserImageReady(`small:${index}`, { width: 160, height: 120 }, undefined, `resource:${index}`);
  }
  expect(leaseMocks.release).toHaveBeenCalledTimes(20);
  expect(isBrowserImageReady("small:0")).toBe(true);
  expect(isBrowserImageReady(`small:${count - 1}`)).toBe(true);
  clearBrowserImageResources();
  expect(leaseMocks.release).toHaveBeenCalledTimes(count);
});

it("does not repopulate a cleared cache from a late browser decode", async () => {
  const { preloadBrowserImage } = await import("./browserImageCache");
  let decoded!: () => void;
  let image!: { onload?: () => void };
  class DeferredImage {
    naturalWidth = 100;
    naturalHeight = 100;
    src = "";
    onload?: () => void;
    constructor() { image = this; }
    decode() { return new Promise<void>((resolve) => { decoded = resolve; }); }
  }
  vi.stubGlobal("Image", DeferredImage);
  try {
    const { signal } = new AbortController();
    const loading = preloadBrowserImage("late:full", signal);
    expect(isBrowserImagePreloading("late:full", signal)).toBe(true);
    expect(isBrowserImagePreloading("other", signal)).toBe(false);
    expect(isBrowserImagePreloading("late:full", new AbortController().signal)).toBe(false);
    const rejected = expect(loading).rejects.toThrow("invalidated");
    image.onload!();
    clearBrowserImageResources();
    expect(isBrowserImagePreloading("late:full", signal)).toBe(false);
    decoded();
    await rejected;
    expect(isBrowserImageReady("late:full")).toBe(false);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("declines speculative Full before loading and rechecks protected pixels after decode", async () => {
  const { preloadBrowserImage } = await import("./browserImageCache");
  clearBrowserImageResources();
  const half = { width: 8192, height: 8192 };
  protectBrowserImages(["selected", "return"]);
  markBrowserImageReady("selected", half);
  let finish!: () => void;
  let image!: { onload?: () => void };
  const created = vi.fn();
  class DeferredImage {
    naturalWidth = half.width;
    naturalHeight = half.height;
    src = "";
    onload?: () => void;
    constructor() { created(); image = this; }
    decode() { return new Promise<void>((resolve) => { finish = resolve; }); }
  }
  vi.stubGlobal("Image", DeferredImage);
  try {
    await preloadBrowserImage("too-large", undefined, undefined, { ...half, width: 8193 });
    expect(created).not.toHaveBeenCalled();
    const pending = preloadBrowserImage("neighbor", undefined, undefined, half);
    image.onload!();
    markBrowserImageReady("return", half);
    finish();
    await pending;
    expect(isBrowserImageReady("neighbor")).toBe(false);
    await preloadBrowserImage("unknown-dimensions");
    expect(created).toHaveBeenCalledTimes(1);
    expect(isBrowserImageReady("selected")).toBe(true);
    expect(isBrowserImageReady("return")).toBe(true);
  } finally {
    clearBrowserImageResources();
    vi.unstubAllGlobals();
  }
});

it.each(["discard", "decode error"])("does not publish a speculative Full after %s", async (action) => {
  const { preloadBrowserImage } = await import("./browserImageCache");
  clearBrowserImageResources();
  let image!: DeferredImage;
  let complete!: () => void;
  let fail!: (error: Error) => void;
  class DeferredImage {
    naturalWidth = 100;
    naturalHeight = 80;
    src = "";
    onload?: () => void;
    constructor() { image = this; }
    decode() { return new Promise<void>((resolve, reject) => { complete = resolve; fail = reject; }); }
  }
  vi.stubGlobal("Image", DeferredImage);
  try {
    const loading = preloadBrowserImage("previous", undefined, "old-id");
    image.onload!();
    if (action === "discard") {
      discardBrowserImageResource("previous");
      complete();
    } else {
      fail(new Error("decode error"));
    }
    await expect(loading).rejects.toThrow(action === "discard" ? "invalidated" : "decode error");
    expect(isBrowserImageReady("previous")).toBe(false);
    expect(image.src).toBe("");
  } finally {
    vi.unstubAllGlobals();
  }
});
