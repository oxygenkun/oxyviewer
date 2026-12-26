// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { editInputConfig } from "@/lib/api";
import { translate } from "@/lib/i18n";
import { DEFAULT_SHORTCUTS } from "@/lib/ui/shortcuts";
import { useWorkspaceStore } from "@/store";
import { ShortcutSettings } from "./ShortcutSettings";

vi.mock("@/lib/api", () => ({ editInputConfig: vi.fn() }));

let root: Root;
let host: HTMLDivElement;

const t = (key: Parameters<typeof translate>[1]) => translate("zh-CN", key);

const plain = (key: string) => ({ key, ctrl: false, alt: false, shift: false, meta: false });

const pressKey = async (key: string, init: KeyboardEventInit = {}) => {
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init }));
  });
};

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  window.localStorage.clear();
  useWorkspaceStore.setState({ inputConfig: undefined });
  useWorkspaceStore.getState().resetShortcuts();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root.render(<ShortcutSettings t={t} />));
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

const row = (actionLabel: string) =>
  [...host.querySelectorAll<HTMLElement>(".shortcut-settings__row")]
    .find((candidate) => candidate.querySelector(".shortcut-settings__action")?.textContent === actionLabel)!;

const slotButton = (actionLabel: string, slot: 0 | 1) =>
  row(actionLabel).querySelectorAll<HTMLButtonElement>(".shortcut-settings__keys")[slot];

const slotText = (actionLabel: string, slot: 0 | 1) => slotButton(actionLabel, slot).textContent;

const restoreButton = (actionLabel: string) =>
  row(actionLabel).querySelector<HTMLButtonElement>(".shortcut-settings__actions button")!;

const clickSlot = async (actionLabel: string, slot: 0 | 1) => {
  await act(async () => slotButton(actionLabel, slot).click());
};

it("lists the default bindings grouped by view", () => {
  const text = host.textContent;
  expect(text).toContain("Loupe 视图");
  expect(text).toContain("网格视图");
  expect(text).toContain("上一张");
  expect(text).toContain("选区下移");
  expect(text).toContain("设为 5 星");
  expect(text).toContain("切换蓝色标签");
  expect(slotText("上一张", 0)).toBe("←");
  expect(slotText("切换对焦区域", 0)).toBe("f");
  expect(slotText("重复上次标签（添加 / 取消）", 0)).toBe("Ctrl+t");
  expect(host.textContent).not.toContain("重新绑定");
});

it("shows both customizable slots per action", () => {
  expect(slotText("清除评分", 0)).toBe("0");
  expect(slotText("清除评分", 1)).toBe("`");
  expect(slotText("上一张", 1)).toBe("未设置");
});

it("rebinds a slot by clicking the key itself", async () => {
  await clickSlot("上一张", 1);
  expect(slotText("上一张", 1)).toBe("按下新快捷键…");

  await pressKey("k");
  expect(useWorkspaceStore.getState().shortcuts["loupe.previousAsset"]).toEqual([plain("arrowleft"), plain("k")]);
  expect(host.querySelector(".shortcut-settings__keys.is-listening")).toBeNull();
});

it("rebinds the first slot without touching the second", async () => {
  await clickSlot("清除评分", 0);
  await pressKey("j");
  expect(useWorkspaceStore.getState().shortcuts["marking.clearRating"]).toEqual([plain("j"), plain("`")]);
});

it("keeps listening through modifier presses and captures a modified side button", async () => {
  await clickSlot("上一张", 1);
  await pressKey("Control", { ctrlKey: true });
  expect(slotText("上一张", 1)).toBe("按下新快捷键…");
  const down = new MouseEvent("mousedown", { button: 3, ctrlKey: true, bubbles: true, cancelable: true });
  await act(async () => window.dispatchEvent(down));
  expect(down.defaultPrevented).toBe(true);
  expect(slotText("上一张", 1)).toBe("Ctrl+MBTN_BACK");
  expect(useWorkspaceStore.getState().shortcuts["loupe.previousAsset"][1]).toEqual({ ...plain("mbtn_back"), ctrl: true });
  const up = new MouseEvent("mouseup", { button: 3, cancelable: true });
  window.dispatchEvent(up);
  expect(up.defaultPrevented).toBe(true);
  window.dispatchEvent(new MouseEvent("auxclick", { button: 3, cancelable: true }));
});

it("records horizontal scrolling and checks mouse conflicts", async () => {
  await clickSlot("下一张", 1);
  const wheel = new WheelEvent("wheel", { deltaX: 120, bubbles: true, cancelable: true });
  await act(async () => window.dispatchEvent(wheel));
  expect(wheel.defaultPrevented).toBe(true);
  expect(slotText("下一张", 1)).toBe("WHEEL_RIGHT");
  await clickSlot("设为 1 星", 1);
  await act(async () => window.dispatchEvent(new WheelEvent("wheel", { deltaX: 120, cancelable: true })));
  expect(host.querySelector("[role=alert]")?.textContent).toContain("下一张");
  expect(useWorkspaceStore.getState().shortcuts["marking.rating1"][1]).toBeNull();
});

it("rebinds the repeat-tag shortcut and prevents conflicts in both views", async () => {
  await clickSlot("重复上次标签（添加 / 取消）", 0);
  await pressKey("y", { altKey: true });
  expect(useWorkspaceStore.getState().shortcuts["marking.repeatLastTag"][0]).toEqual({
    ...plain("y"), alt: true,
  });
  await clickSlot("选区左移", 0);
  await pressKey("y", { altKey: true });
  expect(host.querySelector("[role=alert]")?.textContent).toContain("重复上次标签");
});

it("clears a slot with Backspace", async () => {
  await clickSlot("清除评分", 1);
  await pressKey("Backspace");
  expect(useWorkspaceStore.getState().shortcuts["marking.clearRating"]).toEqual([plain("0"), null]);
  expect(slotText("清除评分", 1)).toBe("未设置");
  expect(host.querySelector("[role=alert]")).toBeNull();
});

it("cancels capture with Escape", async () => {
  await clickSlot("上一张", 0);
  await pressKey("Escape");
  expect(useWorkspaceStore.getState().shortcuts["loupe.previousAsset"]).toEqual(DEFAULT_SHORTCUTS["loupe.previousAsset"]);
  expect(host.querySelector(".shortcut-settings__keys.is-listening")).toBeNull();
});

it("rejects a binding that conflicts with another action", async () => {
  await clickSlot("上一张", 0);
  await pressKey("ArrowRight");
  expect(useWorkspaceStore.getState().shortcuts["loupe.previousAsset"]).toEqual(DEFAULT_SHORTCUTS["loupe.previousAsset"]);
  expect(host.querySelector("[role=alert]")?.textContent).toContain("下一张");
});

it("rejects using one key for both slots of an action", async () => {
  await clickSlot("清除评分", 0);
  await pressKey("`");
  expect(useWorkspaceStore.getState().shortcuts["marking.clearRating"]).toEqual(DEFAULT_SHORTCUTS["marking.clearRating"]);
  expect(host.querySelector("[role=alert]")?.textContent).toContain("两个键位");
});

it("allows grid and loupe actions to share a binding", async () => {
  await clickSlot("选区左移", 0);
  await pressKey("ArrowLeft");
  expect(useWorkspaceStore.getState().shortcuts["grid.moveLeft"][0]?.key).toBe("arrowleft");
  expect(host.querySelector("[role=alert]")).toBeNull();
});

it("restores one action to its defaults", async () => {
  await act(async () => useWorkspaceStore.getState().setShortcut("marking.clearRating", 0, plain("j")));
  await act(async () => useWorkspaceStore.getState().setShortcut("marking.clearRating", 1, null));
  expect(restoreButton("清除评分").disabled).toBe(false);
  await act(async () => restoreButton("清除评分").click());
  expect(useWorkspaceStore.getState().shortcuts["marking.clearRating"]).toEqual([plain("0"), plain("`")]);
  expect(restoreButton("清除评分").disabled).toBe(true);
});

it("resets all bindings to defaults", async () => {
  await act(async () => useWorkspaceStore.getState().setShortcut("loupe.nextAsset", 1, plain("j")));
  const resetAll = [...host.querySelectorAll<HTMLButtonElement>("button")]
    .find((button) => button.textContent?.includes("全部恢复默认"))!;
  await act(async () => resetAll.click());
  expect(useWorkspaceStore.getState().shortcuts).toEqual(DEFAULT_SHORTCUTS);
});

it("shows the file path, valid sequences and line errors separately from the saved slots", async () => {
  await act(async () => useWorkspaceStore.setState({
    inputConfig: {
      path: "/test/input.toml", issues: ["input.toml:7:9: unknown command"],
      bindings: [
        { input: plain("v"), scope: "loupe", commands: ["marking.rating5", "loupe.nextAsset"], repeat: false },
        { input: plain("space"), scope: "loupe", commands: [], repeat: false },
      ],
    },
  }));
  expect(host.textContent).toContain("/test/input.toml");
  expect(host.querySelector("summary")?.textContent).toBe("input.toml (2)");
  expect(host.querySelector("details")?.textContent).toContain("[loupe] Space → 已禁用");
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("input.toml:7:9: unknown command");
  expect(host.textContent).toContain("当前快捷键保持不变");
  expect(host.querySelector("details")?.textContent).toContain("[loupe] v → marking.rating5 → loupe.nextAsset");
  await act(async () => useWorkspaceStore.setState({
    inputConfig: { path: "/test/input.toml", issues: [], bindings: [] },
  }));
  expect(host.querySelector('[role="alert"]')).toBeNull();
  expect(host.querySelector("details")).toBeNull();
  expect(slotText("设为 5 星", 0)).toBe("5");
});

it("opens the profile file even with invalid TOML and allows retry after a launch error", async () => {
  const edit = () => [...host.querySelectorAll("button")].find(b => b.textContent?.includes("编辑 input.toml"));
  expect(edit()).toBeUndefined();
  await act(async () => useWorkspaceStore.setState({
    inputConfig: { path: "/test/input.toml", bindings: [], issues: ["input.toml:3:8: unknown command"] },
  }));
  vi.mocked(editInputConfig).mockRejectedValueOnce("Permission denied").mockResolvedValueOnce(undefined);
  await act(async () => edit()!.click());
  expect(editInputConfig).toHaveBeenCalledExactlyOnceWith();
  expect(host.textContent).toContain("无法打开 input.toml · Permission denied");
  expect(edit()!.disabled).toBe(false);
  await act(async () => edit()!.click());
  expect(host.textContent).not.toContain("Permission denied");
  expect(host.textContent).toContain("input.toml:3:8");
});
