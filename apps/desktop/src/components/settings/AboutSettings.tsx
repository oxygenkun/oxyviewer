import { Button } from "../ui/Button";
import { Check, ExternalLink, Info, LoaderCircle, RefreshCw } from "lucide-react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { getAppInfo, openAboutLink } from "@/lib/api";
import { releaseUpdateQuery, useAvailableUpdate } from "@/lib/hooks/useReleaseUpdates";
import type { MessageKey } from "@/lib/i18n";
import { useWorkspaceStore } from "@/store";

/** How long the transient "already up to date" confirmation stays on screen. */
export const UP_TO_DATE_DISMISS_MS = 6000;

/** GitHub timestamps are ISO-8601; only the calendar date is worth showing. */
function releaseDate(publishedAt: string): string {
  const parsed = new Date(publishedAt);
  return Number.isNaN(parsed.valueOf()) ? publishedAt : parsed.toISOString().slice(0, 10);
}

export function AboutSettings({ t }: { t: (key: MessageKey) => string }) {
  const queryClient = useQueryClient();
  const appInfo = useQuery({
    queryKey: ["app-info"],
    queryFn: getAppInfo,
    staleTime: Infinity,
  });
  const availableUpdate = useAvailableUpdate();
  const autoCheckUpdates = useWorkspaceStore((state) => state.autoCheckUpdates);
  const setAutoCheckUpdates = useWorkspaceStore((state) => state.setAutoCheckUpdates);
  const [confirmingCurrent, setConfirmingCurrent] = useState(false);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string>();

  const info = appInfo.data;

  const runCheck = async () => {
    setChecking(true);
    setConfirmingCurrent(false);
    setError(undefined);
    try {
      const result = await queryClient.fetchQuery(releaseUpdateQuery);
      setConfirmingCurrent(!result.updateAvailable);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setChecking(false);
    }
  };

  const releaseMeta = availableUpdate
    ? [availableUpdate.releaseName, availableUpdate.publishedAt ? releaseDate(availableUpdate.publishedAt) : undefined]
        .filter(Boolean)
        .join(" · ")
    : "";

  useEffect(() => {
    if (!confirmingCurrent) return;
    const timer = window.setTimeout(() => setConfirmingCurrent(false), UP_TO_DATE_DISMISS_MS);
    return () => window.clearTimeout(timer);
  }, [confirmingCurrent]);

  return (
    <>
      <section className="settings-panel__section">
        <div className="about-settings__identity">
          <span className="about-settings__mark" aria-hidden="true"><Info size={17} /></span>
          <div className="about-settings__title">
            <strong>{info?.name ?? "OxyViewer"}</strong>
            <span className="about-settings__version">
              {`${t("aboutVersion")} ${info?.version ?? t("loading")}`}
              <Button size="small" disabled={checking} onClick={() => void runCheck()} type="button">
                {checking ? <LoaderCircle className="is-spinning" size={13} /> : <RefreshCw size={13} />}
                {checking ? t("aboutChecking") : t("aboutCheckUpdates")}
              </Button>
              {availableUpdate ? (
                <span className="about-settings__result is-available">
                  <span>{t("aboutUpdateAvailable").replace("{version}", availableUpdate.latestVersion)}</span>
                  <Button size="small" onClick={() => void openAboutLink("releases", availableUpdate.releaseUrl)} type="button">
                    {t("aboutOpenRelease")}<ExternalLink size={12} />
                  </Button>
                </span>
              ) : confirmingCurrent ? (
                <span className="about-settings__result" role="status">
                  <Check size={13} />
                  {t("aboutUpToDate")}
                </span>
              ) : null}
            </span>
          </div>
        </div>
        {releaseMeta ? <p className="settings-panel__hint">{releaseMeta}</p> : null}
        {error ? <p className="settings-panel__error" role="alert">{error}</p> : null}
        <label className="about-settings__auto-check">
          <span>{t("aboutAutoCheckUpdates")}</span>
          <input
            aria-describedby="about-auto-check-hint"
            checked={autoCheckUpdates}
            onChange={(event) => setAutoCheckUpdates(event.target.checked)}
            role="switch"
            type="checkbox"
          />
        </label>
        <p className="settings-panel__hint" id="about-auto-check-hint">{t("aboutAutoCheckUpdatesHint")}</p>
      </section>

      <section className="settings-panel__section">
        <dl className="about-settings__facts">
          <div>
            <dt>{t("aboutRepository")}</dt>
            <dd>
              <button className="about-settings__link" onClick={() => void openAboutLink("repository")} type="button">
                {info?.repositoryUrl ?? t("loading")}
                <ExternalLink size={12} />
              </button>
            </dd>
          </div>
          <div>
            <dt>{t("aboutAuthor")}</dt>
            <dd>{info?.author ?? t("unavailable")}</dd>
          </div>
          <div>
            <dt>{t("aboutLicense")}</dt>
            <dd>
              <button
                className="about-settings__link"
                onClick={() => void openAboutLink("license")}
                title={info?.license ?? undefined}
                type="button"
              >
                AGPL
                <ExternalLink size={12} />
              </button>
            </dd>
          </div>
        </dl>
      </section>
    </>
  );
}
