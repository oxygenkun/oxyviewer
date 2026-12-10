// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { translate } from "@/lib/i18n";
import type { TagScanStatus } from "@/types";
import { TagBrowseBreadcrumbs, TagScanControls } from "./TagBrowseControls";

it("renders only the navigable tag and directory path in the breadcrumb row", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  const root = createRoot(host);
  const t = (key: Parameters<typeof translate>[1]) => translate("zh-CN", key);
  const show = vi.fn();
  const render = (directory?: string) => act(async () => root.render(
    <TagBrowseBreadcrumbs t={t} browse={{
      root: "/photos", directory, tag: undefined, tagKey: null, show,
    }} />,
  ));

  try {
    await render();
    expect(host.querySelector('nav [aria-current="page"]')?.textContent).toBe(t("allTags"));

    await render("/photos/trips");
    expect([...host.querySelectorAll("nav button")].map((button) => button.textContent))
      .toEqual([t("allTags"), "photos", "trips"]);
    expect(host.querySelector('nav [aria-current="page"]')?.getAttribute("title")).toBe("/photos/trips");
    await act(async () => host.querySelector<HTMLButtonElement>('button[title="/photos"]')!.click());
    expect(show).toHaveBeenCalledWith({ path: "/photos", root: "/photos" });
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("shows one photo count for the active scan phase", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const client = new QueryClient();
  const host = document.createElement("div");
  const root = createRoot(host);
  const render = (scan: TagScanStatus) => act(async () => root.render(
    <QueryClientProvider client={client}>
      <TagScanControls browse={{ scan, tree: undefined }} t={(key) => translate("zh-CN", key)} />
    </QueryClientProvider>,
  ));
  const progress = () => host.querySelector('[role="status"]')?.textContent;
  const scan = { running: true, paused: false, cancelled: false, readingEmbedded: false, processed: 8, failed: 0 };

  try {
    await render(scan);
    expect(progress()).toBe("正在扫描 XMP已扫描 8 张");
    await render({ ...scan, readingEmbedded: true, processed: 2, failed: 1 });
    expect(progress()).toBe("正在读取内嵌元数据已扫描 2 张 · 失败 1");
    await render({ ...scan, paused: true, readingEmbedded: true, processed: 2, failed: 1 });
    expect(progress()).toBe("扫描已暂停已扫描 2 张 · 失败 1");
    expect([...host.querySelectorAll("button")].map((button) => button.textContent)).toEqual(["继续", "取消"]);
  } finally {
    await act(async () => root.unmount());
    client.clear();
    vi.unstubAllGlobals();
  }
});
