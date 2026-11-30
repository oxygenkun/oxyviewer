import type { FolderSession } from "@/types";

export interface FolderRestoreState {
  rootPath: string;
  status: "restoring" | "ready" | "failed";
  error?: string;
  checking?: boolean;
}

// Keep the last known availability visible until a fresh probe settles.
export function mergeFolderRestoreStates(
  current: FolderRestoreState[], incoming: FolderRestoreState[],
): FolderRestoreState[] {
  return incoming.map(state => {
    const previous = current.find(item => item.rootPath === state.rootPath);
    return state.status === "restoring" && previous && previous.status !== "restoring"
      ? { ...previous, checking: true } : state;
  });
}

// A failed recheck must not move the row: the sidebar orders unavailable roots by
// this list, so appending would make the clicked entry jump to the bottom.
export function replaceFolderRestoreFailure(
  states: FolderRestoreState[], rootPath: string, error: string,
): FolderRestoreState[] {
  const failure: FolderRestoreState = { rootPath, status: "failed", error };
  const index = states.findIndex(state => state.rootPath === rootPath);
  if (index < 0) return [...states, failure];
  return states.map((state, position) => position === index ? failure : state);
}

// Publish each result independently: an offline root must not hide ready roots.
export async function restoreFoldersProgressively(
  roots: string[],
  activeRoot: string | undefined,
  open: (path: string) => Promise<FolderSession>,
  publish: (session: FolderSession) => void,
  report: (states: FolderRestoreState[]) => void,
  check?: (path: string) => Promise<void>,
): Promise<void> {
  const states: FolderRestoreState[] = [...new Set(roots)].map((rootPath) => ({
    rootPath, status: "restoring",
  }));
  const notify = () => report(states.map((state) => ({ ...state })));
  notify();
  const prioritized = [...states].sort((a, b) =>
    Number(b.rootPath === activeRoot) - Number(a.rootPath === activeRoot));
  await Promise.all(prioritized.map(async (state) => {
    try {
      if (check) await check(state.rootPath);
      const session = await open(state.rootPath);
      publish(session);
      state.status = "ready";
    } catch (cause) {
      state.status = "failed";
      state.error = String(cause);
    }
    notify();
  }));
}

export function insertRestoredFolder(
  current: FolderSession[], session: FolderSession, roots: string[],
): FolderSession[] {
  if (current.some((item) => item.rootPath === session.rootPath)) return current;
  const rank = roots.indexOf(session.rootPath);
  const next = current.findIndex((item) => {
    const index = roots.indexOf(item.rootPath);
    return index < 0 || index > rank;
  });
  const result = [...current];
  result.splice(next < 0 ? result.length : next, 0, session);
  return result;
}
