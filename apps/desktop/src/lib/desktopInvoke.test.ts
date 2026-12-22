import { invoke as native } from "@tauri-apps/api/core";
import { expect, expectTypeOf, it, vi } from "vitest";
import type { VideoState } from "@/generated/contracts";
import { invoke } from "./desktopInvoke";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

it("passes through native argument counts and infers the registered response", async () => {
  await invoke("get_debug_queue_snapshot");
  const response = invoke("update_video", { id: 7, rect: [0, 0, 80, 60] });
  expectTypeOf(response).toEqualTypeOf<Promise<VideoState>>();
  expect(vi.mocked(native).mock.calls).toEqual([
    ["get_debug_queue_snapshot"],
    ["update_video", { id: 7, rect: [0, 0, 80, 60] }],
  ]);
});

// Compile-only examples. A payload or command name widening would leave an
// unused @ts-expect-error directive and fail pnpm check.
function invalidCalls() {
  // @ts-expect-error unknown command
  invoke("update_viedo", { id: 7 });
  // @ts-expect-error missing required id
  invoke("update_video", {});
  // @ts-expect-error native rectangle requires four coordinates
  invoke("update_video", { id: 7, rect: [0, 0] });
  // @ts-expect-error Tauri arguments use camelCase
  invoke("open_video", { launch_only: true });
}
