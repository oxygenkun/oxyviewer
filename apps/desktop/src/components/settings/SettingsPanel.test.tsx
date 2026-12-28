// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { translate } from "@/lib/i18n";
import { loadLoupeWheelZoom, loadLoupeZoomSensitivity, loadPeopleModuleVisible, loadVideoControlsAutoHide, loadVideoControlsOpacity } from "@/lib/browse/workspacePersistence";
import { useWorkspaceStore } from "@/store";
import { SettingsPanel } from "./SettingsPanel";

vi.mock("./ExternalAppsSettings", () => ({
  ExternalAppsSettings: () => <div data-testid="external-apps">external applications</div>,
}));
vi.mock("./RawDecoderPanel", () => ({
  RawDecoderPanel: () => <div data-testid="raw-decoder">RAW decoder</div>,
}));
vi.mock("@/lib/api", () => ({
  checkForUpdates: vi.fn(),
  chooseCacheParent: vi.fn().mockResolvedValue(null),
  clearPreviewCache: vi.fn(),
  getAppInfo: vi.fn().mockResolvedValue({
    name: "OxyViewer",
    version: "0.1.1",
    repositoryUrl: "https://github.com/oxygenkun/oxyviewer",
    author: "oxygenkun",
    license: "AGPL-3.0-only",
  }),
  getCacheSettings: vi.fn().mockResolvedValue({
    location: "C:\\cache",
    defaultLocation: "C:\\cache",
    customParent: null,
    isCustomLocation: false,
    maxSizeBytes: 10 * 1024 ** 3,
    usedSizeBytes: 2 * 1024 ** 3,
  }),
  getHeifCapabilities: vi.fn().mockResolvedValue([]),
  openAboutLink: vi.fn().mockResolvedValue(undefined),
  updateCacheSettings: vi.fn(),
}));

let root: Root;
let host: HTMLDivElement;
let client: QueryClient;

const clickTab = async (label: string) => {
  const tab = [...host.querySelectorAll<HTMLButtonElement>("[role=tab]")]
    .find((button) => button.textContent?.includes(label));
  await act(async () => tab!.click());
  // Settings modules load their own queries; give the first resolution a tick.
  await act(async () => new Promise((resolve) => setTimeout(resolve, 20)));
};

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  window.localStorage.clear();
  useWorkspaceStore.setState({
    settingsOpen: true,
    settingsSection: "general",
    locale: "zh-CN",
    peopleModuleVisible: loadPeopleModuleVisible(),
    sidebarMode: "browse",
    loupeWheelZoom: loadLoupeWheelZoom(),
    videoControlsAutoHide: loadVideoControlsAutoHide(),
    videoControlsOpacity: loadVideoControlsOpacity(),
  });
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () => root.render(
    <QueryClientProvider client={client}>
      <SettingsPanel t={(key) => translate("zh-CN", key)} onResetFolderGuide={vi.fn()} />
    </QueryClientProvider>,
  ));
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  client.clear();
  vi.unstubAllGlobals();
});

it("separates settings into tabs and renders only the selected module", async () => {
  expect(host.querySelectorAll("[role=tab]")).toHaveLength(6);
  // Tab labels are single-line: the description only belongs to the panel heading.
  expect(host.querySelectorAll("[role=tab] small")).toHaveLength(0);
  expect(host.querySelector('[role=tab][aria-selected="true"]')?.textContent).toContain("常规");
  expect(host.querySelector("[role=tabpanel]")?.textContent).toContain("语言");

  await clickTab("显示");
  expect(useWorkspaceStore.getState().settingsSection).toBe("display");
  expect(host.querySelector("[role=tabpanel]")?.textContent).toContain("评分与颜色标签");
  expect(host.querySelector("[role=tabpanel]")?.textContent).not.toContain("UI 文字大小");

  await clickTab("媒体与缓存");
  expect(host.querySelector("[role=tabpanel]")?.textContent).toContain("预览缓存");
  expect(host.querySelector('[data-testid="raw-decoder"]')).not.toBeNull();

  await clickTab("外部应用");
  expect(host.querySelector('[data-testid="external-apps"]')).not.toBeNull();

  await clickTab("快捷键");
  expect(host.querySelector("[role=tabpanel]")?.textContent).toContain("键盘与鼠标快捷键");

  await clickTab("关于");
  expect(useWorkspaceStore.getState().settingsSection).toBe("about");
  expect(host.querySelector("[role=tabpanel]")?.textContent).toContain("0.1.1");
  expect(host.querySelector("[role=tabpanel]")?.textContent).toContain("检查更新");
  // The running version is stated once, with the update check beside it.
  expect((host.querySelector("[role=tabpanel]")?.textContent ?? "").split("0.1.1")).toHaveLength(2);
  expect(host.querySelectorAll(".about-settings__version > button")).toHaveLength(1);
});

it("opens directly on the external applications tab", async () => {
  await act(async () => useWorkspaceStore.getState().openSettings("externalApps"));
  expect(host.querySelector('[role=tab][aria-selected="true"]')?.textContent).toContain("外部应用");
  expect(host.querySelector('[data-testid="external-apps"]')).not.toBeNull();
});

it("contains keyboard focus and navigates settings tabs with arrow keys", async () => {
  const dialog = host.querySelector<HTMLElement>('[role="dialog"]')!;
  expect(dialog.contains(document.activeElement)).toBe(true);
  expect(document.getElementById(dialog.getAttribute("aria-labelledby")!)?.textContent).toBe("设置");
  expect(document.getElementById(dialog.getAttribute("aria-describedby")!)?.textContent).toBeTruthy();
  const first = host.querySelector<HTMLButtonElement>('[role="tab"]')!;
  first.focus();
  await act(async () => first.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true })));
  expect(document.activeElement?.textContent).toBe("显示");
  expect(useWorkspaceStore.getState().settingsSection).toBe("display");

  const buttons = dialog.querySelectorAll<HTMLButtonElement>('button:not(:disabled):not([tabindex="-1"])');
  buttons[buttons.length - 1].focus();
  await act(async () => document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })));
  expect(document.activeElement).toBe(buttons[0]);
  await act(async () => document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
  expect(useWorkspaceStore.getState().settingsOpen).toBe(false);
});

it("shows the experimental people option disabled by default", () => {
  const toggle = [...host.querySelectorAll<HTMLButtonElement>("button")]
    .find((button) => button.textContent === "显示人物模块（实验性）")!;
  expect(toggle.getAttribute("aria-pressed")).toBe("false");
  expect(useWorkspaceStore.getState().sidebarMode).toBe("browse");
});

it("hides the active people module, persists the choice, and requires explicit re-entry", async () => {
  await act(async () => {
    useWorkspaceStore.getState().setPeopleModuleVisible(true);
    useWorkspaceStore.getState().setSidebarMode("people");
  });
  const toggle = [...host.querySelectorAll<HTMLButtonElement>("button")]
    .find((button) => button.textContent === "显示人物模块（实验性）")!;
  expect(toggle.getAttribute("aria-pressed")).toBe("true");

  await act(async () => toggle.click());
  expect(toggle.getAttribute("aria-pressed")).toBe("false");
  expect(useWorkspaceStore.getState()).toMatchObject({ peopleModuleVisible: false, sidebarMode: "browse" });
  expect(loadPeopleModuleVisible()).toBe(false);
  // A delayed navigation must not reopen a module that was hidden meanwhile.
  await act(async () => useWorkspaceStore.getState().setSidebarMode("people"));
  expect(useWorkspaceStore.getState().sidebarMode).toBe("browse");

  await act(async () => toggle.click());
  expect(loadPeopleModuleVisible()).toBe(true);
  expect(useWorkspaceStore.getState()).toMatchObject({ peopleModuleVisible: true, sidebarMode: "browse" });
  await act(async () => useWorkspaceStore.getState().setSidebarMode("people"));
  expect(useWorkspaceStore.getState().sidebarMode).toBe("people");
});

it("persists and bounds the full-image predecode limit, including disabling it", async () => {
  await clickTab("媒体");
  const { loadFullPredecodeCount } = await import("@/lib/browse/workspacePersistence");
  await act(async () => useWorkspaceStore.getState().setFullPredecodeCount(4));
  expect(document.querySelector<HTMLInputElement>("#full-predecode-count")?.value).toBe("4");
  expect(loadFullPredecodeCount()).toBe(4);
  await act(async () => useWorkspaceStore.getState().setFullPredecodeCount(0));
  expect(loadFullPredecodeCount()).toBe(0);
  await act(async () => useWorkspaceStore.getState().setFullPredecodeCount(999));
  expect(loadFullPredecodeCount()).toBe(20);
  await act(async () => useWorkspaceStore.getState().setFullPredecodeCount(2));
});

it("updates and persists trackpad zoom sensitivity from the Display slider", async () => {
  await clickTab("显示");
  const slider = host.querySelector<HTMLInputElement>("#loupe-zoom-sensitivity")!;
  expect(slider.value).toBe("200");
  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    setValue.call(slider, "275");
    slider.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(slider.getAttribute("aria-valuetext")).toBe("275%");
  expect(useWorkspaceStore.getState().loupeZoomSensitivity).toBe(275);
  expect(loadLoupeZoomSensitivity()).toBe(275);
  await act(async () => useWorkspaceStore.getState().setLoupeZoomSensitivity(Infinity));
  expect(loadLoupeZoomSensitivity()).toBe(200);
});

it("enables direct wheel zoom by default and persists changes from Display settings", async () => {
  await clickTab("显示");
  const toggle = [...host.querySelectorAll<HTMLButtonElement>("button")]
    .find((button) => button.textContent === "直接滚轮缩放")!;
  expect(toggle.getAttribute("aria-pressed")).toBe("true");
  expect(loadLoupeWheelZoom()).toBe(true);

  await act(async () => toggle.click());
  expect(toggle.getAttribute("aria-pressed")).toBe("false");
  expect(useWorkspaceStore.getState().loupeWheelZoom).toBe(false);
  expect(loadLoupeWheelZoom()).toBe(false);

  await act(async () => toggle.click());
  expect(toggle.getAttribute("aria-pressed")).toBe("true");
  expect(useWorkspaceStore.getState().loupeWheelZoom).toBe(true);
  expect(loadLoupeWheelZoom()).toBe(true);
});

it("persists auto-hide separately from the photo controls in Display settings", async () => {
  await clickTab("显示");
  const toggle = [...host.querySelectorAll<HTMLButtonElement>("button")]
    .find((button) => button.textContent === "自动隐藏视频控制栏")!;
  expect(toggle.getAttribute("aria-pressed")).toBe("true");
  await act(async () => toggle.click());
  expect(useWorkspaceStore.getState().videoControlsAutoHide).toBe(false);
  expect(loadVideoControlsAutoHide()).toBe(false);
  expect(loadLoupeWheelZoom()).toBe(true);
  await act(async () => toggle.click());
  expect(loadVideoControlsAutoHide()).toBe(true);
});

it("persists video opacity with auto-hide disabled and keeps controls discoverable", async () => {
  await clickTab("显示");
  const slider = host.querySelector<HTMLInputElement>("#video-controls-opacity")!;
  expect(slider.value).toBe("80");
  await act(async () => useWorkspaceStore.getState().setVideoControlsAutoHide(false));
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(slider, "63");
    slider.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(slider.getAttribute("aria-valuetext")).toBe("63%");
  expect(loadVideoControlsOpacity()).toBe(63);
  expect(loadVideoControlsAutoHide()).toBe(false);
  for (const [input, expected] of [[0, 10], [110, 100], [NaN, 80]]) {
    await act(async () => useWorkspaceStore.getState().setVideoControlsOpacity(input));
    expect(loadVideoControlsOpacity()).toBe(expected);
  }
});
