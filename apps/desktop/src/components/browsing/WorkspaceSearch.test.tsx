// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { WorkspaceSearch } from "./WorkspaceSearch";
import { useWorkspaceStore } from "@/store";
import type { CustomTag } from "@/types";

let client: QueryClient;
let root: Root;
let host: HTMLDivElement;
const original: CustomTag[] = [{ id: 1, name: "Family", path: "People|Family", sortOrder: 0 }];
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  client = new QueryClient({ defaultOptions: { queries: { staleTime: Infinity, retry: false } } });
  client.setQueryData(["custom-tags"], original);
  useWorkspaceStore.setState({ search: "", searchScope: "folder", sidebarMode: "browse", tagIds: [1], tagMatch: "all" });
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  await act(async () => root.render(<QueryClientProvider client={client}><WorkspaceSearch t={(key) => key} /></QueryClientProvider>));
});
afterEach(async () => { await act(async () => root.unmount()); host.remove(); client.clear(); vi.unstubAllGlobals(); });
async function updateTags(tags: CustomTag[]) {
  await act(async () => { client.setQueryData(["custom-tags"], tags); await new Promise((resolve) => setTimeout(resolve, 10)); });
}
it("keeps IDs on rename/move and removes tokens only after a successful deletion refresh", async () => {
  expect(host.textContent).toContain("People › Family");
  await updateTags([{ ...original[0], name: "Friends", path: "Travel|Friends" }]);
  expect(useWorkspaceStore.getState().tagIds).toEqual([1]);
  expect(host.textContent).toContain("Travel › Friends");
  await updateTags([]);
  expect(useWorkspaceStore.getState().tagIds).toEqual([]);
});
it("clears temporary completion when the workspace clear action fires", async () => {
  const input = host.querySelector("input")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "#Family");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(useWorkspaceStore.getState().search).toBe("");
  expect(input.value).toBe("#Family");
  await act(async () => useWorkspaceStore.getState().clearSearch());
  expect(input.value).toBe("");
  expect(useWorkspaceStore.getState().tagIds).toEqual([]);
});

it("switches folder scope without clearing the current text or tag", async () => {
  await act(async () => useWorkspaceStore.setState({ search: "coast", searchScope: "folder", sidebarMode: "browse" }));
  const input = host.querySelector("input")!;
  await act(async () => input.focus());
  const buttons = host.querySelectorAll<HTMLButtonElement>('[aria-label="searchScope"] button');
  expect(buttons[0].getAttribute("aria-pressed")).toBe("true");
  await act(async () => buttons[1].click());
  expect(useWorkspaceStore.getState()).toMatchObject({ searchScope: "subtree", search: "coast", tagIds: [1] });
  expect(buttons[1].getAttribute("aria-pressed")).toBe("true");
  await act(async () => buttons[2].click());
  expect(useWorkspaceStore.getState().searchScope).toBe("root");
});

it("returns focus on Escape and keeps the active scope visible only in browsing", async () => {
  const input = host.querySelector("input")!;
  await act(async () => input.focus());
  const button = host.querySelectorAll<HTMLButtonElement>('[aria-label="searchScope"] button')[1];
  await act(async () => { button.focus(); button.click(); });
  await act(async () => button.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  expect(document.activeElement).toBe(input);
  expect(input.getAttribute("aria-expanded")).toBe("false");
  expect(input.getAttribute("aria-description")).toBe("searchSubtree");
  expect(host.textContent).toContain("searchSubtree");
  await act(async () => useWorkspaceStore.setState({ sidebarMode: "people" }));
  expect(input.hasAttribute("aria-description")).toBe(false);
  expect(host.textContent).not.toContain("searchSubtree");
});

async function typeSearch(text: string) {
  const input = host.querySelector("input")!;
  await act(async () => {
    input.focus();
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  return input;
}

it("keeps rapid filename edits local, commits only the last one and submits immediately with Enter", async () => {
  await act(async () => useWorkspaceStore.setState({ searchScope: "subtree" }));
  vi.useFakeTimers();
  const changes: string[] = [];
  const stop = useWorkspaceStore.subscribe(({ search }, previous) => {
    if (search !== previous.search) changes.push(search);
  });
  try {
    for (const text of ["c", "co", "coa", "coast"]) {
      expect((await typeSearch(text)).value).toBe(text);
      await act(async () => vi.advanceTimersByTimeAsync(50));
    }
    expect(changes).toEqual([]);
    await act(async () => vi.advanceTimersByTimeAsync(100));
    expect(changes).toEqual(["coast"]);
    const input = await typeSearch("coastline");
    await act(async () => input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    expect(input.getAttribute("aria-expanded")).toBe("false");
    expect(changes).toEqual(["coast", "coastline"]);
    await typeSearch("");
    expect(useWorkspaceStore.getState().search).toBe("");
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("commits the draft on scope change and never revives it after clear or tag completion", async () => {
  vi.useFakeTimers();
  try {
    await typeSearch("local");
    expect(useWorkspaceStore.getState().search).toBe("local");
    await act(async () => useWorkspaceStore.setState({ searchScope: "root" }));
    await typeSearch("coast");
    const scope = host.querySelectorAll<HTMLButtonElement>('[aria-label="searchScope"] button')[1];
    await act(async () => scope.click());
    expect(useWorkspaceStore.getState()).toMatchObject({ search: "coast", searchScope: "subtree" });
    await typeSearch("obsolete");
    await act(async () => useWorkspaceStore.getState().clearSearch());
    await act(async () => vi.advanceTimersByTimeAsync(300));
    expect(useWorkspaceStore.getState().search).toBe("");
    const input = await typeSearch("portrait #fam");
    await act(async () => host.querySelector<HTMLElement>('[role="option"]')!.click());
    expect(input.value).toBe("portrait");
    expect(useWorkspaceStore.getState()).toMatchObject({ search: "portrait", tagIds: [1] });
    await typeSearch("sunset");
    await act(async () => input.blur());
    expect(useWorkspaceStore.getState().search).toBe("sunset");
  } finally {
    vi.useRealTimers();
  }
});
