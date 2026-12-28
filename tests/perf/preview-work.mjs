// Offline only. Request IDs and job revisions are local to one Core process.
import { readFileSync } from "node:fs";

function distribution(values) {
  if (!values.length) return null;
  values.sort((a, b) => a - b);
  const percentile = p => values[Math.ceil(p * values.length) - 1];
  return { count: values.length, p50: percentile(.5), p95: percentile(.95), max: values.at(-1) };
}

function optional(value) {
  const digits = /^Some\((\d+)\)$/.exec(value);
  return digits ? Number(digits[1]) : undefined;
}

// A consumer's initial class can differ from the tier at which its producer runs.
// The WebView adapter reserves Full/Preload for speculative requests.
function origin(row) {
  if (!row) return "unknown";
  if (row.purpose === "Neighbor" || row.id?.startsWith("neighbor-")) return "neighbor";
  if (row.purpose === "Selected" || /^(loupe|full)-/.test(row.id)) return "selected";
  if (row.priority === "Loupe") return "selected";
  if (row.priority === "Visible") return "visible";
  if (row.priority === "Nearby") return "nearby";
  if (row.priority === "Preload" && row.level === "Full") return "neighbor";
  if (row.priority === "Preload" && row.level === "Thumbnail") return "folder";
  return "unknown";
}

export function summarizeTrace(lines) {
  const rows = lines.filter(line => line.startsWith("preview_trace ")).map(line =>
    Object.fromEntries(line.split(" ").slice(1).map(field => field.split("="))));
  if (!rows.length) throw new Error("Missing preview trace");
  const footer = rows.filter(row => row.dropped !== undefined);
  if (footer.length > 1) throw new Error("Expected one process per trace");
  const requests = new Map();
  const owners = new Map();
  const groups = {};
  const active = new Map();
  let peak = 0;
  let unmatchedEnds = 0;
  let ambiguous = 0;
  function group(request) {
    const key = origin(request);
    return groups[key] ??= { requests: 0, hits: 0, joins: 0, starts: 0, sessions: 0,
      ends: 0, cancelled: 0, readSamples: 0, readBytes: 0, tailsUs: [] };
  }
  // Enqueue logging happens after unlocking. A worker can log its start first.
  for (const row of rows) {
    if (row.event === "request" || row.event === "heif_request") {
      const first = requests.get(row.id);
      // HEIF artifact fallback goes through preview admission with the same ID.
      if (row.id !== "other" && first?.event === "heif_request" && row.event === "request") {
        requests.set(row.id, { ...row, purpose: first.purpose });
        continue;
      }
      group(row).requests++;
      if (requests.has(row.id)) {
        requests.set(row.id, null);
        ambiguous++;
      } else requests.set(row.id, row);
    }
    if (row.event === "enqueue") owners.set(row.job, row.id);
  }
  for (const row of rows) {
    const session = row.event?.startsWith("session_");
    const key = session ? "session-" + row.id : row.job;
    const request = requests.get(row.id ?? owners.get(row.job));
    switch (row.event) {
      case "hit": group(request).hits++; break;
      case "join_active":
      case "join_pending": group(request).joins++; break;
      case "session_start":
      case "start": {
        const stats = group(request);
        stats.starts++;
        if (session) stats.sessions++;
        if (active.has(key)) ambiguous++;
        active.set(key, stats);
        peak = Math.max(peak, active.size);
        break;
      }
      case "media_return": {
        const bytes = optional(row.read_bytes);
        if (bytes !== undefined) {
          const stats = group(request);
          stats.readSamples++;
          stats.readBytes += bytes;
        }
        break;
      }
      case "session_end":
      case "end": {
        const stats = active.get(key);
        if (!stats) { unmatchedEnds++; break; }
        active.delete(key);
        stats.ends++;
        if (row.cancelled === "true") stats.cancelled++;
        const tail = optional(row.tail_us);
        if (tail !== undefined) stats.tailsUs.push(tail);
        break;
      }
    }
  }
  for (const stats of Object.values(groups)) {
    stats.tailsUs = distribution(stats.tailsUs);
    if (!stats.readSamples) stats.readBytes = null;
  }
  return { dropped: footer.length ? Number(footer[0].dropped) : null, peak,
    openAtSnapshot: active.size, unmatchedEnds, ambiguous, groups };
}

export function summarizeReport(input) {
  if (!input.trimStart().startsWith("{")) return [summarizeTrace(input.split(/\r?\n/))];
  const report = JSON.parse(input);
  return (report.samples ?? [report]).map(sample => summarizeTrace(sample.trace ?? []));
}

if (import.meta.main) {
  if (!process.argv[2]) throw new Error("Pass GPUI JSON or WebView stderr logs");
  for (const file of process.argv.slice(2)) {
    for (const summary of summarizeReport(readFileSync(file, "utf8"))) console.log(JSON.stringify(summary));
  }
}
