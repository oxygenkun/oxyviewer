// One fresh GPUI profile per run. Alternate A/B order to reduce ordering bias.
import { execFile, spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { once } from "node:events";
import { replayOptions, replaySelections } from "./gpui-zoom-report.mjs";
import { completedGridExit } from "./scroll-report.mjs";
import { checkWindowDisplay, watchWindowProgress } from "./window-display.mjs";
import { observeWindows } from "./gpui-windows.mjs";

const [scenario, count, ...files] = process.argv.slice(2);
const mode = ({ jump: "scroll", pan: "zoom", "pan-step": "zoom", tour: "rapid" })[scenario] ?? scenario;
const panning = scenario === "pan" || scenario === "pan-step";
const runs = Number(count);
const looping = mode === "loop";
const dwellMs = looping ? Number(process.env.OXY_GPUI_LOOP_DWELL_MS ?? 0) : 0;
if (!Number.isSafeInteger(dwellMs) || dwellMs < 0 || dwellMs > 60000) {
  throw new Error("OXY_GPUI_LOOP_DWELL_MS must be in 0..60000");
}
const settings = replayOptions(mode, process.env.OXY_GPUI_HIF_SHARPEN);
const replay = settings !== undefined;
const flags = { zoom: "--perf-zoom", rapid: "--perf-rapid", loop: "--smoke-full", preview: "--smoke", full: "--smoke-full", heif: "--smoke-full", grid: "--perf-grid", "grid-exit": "--perf-grid-exit", scroll: "--perf-scroll" };
if (!Object.hasOwn(flags, mode) || !Number.isSafeInteger(runs) || runs < 1 || !files.length ||
    (looping && (files.length < 2 || files.length * runs > 1000)) ||
    (["grid","grid-exit","scroll","heif"].includes(mode) && files.length !== 1)) {
  throw new Error("pnpm gpui:perf <zoom|pan|pan-step|rapid|tour|preview|full|loop|heif|grid|grid-exit|jump|scroll> <runs> <files... or directory>");
}
const binary = process.env.OXY_GPUI_BINARY || fileURLToPath(new URL("../../target/release/oxyviewer-gpui" +
  (process.platform === "win32" ? ".exe" : ""), import.meta.url));
const timed = process.platform === "darwin" && !looping;
// Loop mode reuses the same viewer and profile across every pass.
const sequence = looping ? Array.from({length: runs}, () => files).flat()
  : mode === "heif" ? [...files, ...files] : files;
const reports = process.env.OXY_GPUI_REPORT_DIR || fileURLToPath(new URL("./.reports", import.meta.url));
mkdirSync(reports, { recursive: true });
const samples = [];
const report = join(reports, "gpui-" + scenario + ".json");
// On macOS /usr/bin/time starts a child. A timeout must also stop the
// viewer when a locked screen suspends display callbacks.
async function measure(args, variant) {
  checkWindowDisplay();
  const child = spawn(timed ? "/usr/bin/time" : binary, timed ? ["-l", binary, ...args] : args, {
    detached: timed,
    env: {
      ...process.env,
      ...(panning ? { OXY_GPUI_PAN: scenario === "pan-step" ? "step" : "1" } : {}),
      ...(scenario === "tour" ? { OXY_GPUI_SLOW_TOUR: "1" } : {}),
      ...(scenario === "jump" ? { OXY_GPUI_JUMP: "1" } : {}),
      OXY_GPUI_SMOKE_DWELL_MS: mode === "heif" ? "2000" : String(dwellMs),
      OXY_GPUI_HIF_SHARPEN: settings?.hifSharpen || variant === "sharpened" ? "1" : "0",
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stdout = "";
  let stderr = "";
  child.stdout.setEncoding("utf8").on("data", data => { stdout += data; });
  child.stderr.setEncoding("utf8").on("data", data => { stderr += data; });
  function stop() {
    if (!child.pid) return;
    try {
      if (timed) process.kill(-child.pid, "SIGTERM");
      else child.kill();
    } catch (error) {
      if (error.code !== "ESRCH") throw error;
    }
  }
  const resident = [];
  const start = performance.now();
  const intervalMs = dwellMs ? Math.min(1000, Math.max(100, dwellMs / 2)) : 100;
  const finishWindows = process.platform === "win32" && child.pid && process.env.OXY_GPUI_WINDOWS_RESOURCES === "1"
    ? observeWindows(child.pid, Math.round(intervalMs), () => stdout.match(/^full=/gm)?.length ?? 0)
    : undefined;
  let sampling = false;
  const sampler = looping && process.platform !== "win32" && child.pid ? setInterval(() => {
    if (sampling || child.exitCode !== null) return;
    sampling = true;
    const elapsedMs = Math.round(performance.now() - start);
    const delivered = stdout.match(/^full=/gm)?.length ?? 0;
    execFile("ps", ["-o", "rss=", "-p", String(child.pid)], { timeout: 1000 }, (err, rss) => {
      sampling = false;
      if (!err && Number(rss) > 0 && child.exitCode === null) {
        resident.push({ elapsedMs, delivered, bytes: Number(rss) * 1024 });
      }
    });
  }, intervalMs) : undefined;
  const timer = setTimeout(stop, 60000 + (20000 + dwellMs) * sequence.length);
  let displayLocked = false;
  const stopWatching = watchWindowProgress(
    () => child.exitCode === null && child.signalCode === null ? stdout.length : null,
    () => {
      displayLocked = true;
      stop();
    },
    { dwellMs },
  );
  process.once("SIGINT", stop);
  process.once("SIGTERM", stop);
  try {
    const [status, signal] = await once(child, "close");
    const windows = await finishWindows?.();
    return { status, signal, stdout, stderr, resident: windows?.resident ?? resident, windows, displayLocked };
  } finally {
    stopWatching();
    clearInterval(sampler);
    clearTimeout(timer);
    process.off("SIGINT", stop);
    process.off("SIGTERM", stop);
  }
}

for (let run = 0; run < (looping ? 1 : runs); run++) {
  for (const variant of mode === "heif" ? (run % 2 ? ["sharpened","plain"] : ["plain","sharpened"]) : ["A"]) {
    const args = [flags[mode], ...sequence];
    const result = await measure(args, variant);
    const lines = result.stdout.trim().split(/\r?\n/);
    const measurements = lines.map(line => Object.fromEntries([...line.matchAll(/(\w+)=([^ ]+)/g)]
      .map(([,k,v]) => [k,Number.isFinite(+v) ? +v : v]))).filter(row => Object.keys(row).length);
    const expected = mode === "rapid" ? 1 : sequence.length;
    const selections = replay ? replaySelections(sequence, measurements) : null;
    const trace = process.env.OXY_PREVIEW_TRACE === "1"
      ? result.stderr.split(/\r?\n/).filter(line => line.startsWith("preview_trace ") ||
        line.startsWith("analysis_timing "))
      : undefined;
    const ok = replay ? selections && lines.includes("smoke complete: " + selections.at(-1) + " previews") &&
      ["response_proxy_ms", "focus_proxy_ms", "viewport_proxy_ms"].every(key =>
        measurements.filter(m => Number.isFinite(m[key])).length === expected)
      : mode === "grid" ? measurements.some(m => m.grid_first_ms && m.rows > 0)
      : mode === "grid-exit" ? completedGridExit(measurements, trace)
      : mode === "scroll" ? measurements.some(m => m.scroll_p95_ms && m.errors === 0 && m.repeat_requests === 0)
      : lines.includes("smoke complete: " + sequence.length + " previews") &&
        measurements.filter(m => m.metadata).length === sequence.length &&
        (mode === "preview" || measurements.filter(m => m.full).length === sequence.length);
    // Fixed fixtures can be served entirely from caches. A second content
    // open for an unchanged selection indicates a lost shared input.
    const opens = measurements.filter(m => m.media_opens !== undefined);
    const shared = replay || mode === "grid" || mode === "grid-exit" || mode === "scroll" ||
      (opens.length === sequence.length && opens.every(m => m.media_opens <= 1));
    const delivery = mode !== "heif" ||
      measurements.filter(m => m.delivery).map(m => m.delivery).join(",") === "tiles,artifact";
    const released = mode === "grid" || mode === "scroll" ||
      measurements.some(m => m.leases === 0 && m.reads === 0);
    const pans = measurements.filter(m => m.pan_step);
    const moved = scenario !== "pan-step" || pans.every((row, i) =>
      row.selection === selections?.[Math.floor(i / 2)] && row.pan_step === i % 2 + 1 &&
      row.offset_px === (i % 2 ? 0 : 1024) && Number.isFinite(row.pan_proxy_ms));
    if (result.displayLocked || (panning && pans.length !== 2 * expected) || !moved ||
        (scenario === "jump" && measurements.filter(m => m.jump).length !== 3) || result.status !== 0 || !lines.includes("core stopped") || !ok || !shared || !delivery || !released) {
      const failed = { run, variant, ...settings, status: result.status, signal: result.signal,
        measurements, resident: result.resident, trace, ...result.windows };
      if (result.displayLocked) failed.displayLocked = true;
      writeFileSync(report + ".failed", JSON.stringify(failed, null, 2));
      const reason = result.displayLocked ? "GPUI stopped after the macOS display locked.\n"
        : result.signal ? `GPUI interrupted (${result.signal}). Verify the display is unlocked.\n` : "";
      throw new Error(reason + result.stdout + "\n" + result.stderr);
    }
    const rss = result.stderr.match(/(\d+)\s+maximum resident set size/);
    const sample = { run, variant, peakRss: rss ? Number(rss[1]) : null, measurements, ...result.windows };
    const cpu = result.stderr.match(/([\d.]+) real\s+([\d.]+) user\s+([\d.]+) sys/);
    if (cpu) sample.seconds = { wall: +cpu[1], user: +cpu[2], kernel: +cpu[3] };
    if (trace) sample.trace = trace;
    if (looping) {
      sample.cycles = runs;
      sample.dwellMs = dwellMs;
    }
    if (looping || result.windows) {
      sample.resident = result.resident;
      sample.sampledPeakRss = result.resident.reduce((max, p) => Math.max(max, p.bytes), 0) || null;
    }
    samples.push(sample);
    writeFileSync(report, JSON.stringify({ mode, scenario, ...settings, files, samples }, null, 2));
    if (looping) console.log("full deliveries", sequence.length, "RSS samples", sample.resident.length, "sampled peak bytes", sample.sampledPeakRss);
    else console.log(mode, run + 1, variant, lines.filter(l => /_ms=/.test(l)).join(" "));
  }
}
console.log(report);
