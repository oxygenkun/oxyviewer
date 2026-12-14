// One fresh GPUI profile per run. Alternate A/B order to reduce ordering bias.
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { once } from "node:events";

const [mode, count, ...files] = process.argv.slice(2);
const runs = Number(count);
const flags = { preview: "--smoke", full: "--smoke-full", heif: "--smoke-full", grid: "--perf-grid", scroll: "--perf-scroll" };
if (!Object.hasOwn(flags, mode) || !Number.isSafeInteger(runs) || runs < 1 || !files.length ||
    (["grid","scroll","heif"].includes(mode) && files.length !== 1)) {
  throw new Error("pnpm gpui:perf <preview|full|heif|grid|scroll> <runs> <files... or directory>");
}
const binary = fileURLToPath(new URL("../../target/release/oxyviewer-gpui" +
  (process.platform === "win32" ? ".exe" : ""), import.meta.url));
const timed = process.platform === "darwin";
const reports = fileURLToPath(new URL("./.reports", import.meta.url));
mkdirSync(reports, { recursive: true });
const samples = [];
const report = join(reports, "gpui-" + mode + ".json");
// On macOS /usr/bin/time starts a child. A timeout must also stop the
// viewer when a locked screen suspends display callbacks.
async function measure(args, variant) {
  const child = spawn(timed ? "/usr/bin/time" : binary, timed ? ["-l", binary, ...args] : args, {
    detached: timed,
    env: {
      ...process.env,
      OXY_GPUI_HEIF_TILES: variant === "B" ? "1" : "0",
      OXY_GPUI_HIF_SHARPEN: "0",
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
  const timer = setTimeout(stop, 60000 + 20000 * files.length);
  process.once("SIGINT", stop);
  process.once("SIGTERM", stop);
  try {
    const [status, signal] = await once(child, "close");
    if (signal) throw new Error(`GPUI interrupted (${signal}). Verify the display is unlocked.\n${stdout}`);
    return { status, stdout, stderr };
  } finally {
    clearTimeout(timer);
    process.off("SIGINT", stop);
    process.off("SIGTERM", stop);
  }
}

for (let run = 0; run < runs; run++) {
  for (const variant of mode === "heif" ? (run % 2 ? ["B","A"] : ["A","B"]) : ["A"]) {
    const args = [flags[mode], ...files];
    const result = await measure(args, variant);
    const lines = result.stdout.trim().split(/\r?\n/);
    const measurements = lines.map(line => Object.fromEntries([...line.matchAll(/(\w+)=([^ ]+)/g)]
      .map(([,k,v]) => [k,Number.isFinite(+v) ? +v : v]))).filter(row => Object.keys(row).length);
    const ok = mode === "grid" ? measurements.some(m => m.grid_first_ms && m.rows > 0)
      : mode === "scroll" ? measurements.some(m => m.scroll_p95_ms && m.errors === 0 && m.repeat_requests === 0)
      : lines.includes("smoke complete: " + files.length + " previews") &&
        measurements.filter(m => m.metadata).length === files.length &&
        (mode === "preview" || measurements.filter(m => m.full).length === files.length);
    const delivery = mode !== "heif" || measurements.some(m =>
      m.delivery === (variant === "B" ? "tiles" : "artifact"));
    const released = mode === "grid" || mode === "scroll" ||
      measurements.some(m => m.leases === 0 && m.reads === 0);
    if (result.status !== 0 || !lines.includes("core stopped") || !ok || !delivery || !released) {
      throw new Error(result.stdout + "\n" + result.stderr);
    }
    const rss = result.stderr.match(/(\d+)\s+maximum resident set size/);
    samples.push({ run, variant, peakRss: rss ? Number(rss[1]) : null, measurements });
    writeFileSync(report, JSON.stringify({ mode, files, samples }, null, 2));
    console.log(mode, run + 1, variant, lines.filter(l => /_ms=/.test(l)).join(" "));
  }
}
console.log(report);
