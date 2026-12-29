import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Circle, Download, FolderSearch, Image, RefreshCw, Star, X } from "lucide-react";
import {
  chooseAndConfigureExiftool,
  getAssetDetails,
  getExiftoolStatus,
  installExiftool,
  patchMetadata,
  syncMetadataToEmbedded,
} from "@/lib/api";
import type { MessageKey } from "@/lib/i18n";
import {
  applyMetadataProjectionPatch,
  useMetadataProjectionStore,
} from "@/lib/projection/metadataProjection";
import { requiresExiftoolSetup, type ExiftoolSetupAction } from "@/lib/projection/metadataProvider";
import { assetDetailsQueryKey } from "@/lib/preview/preview";
import type { AssetSummary, MetadataPatch, PickLabel } from "@/types";
import { formatBytes } from "@/components/browsing/AssetBrowser";
import { PickFlagIcon } from "@/components/common/PickFlagIcon";
import { TagEditor } from "./TagEditor";
import { TagSyncIndicator } from "./TagSyncIndicator";

interface InspectorProps {
  hasVideo?: boolean;
  asset?: AssetSummary;
  selectedPaths: string[];
  t: (key: MessageKey) => string;
}

const colorLabels = ["Red", "Yellow", "Green", "Blue", "Purple"] as const;
const pickLabels: Array<[PickLabel, MessageKey]> = [
  ["accepted", "flagAccepted"],
  ["pending", "flagPending"],
  ["rejected", "flagRejected"],
];

export function Inspector(props: InspectorProps) {
  const { asset, t } = props;
  if (!props.hasVideo && asset?.kind !== "video") return <PhotoInspector {...props} />;
  return <aside className="inspector" data-guide-anchor="inspector" aria-label={t("inspector")}>
    <div className="inspector__body"><InspectorSection title={t("basicInfo")}>
      {asset && <><strong style={{overflowWrap: "anywhere"}}>{asset.name}</strong>
        <DataRow label={t("format")} value={asset.extension} />
        <DataRow label={t("size")} value={formatBytes(asset.sizeBytes)} /></>}
      <p>{t("videoReadOnly")}</p>
    </InspectorSection></div>
  </aside>;
}

function PhotoInspector({ asset, selectedPaths, t }: InspectorProps) {
  const queryClient = useQueryClient();
  const [syncPending, setSyncPending] = useState(false);
  const projection = useMetadataProjectionStore((state) => asset ? state.records[asset.path] : undefined);
  const details = useQuery({
    queryKey: assetDetailsQueryKey(asset),
    queryFn: () => getAssetDetails(asset!),
    enabled: Boolean(asset),
  });
  const patch = useMutation({
    mutationFn: (value: MetadataPatch) =>
      patchMetadata(selectedPaths.length ? selectedPaths : [asset!.path], value),
    onSettled: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["asset-details"] }),
        queryClient.invalidateQueries({ queryKey: ["assets"] }),
        queryClient.invalidateQueries({ queryKey: ["preload-assets"] }),
        queryClient.invalidateQueries({ queryKey: ["progressive-metadata-assets"] }),
        queryClient.invalidateQueries({ queryKey: ["tag-browse-page"] }),
      ]);
    },
  });
  const currentRating = projection ? projection.rating : asset?.rating;
  const currentColor = projection ? projection.colorLabel : asset?.colorLabel;
  const currentPickLabel = projection ? projection.pickLabel : asset?.pickLabel;
  const metadataPaths = selectedPaths.length ? selectedPaths : asset ? [asset.path] : [];
  const syncEmbedded = useMutation({
    mutationFn: () => syncMetadataToEmbedded(metadataPaths),
    onSettled: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["asset-details"] }),
        queryClient.invalidateQueries({ queryKey: ["assets"] }),
        queryClient.invalidateQueries({ queryKey: ["progressive-metadata-assets"] }),
        queryClient.invalidateQueries({ queryKey: ["tag-browse-page"] }),
      ]);
    },
  });
  const providerSetup = useMutation({
    mutationFn: (source: ExiftoolSetupAction) => source === "check" ? getExiftoolStatus()
      : source === "download" ? installExiftool() : chooseAndConfigureExiftool(),
    onSuccess: async (status) => {
      if (!status?.available || !syncPending) return;
      setSyncPending(false);
      await queryClient.invalidateQueries({ queryKey: ["asset-details", asset?.id] });
      syncEmbedded.mutate();
    },
  });
  const providerCheck = useMutation({
    mutationFn: getExiftoolStatus,
    onSuccess: (status) => {
      if (asset && requiresExiftoolSetup(asset.kind, !status.available)) {
        setSyncPending(true);
        providerSetup.reset();
      } else {
        syncEmbedded.mutate();
      }
    },
  });
  const requestPatch = (value: MetadataPatch) => {
    const paths = [...metadataPaths];
    patch.mutate(value, {
      onSuccess: () => applyMetadataProjectionPatch(paths, value),
    });
  };
  const requestEmbeddedSync = () => {
    providerCheck.mutate();
  };
  const capture = details.data?.captureMetadata;

  return (
    <aside className="inspector" data-guide-anchor="inspector" aria-label={t("inspector")}>
      <div className="inspector__body">
        <TagSyncIndicator t={t} />
        {!asset ? (
          <div className="inspector__empty">
            <Image size={25} strokeWidth={1.25} />
            <span>{t("noSelection")}</span>
          </div>
        ) : <>
          <InspectorSection title={t("basicInfo")}>
            <div className="capture-strip">
              <CaptureValue label={t("aperture")} value={capture?.aperture} />
              <CaptureValue label={t("shutterSpeed")} value={capture?.exposureTime} />
              <CaptureValue label={t("focalLength")} value={capture?.focalLength} />
              <CaptureIsoValue
                label={t("exposure")}
                value={capture?.iso ? `ISO ${capture.iso}` : undefined}
                exposureCompensation={capture?.exposureCompensation}
                exposureLabel={t("exposureCompensation")}
              />
            </div>
            <DataRow label={t("pixelDimensions")} value={
              details.data?.width ? `${details.data.width} × ${details.data.height}` : "—"
            } />
            <DataRow label={t("chromaSubsampling")} value={capture?.chromaSubsampling ?? "—"} />
            <DataRow label={t("colorTemperature")} value={capture?.colorTemperature ?? "—"} />
            <DataRow label={t("tint")} value={capture?.tint ?? "—"} />
            <DataRow label={t("droStatus")} value={capture?.dynamicRangeOptimizer ?? "—"} />
            <DataRow label={t("capturedAt")} value={formatExifDate(capture?.capturedAt)} />
            <DataRow label={t("modified")} value={new Date(asset.modifiedAtMs).toLocaleString()} />
            <DataRow label={t("cameraMake")} value={capture?.cameraMake ?? "—"} />
            <DataRow label={t("cameraModel")} value={capture?.cameraModel ?? "—"} />
            <DataRow label={t("lensMake")} value={capture?.lensMake ?? "—"} />
            <DataRow label={t("lensModel")} value={capture?.lensModel ?? "—"} />
          </InspectorSection>
          <InspectorSection title={t("marking")}>
            <div
              className={`marking-controls${patch.isPending ? " is-pending" : ""}`}
              aria-busy={patch.isPending}
            >
              <div className="marking-control-row">
                <span className="marking-control-row__label">{t("stars")}</span>
                <div className="rating" aria-label={t("rating")}>
                  {[1, 2, 3, 4, 5].map((rating) => (
                    <button
                      key={rating}
                      className="rating__star"
                      onClick={() => requestPatch({ rating: currentRating === rating ? null : rating })}
                      disabled={patch.isPending || details.isLoading || providerSetup.isPending}
                      title={`${rating} / 5`}
                    >
                      <Star
                        className={(currentRating ?? 0) >= rating ? "is-filled" : undefined}
                        size={13}
                      />
                    </button>
                  ))}
                </div>
              </div>
              <div className="marking-control-row">
                <span className="marking-control-row__label">{t("color")}</span>
                <div className="color-labels" aria-label={t("colorLabel")}>
                  {colorLabels.map((label) => (
                    <button
                      key={label}
                      className={currentColor?.toLowerCase() === label.toLowerCase() ? "is-active" : ""}
                      style={{ "--label-color": `var(--label-${label.toLowerCase()})` } as React.CSSProperties}
                      onClick={() => requestPatch({
                        colorLabel: currentColor?.toLowerCase() === label.toLowerCase() ? null : label,
                      })}
                      disabled={patch.isPending || details.isLoading || providerSetup.isPending}
                      title={t(label.toLowerCase() as MessageKey)}
                    />
                  ))}
                  <button
                    className="color-labels__clear"
                    onClick={() => requestPatch({ colorLabel: null })}
                    disabled={patch.isPending || !currentColor || providerSetup.isPending}
                    title={t("clearColor")}
                  ><X size={11} /></button>
                </div>
              </div>
              <div className="marking-control-row">
                <span className="marking-control-row__label">{t("flag")}</span>
                <div className="pick-labels" role="group" aria-label={t("flag")}>
                  {pickLabels.map(([value, label]) => (
                    <button
                      key={value}
                      className={`pick-labels__${value}${currentPickLabel === value ? " is-active" : ""}`}
                      onClick={() => requestPatch({ pickLabel: currentPickLabel === value ? null : value })}
                      disabled={patch.isPending || details.isLoading || providerSetup.isPending}
                      title={t(label)}
                      aria-label={t(label)}
                      aria-pressed={currentPickLabel === value}
                    >
                      <PickFlagIcon value={value} size={13} />
                    </button>
                  ))}
                </div>
              </div>
              <div className="marking-control-row marking-control-row--tags">
                <span className="marking-control-row__label">{t("tagsLabel")}</span>
                <TagEditor
                  currentPath={asset.path}
                  paths={metadataPaths}
                  sidecarKeywords={asset.hasSidecar ? details.data?.metadata.keywords ?? [] : []}
                  sidecarHierarchicalKeywords={asset.hasSidecar ? details.data?.metadata.hierarchicalKeywords ?? [] : []}
                  embeddedKeywords={details.data?.embeddedKeywords ?? []}
                  embeddedHierarchicalKeywords={details.data?.embeddedHierarchicalKeywords ?? []}
                  t={t}
                />
              </div>
            </div>
            {patch.isError || details.isError || projection?.status === "error" ? (
              <small className="metadata-error">{String(patch.error ?? details.error ?? projection?.error)}</small>
            ) : null}
            {asset.kind !== "raw" && details.data?.asset.hasSidecar ? (
              <button
                className="metadata-sync-button"
                onClick={requestEmbeddedSync}
                disabled={syncEmbedded.isPending || providerSetup.isPending || providerCheck.isPending}
              >
                {syncEmbedded.isPending ? t("syncingEmbeddedMetadata") : t("syncEmbeddedMetadata")}
              </button>
            ) : null}
            {syncEmbedded.isError ? (
              <small className="metadata-error">{String(syncEmbedded.error)}</small>
            ) : null}
            {providerCheck.isError ? (
              <small className="metadata-error">{String(providerCheck.error)}</small>
            ) : null}
          </InspectorSection>
          <InspectorSection title={t("fileInfo")}>
            <DataRow label={t("format")} value={asset.extension} />
            <DataRow label={t("size")} value={formatBytes(asset.sizeBytes)} />
            <DataRow
              label={t("sidecar")}
              value={details.data?.asset.hasSidecar ? "XMP" : "—"}
              accent={details.data?.asset.hasSidecar}
            />
            <DataRow
              label={t("metadataSource")}
              value={details.data?.asset.hasSidecar
                ? t("sidecarOverridesEmbedded")
                : details.data?.metadataCapability.provider === "native" ||
                    details.data?.metadataCapability.provider === "exiftool"
                  ? t("embeddedMetadata")
                  : "—"}
            />
          </InspectorSection>
        </>}
      </div>
      {syncPending ? (
        <div className="metadata-provider-overlay" role="presentation">
          <div
            className="metadata-provider-dialog"
            role="dialog"
            aria-modal="true"
            aria-labelledby="exiftool-required-title"
          >
            <header>
              <strong id="exiftool-required-title">{t("exiftoolRequiredTitle")}</strong>
              <button
                onClick={() => setSyncPending(false)}
                disabled={providerSetup.isPending}
                aria-label={t("cancel")}
              ><X size={14} /></button>
            </header>
            <p>{t("exiftoolRequiredBody")}</p>
            <p>{t("exiftoolManualInstallHint")}</p>
            {providerSetup.isPending ? <small role="status">{t(providerSetup.variables === "check"
              ? "checkingExiftool" : "installingExiftool")}</small> : null}
            {providerSetup.isSuccess && providerSetup.variables === "check" && !providerSetup.data?.available ? (
              <small className="metadata-error" role="status">{t("exiftoolNotFound")}</small>
            ) : null}
            {providerSetup.isError ? (
              <small className="metadata-error">{String(providerSetup.error)}</small>
            ) : null}
            <div className="metadata-provider-dialog__actions">
              <button
                className="is-primary"
                onClick={() => providerSetup.mutate("download")}
                disabled={providerSetup.isPending}
              ><Download size={13} />{t("downloadExiftool")}</button>
              <button
                onClick={() => providerSetup.mutate("select")}
                disabled={providerSetup.isPending}
              ><FolderSearch size={13} />{t("selectExiftool")}</button>
              <button
                onClick={() => providerSetup.mutate("check")}
                disabled={providerSetup.isPending}
              ><RefreshCw size={13} />{t("recheckExiftool")}</button>
              <button
                onClick={() => setSyncPending(false)}
                disabled={providerSetup.isPending}
              >{t("cancel")}</button>
            </div>
          </div>
        </div>
      ) : null}
    </aside>
  );
}

function CaptureValue({ label, value }: { label: string; value?: string | null }) {
  return (
    <div className="capture-value">
      <strong>{value ?? "—"}</strong>
      <span>{label}</span>
    </div>
  );
}

function CaptureIsoValue({
  label,
  value,
  exposureCompensation,
  exposureLabel,
}: {
  label: string;
  value?: string | null;
  exposureCompensation?: string | null;
  exposureLabel: string;
}) {
  return (
    <div className="capture-value capture-value--iso">
      <strong>{value ?? "—"}</strong>
      <div className="capture-value__meta">
        <span>{label}</span>
        <small
          className="capture-value__ev"
          aria-label={`${exposureLabel}: ${exposureCompensation ?? "—"}`}
          title={exposureLabel}
        >
          {exposureCompensation ?? "—"}
        </small>
      </div>
    </div>
  );
}

function formatExifDate(value?: string | null): string {
  if (!value) return "—";
  return value.replace(/^(\d{4}):(\d{2}):(\d{2})/, "$1-$2-$3");
}

function InspectorSection({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section className="inspector-section">
      <h3>{title}</h3>
      {children}
    </section>
  );
}

function DataRow({ label, value, accent = false }: { label: string; value: string; accent?: boolean }) {
  return (
    <div className="data-row">
      <span>{label}</span>
      <strong className={accent ? "data-row--accent" : ""}>
        {accent ? <Circle size={6} fill="currentColor" /> : null}{value}
      </strong>
    </div>
  );
}
