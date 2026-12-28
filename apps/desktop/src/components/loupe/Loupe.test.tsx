// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useWorkspaceStore } from "@/store";
import type { AssetSummary } from "@/types";
import { Loupe } from "./Loupe";

vi.mock("@/lib/api", () => ({ getAssetDetails: () => new Promise(() => {}) }));
vi.mock("@/components/browsing/Filmstrip", () => ({ Filmstrip: () => null }));
vi.mock("@/components/people/GlobalPersonBoxes", () => ({ GlobalPersonBoxes: () => null }));
vi.mock("./LoupePredecoder", () => ({ LoupePredecoder: () => null }));
vi.mock("@/components/browsing/Thumbnail", () => ({ Thumbnail: () => null }));

const assets: AssetSummary[] = ["a", "b"].map(id => ({
  id, name: id + ".jpg", path: "/" + id + ".jpg", kind: "jpeg", extension: "jpg",
  sizeBytes: 1, modifiedAtMs: 1, hasSidecar: false,
}));
let root: Root;
let client: QueryClient;
let host: HTMLDivElement;
let layout: (width?: number) => void;
const label = () => host.querySelector(".loupe__zoom-label")?.textContent;
const press = (key = " ") => act(async () => {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
  window.dispatchEvent(event);
  expect(event.defaultPrevented).toBe(true);
});
const details = (id: string, width = 6000) => act(async () => {
  const height = width * 2 / 3;
  client.setQueryData(["asset-details", id], {
    width, height, focusInfo: { coordinateWidth: width, coordinateHeight: height,
      regions: [{ centerX: width * 0.6, centerY: height / 2 }] },
  });
  await new Promise(resolve => setTimeout(resolve, 0));
});

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", class {
    constructor(private notify: (entries: unknown[]) => void) {}
    observe(stage: HTMLElement) {
      stage.getBoundingClientRect = () => new DOMRect(0, 0, 888, 656);
      layout = (width = 800) => this.notify([{ contentRect: { width, height: 600 } }]);
    }
    disconnect() {}
  });
  useWorkspaceStore.setState({ inputConfig: undefined, view: "loupe", activeId: "a", navigatorVisible: false, loupeMetadataVisible: false });
  client = new QueryClient();
  host = document.createElement("div");
  root = createRoot(host);
  await act(async () => root.render(<QueryClientProvider client={client}>
    <Loupe assets={assets} total={2} fetchNextPage={vi.fn()} hasNextPage={false} isFetchingNextPage={false}
      onAssetContextMenu={vi.fn()} onAssetDrag={vi.fn()} t={key => key} />
  </QueryClientProvider>));
});

afterEach(async () => {
  await act(async () => root.unmount());
  client.clear();
  vi.unstubAllGlobals();
});

it("applies Space at the shooting focus after layout and source dimensions arrive", async () => {
  await press();
  await act(async () => layout());
  expect(label()).toBe("—");
  await details("a");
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

it("resolves multiple early presses against the actual list of useful steps", async () => {
  await act(async () => layout());
  await press();
  await press();
  await details("a");
  expect(label()).toBe("100%");
  await press("ArrowRight");
  await press();
  await press();
  await details("b", 3000);
  expect(label()).toBe("27%");
});

it("does not apply a pending cycle to another selection", async () => {
  await act(async () => layout());
  await press();
  await press("ArrowRight");
  await details("a");
  await details("b");
  expect(label()).toBe("13%");
});

it("lets Fit supersede a cycle before dimensions arrive", async () => {
  useWorkspaceStore.setState({ inputConfig: { path: "", issues: [], bindings: [{
    scope: "loupe", commands: ["loupe.fit"], repeat: false,
    input: { key: "0", ctrl: false, alt: false, shift: false, meta: false },
  }] } });
  await press();
  await press("0");
  await details("a");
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
  await details("a");
  expect(label()).toBe("100%");
  await press("ArrowRight");
  await press("1");
  await press();
  await details("b");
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
