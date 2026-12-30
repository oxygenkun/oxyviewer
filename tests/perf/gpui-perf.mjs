// One fresh GPUI profile per run. Alternate A/B order to reduce ordering bias.
import { execFile, spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { closeSync, mkdirSync, openSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { once } from "node:events";
import { replayOptions, windowReplayCount } from "./gpui-zoom-report.mjs";
import { completedGridExit } from "./scroll-report.mjs";
import { checkWindowDisplay, watchWindowProgress } from "./window-display.mjs";
import { observeWindows } from "./gpui-windows.mjs";

const binary = process.env.OXY_GPUI_BINARY || fileURLToPath(new URL("../../target/release/oxyviewer-gpui" +
  (process.platform === "win32" ? ".exe" : ""), import.meta.url));
const defaultReports = process.env.OXY_GPUI_REPORT_DIR || fileURLToPath(new URL("./.reports", import.meta.url));

// On macOS /usr/bin/time starts a child. A timeout must also stop the
// viewer when a locked screen suspends display callbacks.
async function measureWindow({ args, variant, mode, scenario, dwellMs, settings }) {
  const looping = mode === "loop";
  const timed = process.platform === "darwin" && !looping;
  const panning = scenario === "pan" || scenario === "pan-step";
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
  let stopped;
  function stop(reason) {
    if (stopped || !child.pid || child.exitCode !== null || child.signalCode !== null) return;
    stopped = reason;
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
  const timeoutMs = 60000 + (20000 + dwellMs) * (args.length - 1);
  const timer = setTimeout(() => stop("timeout"), timeoutMs);
  const stopWatching = watchWindowProgress(
    () => child.exitCode === null && child.signalCode === null ? stdout.length : null,
    () => stop("displayLocked"),
    { dwellMs },
  );
  process.once("SIGINT", stop);
  process.once("SIGTERM", stop);
  try {
    const [status, signal] = await once(child, "close");
    const windows = await finishWindows?.();
    return { status, signal, stdout, stderr, resident: windows?.resident ?? resident, windows, stopped, timeoutMs };
  } finally {
    stopWatching();
    clearInterval(sampler);
    clearTimeout(timer);
    process.off("SIGINT", stop);
    process.off("SIGTERM", stop);
  }
}

// Publish only complete files, even if serialization or writing fails.
function publish(path, value) {
  const json = JSON.stringify(value, null, 2);
  const temp = path + "." + process.pid + ".tmp";
  const fd = openSync(temp, "wx");
  try {
    try {
      writeFileSync(fd, json);
    } finally {
      closeSync(fd);
    }
    renameSync(temp, path);
  } catch (error) {
    rmSync(temp, { force: true });
    throw error;
  }
}

function checkSample({ scenario, mode, sequence, run }, lines, measurements, trace) {
  const complete = n => lines.includes("smoke complete: " + n + " previews");
  if (measurements.some(m => "zoom_stall" in m)) return "zoom_stall";
  if (!lines.includes("core stopped")) return "missingCoreStop";
  if (mode === "zoom" || mode === "rapid") {
    // Checking aggregate event counts misses events on the wrong selection.
    const count = windowReplayCount(measurements, run + 1, scenario, sequence);
    if (!complete(count)) return "missingCompletion";
  } else if (mode === "grid") {
    if (!measurements.some(m => m.grid_first_ms && m.rows > 0)) return "missingGridFrame";
  } else if (mode === "grid-exit") {
    if (!completedGridExit(measurements, trace)) return "invalidGridExit";
  } else if (mode === "scroll") {
    if (!measurements.some(m => m.scroll_p95_ms && m.errors === 0 && m.repeat_requests === 0)) return "invalidScroll";
    if (scenario === "jump" && measurements.filter(m => m.jump).length !== 3) return "missingJump";
  } else {
    if (!complete(sequence.length) || measurements.filter(m => m.metadata).length !== sequence.length ||
        (mode !== "preview" && measurements.filter(m => m.full).length !== sequence.length)) return "missingCompletion";
    // Fixed fixtures may be served entirely from caches. A second content
    // open for an unchanged selection indicates a lost shared input.
    const opens = measurements.filter(m => m.media_opens !== undefined);
    if (opens.length !== sequence.length || !opens.every(m => m.media_opens <= 1)) return "invalidMediaOpens";
    if (mode === "heif" && measurements.filter(m => m.delivery).map(m => m.delivery).join(",") !== "tiles,artifact") {
      return "invalidDelivery";
    }
    if (!measurements.some(m => m.leases === 0 && m.reads === 0)) return "missingRelease";
  }
}

export async function runGpuiPerf(argv, { reports = defaultReports, measure = measureWindow } = {}) {
  const [scenario, count, ...files] = argv;
  const mode = ({ jump: "scroll", pan: "zoom", "pan-step": "zoom", tour: "rapid" })[scenario] ?? scenario;
  const runs = Number(count);
  const looping = mode === "loop";
  const dwellMs = looping ? Number(process.env.OXY_GPUI_LOOP_DWELL_MS ?? 0) : 0;
  if (!Number.isSafeInteger(dwellMs) || dwellMs < 0 || dwellMs > 60000) {
    throw new Error("OXY_GPUI_LOOP_DWELL_MS must be in 0..60000");
  }
  const settings = replayOptions(mode, process.env.OXY_GPUI_HIF_SHARPEN);
  const flags = { zoom: "--perf-zoom", rapid: "--perf-rapid", loop: "--smoke-full", preview: "--smoke", full: "--smoke-full", heif: "--smoke-full", grid: "--perf-grid", "grid-exit": "--perf-grid-exit", scroll: "--perf-scroll" };
  if (!Object.hasOwn(flags, mode) || !Number.isSafeInteger(runs) || runs < 1 || !files.length ||
      (looping && (files.length < 2 || files.length * runs > 1000)) ||
      (["grid","grid-exit","scroll","heif"].includes(mode) && files.length !== 1)) {
    throw new Error("pnpm gpui:perf <zoom|pan|pan-step|rapid|tour|preview|full|loop|heif|grid|grid-exit|jump|scroll> <runs> <files... or directory>");
  }
  // Loop mode reuses the same viewer and profile across every pass.
  const sequence = looping ? Array.from({length: runs}, () => files).flat()
    : mode === "heif" ? [...files, ...files] : files;
  mkdirSync(reports, { recursive: true });
  const batch = { mode, scenario, ...settings, files };
  const samples = [];
  const report = join(reports, "gpui-" + scenario + ".json");

  for (let run = 0; run < (looping ? 1 : runs); run++) {
    const variants = mode === "heif" ? (run % 2 ? ["sharpened", "plain"] : ["plain", "sharpened"]) : ["A"];
    for (const variant of variants) {
      const args = [flags[mode], ...sequence];
      const fail = details => publish(report + ".failed", {
        ...batch, requestedRuns: runs, completedSamples: samples, run, variant, ...details,
      });
      let result;
      try {
        result = await measure({ args, variant, mode, scenario, dwellMs, settings });
      } catch (error) {
        // A confirmed lock before the first launch has no sample to save.
        if (samples.length || !error.displayLocked) {
          fail({ failure: error.displayLocked ? "displayLocked" : "launch", displayLocked: error.displayLocked,
            status: null, signal: null, measurements: [], resident: [] });
        }
        throw error;
      }
      const lines = result.stdout.trim().split(/\r?\n/);
      // An empty viewport is "0x0", which Number would parse as hexadecimal.
      const measurements = lines.map(line => Object.fromEntries([...line.matchAll(/(\w+)=([^ ]+)/g)]
        .map(([,k,v]) => [k,!k.endsWith("_pt") && Number.isFinite(+v) ? +v : v]))).filter(row => Object.keys(row).length);
      const trace = process.env.OXY_PREVIEW_TRACE === "1"
        ? result.stderr.split(/\r?\n/).filter(line => line.startsWith("preview_trace ") ||
          line.startsWith("analysis_timing "))
        : undefined;
      const { status, signal, stopped } = result;
      let failure = stopped ?? (signal ? "signal" : status !== 0 ? "exit" : undefined);
      let reason;
      if (!failure) {
        try {
          failure = checkSample({ scenario, mode, sequence, run }, lines, measurements, trace);
        } catch (error) {
          failure = "invalidReplay";
          reason = error.message;
        }
      }
      if (failure) {
        fail({ failure, reason, status, signal, measurements, resident: result.resident, trace, ...result.windows,
          ...(failure === "displayLocked" && { displayLocked: true }),
          ...(failure === "timeout" && { timeoutMs: result.timeoutMs }) });
        throw new Error(`GPUI ${scenario} run ${run + 1} ${variant}: ${reason ?? failure}\n${result.stdout}\n${result.stderr}`);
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
      if (looping) console.log("full deliveries", sequence.length, "RSS samples", sample.resident.length, "sampled peak bytes", sample.sampledPeakRss);
      else console.log(mode, run + 1, variant, lines.filter(l => /_ms=/.test(l)).join(" "));
    }
  }
  publish(report, { ...batch, samples });
  console.log(report);
}

if (import.meta.main) await runGpuiPerf(process.argv.slice(2));
