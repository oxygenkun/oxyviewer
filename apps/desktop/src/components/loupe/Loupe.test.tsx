// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  canPreloadBrowserImage, clearBrowserImageResources, discardBrowserImageResource, markBrowserImageReady,
} from "@/lib/cache/browserImageCache";
import { acceptImageProjection, clearImageProjections } from "@/lib/projection/imageProjection";
import { useWorkspaceStore } from "@/store";
import { assetDetailsQueryKey, heifDisplayKey } from "@/lib/preview/preview";
import type { ViewportAssets } from "@/lib/hooks/useViewportAssets";
import type { AssetSummary } from "@/types";
import { directoryWarmupDelay } from "@/lib/preview/directoryWarmup";
import { FilmstripPreviewPreloader } from "./FilmstripPreviewPreloader";
import { Loupe } from "./Loupe";

const readers = vi.hoisted(() => ({
  base: vi.fn((_asset: AssetSummary, _signal: AbortSignal, _priority: string) => new Promise<void>(() => {})),
  predecode: vi.fn(() => new Promise<void>(() => {})),
  heif: vi.fn(),
  renew: vi.fn(async (_id: string) => true),
  release: vi.fn(async (_id: string) => {}),
}));
vi.mock("@/lib/api", () => ({
  getAssetDetails: () => new Promise(() => {}),
  isTauri: () => true,
  generatedPreview: async () => undefined,
  previewUrl: () => undefined,
  preloadAssetThumbnail: readers.base,
  renewMediaResource: readers.renew,
  releaseMediaResource: readers.release,
}));
vi.mock("@/components/browsing/Filmstrip", () => ({
  Filmstrip: ({ nearbyPreviewAssets }: { nearbyPreviewAssets: AssetSummary[] }) =>
    <FilmstripPreviewPreloader assets={nearbyPreviewAssets} nearbyAssets={nearbyPreviewAssets} />,
}));
vi.mock("@/components/people/GlobalPersonBoxes", () => ({ GlobalPersonBoxes: () => null }));
vi.mock("@/lib/preview/fullPredecode", () => ({ predecodeFullImage: readers.predecode }));
vi.mock("./HeifTileCanvas", () => ({ HeifTileCanvas: (props: unknown) => { readers.heif(props); return null; } }));

const assets: AssetSummary[] = ["a", "b"].map(id => ({
  id, name: id + ".jpg", path: "/" + id + ".jpg", kind: "jpeg", extension: "jpg",
  sizeBytes: 1, modifiedAtMs: 1, hasSidecar: false,
}));
let root: Root;
let client: QueryClient;
let host: HTMLDivElement;
let layout: (width?: number) => void;
const label = () => host.querySelector(".loupe__zoom-label")?.textContent;
const render = (
  photos: AssetSummary[], options: { heldAsset?: AssetSummary; heldIndex?: number; viewport?: ViewportAssets } = {},
) => act(async () => root.render(<QueryClientProvider client={client}>
  <Loupe {...options} assets={photos} total={photos.length} fetchNextPage={vi.fn()} hasNextPage={false} isFetchingNextPage={false}
    onAssetContextMenu={vi.fn()} onAssetDrag={vi.fn()} t={key => key} />
</QueryClientProvider>));
const press = (key = " ") => act(async () => {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
  window.dispatchEvent(event);
  expect(event.defaultPrevented).toBe(true);
});
const details = (asset: AssetSummary, width = 6000, focusX = 0.6) => act(async () => {
  const height = width * 2 / 3;
  client.setQueryData(assetDetailsQueryKey(asset), {
    width, height, focusInfo: { coordinateWidth: width, coordinateHeight: height,
      regions: [{ centerX: width * focusX, centerY: height / 2 }] },
  });
  await new Promise(resolve => setTimeout(resolve, 0));
});

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("__OXY_DEBUG__", false);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Macintosh");
  vi.clearAllMocks();
  vi.stubGlobal("ResizeObserver", class {
    constructor(private notify: (entries: unknown[]) => void) {}
    observe(stage: HTMLElement) {
      stage.getBoundingClientRect = () => new DOMRect(0, 0, 888, 656);
      layout = (width = 800) => this.notify([{ contentRect: { width, height: 600 } }]);
    }
    disconnect() {}
  });
  useWorkspaceStore.setState({ inputConfig: undefined, view: "loupe", activeId: "a",
    navigatorVisible: false, loupeMetadataVisible: false, fullPredecodeCount: 1 });
  client = new QueryClient();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await render(assets);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  client.clear();
  clearImageProjections();
  clearBrowserImageResources();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("keeps the base and holds neighbors on a rapid return until this HEIF presentation is ready", async () => {
  const photo: AssetSummary = { ...assets[0], path: "/a.hif", kind: "heif", extension: "hif" };
  const previous = { ...assets[1], id: "previous", path: "/previous.jpg" };
  await render([previous, photo, assets[1]]);
  const first = readers.heif.mock.calls.at(-1)![0];
  await act(async () => {
    first.onArtifactDisplayed();
    first.onPresentationReady();
  });
  expect(host.querySelector(".loupe__render .thumbnail")).toBeNull();
  expect(readers.predecode).toHaveBeenCalledExactlyOnceWith(assets[1], expect.anything());
  await press("ArrowRight");
  await press("ArrowLeft");
  const returned = readers.heif.mock.calls.at(-1)![0];
  expect(readers.predecode).toHaveBeenCalledOnce();
  expect(host.querySelector(".loupe__render .thumbnail")).not.toBeNull();
  await act(async () => {
    first.onArtifactDisplayed();
    first.onPresentationReady();
  });
  expect(readers.predecode).toHaveBeenCalledOnce();
  expect(host.querySelector(".loupe__render .thumbnail")).not.toBeNull();
  await act(async () => returned.onPresentationReady());
  expect(readers.predecode).toHaveBeenLastCalledWith(previous, expect.anything());
});

it("mirrors the committed photo in the navigator without another decode or lease renewal", async () => {
  await act(async () => {
    layout();
    useWorkspaceStore.setState({ navigatorVisible: true });
  });
  await details(assets[0]);
  await press();
  const show = (revision: number) => act(async () => {
    const id = "full-" + revision;
    acceptImageProjection({
      path: assets[0].path, sourceRevision: "same", stateRevision: revision, validAt: revision,
      level: "full", status: "ready", result: {
        kind: "original", renderLevel: "full", path: assets[0].path, width: 6000, height: 4000,
        resource: { resourceId: id, url: "blob:" + id, mediaType: "image/jpeg" },
      },
    });
  });
  const nav = () => host.querySelector<HTMLImageElement>(".loupe__navigator-image img");
  const pending = () => host.querySelector<HTMLImageElement>(".loupe__render .thumbnail__pending-image")!;
  await show(1);
  expect(host.querySelectorAll(".thumbnail__pending-image")).toHaveLength(1);
  expect(readers.renew).toHaveBeenCalledExactlyOnceWith("full-1");
  expect(nav()).toBeNull();
  const photo = pending();
  Object.defineProperties(photo, { naturalWidth: { value: 6000 }, naturalHeight: { value: 4000 } });
  await act(async () => photo.dispatchEvent(new Event("load")));
  expect(nav()?.src).toBe(photo.src);
  await act(async () => useWorkspaceStore.setState({ navigatorVisible: false }));
  expect(nav()).toBeNull();
  await act(async () => useWorkspaceStore.setState({ navigatorVisible: true }));
  expect(nav()?.src).toBe(photo.src);
  expect(readers.renew).toHaveBeenCalledOnce();
  await show(2);
  expect(nav()?.src).toBe(photo.src);
  await act(async () => pending().dispatchEvent(new Event("error")));
  expect(nav()?.src).toBe(photo.src);
  await act(async () => discardBrowserImageResource(photo.src));
  expect(readers.release).not.toHaveBeenCalledWith("full-1");
  await press("ArrowRight");
  expect(nav()).toBeNull();
  expect(readers.release).toHaveBeenCalledWith("full-1");
});

it("keeps the navigator crop when a HEIF artifact replaces the main thumbnail", async () => {
  const photo: AssetSummary = { ...assets[0], path: "/a.hif", kind: "heif", extension: "hif" };
  const path = "blob:thumb";
  markBrowserImageReady(path, { width: 120, height: 160 });
  acceptImageProjection({
    path: photo.path, sourceRevision: "source", stateRevision: 1, validAt: 1,
    level: "thumbnail", status: "ready", result: {
      kind: "embedded", renderLevel: "thumbnail", path, width: 120, height: 160,
      geometry: { displaySize: { width: 4672, height: 7008 }, contentRect: { x: 7, y: 0, width: 106, height: 160 } },
    },
  });
  await render([photo, assets[1]]);
  await act(async () => {
    layout();
    useWorkspaceStore.setState({ navigatorVisible: true });
  });
  await press();
  const main = host.querySelector<HTMLImageElement>(".loupe__render .thumbnail__content img")!;
  const nav = () => host.querySelector<HTMLImageElement>(".loupe__navigator-image .thumbnail__content img")!;
  expect(parseFloat(main.style.left)).toBeCloseTo(-7 / 106 * 100);
  expect(nav().src).toBe(path);
  expect(nav().style.cssText).toBe(main.style.cssText);
  const canvas = readers.heif.mock.calls.at(-1)![0];
  await act(async () => {
    canvas.onArtifactDisplayed();
    canvas.onPresentationReady();
  });
  expect(host.querySelector(".loupe__render .thumbnail")).toBeNull();
  expect(nav().src).toBe(path);
  expect(nav().style.cssText).toBe(main.style.cssText);
});

it("applies Space at the shooting focus after layout and source dimensions arrive", async () => {
  await press();
  await act(async () => layout());
  expect(label()).toBe("—");
  await details(assets[0]);
  expect(label()).toBe("20%");
  const translation = host.querySelector<HTMLElement>(".loupe__image")!.style.transform;
  expect(parseFloat(translation.split("(")[1])).toBeCloseTo(-120);
  await act(async () => layout(700));
  expect(label()).toBe("20%");
  await act(async () => layout());
  await press();
  expect(label()).toBe("100%");
  await press();
  expect(label()).toBe("13%");
});

const heifPhoto: AssetSummary = { ...assets[0], path: "/a.hif", kind: "heif", extension: "hif" };
const translateX = () => parseFloat(host.querySelector<HTMLElement>(".loupe__image")!.style.transform.split("(")[1]);

it("does not rescan loaded photos when changing zoom or stage size", async () => {
  let reads = 0;
  const prefix = Array.from({ length: 10_000 }, (_, index) => ({
    ...assets[1], get id() { reads++; return String(index); },
  }));
  const photos = [...prefix, ...assets];
  await render(photos);
  reads = 0;
  await act(async () => layout());
  await press();
  await act(async () => layout(720));
  expect(reads).toBe(0);

  await press("ArrowRight");
  expect(useWorkspaceStore.getState().activeId).toBe("b");
  expect(readers.base.mock.calls.some(([asset]) => asset === assets[1])).toBe(true);
});

it("keeps a held photo's base in flight without promoting the first remaining result", async () => {
  const [a, b] = assets;
  const c = { ...b, id: "c", path: "/c.jpg" };
  const signal = readers.base.mock.calls[0][1];
  await render([c, b], { heldAsset: a, heldIndex: 50 });
  expect(signal.aborted).toBe(false);
  await render([], { heldAsset: a, heldIndex: 50 });
  await render([b, a, c]);
  expect(signal.aborted).toBe(false);
  expect(readers.base.mock.calls.filter(([, , priority]) => priority === "loupe").map(([file]) => file)).toEqual([a]);
});

it("uses the restored position for the first direction change after filtering", async () => {
  const [a, b] = assets;
  const c = { ...heifPhoto, id: "c", path: "/c.hif" };
  await render([b], { heldAsset: a, heldIndex: 0 });
  await render([b, c, a]);
  await press("ArrowLeft");
  await act(async () => readers.heif.mock.calls.at(-1)![0].onPresentationReady());
  expect(readers.predecode).toHaveBeenCalledExactlyOnceWith(b, expect.anything());
});

it.each(["missing", "stale"])("waits for a %s viewport position before preparing neighbors", async kind => {
  const b = assets[1];
  const photos = [heifPhoto, b];
  const viewport: ViewportAssets = {
    loaded: photos, remotePages: [], busy: false,
    request: vi.fn(), step: vi.fn(), range: vi.fn(), retry: vi.fn(),
    indexOf: () => kind === "missing" ? undefined : 0,
    at: index => [{ ...heifPhoto, sizeBytes: 2 }, b][index],
  };
  markBrowserImageReady(heifDisplayKey(heifPhoto, useWorkspaceStore.getState().displaySharpening),
    { width: 8192, height: 8192 });
  await render(photos, { viewport });
  await act(async () => readers.heif.mock.calls.at(-1)![0].onPresentationReady());
  expect(readers.predecode).not.toHaveBeenCalled();
  expect(readers.base.mock.calls.at(-1)?.[0]).toEqual(heifPhoto);
  expect(canPreloadBrowserImage({ width: 8192, height: 8193 })).toBe(false);
  await render(photos, { viewport: { ...viewport, indexOf: () => 0, at: index => index === 0 ? { ...heifPhoto } : photos[index] } });
  expect(readers.predecode).toHaveBeenCalledExactlyOnceWith(b, expect.anything());
});

async function showHeifBeforeDetails() {
  await render([heifPhoto, assets[1]]);
  await act(async () => {
    layout();
    readers.heif.mock.calls.at(-1)![0].onImageSize({ width: 6000, height: 4000 });
  });
}

it.each(["jpeg", "heif"])("applies Space immediately on %s and centers once when focus arrives", async kind => {
  if (kind === "heif") {
    await showHeifBeforeDetails();
    await press();
  } else {
    await press();
    await act(async () => {
      layout();
      acceptImageProjection({
        path: assets[0].path, sourceRevision: "same", stateRevision: 1, validAt: 1,
        level: "full", status: "ready", result: {
          kind: "original", renderLevel: "full", path: assets[0].path, width: 6000, height: 4000,
          resource: { resourceId: "full", url: "blob:full", mediaType: "image/jpeg" },
        },
      });
    });
    const photo = host.querySelector<HTMLImageElement>(".loupe__render .thumbnail__pending-image")!;
    Object.defineProperties(photo, { naturalWidth: { value: 6000 }, naturalHeight: { value: 4000 } });
    await act(async () => photo.dispatchEvent(new Event("load")));
  }
  expect(label()).toBe("20%");
  expect(translateX()).toBe(0);
  await act(async () => layout(700));
  const photo = kind === "heif" ? heifPhoto : assets[0];
  await details(photo);
  expect(label()).toBe("20%");
  expect(translateX()).toBeCloseTo(-120);
  await details(photo, 6000, 0.4);
  expect(translateX()).toBeCloseTo(-120);
});

it("centers late focus using the HEIF canvas that replaced a differently cropped thumbnail", async () => {
  markBrowserImageReady("blob:thumb", { width: 120, height: 120 });
  acceptImageProjection({
    path: heifPhoto.path, sourceRevision: "source", stateRevision: 1, validAt: 1,
    level: "thumbnail", status: "ready", result: {
      kind: "embedded", renderLevel: "thumbnail", path: "blob:thumb", width: 120, height: 120,
      geometry: { displaySize: { width: 4000, height: 4000 }, contentRect: { x: 0, y: 0, width: 120, height: 120 } },
    },
  });
  await showHeifBeforeDetails();
  await act(async () => readers.heif.mock.calls.at(-1)![0].onPresentationReady());
  await press();
  await details(heifPhoto);
  expect(translateX()).toBeCloseTo(-120);
});

it.each(["drag", "navigator", "pan", "wheel", "actual", "fit", "switch", "replace"])(
  "lets %s supersede the delayed Space focus", async action => {
    await showHeifBeforeDetails();
    await press();
    const stage = host.querySelector<HTMLElement>(".loupe__stage")!;
    if (action === "drag" || action === "navigator") {
      await act(async () => useWorkspaceStore.setState({ navigatorVisible: true }));
      const target = action === "drag" ? stage : host.querySelector<HTMLElement>(".loupe__navigator-image")!;
      target.setPointerCapture = vi.fn();
      if (target !== stage) target.getBoundingClientRect = () => new DOMRect(0, 0, 150, 100);
      await act(async () => {
        target.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, pointerId: 1 }));
        target.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, pointerId: 1, clientX: 10 }));
      });
      expect(translateX()).toBeCloseTo(action === "drag" ? 10 : -80);
    } else if (action === "pan") {
      await act(async () => stage.dispatchEvent(new WheelEvent("wheel", { deltaX: -50 })));
      expect(translateX()).toBe(50);
    } else if (action === "wheel") {
      await wheelZoom();
      expect(translateX()).toBeCloseTo(-100);
    } else if (action === "replace") {
      await render([{ ...heifPhoto, sizeBytes: 2 }, assets[1]]);
    } else if (action === "switch") {
      await press("ArrowRight");
    } else {
      bindPixelZoom();
      await press();
      await press(action === "fit" ? "0" : "1");
    }
    const before = translateX();
    await details(action === "replace" ? { ...heifPhoto, sizeBytes: 2 } : heifPhoto);
    await details(assets[1]);
    expect(translateX()).toBeCloseTo(before);
  },
);

it("ignores details from a previous size when a same-path replacement is waiting for Space", async () => {
  await act(async () => layout());
  await details(assets[0]);
  expect(label()).toBe("13%");
  const replacement = { ...assets[0], sizeBytes: 2 };
  await render([replacement, assets[1]]);
  await press();
  await details(assets[0], 6000, 0.4);
  expect(label()).toBe("—");
  expect(translateX()).toBe(0);
  await details(replacement, 3000, 0.6);
  expect(label()).toBe("100%");
  expect(translateX()).toBeCloseTo(-300);
});

it("resolves multiple early presses against the actual list of useful steps", async () => {
  await act(async () => layout());
  await press();
  await press();
  await details(assets[0]);
  expect(label()).toBe("100%");
  await press("ArrowRight");
  await press();
  await press();
  await details(assets[1], 3000);
  expect(label()).toBe("27%");
});

it("does not apply a pending cycle to another selection", async () => {
  await act(async () => layout());
  await press();
  await press("ArrowRight");
  await details(assets[0]);
  await details(assets[1]);
  expect(label()).toBe("13%");
});

it("lets Fit supersede a cycle before dimensions arrive", async () => {
  useWorkspaceStore.setState({ inputConfig: { path: "", issues: [], bindings: [{
    scope: "loupe", commands: ["loupe.fit"], repeat: false,
    input: { key: "0", ctrl: false, alt: false, shift: false, meta: false },
  }] } });
  await press();
  expect(directoryWarmupDelay()).toBeDefined();
  await press("0");
  expect(directoryWarmupDelay()).toBeUndefined();
  await details(assets[0]);
  await act(async () => layout());
  expect(label()).toBe("13%");
});

it("uses the last command when Actual and Space arrive before layout", async () => {
  useWorkspaceStore.setState({ inputConfig: { path: "", issues: [], bindings: [{
    scope: "loupe", commands: ["loupe.actual"], repeat: false,
    input: { key: "1", ctrl: false, alt: false, shift: false, meta: false },
  }] } });
  await press("1");
  await press();
  await press("1");
  await act(async () => layout());
  await details(assets[0]);
  expect(label()).toBe("100%");
  await press("ArrowRight");
  await press("1");
  await press();
  await details(assets[1]);
  expect(label()).toBe("13%");
});

it("never pre-fills the zoom editor from placeholder dimensions", async () => {
  await act(async () => layout());
  await act(async () => host.querySelector<HTMLButtonElement>(".loupe__zoom-label")!.click());
  const input = host.querySelector<HTMLInputElement>(".loupe__zoom-input input")!;
  expect(input.value).toBe("");
  expect(input.validity.rangeUnderflow).toBe(false);
  expect(Number(input.min)).toBeLessThanOrEqual(100);
});

it("applies a relative button step before the image size is known", async () => {
  await act(async () => layout());
  await act(async () => host.querySelector<HTMLButtonElement>('[title="zoomIn"]')!.click());
  await details(assets[0]);
  expect(host.querySelector<HTMLElement>(".loupe__render")!.style.width).toBe("1000px");
  expect(label()).toBe("17%");
});

async function wheelZoom(factor = 2, clientX = 544, clientY = 378) {
  useWorkspaceStore.setState({ loupeZoomSensitivity: 100 });
  const stage = host.querySelector<HTMLElement>(".loupe__stage")!;
  const wheel = new WheelEvent("wheel", {
    clientX, clientY, deltaY: -Math.log(factor) / 0.002, ctrlKey: true, cancelable: true,
  });
  await act(async () => stage.dispatchEvent(wheel));
  expect(wheel.defaultPrevented).toBe(true);
}

it.each([true, false])("keeps the wheel anchor when layout precedes input = %s", async measured => {
  if (measured) await act(async () => layout());
  await wheelZoom();
  if (!measured) await act(async () => layout());
  await details(assets[0]);
  expect(label()).toBe("27%");
  expect(host.querySelector<HTMLElement>(".loupe__image")!.style.transform).toContain("translate3d(-100px, -50px,");
});

function bindPixelZoom() {
  useWorkspaceStore.setState({ inputConfig: { path: "", issues: [], bindings: [
    { scope: "loupe", commands: ["loupe.actual"], repeat: false,
      input: { key: "1", ctrl: false, alt: false, shift: false, meta: false } },
    { scope: "loupe", commands: ["loupe.fit"], repeat: false,
      input: { key: "0", ctrl: false, alt: false, shift: false, meta: false } },
  ] } });
}

it.each([100, 73])("anchors wheel input after %i percent identically before and after source dimensions", async percent => {
  bindPixelZoom();
  await act(async () => layout());
  const zoom = async () => {
    if (percent === 100) await press("1");
    else {
      await act(async () => host.querySelector<HTMLButtonElement>(".loupe__zoom-label")!.click());
      const input = host.querySelector<HTMLInputElement>(".loupe__zoom-input input")!;
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, String(percent));
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => input.blur());
    }
    await wheelZoom();
  };
  const position = () => host.querySelector<HTMLElement>(".loupe__image")!.style.transform;
  await zoom();
  await details(assets[0]);
  const early = { label: label(), transform: position() };
  await press("0");
  await zoom();
  expect(label()).toBe(`${percent * 2}%`);
  expect(position()).toContain("translate3d(-100px, -50px,");
  expect(early).toEqual({ label: label(), transform: position() });
});

it("zooms a temporary thumbnail immediately and composes early gestures up to 400%", async () => {
  bindPixelZoom();
  await press("1");
  await wheelZoom();
  await act(async () => {
    layout();
    markBrowserImageReady("blob:thumb", { width: 510, height: 340 });
    acceptImageProjection({
      path: assets[0].path, sourceRevision: "same", stateRevision: 1, validAt: 1,
      level: "thumbnail", status: "ready", result: {
        kind: "embedded", renderLevel: "thumbnail", path: "blob:thumb", width: 510, height: 340,
      },
    });
  });
  const position = () => host.querySelector<HTMLElement>(".loupe__image")!.style.transform;
  expect(label()).toBe("—");
  expect(position()).toContain("translate3d(-100px, -50px,");
  await wheelZoom(4, 394, 353);
  await details(assets[0]);
  expect(label()).toBe("400%");
  expect(position()).toContain("translate3d(-150px, -125px,");
});

it.each(["0", "ArrowRight", "zoom-out"])("clears pending Actual and wheel input on %s", async key => {
  bindPixelZoom();
  await act(async () => layout());
  await press("1");
  await wheelZoom();
  if (key === "zoom-out") await wheelZoom(1 / 32);
  else await press(key);
  await details(assets[0]);
  await details(assets[1]);
  expect(label()).toBe("13%");
  expect(host.querySelector<HTMLElement>(".loupe__image")!.style.transform).toContain("translate3d(0px, 0px,");
});

it("bounds an early wheel gesture at 400% once the actual image size is known", async () => {
  await act(async () => layout());
  const stage = host.querySelector<HTMLElement>(".loupe__stage")!;
  await act(async () => stage.dispatchEvent(new WheelEvent("wheel", {
    clientX: 444, clientY: 328, deltaY: -5000, ctrlKey: true, cancelable: true,
  })));
  await details(assets[0], 1200);
  expect(label()).toBe("400%");
});

it.each(["wheel", "pinch", "pan", "actual"])("keeps the RAW point selected by %s when Full replaces the thumbnail", async input => {
  const raw = { ...assets[0], kind: "raw" as const, path: "/a.arw", extension: "arw" };
  await act(async () => {
    useWorkspaceStore.setState({ loupeZoomSensitivity: 100 });
    client.setQueryData(assetDetailsQueryKey(raw), { width: 4688, height: 7028 });
  });
  const publish = (level: "thumbnail" | "full", width: number, height: number) => {
    acceptImageProjection({
      path: raw.path, sourceRevision: "same", stateRevision: 1, validAt: 1,
      level, status: "ready", result: {
        kind: "embedded", renderLevel: level, path: raw.path, width, height,
        resource: { resourceId: level, url: "blob:" + level, mediaType: "image/jpeg" },
      },
    });
  };
  markBrowserImageReady("blob:thumbnail", { width: 341, height: 512 });
  publish("thumbnail", 341, 512);
  await render([raw]);
  await act(async () => layout());
  const stage = host.querySelector<HTMLElement>(".loupe__stage")!;
  const point = { clientX: 594, clientY: 228 };
  if (input === "actual") {
    bindPixelZoom();
    await press("1");
  }
  const factor = input === "actual" ? 2 : 12;
  await act(async () => {
    if (input === "pinch") {
      stage.dispatchEvent(new Event("gesturestart"));
      stage.dispatchEvent(Object.assign(new MouseEvent("gesturechange", point), { scale: 12 }));
    } else {
      stage.dispatchEvent(new WheelEvent("wheel", { ...point, deltaY: -Math.log(factor) / 0.002, ctrlKey: true }));
    }
  });
  if (input === "pan") await act(async () => stage.dispatchEvent(new WheelEvent("wheel", { deltaX: -50 })));
  const anchor = input === "pan" ? 0 : 150;
  const normalizedX = () => {
    const x = parseFloat(host.querySelector<HTMLElement>(".loupe__image")!.style.transform.split("(")[1]);
    const width = parseFloat(host.querySelector<HTMLElement>(".loupe__render")!.style.width);
    return (anchor - x) / width;
  };
  const before = normalizedX();
  if (input === "actual") expect(before).toBeCloseTo(300 / (2 * 4688), 5);
  else expect(before).toBeCloseTo((input === "pan" ? 1600 : 1800) / (12 * 600 * 341 / 512), 5);
  expect(directoryWarmupDelay()).toBeDefined();
  await act(async () => publish("full", 4672, 7008));
  const image = host.querySelector<HTMLImageElement>(".loupe__render .thumbnail__pending-image")!;
  Object.defineProperties(image, { naturalWidth: { value: 4672 }, naturalHeight: { value: 7008 } });
  await act(async () => image.dispatchEvent(new Event("load")));
  expect(directoryWarmupDelay()).toBeUndefined();
  if (input === "actual") {
    const width = parseFloat(host.querySelector<HTMLElement>(".loupe__render")!.style.width);
    expect(width).toBeCloseTo(2 * 4672);
    expect(Math.abs(normalizedX() - before) * width).toBeLessThan(1);
  } else expect(normalizedX()).toBeCloseTo(before, 5);
});

it.each([false, true])("does not clamp an early vertical anchor to the landscape placeholder (pan = %s)", async pan => {
  await act(async () => layout());
  await wheelZoom(1.25, 444, 488);
  if (pan) {
    const stage = host.querySelector<HTMLElement>(".loupe__stage")!;
    await act(async () => stage.dispatchEvent(new WheelEvent("wheel", { deltaX: -10 })));
  }
  await act(async () => {
    client.setQueryData(assetDetailsQueryKey(assets[0]), { width: 4000, height: 6000 });
    await new Promise(resolve => setTimeout(resolve, 0));
  });
  const translation = host.querySelector<HTMLElement>(".loupe__image")!.style.transform;
  expect(parseFloat(translation.split(",")[1])).toBeCloseTo(-40);
  expect(translateX()).toBe(0);
});

it.each([false, true])("accumulates early wheel pans only for the same selection (switch = %s)", async moved => {
  await wheelZoom(2, 444, 328);
  const stage = host.querySelector<HTMLElement>(".loupe__stage")!;
  const pan = (deltaX: number) => act(async () => stage.dispatchEvent(new WheelEvent("wheel", { deltaX })));
  await pan(-60);
  await pan(-30);
  if (moved) await press("ArrowRight");
  await act(async () => layout());
  await details(assets[moved ? 1 : 0]);
  expect(translateX()).toBe(moved ? 0 : 90);
  if (moved) return;
  await pan(-1000);
  expect(translateX()).toBe(356);
  await pan(20);
  expect(translateX()).toBe(336);
});

it("applies a button step to an early Actual target instead of the fitted placeholder", async () => {
  useWorkspaceStore.setState({ inputConfig: { path: "", issues: [], bindings: [{
    scope: "loupe", commands: ["loupe.actual"], repeat: false,
    input: { key: "1", ctrl: false, alt: false, shift: false, meta: false },
  }] } });
  await press("1");
  await act(async () => host.querySelector<HTMLButtonElement>('[title="zoomIn"]')!.click());
  await act(async () => layout());
  await details(assets[0]);
  expect(label()).toBe("125%");
});
