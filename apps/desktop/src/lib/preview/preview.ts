import type { AssetKind, AssetSummary, RenderLevel } from "@/types";

export type RenderPlatform = "windows" | "macos" | "linux";
export type RenderSurface = "thumbnail" | "loupe";

export type RenderMethod =
  | { type: "originalImage" }
  | { type: "generatedImage"; requestLevel: RenderLevel }
  | { type: "heifFull" };

type ConfiguredRenderMethod = RenderMethod | { type: "reuse"; level: RenderLevel };
type RenderProfile = Record<RenderLevel, ConfiguredRenderMethod>;

export interface RenderStep {
  /** Interaction semantics. Never infer this from the artifact's dimensions. */
  level: RenderLevel;
  /** Concrete renderer selected by the file-type/platform profile. */
  method: RenderMethod;
}

/**
 * The interaction graph is deliberately format- and pixel-independent.
 * A list/grid asks for thumbnail; loupe retains that thumbnail as its
 * cached base layer without requesting it, and requests full immediately. Profiles below
 * decide how each node is rendered and may map several nodes to the same artifact.
 */
const SURFACE_LEVELS: Record<RenderSurface, readonly RenderLevel[]> = {
  thumbnail: ["thumbnail"],
  loupe: ["thumbnail", "full"],
};

const originalProfile: RenderProfile = {
  thumbnail: { type: "generatedImage", requestLevel: "thumbnail" },
  preview: { type: "reuse", level: "thumbnail" },
  full: { type: "generatedImage", requestLevel: "full" },
};

const rawProfile: RenderProfile = {
  thumbnail: { type: "generatedImage", requestLevel: "thumbnail" },
  preview: { type: "generatedImage", requestLevel: "preview" },
  full: { type: "generatedImage", requestLevel: "full" },
};

const tiffProfile: RenderProfile = {
  thumbnail: { type: "generatedImage", requestLevel: "thumbnail" },
  preview: { type: "generatedImage", requestLevel: "preview" },
  full: { type: "generatedImage", requestLevel: "full" },
};

const heifTileProfile: RenderProfile = {
  thumbnail: { type: "generatedImage", requestLevel: "thumbnail" },
  // Rust probes the source representation on demand. Generic HEIF needs a
  // fit-to-window preview; a recognized Sony quick JPEG may still resolve both
  // requests to the same artifact path without a format-wide frontend alias.
  preview: { type: "generatedImage", requestLevel: "preview" },
  full: { type: "heifFull" },
};

// Keep platform as an explicit policy dimension even where the qualified
// strategy is currently identical. A platform may diverge only after its
// native path has its own fixture-backed performance and fidelity evidence.
const heifProfiles: Record<RenderPlatform, RenderProfile> = {
  windows: heifTileProfile,
  macos: heifTileProfile,
  linux: heifTileProfile,
};

export function runtimeRenderPlatform(
  userAgent = globalThis.navigator?.userAgent ?? "",
): RenderPlatform {
  if (/Windows/i.test(userAgent)) return "windows";
  if (/Macintosh|Mac OS X/i.test(userAgent)) return "macos";
  if (/Linux/i.test(userAgent)) return "linux";
  throw new Error(`unsupported render platform: ${userAgent || "unknown user agent"}`);
}

function renderProfile(kind: AssetKind, platform: RenderPlatform): RenderProfile {
  if (kind === "raw") return rawProfile;
  if (kind === "heif") return heifProfiles[platform];
  if (kind === "tiff") return tiffProfile;
  return originalProfile;
}

function resolveMethod(profile: RenderProfile, level: RenderLevel): RenderMethod {
  const method = profile[level];
  if (method.type !== "reuse") return method;
  const reused = profile[method.level];
  if (reused.type === "reuse") {
    throw new Error(`render profile contains a reuse cycle at ${method.level}`);
  }
  return reused;
}

export function renderPlan(
  kind: AssetKind,
  surface: RenderSurface,
  platform = runtimeRenderPlatform(),
): RenderStep[] {
  if (kind === "video") return [{ level: "thumbnail", method: { type: "generatedImage", requestLevel: "thumbnail" } }];
  const profile = renderProfile(kind, platform);
  return SURFACE_LEVELS[surface].map((level) => ({
    level,
    method: resolveMethod(profile, level),
  }));
}

/** Stable artifact identity for query reuse; scheduling priority is not data identity. */
export function renderMethodKey(method: RenderMethod): string {
  return method.type === "generatedImage"
    ? `${method.type}:${method.requestLevel}`
    : method.type;
}

/** A host hint for sharing pixels. Rust still validates the source on admission. */
export function imageSourceKey(asset: AssetSummary) {
  return `${asset.path}\0${asset.id}\0${asset.kind}\0${asset.modifiedAtMs}\0${asset.sizeBytes}`;
}

// The inspector and loupe share the same camera geometry and focus data.
// Keep the id prefix for metadata invalidations across source revisions.
export function assetDetailsQueryKey(asset: AssetSummary | undefined) {
  return ["asset-details", asset?.id, asset && imageSourceKey(asset)] as const;
}

export function heifDisplayKey(asset: AssetSummary, displaySharpening: boolean) {
  return `heif-display:${imageSourceKey(asset)}:${displaySharpening}`;
}

export function assetRenderQueryKey(asset: AssetSummary, method: RenderMethod) {
  return ["asset-render", asset.id, imageSourceKey(asset), renderMethodKey(method)] as const;
}
