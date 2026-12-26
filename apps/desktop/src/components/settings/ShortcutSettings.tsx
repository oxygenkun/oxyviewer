import { Button } from "../ui/Button";
import { FilePenLine, RotateCcw } from "lucide-react";
import { useEffect, useState } from "react";
import { editInputConfig } from "@/lib/api";
import type { MessageKey } from "@/lib/i18n";
import { listenShortcutInput } from "@/lib/ui/shortcutInput";
import {
  DEFAULT_SHORTCUTS,
  SHORTCUT_ACTIONS,
  findShortcutConflict,
  formatShortcut,
  shortcutFromEvent,
  shortcutSlotsEqual,
  type ShortcutAction,
  type ShortcutSlot,
} from "@/lib/ui/shortcuts";
import { useWorkspaceStore } from "@/store";

const ACTION_LABELS: Record<ShortcutAction, MessageKey> = {
  "loupe.previousAsset": "shortcutPreviousAsset",
  "loupe.nextAsset": "shortcutNextAsset",
  "loupe.toggleFocusAreas": "shortcutToggleFocusAreas",
  "loupe.cycleZoom": "shortcutCycleZoom",
  "grid.moveLeft": "shortcutGridMoveLeft",
  "grid.moveRight": "shortcutGridMoveRight",
  "grid.moveUp": "shortcutGridMoveUp",
  "grid.moveDown": "shortcutGridMoveDown",
  "grid.openLoupe": "shortcutOpenLoupe",
  "marking.rating1": "shortcutRating1",
  "marking.rating2": "shortcutRating2",
  "marking.rating3": "shortcutRating3",
  "marking.rating4": "shortcutRating4",
  "marking.rating5": "shortcutRating5",
  "marking.clearRating": "shortcutClearRating",
  "marking.colorRed": "shortcutColorRed",
  "marking.colorYellow": "shortcutColorYellow",
  "marking.colorGreen": "shortcutColorGreen",
  "marking.colorBlue": "shortcutColorBlue",
  "marking.repeatLastTag": "shortcutRepeatLastTag",
};

const ACTION_GROUPS: Array<{ labelKey: MessageKey; actions: ShortcutAction[] }> = [
  { labelKey: "shortcutGroupLoupe", actions: ["loupe.previousAsset", "loupe.nextAsset", "loupe.toggleFocusAreas", "loupe.cycleZoom"] },
  { labelKey: "shortcutGroupGrid", actions: ["grid.moveLeft", "grid.moveRight", "grid.moveUp", "grid.moveDown", "grid.openLoupe"] },
  {
    labelKey: "shortcutGroupMarking",
    actions: [
      "marking.rating1", "marking.rating2", "marking.rating3", "marking.rating4", "marking.rating5",
      "marking.clearRating",
      "marking.colorRed", "marking.colorYellow", "marking.colorGreen", "marking.colorBlue",
      "marking.repeatLastTag",
    ],
  },
];

const CLEAR_KEYS = new Set(["Backspace", "Delete"]);

interface Capture {
  action: ShortcutAction;
  slot: ShortcutSlot;
}

export function ShortcutSettings({ t }: { t: (key: MessageKey) => string }) {
  const config = useWorkspaceStore(state => state.inputConfig);
  const shortcuts = useWorkspaceStore((state) => state.shortcuts);
  const setShortcut = useWorkspaceStore((state) => state.setShortcut);
  const resetShortcut = useWorkspaceStore((state) => state.resetShortcut);
  const resetShortcuts = useWorkspaceStore((state) => state.resetShortcuts);
  const [capturing, setCapturing] = useState<Capture>();
  const [error, setError] = useState<string>();
  const [opening, setOpening] = useState(false);
  const [openError, setOpenError] = useState<string>();

  const editFile = async () => {
    setCapturing(undefined);
    setOpening(true);
    setOpenError(undefined);
    try {
      await editInputConfig();
    } catch (cause) {
      setOpenError(String(cause));
    } finally {
      setOpening(false);
    }
  };

  useEffect(() => {
    if (!capturing) return;
    return listenShortcutInput((event) => {
      event.preventDefault();
      event.stopPropagation();
      const { action, slot } = capturing;
      if ("key" in event && event.key === "Escape") {
        setCapturing(undefined);
        return;
      }
      if ("key" in event && CLEAR_KEYS.has(event.key)) {
        setCapturing(undefined);
        setError(undefined);
        setShortcut(action, slot, null);
        return;
      }
      const binding = shortcutFromEvent(event);
      if (!binding) return;
      setCapturing(undefined);
      const conflict = findShortcutConflict(shortcuts, action, slot, binding);
      if (conflict) {
        setError(conflict === action
          ? t("shortcutDuplicate")
          : t("shortcutConflict").replace("{action}", t(ACTION_LABELS[conflict])));
      } else {
        setError(undefined);
        setShortcut(action, slot, binding);
      }
    }, { capture: true });
  }, [capturing, shortcuts, setShortcut, t]);

  const customized = SHORTCUT_ACTIONS.some(
    (action) => !shortcutSlotsEqual(shortcuts[action], DEFAULT_SHORTCUTS[action]),
  );

  return (
    <section className="settings-panel__section shortcut-settings">
      <div className="settings-panel__section-heading">
        <span className="settings-panel__label">{t("shortcutActions")}</span>
        <div className="shortcut-settings__tools">
          {config?.path && <Button size="small" loading={opening} onClick={editFile}>
            {!opening && <FilePenLine size={14} />} {t("shortcutFileEdit")}
          </Button>}
          <Button size="small" disabled={!customized} onClick={() => { setError(undefined); resetShortcuts(); }}>
            <RotateCcw size={14} /> {t("shortcutResetAll")}
          </Button>
        </div>
      </div>
      <p className="settings-panel__hint">{t("shortcutHint")}</p>
      <p className="settings-panel__hint">{t("shortcutMouseHint")}</p>
      {config?.path && <div className="settings-panel__hint is-selectable" style={{ overflowWrap: "anywhere" }}>
        <div>{t("shortcutFileHint")}</div>
        <code>{config.path}</code>
        {openError && <div role="alert" className="settings-panel__error">
          {t("shortcutFileOpenError")} · {openError}
        </div>}
        {config.issues.length > 0 && <div className="settings-panel__error" role="alert">
          <div>{t("shortcutFileRejected")}</div>
          {config.issues.map(issue => <div key={issue}>{issue}</div>)}
        </div>}
        {config.bindings.length > 0 && <details>
          <summary>input.toml ({config.bindings.length})</summary>
          {config.bindings.map(({ input, commands, scope }, index) =>
            <div key={index}><code>[{scope === "both" ? "global" : scope}] {formatShortcut(input)} → {commands.join(" → ") || t("shortcutFileDisabled")}</code></div>)}
        </details>}
      </div>}
      {ACTION_GROUPS.map((group) => (
        <div className="shortcut-settings__group" key={group.labelKey}>
          <h3 className="shortcut-settings__group-title">{t(group.labelKey)}</h3>
          {group.actions.map((action) => {
            const bindingSlots = shortcuts[action];
            const isDefault = shortcutSlotsEqual(bindingSlots, DEFAULT_SHORTCUTS[action]);
            const label = t(ACTION_LABELS[action]);
            return (
              <div className="shortcut-settings__row" key={action}>
                <span className="shortcut-settings__action">{label}</span>
                {bindingSlots.map((binding, slot) => {
                  const isCapturing = capturing?.action === action && capturing.slot === slot;
                  return (
                    <button
                      key={slot}
                      type="button"
                      aria-label={`${label} · ${t("shortcutSlotLabel").replace("{index}", String(slot + 1))}`}
                      aria-pressed={isCapturing}
                      title={t("shortcutEditHint")}
                      className={["shortcut-settings__keys", isCapturing && "is-listening", !binding && "is-unset"]
                        .filter(Boolean)
                        .join(" ")}
                      onClick={() => {
                        setError(undefined);
                        setCapturing(isCapturing ? undefined : { action, slot: slot as ShortcutSlot });
                      }}
                    >
                      {isCapturing ? t("shortcutListening") : binding ? formatShortcut(binding) : t("shortcutUnset")}
                    </button>
                  );
                })}
                <div className="shortcut-settings__actions">
                  <Button size="small"
                    aria-label={`${t("restoreDefault")} ${label}`}
                    disabled={isDefault}
                    onClick={() => { setError(undefined); resetShortcut(action); }}
                  >
                    {t("restoreDefault")}
                  </Button>
                </div>
              </div>
            );
          })}
        </div>
      ))}
      {error ? <p role="alert" className="settings-panel__error">{error}</p> : null}
    </section>
  );
}
