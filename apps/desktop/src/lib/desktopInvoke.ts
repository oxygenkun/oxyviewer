import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import type { DesktopCommands } from "@/generated/commands";

/** Infer the payload and reply from the registered Rust command. */
export const invoke: <K extends keyof DesktopCommands>(
  command: K,
  ...args: Parameters<DesktopCommands[K]>
) => Promise<ReturnType<DesktopCommands[K]>> = tauriInvoke;
