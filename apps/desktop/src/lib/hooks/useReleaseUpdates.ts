import { queryOptions, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { checkForUpdates } from "@/lib/api";
import { useWorkspaceStore } from "@/store";
import type { UpdateStatus } from "@/types";

export const STARTUP_UPDATE_DELAY_MS = 60_000;

export const releaseUpdateQuery = queryOptions({
  queryKey: ["release-update"],
  queryFn: () => checkForUpdates(),
  gcTime: Infinity,
  staleTime: 0,
  retry: false,
  networkMode: "always",
});

const availableRelease = (status: UpdateStatus) => status.updateAvailable ? status : undefined;

export function useAvailableUpdate() {
  return useQuery({ ...releaseUpdateQuery, enabled: false, select: availableRelease }).data;
}

export function useStartupUpdateCheck(enabled: boolean) {
  const queryClient = useQueryClient();
  useEffect(() => {
    if (!enabled) return;
    const timer = window.setTimeout(() => {
      if (useWorkspaceStore.getState().autoCheckUpdates) {
        void queryClient.fetchQuery(releaseUpdateQuery).catch(() => {});
      }
    }, STARTUP_UPDATE_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [enabled, queryClient]);
}
