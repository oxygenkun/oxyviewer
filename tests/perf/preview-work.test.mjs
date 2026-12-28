import assert from "node:assert/strict";
import test from "node:test";
import { summarizeReport, summarizeTrace } from "./preview-work.mjs";

const trace = (...events) => events.map((event, i) => `preview_trace us=${i} event=${event}`);

test("a promoted neighbor has one producer, separate waiters and a later cache hit", () => {
  const report = summarizeTrace([
    ...trace("request id=neighbor-1-0 level=Full priority=Loupe",
      "start job=7 level=Full priority=Loupe",
      "enqueue id=neighbor-1-0 job=7",
      "request id=loupe-2 level=Full priority=Loupe",
      "join_active id=loupe-2 job=7",
      "media_return job=7 read_bytes=Some(2048)",
      "end job=7 consumers=2 cancelled=false tail_us=None",
      "request id=full-2 level=Full priority=Loupe",
      "hit id=full-2 job=7"),
    "preview_trace dropped=0",
  ]);
  assert.equal(report.dropped, 0);
  assert.equal(report.peak, 1);
  assert.equal(report.openAtSnapshot, 0);
  assert.equal(report.groups.neighbor.starts, 1);
  assert.equal(report.groups.neighbor.readBytes, 2048);
  assert.equal(report.groups.selected.requests, 2);
  assert.equal(report.groups.selected.starts, 0);
  assert.equal(report.groups.selected.joins, 1);
  assert.equal(report.groups.selected.hits, 1);
  assert.equal(report.groups.selected.readBytes, null);
});

test("counts HEIF artifact fallback once and separates sessions from queue jobs", () => {
  const lines = trace("heif_request id=full-1 purpose=Selected",
    "request id=full-1 level=Full priority=Loupe",
    "enqueue id=full-1 job=2", "start job=2",
    "heif_request id=full-2 purpose=Neighbor priority=Loupe",
    "session_start id=full-2",
    "session_end id=full-2 cancelled=true tail_us=Some(1200)",
    "end job=2 cancelled=false tail_us=None");
  const report = summarizeTrace(lines);
  assert.equal(report.peak, 2);
  assert.equal(report.groups.selected.requests, 1);
  assert.equal(report.groups.selected.sessions, 0);
  assert.equal(report.groups.neighbor.sessions, 1);
  assert.equal(report.groups.neighbor.cancelled, 1);
  assert.equal(report.groups.neighbor.tailsUs.p95, 1200);
});

test("keeps each process separate and exposes incomplete or ambiguous snapshots", () => {
  const lines = trace("request id=other level=Thumbnail priority=Visible",
    "request id=other level=Thumbnail priority=Preload",
    "enqueue id=other job=4", "start job=4", "end job=9");
  const failed = summarizeReport(JSON.stringify({ trace: lines }))[0];
  assert.equal(failed.ambiguous, 1);
  assert.equal(failed.groups.unknown.starts, 1);
  assert.equal(failed.groups.folder.requests, 1);
  assert.equal(failed.openAtSnapshot, 1);
  assert.equal(failed.unmatchedEnds, 1);
  assert.equal(failed.dropped, null);
  const stderr = ["private paths outside the trace", ...lines, "preview_trace dropped=3"].join("\n");
  assert.equal(summarizeReport(stderr)[0].dropped, 3);
  const sample = { trace: lines };
  assert.deepEqual(summarizeReport(JSON.stringify({ samples: [sample, sample] })), [failed, failed]);
  assert.throws(() => summarizeReport("no report"), /Missing preview trace/);
  assert.throws(() => summarizeReport(stderr + "\n" + stderr), /one process/);
});
