// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { checkForUpdates } from "@/lib/api";
import { loadAutoCheckUpdates, saveFolderOnboarding } from "@/lib/browse/workspacePersistence";
import { useWorkspaceStore } from "@/store";
import { App } from "./App";

vi.mock("@/lib/api", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/lib/api")>(),
  isTauri: () => true,
  checkForUpdates: vi.fn(),
}));

const release = {
  currentVersion: "0.2.2",
  latestVersion: "0.3.0",
  releaseUrl: "https://github.com/oxygenkun/oxyviewer/releases/tag/v0.3.0",
  updateAvailable: true,
};

let host: HTMLDivElement;
let root: Root;
let client: QueryClient;
let initialState: ReturnType<typeof useWorkspaceStore.getState>;

const advance = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
const click = (selector: string) => act(async () => host.querySelector<HTMLElement>(selector)!.click());
const updateDot = () => host.querySelector(".sidebar__update-dot");
const aboutBadge = () => host.querySelector("#settings-tab-about .settings-panel__update-badge");

beforeEach(async () => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", class {
    observe() {}
    disconnect() {}
  });
  vi.mocked(checkForUpdates).mockReset().mockResolvedValue(release);
  localStorage.clear();
  saveFolderOnboarding("done");
  initialState = useWorkspaceStore.getState();
  useWorkspaceStore.setState({ autoCheckUpdates: loadAutoCheckUpdates(), settingsOpen: false, locale: "zh-CN" });
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () => root.render(
    <StrictMode><QueryClientProvider client={client}><App /></QueryClientProvider></StrictMode>,
  ));
});

afterEach(async () => {
  await act(async () => root.unmount());
  client.clear();
  host.remove();
  useWorkspaceStore.setState(initialState);
  localStorage.clear();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it("checks once at startup after one minute and shows the release in both settings indicators", async () => {
  await advance(59_999);
  expect(checkForUpdates).not.toHaveBeenCalled();
  expect(updateDot()).toBeNull();

  await advance(1);
  expect(checkForUpdates).toHaveBeenCalledTimes(1);
  await advance(20);
  expect(updateDot()).not.toBeNull();

  await click(".sidebar__bottom-btn");
  expect(aboutBadge()?.textContent).toBe("可更新");
  await click("#settings-tab-about");
  expect(host.textContent).toContain("发现新版本 0.3.0");
  expect(host.textContent).toContain("打开发布页");
  expect(host.querySelector<HTMLInputElement>('[role="switch"]')?.checked).toBe(true);

  await advance(60_000);
  expect(checkForUpdates).toHaveBeenCalledTimes(1);

  vi.mocked(checkForUpdates).mockResolvedValue({ ...release, updateAvailable: false });
  await click(".about-settings__version > button");
  await advance(20);
  expect(updateDot()).toBeNull();
  expect(aboutBadge()).toBeNull();
  expect(host.textContent).toContain("已是最新版本");
});

it("persists turning automatic checks off and still allows a manual check", async () => {
  await click(".sidebar__bottom-btn");
  await click("#settings-tab-about");
  await click('[role="switch"]');
  expect(loadAutoCheckUpdates()).toBe(false);

  await advance(60_020);
  expect(checkForUpdates).not.toHaveBeenCalled();
  expect(aboutBadge()).toBeNull();

  await click(".about-settings__version > button");
  await advance(20);
  expect(checkForUpdates).toHaveBeenCalledTimes(1);
  expect(aboutBadge()?.textContent).toBe("可更新");
});

it("keeps a failed automatic check quiet and allows retrying in About", async () => {
  vi.mocked(checkForUpdates).mockRejectedValueOnce("startup request timed out");
  await advance(60_020);
  expect(checkForUpdates).toHaveBeenCalledTimes(1);
  expect(updateDot()).toBeNull();

  await click(".sidebar__bottom-btn");
  await click("#settings-tab-about");
  expect(host.textContent).not.toContain("startup request timed out");
  await click(".about-settings__version > button");
  await advance(20);
  expect(checkForUpdates).toHaveBeenCalledTimes(2);
  expect(aboutBadge()?.textContent).toBe("可更新");
});
