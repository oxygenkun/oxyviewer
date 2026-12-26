import { useEffect, useEffectEvent } from "react";
import type { AssetSummary } from "@/types";
import { useWorkspaceStore } from "@/store";
import { listenShortcutInput } from "@/lib/ui/shortcutInput";
import { shortcutFromEvent, type ShortcutInputEvent } from "@/lib/ui/shortcuts";
import { dispatchViewerCommands, resolveFileBinding, resolveSlots, type MarkCommand, type PhotoView, type ViewHandlers } from "@/lib/ui/viewerCommands";
import { useMarkingCommand } from "./useMarkingCommand";

interface Options {
  view: PhotoView;
  assets: AssetSummary[];
  active?: AssetSummary;
  suppressed: boolean;
  folderFocused?: boolean;
  handlers?: ViewHandlers;
}

const editor = 'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="textbox"], [role="dialog"], [role="menu"]';

export function useViewerCommands({ view, assets, active, suppressed, folderFocused, handlers = {} }: Options) {
  const mark = useMarkingCommand(assets, active);
  useCommandInput(view, suppressed, handlers, actions => !folderFocused && mark(actions));
}

// Keep panel and settings commands available before the first folder opens.
export function useEmptyWorkspaceCommands(enabled: boolean) {
  useCommandInput("grid", !enabled, {});
}

function useCommandInput(
  view: PhotoView, suppressed: boolean, handlers: ViewHandlers, mark?: (actions: MarkCommand[]) => boolean,
) {
  const handle = useEffectEvent((event: ShortcutInputEvent, file: boolean) => {
    const { settingsOpen, shortcuts, inputConfig } = useWorkspaceStore.getState();
    if (suppressed || settingsOpen || ("key" in event && event.isComposing)) return;
    if (file && !inputConfig?.bindings.length) return;
    if (event.target instanceof Element && event.target.closest(editor)) return;
    if (!("key" in event) && document.activeElement?.closest(editor)) return;
    const input = shortcutFromEvent(event);
    if (!input) return;
    const binding = file && inputConfig
      ? resolveFileBinding(input, view, inputConfig)
      : resolveSlots(input, view, shortcuts);
    if (!binding || document.querySelector('[aria-modal="true"], dialog[open], [role="menu"]')) return;
    if (!mark && !binding.commands.every(command => command.startsWith("ui."))) return;
    event.preventDefault();
    if (file) event.stopPropagation();
    if ("key" in event && event.repeat && !binding.repeat) return;
    dispatchViewerCommands(binding.commands, handlers, mark ?? (() => false));
  });
  const slotsEnabled = Boolean(mark);
  useEffect(() => {
    if (suppressed) return;
    // Explicit overrides run before target handlers (e.g. Enter on a folder).
    // Unmapped keys retain normal bubbling, including editor and menu handling.
    const capture = listenShortcutInput(event => handle(event, true), { capture: true });
    const bubble = slotsEnabled ? listenShortcutInput(event => handle(event, false)) : undefined;
    return () => { capture(); bubble?.(); };
  }, [suppressed, slotsEnabled]);
}
