// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { useWorkspaceStore } from "@/store";
import { PerfHarness } from "./PerfHarness";

it.each([
  ["filmstrip-scroll", "loupe"],
  ["grid-scroll", "grid"],
])("chooses the %s surface before the first page can mount", async (resourceStress, expected) => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const root = createRoot(document.createElement("div"));
  const views: string[] = [];
  try {
    await act(async () => root.render(
      <PerfHarness
        scenario={{
          name: "scroll", resourceStress, folder: "/photos", reportPath: "scroll.json",
          expectedAssets: null, selectName: null, enterLoupe: null, scrollToEnd: false,
          awaitMarks: ["resource:stress-complete"], timeoutMs: null,
        }}
        assets={[]}
        assetsLoading
        onOpenPath={async () => { views.push(useWorkspaceStore.getState().view); }}
      />,
    ));
    expect(views).toEqual([expected]);
  } finally {
    await act(async () => root.unmount());
    useWorkspaceStore.getState().setView("grid");
    vi.unstubAllGlobals();
  }
});
