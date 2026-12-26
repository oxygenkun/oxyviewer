import type { InputConfig, ViewerCommand } from "@/generated/contracts";
import { useWorkspaceStore } from "@/store";
import {
  bindingsEqual, SHORTCUT_ACTIONS, SHORTCUT_SCOPES, type ShortcutBinding, type ShortcutBindings,
} from "./shortcuts";

export type PhotoView = "grid" | "loupe";

export function resolveFileBinding(input: ShortcutBinding, view: PhotoView, config: InputConfig) {
  for (let i = config.bindings.length - 1; i >= 0; i--) {
    const binding = config.bindings[i];
    if ((binding.scope === view || binding.scope === "both") && bindingsEqual(binding.input, input)) return binding;
  }
}

export function resolveSlots(input: ShortcutBinding, view: PhotoView, shortcuts: ShortcutBindings) {
  const command = SHORTCUT_ACTIONS.find(action =>
    (SHORTCUT_SCOPES[action] === view || SHORTCUT_SCOPES[action] === "marking")
    && shortcuts[action].some(slot => slot && bindingsEqual(slot, input)));
  if (!command) return;
  const repeat = command.startsWith("grid.move") || command === "loupe.nextAsset" || command === "loupe.previousAsset";
  return { commands: [command], repeat };
}

type WorkspaceCommand = Extract<ViewerCommand, `ui.${string}` | "loupe.showGrid" | "loupe.toggleNavigator" | "loupe.toggleFocusAreas">;
export type MarkCommand = Extract<ViewerCommand, `marking.${string}`>;
type ViewCommand = Exclude<ViewerCommand, WorkspaceCommand | MarkCommand>;

export function runWorkspaceCommand(command: WorkspaceCommand) {
  const state = useWorkspaceStore.getState();
  switch (command) {
    case "ui.toggleSidebar": return state.toggleLeftPanel();
    case "ui.toggleInspector": return state.toggleInspector();
    case "ui.settings": return state.openSettings();
    case "ui.toggleSharpening": return state.setDisplaySharpening(!state.displaySharpening);
    case "ui.toggleMetadata": return state.view === "grid"
      ? state.setGridMetadataVisible(!state.gridMetadataVisible)
      : state.setLoupeMetadataVisible(!state.loupeMetadataVisible);
    case "loupe.showGrid": return state.setView("grid");
    case "loupe.toggleNavigator": return state.setNavigatorVisible(!state.navigatorVisible);
    case "loupe.toggleFocusAreas": return state.setFocusAreasVisible(!state.focusAreasVisible);
  }
}

export type ViewHandlers = Partial<Record<ViewCommand, () => void>>;

// A caller supplies the active view's operations, never a synthesized DOM event.
export function dispatchViewerCommands(
  commands: readonly ViewerCommand[], handlers: ViewHandlers, mark: (commands: MarkCommand[]) => boolean,
) {
  let marked = false;
  for (const command of commands) {
    switch (command) {
      case "ui.toggleSidebar": case "ui.toggleInspector": case "ui.settings":
      case "ui.toggleSharpening": case "ui.toggleMetadata":
      case "loupe.showGrid": case "loupe.toggleNavigator": case "loupe.toggleFocusAreas":
        runWorkspaceCommand(command);
        break;
      case "grid.moveLeft": case "grid.moveRight": case "grid.moveUp": case "grid.moveDown":
      case "grid.openLoupe": case "loupe.previousAsset": case "loupe.nextAsset":
      case "loupe.cycleZoom": case "loupe.zoomIn": case "loupe.zoomOut": case "loupe.fit": case "loupe.actual": {
        const run = handlers[command];
        if (!run) return false;
        run();
        break;
      }
      default:
        if (!marked) {
          const edits = commands.filter((item): item is MarkCommand => item.startsWith("marking."));
          if (!mark(edits)) return false;
          marked = true;
        }
    }
  }
  return true;
}
