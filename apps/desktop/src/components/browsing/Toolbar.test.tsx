// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { useWorkspaceStore } from "@/store";
import { Toolbar } from "./Toolbar";

it("cycles the button left of the stars without clearing the rating", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const initial = useWorkspaceStore.getState();
  const client = new QueryClient();
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    useWorkspaceStore.setState({ tagPresence: "all", minimumRating: 3 });
    await act(async () => root.render(
      <QueryClientProvider client={client}>
        <Toolbar total={10} t={key => key} />
      </QueryClientProvider>,
    ));
    const button = host.querySelector(".filterbar__rating")!.previousElementSibling as HTMLButtonElement;
    expect(button.getAttribute("aria-label")).toBe("tagPresenceAll");
    for (const [mode, label] of [
      ["tagged", "tagPresenceTagged"],
      ["untagged", "tagPresenceUntagged"],
      ["all", "tagPresenceAll"],
    ]) {
      await act(async () => button.click());
      expect(button.getAttribute("aria-label")).toBe(label);
      expect(button.getAttribute("aria-pressed")).toBe(String(mode !== "all"));
      expect(useWorkspaceStore.getState()).toMatchObject({ tagPresence: mode, minimumRating: 3 });
    }
  } finally {
    await act(async () => root.unmount());
    useWorkspaceStore.setState(initial);
    client.clear();
    vi.unstubAllGlobals();
  }
});
