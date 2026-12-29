#!/usr/bin/env node
/**
 * End-to-end performance regression runner. Launches the packaged release app
 * with an injected scenario (OXY_PERF_SCENARIO), lets the in-app performance
 * harness drive the real UI/backend pipeline, collects JSON reports, and
 * checks absolute budgets plus baseline regressions. See docs/PERF_E2E.md.
 *
 * Usage:
 *   node tests/perf/perf-e2e.mjs [--scenario <name>]... [--runs N]
 *                            [--update-baseline] [--verbose] [--app <path>] [--state-layout core-v2|legacy]
 *   node tests/perf/perf-e2e.mjs --folder <path> --select-name <file>
 *                            [--scroll-end] [--cold-cache] [--await-mark <token>]
 *
 * Requires an embedded release build: pnpm tauri build --no-bundle
 */
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import zlib from "node:zlib";
import { checkWindowDisplay } from "./window-display.mjs";

const PERF_DIR = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(PERF_DIR, "..", "..");
const GENERATED_DIR = path.join(PERF_DIR, "generated");
const REPORTS_DIR = path.join(PERF_DIR, ".reports");
const SCENARIOS_PATH = path.join(PERF_DIR, "scenarios.json");
const BASELINE_PATH = path.join(PERF_DIR, "baseline.json");

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

export function parseArgs(argv) {
  const args = {
    scenarios: [],
    runs: undefined,
    updateBaseline: false,
    verbose: false,
    app: undefined,
    config: SCENARIOS_PATH,
    stateLayout: "core-v2",
    folder: undefined,
    selectName: undefined,
    scrollEnd: false,
    gridScroll: false,
    coldCache: false,
    awaitMarks: [],
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--scenario") args.scenarios.push(argv[++index]);
    else if (arg === "--runs") args.runs = Number(argv[++index]);
    else if (arg === "--update-baseline") args.updateBaseline = true;
    else if (arg === "--verbose") args.verbose = true;
    else if (arg === "--app") args.app = argv[++index];
    else if (arg === "--config") args.config = path.resolve(argv[++index]);
    else if (arg === "--state-layout") args.stateLayout = argv[++index];
    else if (arg === "--folder") args.folder = argv[++index];
    else if (arg === "--select-name") args.selectName = argv[++index];
    else if (arg === "--scroll-end") args.scrollEnd = true;
    else if (arg === "--pan") args.pan = true;
    else if (arg === "--grid-scroll") args.gridScroll = true;
    else if (arg === "--retain-thumbnails") args.retain = Number(argv[++index]);
    else if (arg === "--cold-cache") args.coldCache = true;
    else if (arg === "--await-mark") args.awaitMarks.push(argv[++index]);
    else if (arg === "--help" || arg === "-h") {
      console.log("Usage: node tests/perf/perf-e2e.mjs [--config path] [--scenario name]... [--runs N] [--update-baseline] [--verbose] [--app path] [--state-layout core-v2|legacy]");
      console.log("       node tests/perf/perf-e2e.mjs --folder path --select-name file [--scroll-end] [--cold-cache] [--await-mark token]");
      console.log("       pnpm perf:zoom [--pan] [--app path]");
      console.log("       node tests/perf/perf-e2e.mjs --folder path --grid-scroll [--cold-cache] [--runs N]");
      console.log("       node tests/perf/perf-e2e.mjs --folder path --retain-thumbnails count [--cold-cache] [--runs N]");
      process.exit(0);
    } else {
      console.error(`Unknown argument: ${arg}`);
      process.exit(2);
    }
  }
  if (!["core-v2", "legacy"].includes(args.stateLayout)) {
    throw new Error("--state-layout must be core-v2 or legacy (baseline-only)");
  }
  if (args.retain !== undefined && (!Number.isSafeInteger(args.retain) || args.retain < 1 ||
      !args.folder || args.gridScroll || args.scrollEnd || args.selectName || args.awaitMarks.length ||
      args.scenarios.length || args.pan || args.updateBaseline ||
      (args.runs !== undefined && (!Number.isSafeInteger(args.runs) || args.runs < 1)))) {
    throw new Error("Use --folder path --retain-thumbnails positive-count without other scenarios or baseline updates");
  }
  return args;
}

// A successful final viewport alone cannot establish whole-folder retention.
export function checkRetention(marks, count) {
  const warmed = marks.find(mark => mark.name === "folder-thumbnails:warmed")?.detail;
  const done = marks.find(mark => mark.name === "resource:stress-complete")?.detail;
  const waits = done?.viewportWaitsMs;
  if (warmed?.count !== count || done?.count !== count || done.mode !== "folder-thumbnails" ||
      warmed.unavailable !== 0 || done.unavailable !== 0 || done.nativeRequestsOnWarmScroll !== 0 ||
      !Array.isArray(waits) || waits.length !== 4 || marks.some(mark => mark.name === "image:error") ||
      ![warmed.elapsedMs, ...waits].every(ms => Number.isFinite(ms) && ms >= 0)) {
    throw new Error(`Expected ${count} decoded thumbnails and four warm jumps without reloads or image errors`);
  }
  return { folderWarmMs: warmed.elapsedMs, warmJumpMaxMs: Math.max(...waits) };
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/** Builds a solid-color RGB PNG without external dependencies. */
function makeSolidPng(width, height, [r, g, b]) {
  const stride = 1 + width * 3;
  const raw = Buffer.alloc(height * stride);
  for (let y = 0; y < height; y += 1) {
    const row = y * stride;
    raw[row] = 0; // filter: none
    for (let x = 0; x < width; x += 1) {
      const px = row + 1 + x * 3;
      raw[px] = (r + x) % 256;
      raw[px + 1] = (g + y) % 256;
      raw[px + 2] = b;
    }
  }
  const chunk = (type, data) => {
    const length = Buffer.alloc(4);
    length.writeUInt32BE(data.length, 0);
    const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(zlib.crc32(body), 0);
    return Buffer.concat([length, body, crc]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 2; // color type: truecolor RGB
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", ihdr),
    chunk("IDAT", zlib.deflateSync(raw)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

function linkOrCopy(source, destination) {
  try {
    fs.linkSync(source, destination);
  } catch {
    fs.copyFileSync(source, destination);
  }
}

/** Creates (or reuses) a directory with `count` synthetic images. */
function prepareSyntheticFixture(name, fixture) {
  const { format, count, width, height } = fixture;
  const extension = format === "jpeg" ? "jpg" : "png";
  const directory = path.join(GENERATED_DIR, `${name}-${count}`);
  const markerPath = path.join(directory, ".marker.json");
  const marker = JSON.stringify({ format, count, width, height });
  if (fs.existsSync(markerPath) && fs.readFileSync(markerPath, "utf8") === marker) {
    return directory;
  }
  fs.rmSync(directory, { recursive: true, force: true });
  fs.mkdirSync(directory, { recursive: true });
  const png = makeSolidPng(width, height, [128, 64, 200]);
  const seedPath = path.join(directory, `IMG_000001.${extension}`);
  if (format === "jpeg") {
    const pngPath = path.join(directory, ".seed.png");
    fs.writeFileSync(pngPath, png);
    try {
      execFileSync("sips", ["-s", "format", "jpeg", pngPath, "--out", seedPath], { stdio: "pipe" });
    } catch {
      throw new Error(
        `Scenario "${name}" needs JPEG fixtures; generating them requires macOS 'sips'. ` +
        "Provide a 'file' fixture instead or run on macOS.",
      );
    } finally {
      fs.rmSync(pngPath, { force: true });
    }
  } else {
    fs.writeFileSync(seedPath, png);
  }
  for (let index = 2; index <= count; index += 1) {
    linkOrCopy(seedPath, path.join(directory, `IMG_${String(index).padStart(6, "0")}.${extension}`));
  }
  fs.writeFileSync(markerPath, marker);
  return directory;
}

/** Creates (or reuses) a single-file directory holding the fixture file. */
function prepareFileFixture(name, fixture) {
  const source = path.resolve(ROOT, fixture.path);
  if (!fs.existsSync(source)) throw new Error(`Fixture not found: ${source}`);
  const directory = path.join(GENERATED_DIR, name);
  const destination = path.join(directory, path.basename(source));
  const markerPath = path.join(directory, ".marker.json");
  const marker = JSON.stringify({ source, mtimeMs: fs.statSync(source).mtimeMs, count: fixture.count ?? 1 });
  if (fs.existsSync(markerPath) && fs.readFileSync(markerPath, "utf8") === marker) {
    return directory;
  }
  fs.rmSync(directory, { recursive: true, force: true });
  fs.mkdirSync(directory, { recursive: true });
  linkOrCopy(source, destination);
  for (let index = 2; index <= (fixture.count ?? 1); index += 1) {
    linkOrCopy(source, path.join(directory, `COPY_${String(index).padStart(6, "0")}${path.extname(source)}`));
  }
  fs.writeFileSync(markerPath, marker);
  return directory;
}

function prepareFixture(name, fixture) {
  if (fixture.type === "directory") {
    const directory = path.resolve(fixture.path);
    if (!fs.statSync(directory, { throwIfNoEntry: false })?.isDirectory()) {
      throw new Error(`Fixture directory not found: ${directory}`);
    }
    return directory;
  }
  fs.mkdirSync(GENERATED_DIR, { recursive: true });
  if (fixture.type === "folder-switch") {
    const root = path.join(GENERATED_DIR, name);
    fs.mkdirSync(root, { recursive: true });
    for (let step = 0; step <= 20; step++) {
      const folder = step ? path.join(root, String(step)) : root;
      fs.mkdirSync(folder, { recursive: true });
      const png = makeSolidPng(160, 120, [step * 10, 64, 200]);
      for (let i = 0; i < 96; i++) {
        const file = path.join(folder, `set-${step}-${i}.png`);
        if (!fs.existsSync(file)) fs.writeFileSync(file, png);
      }
    }
    return root;
  }
  if (fixture.type === "video") {
    // Six seconds of changing luminance, no system encoder or audio device needed.
    const directory = path.join(GENERATED_DIR, name);
    fs.mkdirSync(directory, { recursive: true });
    const video = [Buffer.from("YUV4MPEG2 W320 H180 F24:1 Ip A1:1 C420jpeg\n")];
    for (let frame = 0; frame < 144; frame++) {
      video.push(Buffer.from("FRAME\n"), Buffer.alloc(320 * 180, 32 + frame), Buffer.alloc(320 * 90, 128));
    }
    fs.writeFileSync(path.join(directory, "playback.y4m"), Buffer.concat(video));
    return directory;
  }
  return fixture.type === "synthetic"
    ? prepareSyntheticFixture(name, fixture)
    : prepareFileFixture(name, fixture);
}

// ---------------------------------------------------------------------------
// Runner-owned application state (never the normal user cache/database)
// ---------------------------------------------------------------------------

function hasManagedArtifact(cacheDir) {
  const root = path.join(cacheDir, "media-cache-v3");
  if (!fs.statSync(root, { throwIfNoEntry: false })?.isDirectory()) return false;
  for (const prefix of fs.readdirSync(root, { withFileTypes: true })) {
    if (!prefix.isDirectory() || !/^[0-9a-f]{2}$/.test(prefix.name)) continue;
    const prefixPath = path.join(root, prefix.name);
    for (const source of fs.readdirSync(prefixPath, { withFileTypes: true })) {
      if (!source.isDirectory() || !/^[0-9a-f]{64}$/.test(source.name)) continue;
      const hasArtifact = fs
        .readdirSync(path.join(prefixPath, source.name), { withFileTypes: true })
        .some((entry) => entry.isFile() && entry.name.endsWith(".jpg"));
      if (hasArtifact) return true;
    }
  }
  return false;
}

function clearIsolatedState(runtime, clearData = false) {
  for (const directory of [runtime.cacheDir, ...(clearData ? [runtime.dataDir] : [])]) {
    const relative = path.relative(REPORTS_DIR, directory);
    if (!relative || relative.startsWith("..") || path.isAbsolute(relative)) {
      throw new Error("Refusing to clear state outside the runner report directory");
    }
    // Windows may retain a file handle briefly after the child has exited.
    fs.rmSync(directory, { recursive: true, force: true, maxRetries: 20, retryDelay: 50 });
  }
}

// ---------------------------------------------------------------------------
// App process
// ---------------------------------------------------------------------------

function defaultAppBinary() {
  const name = process.platform === "win32" ? "oxyviewer.exe" : "oxyviewer";
  return path.join(ROOT, "target", "release", name);
}

function runScenarioOnce(
  appBinary,
  scenarioPayload,
  runtime,
  timeoutMs,
  verbose,
  settleAfterReportMs = 0,
) {
  return new Promise((resolve) => {
    fs.rmSync(scenarioPayload.reportPath, { force: true });
    const child = spawn(appBinary, [], {
      env: {
        ...process.env,
        OXY_PERF_SCENARIO: JSON.stringify(scenarioPayload),
        OXY_PERF_DATA_DIR: runtime.dataDir,
        OXY_PERF_CACHE_DIR: runtime.cacheDir,
      },
      stdio: ["ignore", verbose ? "pipe" : "ignore", "pipe"],
      detached: process.platform !== "win32",
      windowsHide: scenarioPayload.name !== "video-playback",
    });
    const closed = new Promise((done) => child.once("close", done));
    const stderrLimit = process.env.OXY_PREVIEW_TRACE === "1" ? 4 * 1024 * 1024 : 64_000;
    let stderr = "";
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
      if (stderr.length > stderrLimit) stderr = stderr.slice(-stderrLimit);
    });
    if (verbose) child.stdout.on("data", (chunk) => process.stdout.write(`[app] ${chunk}`));

    const kill = () => {
      try {
        if (process.platform === "win32") child.kill("SIGKILL");
        else process.kill(-child.pid, "SIGKILL");
      } catch { /* already exited */ }
    };
    const deadline = Date.now() + timeoutMs + 30_000;
    let firstWrite;
    const poll = setInterval(() => {
      if (fs.existsSync(scenarioPayload.reportPath)) {
        // A create/truncate is visible before the last JSON bytes are written.
        // Never stop the writer on a partially observed report.
        firstWrite ??= Date.now();
        let report;
        try {
          report = JSON.parse(fs.readFileSync(scenarioPayload.reportPath, "utf8"));
        } catch (error) {
          if (Date.now() < Math.min(deadline, firstWrite + 2000)) return;
          clearInterval(poll);
          kill();
          void closed.then(() => resolve({ ok: false, error: `invalid report: ${error}`, stderr }));
          return;
        }
        clearInterval(poll);
        const finish = async () => {
          kill();
          await closed;
          try {
            fs.writeFileSync(`${scenarioPayload.reportPath}.stderr.log`, stderr);
            resolve({ ok: true, report, stderr });
          } catch (error) {
            resolve({ ok: false, error: `invalid report: ${error}`, stderr });
          }
        };
        if (settleAfterReportMs > 0) setTimeout(finish, settleAfterReportMs);
        else void finish();
      } else if (Date.now() > deadline) {
        clearInterval(poll);
        kill();
        void closed.then(() => resolve({ ok: false, error: "runner deadline exceeded (no report written)", stderr }));
      }
    }, 100);
    child.on("error", (error) => {
      clearInterval(poll);
      resolve({ ok: false, error: `failed to launch app: ${error}`, stderr });
    });
  });
}

// ---------------------------------------------------------------------------
// Metrics
// ---------------------------------------------------------------------------

function markTime(report, name, detailKey, detailValue) {
  const marks = report.marks.filter((entry) =>
    entry.name === name
    && (detailKey === undefined || entry.detail?.[detailKey] === detailValue)
  );
  return marks.length > 0 ? Math.min(...marks.map((entry) => entry.t)) : undefined;
}

export function computeMetrics(report, selectName) {
  const metrics = {};
  const openRequested = markTime(report, "folder:open-requested");
  const firstPainted = markTime(report, "harness:first-page-painted");
  if (openRequested !== undefined && firstPainted !== undefined) {
    metrics.firstPageMs = firstPainted - openRequested;
  }
  const firstPageReturned = report.marks.find((mark) => mark.name === "assets:first-page-returned");
  if (firstPageReturned) {
    const returnedAt = firstPageReturned.t;
    if (openRequested !== undefined) metrics.firstPageReturnMs = returnedAt - openRequested;
    if (firstPainted !== undefined) metrics.firstPagePaintMs = firstPainted - returnedAt;
    for (const [detail, metric] of [
      ["cacheMs", "browse:cacheMs"],
      ["resolveMs", "browse:resolveMs"],
      ["enumerationMs", "browse:enumerationMs"],
      ["attributesMs", "browse:attributesMs"],
      ["snapshotSerializeMs", "browse:snapshotSerializeMs"],
      ["snapshotPersistMs", "browse:snapshotPersistMs"],
      ["sortMs", "browse:sortMs"],
      ["elapsedMs", "browse:nativeMs"],
      ["ipcMs", "browse:ipcMs"],
    ]) {
      if (firstPageReturned.detail?.[detail] !== undefined) {
        metrics[metric] = firstPageReturned.detail[detail];
      }
    }
  }
  const select = markTime(report, "harness:select");
  if (select !== undefined && selectName) {
    const loaded = report.marks.filter((mark) =>
      mark.name === "image:loaded"
      && mark.detail?.assetName === selectName
      && mark.detail?.large === true
    );
    if (loaded.length > 0) {
      metrics.firstPreviewMs = Math.min(...loaded.map((mark) => mark.t)) - select;
    }
    for (const [level, metric] of [["thumbnail", "thumbnailMs"], ["preview", "previewMs"], ["full", "fullMs"]]) {
      const mark = report.marks.find((entry) =>
        entry.name === "image:loaded"
        && entry.detail?.stage === level
        && entry.detail?.assetName === selectName
      );
      if (mark) metrics[metric] = mark.t - select;
    }
    const firstTile = markTime(report, "heif:first-tile-painted", "assetName", selectName);
    if (firstTile !== undefined) metrics.heifFirstTileMs = firstTile - select;
    const allTiles = markTime(report, "heif:all-tiles-painted", "assetName", selectName);
    if (allTiles !== undefined) metrics.heifAllTilesMs = allTiles - select;
    const fullCacheHit = markTime(report, "heif:full-cache-hit", "assetName", selectName);
    if (fullCacheHit !== undefined) metrics.heifFullCacheHitMs = fullCacheHit - select;
    // Backend arrival of the semantic preview level, independent of which
    // concrete dimensions the platform/format policy selected.
    const previewResult = report.marks.find((mark) =>
      mark.name === "preview:result"
      && mark.detail?.assetName === selectName
      && mark.detail?.level === "preview"
    );
    if (previewResult) metrics.previewResultMs = previewResult.t - select;
  }
  for (const [metric, start, end] of [
    ["tagHomeMs", "tags:home-requested", "tags:home-painted"],
    ["tagMixedMs", "tags:mixed-requested", "tags:mixed-painted"],
    ["tagScrollReadyMs", "tags:scroll-requested", "tags:scroll-ready"],
    ["tagLoupeFirstMs", "tags:loupe-requested", "tags:loupe-first-ready"],
    ["tagLoupeSwitchMs", "tags:loupe-switch", "tags:loupe-ready"],
    ["tagTreeIpcMs", "tags:tree-requested", "tags:tree-returned"],
    ["tagPageIpcMs", "tags:page-requested", "tags:page-returned"],
  ]) {
    const begin = markTime(report, start);
    const finish = markTime(report, end);
    if (begin !== undefined && finish !== undefined) metrics[metric] = finish - begin;
  }
  const viewportJump = markTime(report, "harness:viewport-jump");
  if (viewportJump !== undefined && selectName) {
    const loaded = report.marks.find((mark) =>
      mark.name === "image:loaded"
      && mark.detail?.assetName === selectName
      && mark.detail?.large === false
    );
    if (loaded) metrics.viewportJumpPreviewMs = loaded.t - viewportJump;
  }
  const scrollReady = report.marks.filter((mark) => mark.name === "grid-scroll:ready");
  if (scrollReady.length) {
    const first = scrollReady.map((mark) => mark.detail.firstReadyMs).filter(Number.isFinite);
    if (first.length) metrics.gridScrollFirstMs = Math.max(...first);
    metrics.gridScrollAllMs = Math.max(...scrollReady.map((mark) => mark.detail.allReadyMs));
  }
  // Backend-reported durations (recorded only, no absolute budgets).
  for (const mark of report.marks) {
    if (mark.name === "preview:result" && mark.detail?.diagnostics?.totalMs !== undefined) {
      metrics[`backend:${String(mark.detail.level)}Ms`] =
        mark.detail.diagnostics.totalMs;
    }
    if (mark.name === "heif:backend-complete" && mark.detail?.diagnostics?.totalMs !== undefined) {
      metrics["backend:heifSessionMs"] = mark.detail.diagnostics.totalMs;
    }
  }
  const done = report.marks.find((mark) => mark.name === "harness:done");
  metrics.completed = done?.detail?.reason === "complete" ? 1 : 0;
  return metrics;
}

function median(values) {
  const sorted = [...values].sort((a, b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
}

function p95(values) {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.ceil(sorted.length * 0.95) - 1)];
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------

export const panMoves = ["corner", "reverse", "center", "fit", "again"];
const twoFramesMs = 2000 / 60;

// A successful final frame can hide a failed load earlier in the session.
export function zoomImageErrors(marks, files) {
  const failures = new Set(["image:error", "heif:incomplete-tiles", "heif:listen-failed", "heif:start-failed",
    "heif:artifact-failed", "heif:backend-failed", "heif:tile-error"]);
  return marks.filter(mark => failures.has(mark.name))
    .map(({ name, t, detail = {} }) => {
      const index = files.indexOf(detail.assetName);
      const photo = index >= 0 && index === files.lastIndexOf(detail.assetName) ? index + 1 : null;
      return { name, t, photo, stage: detail.stage, large: detail.large };
    });
}

// Keep smoke checks opt-in. Historical baselines predate focus/visible marks.
export function zoomSamples(marks, files, pan = false) {
  const stages = ["select", "input", "response", "focus", "visible", "viewport"];
  if (pan) stages.push(...panMoves);
  const names = new Set(stages.map(stage => `zoom:${stage}`));
  const events = marks.filter(mark => names.has(mark.name));
  const failed = events.find(mark => mark.detail?.correct === false);
  if (failed) throw new Error(`Failed ${failed.name} at selection ${failed.detail.selection}`);
  if (events.length !== files.length * stages.length) throw new Error("Unexpected zoom sample count");
  return files.map((file, i) => {
    const samples = stages.map((stage, j) => {
      const { name, detail } = events[i * stages.length + j];
      if (name !== `zoom:${stage}` || detail?.selection !== i + 1) {
        throw new Error(`Expected zoom:${stage} for selection ${i + 1}`);
      }
      return detail;
    });
    const [select, input, response, focus, visible, viewport, ...steps] = samples;
    const times = [response.elapsed, focus.elapsed, visible.elapsed, viewport.elapsed];
    if (select.assetName !== file || input.delay !== [0, 50, 150, 500][i % 4]
      || typeof input.base !== "boolean" || typeof input.focusReady !== "boolean" || typeof input.fullReady !== "boolean"
      || viewport.correct !== true || viewport.full !== true || viewport.actual !== true
      || steps.some(step => step.correct !== true || !Number.isFinite(step.elapsed) || step.elapsed < 0)
      || times.some((ms, j) => !Number.isFinite(ms) || ms < (times[j - 1] ?? 0))) {
      throw new Error(`Invalid zoom sample for ${file}`);
    }
    // Old logs have elapsed only. Invalid callback details cannot be used
    // to split a valid response into stages.
    const { dispatchMs, firstFrameMs, frames } = response;
    const timed = Number.isSafeInteger(frames) && frames > 0 && Number.isFinite(dispatchMs) &&
      Number.isFinite(firstFrameMs) && dispatchMs >= 0 && dispatchMs <= firstFrameMs &&
      firstFrameMs <= response.elapsed && (frames > 1 || firstFrameMs === response.elapsed);
    return { file, delay: input.delay, base: input.base, focusReady: input.focusReady, fullReady: input.fullReady,
      ...(timed && { dispatchMs, firstFrameMs, frames, afterFirstFrameMs: response.elapsed - firstFrameMs }),
      selectedToInputMs: Number.isFinite(input.inputMs) && input.inputMs >= 0 ? input.inputMs : null,
      response: response.elapsed, focus: focus.elapsed, visible: visible.elapsed, full: viewport.elapsed,
      ...Object.fromEntries(steps.map((step, i) => [panMoves[i], step.elapsed])) };
  });
}

// Earlier reports only timed the geometry match. Leave missing frame data absent.
export function slowPanSteps(marks) {
  const steps = [];
  for (const { name, detail } of marks) {
    const step = panMoves.find(move => name === `zoom:${move}`);
    if (!step || detail.elapsed <= twoFramesMs) continue;
    const { selection, elapsed, dispatchMs, firstFrameMs, frames } = detail;
    steps.push({ selection, step, elapsed, ...(frames !== undefined && { dispatchMs, firstFrameMs, frames }) });
  }
  return steps;
}

// Check before preparing fixtures or replacing any existing reports.
export function checkReplaySetup(scenario, check = checkWindowDisplay) {
  const mode = scenario.resourceStress;
  // The harness skips named selection during stress runs. Its completion
  // mark has no assetName, so the selected-file filter can never match.
  if (mode && scenario.selectName && scenario.awaitMarks?.includes("resource:stress-complete")) {
    throw new Error(`${mode}: remove selectName when awaiting resource:stress-complete`);
  }
  if (mode?.startsWith("loupe-") || mode === "mixed-browse" || mode === "mixed-control"
    || mode === "grid-scroll" || mode === "filmstrip-scroll") check();
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args.gridScroll && (!args.folder || args.scrollEnd || args.selectName)) {
    throw new Error("--grid-scroll requires --folder and cannot be combined with --scroll-end or --select-name");
  }
  const config = JSON.parse(fs.readFileSync(args.config, "utf8"));
  if (args.pan) {
    const zoom = config.scenarios["zoom-smoke"];
    if (!zoom?.expectedZoomFiles || args.folder || args.scenarios.length) throw new Error("Use pnpm perf:zoom --pan");
    config.scenarios = { "zoom-pan": { ...zoom, resourceStress: "loupe-pan" } };
  }
  const manualName = args.retain ? "manual-retention" : "manual-folder";
  if (args.folder) {
    if (args.scrollEnd && !args.selectName) {
      throw new Error("--scroll-end requires --select-name so the painted target can be verified");
    }
    const stress = args.retain ? "folder-thumbnails" : args.gridScroll ? "grid-scroll" : undefined;
    config.scenarios[manualName] = {
      fixture: { type: "directory", path: args.folder },
      selectName: args.selectName,
      enterLoupe: !args.scrollEnd && !stress,
      scrollToEnd: args.scrollEnd,
      resourceStress: stress,
      expectedAssets: args.retain,
      awaitMarks: args.awaitMarks.length > 0
        ? args.awaitMarks
        : stress
          ? ["resource:stress-complete"]
          : args.selectName
            ? ["image:loaded"]
            : ["harness:first-page-painted"],
      coldCache: args.coldCache,
      runs: 1,
      timeoutMs: 60_000,
      budgets: args.scrollEnd
        ? { viewportJumpPreviewMs: 800 }
        : args.selectName
          ? { firstPreviewMs: 800 }
          : {},
    };
  }
  const baseline = fs.existsSync(BASELINE_PATH)
    ? JSON.parse(fs.readFileSync(BASELINE_PATH, "utf8"))
    : { scenarios: {} };
  const regressionFactor = config.regressionFactor ?? 1.2;
  const appBinary = args.app ?? defaultAppBinary();
  if (!fs.existsSync(appBinary)) {
    console.error(`Release binary not found: ${appBinary}`);
    console.error("Build it first: pnpm tauri build --no-bundle");
    process.exit(2);
  }
  fs.mkdirSync(REPORTS_DIR, { recursive: true });

  const names = args.folder
    ? [manualName]
    : args.scenarios.length > 0
      ? args.scenarios
      : Object.keys(config.scenarios);
  const failures = [];
  const newBaseline = { meta: baseline.meta ?? null, scenarios: { ...baseline.scenarios } };

  for (const name of names) {
    const scenario = config.scenarios[name];
    if (!scenario) {
      console.error(`Unknown scenario: ${name}`);
      failures.push(`${name}: unknown scenario`);
      continue;
    }
    checkReplaySetup(scenario);
    let folder;
    try {
      folder = prepareFixture(name, scenario.fixture);
      for (const file of scenario.expectedZoomFiles ?? []) {
        if (!fs.statSync(path.join(folder, file), { throwIfNoEntry: false })?.isFile()) {
          throw new Error(`Missing zoom fixture: ${file}`);
        }
      }
    } catch (error) {
      if (scenario.fixture.type === "video" || scenario.expectedZoomFiles || args.retain) throw error;
      console.error(`\n== ${name} == SKIPPED: ${error.message}`);
      continue;
    }
    const runs = args.runs ?? scenario.runs ?? 3;
    const cacheRoot = path.join(REPORTS_DIR, ".runtime", name, "cache");
    const runtime = {
      dataDir: path.join(REPORTS_DIR, ".runtime", name, "data"),
      cacheDir: args.stateLayout === "legacy" ? path.join(cacheRoot, "previews") : cacheRoot,
      previewDir: args.stateLayout === "legacy"
        ? path.join(cacheRoot, "previews")
        : path.join(cacheRoot, "core-v2", "previews"),
    };
    fs.rmSync(path.join(REPORTS_DIR, ".runtime", name), { recursive: true, force: true });
    const selectName = scenario.selectName
      ?? (!scenario.resourceStress && scenario.fixture.type === "file" ? path.basename(scenario.fixture.path) : undefined);
    console.log(`\n== ${name} == runs=${runs} coldCache=${Boolean(scenario.coldCache)} folder=${folder}`);

    const payload = (reportName, awaitMarks = scenario.awaitMarks) => ({
      name,
      folder,
      selectName,
      enterLoupe: scenario.enterLoupe,
      scrollToEnd: scenario.scrollToEnd,
      resourceStress: scenario.resourceStress,
      expectedAssets: scenario.expectedAssets,
      awaitMarks: awaitMarks ?? ["harness:first-page-painted"],
      timeoutMs: scenario.timeoutMs,
      reportPath: path.join(REPORTS_DIR, reportName),
    });

    if (scenario.warmup && !scenario.coldCache) {
      if (args.verbose) console.log("  warmup run (not measured)");
      if (scenario.clearCacheBeforeWarmup) clearIsolatedState(runtime, true);
      const warmup = await runScenarioOnce(
        appBinary,
        payload(`${name}.warmup.json`, scenario.warmupAwaitMarks),
        runtime,
        scenario.timeoutMs ?? 30_000,
        args.verbose,
        scenario.warmupSettleMs ?? 0,
      );
      if (!warmup.ok) {
        const message = `${name}: warmup failed: ${warmup.error}`;
        failures.push(message);
        console.error(`  WARMUP FAILED: ${warmup.error}; measured runs rejected`);
        if (warmup.stderr) console.error(`  stderr tail: ${warmup.stderr.slice(-2000)}`);
        continue;
      }
      const warmupMetrics = computeMetrics(warmup.report, selectName);
      if (!warmupMetrics.completed) {
        failures.push(`${name}: warmup timed out or required marks were missing`);
        console.error("  WARMUP INCOMPLETE: measured runs rejected");
        continue;
      }
      if (scenario.requireWarmArtifact
        && !hasManagedArtifact(runtime.previewDir)) {
        failures.push(`${name}: warmup did not publish a managed cache artifact`);
        console.error("  WARMUP INCOMPLETE: no managed cache artifact; measured runs rejected");
        continue;
      }
    }

    const samples = [];
    for (let run = 0; run < runs; run += 1) {
      if (scenario.coldCache) clearIsolatedState(runtime, true);
      const reportName = `${name}.run${run + 1}.json`;
      const result = await runScenarioOnce(
        appBinary,
        payload(reportName),
        runtime,
        scenario.timeoutMs ?? 30_000,
        args.verbose,
      );
      if (!result.ok) {
        console.error(`  run ${run + 1}: FAILED to produce report: ${result.error}`);
        if (result.stderr) console.error(`  stderr tail: ${result.stderr.slice(-2000)}`);
        failures.push(`${name} run ${run + 1}: ${result.error}`);
        continue;
      }
      if (scenario.resourceStress && /media resource .*budget is exhausted/.test(result.stderr)) {
        failures.push(`${name} run ${run + 1}: resource budget exhausted`);
        console.error(result.stderr.slice(-4000));
        continue;
      }
      if (scenario.expectedHeifBackend) {
        const backend = result.report.marks.find((mark) =>
          mark.name === "heif:backend-complete"
          && mark.detail?.assetName === selectName
        )?.detail?.diagnostics?.backend;
        if (backend !== scenario.expectedHeifBackend) {
          const error = `expected HEIF backend ${scenario.expectedHeifBackend}, received ${backend ?? "none"}`;
          console.error(`  run ${run + 1}: REJECTED: ${error}`);
          failures.push(`${name} run ${run + 1}: ${error}`);
          continue;
        }
      }
      if (scenario.expectedPreviewBackend) {
        const backend = result.report.marks.find((mark) =>
          mark.name === "preview:result"
          && mark.detail?.assetName === selectName
          && (!scenario.expectedBackendLevel || mark.detail?.level === scenario.expectedBackendLevel)
          && mark.detail?.diagnostics?.backend
        )?.detail?.diagnostics?.backend;
        if (backend !== scenario.expectedPreviewBackend) {
          const error = `expected preview backend ${scenario.expectedPreviewBackend}, received ${backend ?? "none"}`;
          console.error(`  run ${run + 1}: REJECTED: ${error}`);
          failures.push(`${name} run ${run + 1}: ${error}`);
          continue;
        }
      }
      if (scenario.expectedZoomFiles) {
        try {
          const pan = scenario.resourceStress === "loupe-pan";
          const rows = zoomSamples(result.report.marks, scenario.expectedZoomFiles, pan);
          console.table(rows);
          const errors = zoomImageErrors(result.report.marks, scenario.expectedZoomFiles);
          if (errors.length) {
            console.table(errors);
            failures.push(`${name} run ${run + 1}: ${errors.length} image delivery error(s)`);
          }
          const slow = rows.filter(row => row.base && row.response > twoFramesMs);
          if (slow.length) console.warn(`  ${slow.length} response(s) with a base exceeded two 60 Hz frames (record only)`);
          const moves = pan ? slowPanSteps(result.report.marks) : [];
          if (moves.length) {
            console.warn(`  ${moves.length} pan step(s) exceeded two 60 Hz frames (record only)`);
            console.table(moves);
          }
        } catch (error) {
          failures.push(`${name} run ${run + 1}: ${error.message}`);
          continue;
        }
      }
      const metrics = computeMetrics(result.report, selectName);
      if (args.retain && metrics.completed) {
        try {
          Object.assign(metrics, checkRetention(result.report.marks, args.retain));
        } catch (error) {
          failures.push(`${name} run ${run + 1}: ${error.message}`);
          continue;
        }
      }
      samples.push(metrics);
      if (args.verbose) {
        console.log(`  run ${run + 1}: ${JSON.stringify(metrics)}`);
      } else {
        console.log(`  run ${run + 1}: ${metrics.completed ? "complete" : "INCOMPLETE"}`);
      }
      if (!metrics.completed) failures.push(`${name} run ${run + 1}: scenario timed out or marks missing`);
    }
    if (samples.length === 0) continue;

    // Aggregate numeric metrics.
    const keys = [...new Set(samples.flatMap((sample) =>
      Object.keys(sample).filter((key) => key !== "completed" && typeof sample[key] === "number")
    ))];
    const summary = {};
    for (const key of keys) {
      const values = samples.flatMap((sample) => (typeof sample[key] === "number" ? [sample[key]] : []));
      summary[key] = { median: median(values), p95: p95(values), min: Math.min(...values), n: values.length };
    }

    console.log("  metrics (median / p95, ms):");
    for (const [key, stats] of Object.entries(summary)) {
      console.log(`    ${key}: ${stats.median.toFixed(1)} / ${stats.p95.toFixed(1)}`);
    }

    // Absolute budget checks.
    for (const [metric, budget] of Object.entries(scenario.budgets ?? {})) {
      const stats = summary[metric];
      if (!stats) {
        failures.push(`${name}: budgeted metric ${metric} was not recorded`);
        console.error(`    BUDGET MISS: ${metric} not recorded (budget ${budget} ms)`);
        continue;
      }
      if (stats.median > budget) {
        failures.push(`${name}: ${metric} median ${stats.median.toFixed(1)} ms > budget ${budget} ms`);
        console.error(`    BUDGET FAIL: ${metric} median ${stats.median.toFixed(1)} ms > ${budget} ms`);
      } else {
        console.log(`    budget ok: ${metric} ${stats.median.toFixed(1)} ms <= ${budget} ms`);
      }
    }

    // Baseline regression checks.
    const baselineEntry = baseline.scenarios?.[name] ?? {};
    for (const [key, stats] of Object.entries(summary)) {
      const reference = baselineEntry[key]?.median;
      if (reference === undefined) {
        if (!args.updateBaseline) console.log(`    baseline: no reference for ${key} (record-only)`);
        continue;
      }
      const limit = reference * regressionFactor;
      if (stats.median > limit) {
        failures.push(
          `${name}: ${key} median ${stats.median.toFixed(1)} ms regressed vs baseline ${reference.toFixed(1)} ms (limit ${limit.toFixed(1)} ms)`,
        );
        console.error(`    REGRESSION: ${key} ${stats.median.toFixed(1)} ms > ${limit.toFixed(1)} ms (baseline ${reference.toFixed(1)} ms)`);
      }
    }

    if (args.updateBaseline) {
      newBaseline.scenarios[name] = Object.fromEntries(
        Object.entries(summary).map(([key, stats]) => [key, { median: stats.median, p95: stats.p95 }]),
      );
    }
  }

  if (args.updateBaseline) {
    newBaseline.meta = {
      updatedAt: new Date().toISOString(),
      platform: process.platform,
      arch: process.arch,
      host: os.hostname(),
      regressionFactor,
    };
    fs.writeFileSync(BASELINE_PATH, `${JSON.stringify(newBaseline, null, 2)}\n`);
    console.log(`\nBaseline updated: ${path.relative(ROOT, BASELINE_PATH)}`);
  }

  console.log(`\nReports written to ${path.relative(ROOT, REPORTS_DIR)}/`);
  if (failures.length > 0) {
    console.error(`\nFAILED (${failures.length}):`);
    for (const failure of failures) console.error(`  - ${failure}`);
    process.exit(1);
  }
  console.log("\nAll scenarios passed.");
}

if (import.meta.main) main().catch((error) => {
  console.error(error);
  process.exit(2);
});
