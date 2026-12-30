import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./gpui-windows.ps1", import.meta.url));
const valid = value => Number.isFinite(value) && value >= 0;

// A missed final reading must not turn the last partial CPU times or
// working-set high water mark into whole-process measurements.
export function recordWindowsSample(report, line, delivered, pid) {
  let row;
  try {
    row = JSON.parse(line);
  } catch {
    return;
  }
  if (row?.seconds) {
    const { wall, user, kernel } = row.seconds;
    if ([wall, user, kernel].every(valid)) report.seconds = { wall, user, kernel };
    return;
  }
  if (!valid(row?.elapsedMs)) return;
  const { elapsedMs, bytes, peakWorkingSet, user, kernel, gpu } = row;
  if ("gpu" in row) {
    const adapters = Array.isArray(gpu) ? gpu.filter(g =>
      typeof g?.Name === "string" && g.Name.startsWith("pid_" + pid + "_"))
      .map(g => ({
        instance: g.Name,
        dedicatedBytes: valid(g.DedicatedUsage) ? g.DedicatedUsage : null,
        sharedBytes: valid(g.SharedUsage) ? g.SharedUsage : null,
      })) : [];
    report.gpu.push({ elapsedMs, adapters: adapters.length ? adapters : null });
  } else if (bytes > 0 && [bytes, peakWorkingSet, user, kernel].every(valid)) {
    report.resident.push({ elapsedMs, delivered, bytes, peakWorkingSet, user, kernel });
  }
}

export function observeWindows(pid, intervalMs, delivered, launch = spawn) {
  const report = { resident: [], gpu: [], seconds: null };
  const observer = launch("powershell.exe", [
    "-NoProfile", "-NonInteractive", "-File", script, String(pid), String(Date.now()), String(intervalMs),
  ], { windowsHide: true, stdio: ["ignore", "pipe", "ignore"] });
  const lines = createInterface({ input: observer.stdout });
  lines.on("line", line => recordWindowsSample(report, line, delivered(), pid));
  const done = new Promise(resolve => {
    observer.once("error", resolve);
    observer.once("close", resolve);
  });
  return async () => {
    const deadline = setTimeout(() => observer.kill(), 1500);
    await done;
    clearTimeout(deadline);
    return report;
  };
}
