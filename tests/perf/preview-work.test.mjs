import assert from "node:assert/strict";
import test from "node:test";
import { nativeZoomSessions, summarizeReport, summarizeTrace } from "./preview-work.mjs";

const trace = (...events) => events.map((event, i) => `preview_trace us=${i} event=${event}`);

test("memory pressure distinguishes grid coalescing from a missing host signal", () => {
  const rows = trace("memory_pressure stage=subscribed", "memory_pressure stage=signal level=Normal",
    "memory_pressure stage=signal level=Warning", "memory_pressure stage=grid level=Warning");
  const end = "preview_trace dropped=0";
  assert.deepEqual(summarizeTrace([...rows, end]).memoryPressure, [
    { traceUs: 0, stage: "subscribed" },
    { traceUs: 1, stage: "signal", level: "Normal" },
    { traceUs: 2, stage: "signal", level: "Warning" },
    { traceUs: 3, stage: "grid", level: "Warning" },
  ]);
  for (const lines of [[end], rows, [...rows, "preview_trace dropped=1"],
    [rows[1].replace("Normal", "private-name"), end], [rows[1] + " level=Warning", end],
    [rows[1].replace("us=1", "us=9007199254740993"), end], [rows[0] + " id=private", end]]) {
    assert.equal(summarizeTrace(lines).memoryPressure, undefined);
  }
});

test("volume backlog includes only started producers and uses half-open waits on the Core clock", () => {
  const rows = [
    "us=13 event=start job=9007199254740992 level=Full priority=Loupe slots=2 volume=Some(7)",
    "us=14 event=enqueue id=other job=9007199254740992 queued_us=3",
    "us=5 event=enqueue id=other job=9007199254740993 queued_us=5",
    "us=8 event=start job=9007199254740993 level=Thumbnail priority=Visible slots=4 volume=Some(7)",
    "us=6 event=enqueue id=grid-3 job=3 queued_us=6",
    "us=6 event=start job=3 level=Thumbnail priority=Nearby slots=4 volume=Some(7)",
    "us=8 event=enqueue id=grid-4 job=4 queued_us=8",
    "us=13 event=start job=4 level=Preview priority=Loupe slots=4 volume=Some(7)",
    "us=5 event=enqueue id=grid-5 job=5 queued_us=5",
    "us=5 event=start job=5 level=Thumbnail priority=Preload slots=4 volume=None",
    "us=6 event=enqueue id=never-started job=6 queued_us=5",
    "us=7 event=join_pending id=grid-7 job=9007199254740993",
    "us=9 event=join_active id=grid-8 job=9007199254740993",
    "us=10 event=hit id=grid-9 job=9007199254740993",
    "us=11 event=session_start id=full-2 slots=2",
    "dropped=0",
  ].map(row => "preview_trace " + row);
  assert.deepEqual(summarizeTrace(rows).storage, { volumes: [
    { volume: "7", queueWaitUs: { count: 4, p50: 3, p95: 10, max: 10 }, peakQueued: 2, mapped: null, stream: null },
    { volume: null, queueWaitUs: { count: 1, p50: 0, p95: 0, max: 0 }, peakQueued: 0, mapped: null, stream: null },
  ] });
});

test("keeps read volumes and modes independent of sources, counts repeated reads and excludes partial bytes", () => {
  const rows = trace(
    "enqueue id=private-name job=3 queued_us=0",
    "start job=3 level=Full priority=Loupe slots=2 volume=Some(9007199254740992)",
    "file_read serial=5 token=8 volume=Some(9007199254740993) mapped=true bytes=512 elapsed_us=55 outcome=Complete",
    "file_read serial=5 token=8 volume=Some(9007199254740993) mapped=true bytes=0 elapsed_us=0 outcome=Complete",
    "file_read serial=5 token=8 volume=Some(9007199254740993) mapped=true bytes=300 elapsed_us=2048 outcome=Failed",
    "file_read serial=6 token=9 volume=Some(9007199254740993) mapped=false bytes=900 elapsed_us=90 outcome=Cancelled",
    "file_read serial=7 token=10 volume=None mapped=false bytes=0 elapsed_us=100 outcome=Complete",
    "file_read serial=8 token=11 volume=Some(18446744073709551615) mapped=true bytes=1 elapsed_us=3 outcome=Failed",
  );
  rows.push(rows[2], "preview_trace dropped=0");
  const { storage } = summarizeTrace(rows);
  assert.deepEqual(storage.volumes, [
    { volume: "9007199254740992", queueWaitUs: { count: 1, p50: 1, p95: 1, max: 1 }, peakQueued: 1,
      mapped: null, stream: null },
    { volume: "9007199254740993", queueWaitUs: null, peakQueued: null,
      mapped: { completed: 3, bytes: 1024, elapsedUs: { count: 3, p50: 55, p95: 55, max: 55 }, failed: 1, cancelled: 0 },
      stream: { completed: 0, bytes: null, elapsedUs: null, failed: 0, cancelled: 1 } },
    { volume: null, queueWaitUs: null, peakQueued: null, mapped: null,
      stream: { completed: 1, bytes: 0, elapsedUs: { count: 1, p50: 100, p95: 100, max: 100 }, failed: 0, cancelled: 0 } },
    { volume: "18446744073709551615", queueWaitUs: null, peakQueued: null, stream: null,
      mapped: { completed: 0, bytes: null, elapsedUs: null, failed: 1, cancelled: 0 } },
  ]);
});

test("reports only known cancelled copy totals per volume and mode, apart from successful bytes", () => {
  const attempt = "file_read serial=1 token=2 volume=Some(3) mapped=true bytes=1048593 elapsed_us=12 outcome=";
  const legacy = attempt + "Cancelled";
  const small = legacy + " copied_bytes=17";
  const full = legacy + " copied_bytes=1048593";
  const read = (...events) => summarizeTrace([...trace(...events), "preview_trace dropped=0"]).storage;
  const { mapped, stream } = read(attempt + "Complete", small, full,
    legacy.replace("mapped=true", "mapped=false") + " copied_bytes=0").volumes[0];
  assert.equal(mapped.cancelledBytes, 1048610);
  assert.equal(mapped.cancelled, 2);
  assert.equal(mapped.bytes, 1048593);
  assert.equal(stream.cancelledBytes, 0);
  assert.equal(stream.bytes, null);
  for (const events of [[legacy], [legacy, small], [full, legacy, small]]) {
    assert.ok(!("cancelledBytes" in read(...events).volumes[0].mapped));
  }
  for (const invalid of ["-1", "1.5", "1048594", "1 copied_bytes=1", "9007199254740992"]) {
    assert.equal(read(legacy + " copied_bytes=" + invalid), null);
  }
  for (const outcome of ["Complete", "Failed"]) assert.equal(read(attempt + outcome + " copied_bytes=1"), null);
  assert.equal(read(full.replaceAll("1048593", "9007199254740991"), small), null);
});

test("withholds storage on old, incomplete, ambiguous or malformed traces and never emits unchecked labels", () => {
  const [enqueue, start, read] = trace(
    "enqueue id=grid-1 job=1 queued_us=0",
    "start job=1 level=Thumbnail priority=Visible slots=2 volume=Some(14)",
    "file_read serial=5 token=8 volume=Some(14) mapped=true bytes=1 elapsed_us=55 outcome=Complete",
  );
  const footer = "preview_trace dropped=0";
  for (const lines of [
    [enqueue, start, read], [read, "preview_trace dropped=1"], [read, footer + " dropped=0"],
    [enqueue, start.split(" volume=")[0], footer], [start, footer], [enqueue, enqueue, start, footer],
    [enqueue, start, ...trace("end job=1"), start, footer], [enqueue, start + " volume=None", footer],
    [enqueue + " queued_us=0", start, footer], [enqueue.replace("queued_us=0", "queued_us=2"), start, footer],
    [read, read + " event=hit", footer], [read, read.replace("bytes=1", "bytes=9007199254740991"), footer],
  ]) assert.equal(summarizeTrace(lines).storage, null);
  for (const invalid of ["Some(/private/name)", "Some(18446744073709551616)", "Some(14)=private", "Some(-1)"]) {
    const result = summarizeTrace([read.replace("Some(14)", invalid), footer]);
    assert.equal(result.storage, null);
    assert.ok(!JSON.stringify(result).includes("private"));
  }
  for (const field of ["serial=5", "token=8", "volume=Some(14)", "mapped=true", "bytes=1", "elapsed_us=55", "outcome=Complete"]) {
    assert.equal(summarizeTrace([read.replace(" " + field, ""), footer]).storage, null);
    assert.equal(summarizeTrace([read + " " + field, footer]).storage, null);
    assert.equal(summarizeTrace([read.replace(field, field + "x"), footer]).storage, null);
  }
  const samples = [{ trace: [read, footer] }, { trace: [enqueue, start, footer] }];
  const [first, second] = summarizeReport(JSON.stringify({ samples }));
  assert.equal(first.storage.volumes[0].queueWaitUs, null);
  assert.equal(second.storage.volumes[0].mapped, null);
});

test("counts distinct pins and measures only reads spanning the last observed UI release", () => {
  const rows = trace("lease_begin", "lease serial=11 action=Published(1)",
    "media_return job=5 serial=Some(11)", "end job=5 serial=Some(11)", "hit id=grid-1 serial=Some(11)",
    "lease serial=11 action=Read(2)", "lease serial=11 action=Read(3)",
    "lease serial=11 action=Released", "lease serial=11 action=Unpinned(2)",
    "lease serial=11 action=Unpinned(3)", "lease serial=11 action=Unpinned(1)",
    "lease serial=12 action=Read(4)", "lease serial=12 action=Released",
    "lease serial=12 action=Renewed", "lease serial=12 action=Unpinned(4)",
    "lease serial=13 action=Unpinned(5)", "lease serial=13 action=Read(6)");
  const report = lines => summarizeTrace([...lines, "preview_trace dropped=0"]).leases;
  assert.deepEqual(report(rows), {
    resources: 3, linkedResources: 1, publications: 1, reads: 4, released: 1, unmatchedEnds: 1, openPins: 1,
    readTailAfterReleaseUs: { count: 1, p50: 2, p95: 2, max: 2 }, cacheWrites: null,
  });
  assert.equal(report(rows.slice(1)), null);
  const refreshed = report(rows.map(row => row.replace("Renewed", "Refreshed")));
  assert.deepEqual(refreshed, report(rows));
  assert.equal(report([...rows, ...trace("lease serial=14 action=Unpinned(6)")]), null);
  assert.equal(summarizeTrace([...rows, "preview_trace dropped=1"]).leases, null);
  const tied = trace("lease_begin", "lease serial=1 action=Read(1)",
    "lease serial=1 action=Released", "lease serial=1 action=Unpinned(1)");
  tied[1] = tied[1].replace("us=1", "us=2");
  assert.equal(report(tied).readTailAfterReleaseUs.max, 1);
  [tied[1], tied[2]] = [tied[2], tied[1]];
  assert.equal(report(tied).readTailAfterReleaseUs, null);
});

test("counts observed cache payload writes once per resource without inferring missing completions", () => {
  const rows = trace("lease_begin", "lease serial=1 action=Published(11)",
    "media_return job=5 serial=Some(1)", "hit id=grid-2 serial=Some(1)",
    "lease serial=1 action=Unpinned(11)", "lease serial=1 action=Released",
    "lease serial=1 action=CacheWritten(3400)", "lease serial=2 action=CacheWritten(0)",
    "lease serial=3 action=CacheWriteFailed", "lease serial=4 action=CacheWriteSkipped",
    "lease serial=5 action=Published(12)");
  const report = lines => summarizeTrace([...lines, "preview_trace dropped=0"]).leases;
  const summary = report(rows);
  assert.deepEqual(summary.cacheWrites, { completed: 2, bytes: 3400, failed: 1, skipped: 1 });
  assert.equal(summary.publications, 2);
  assert.equal(summary.released, 1);
  assert.equal(summary.openPins, 1);
  assert.equal(report([...rows, rows[6]]), null);
  assert.equal(report(trace("lease_begin", "lease serial=1 action=CacheWritten(9007199254740992)")), null);
  assert.deepEqual(report(trace("lease_begin", "lease serial=1 action=CacheWriteFailed")).cacheWrites,
    { completed: 0, bytes: null, failed: 1, skipped: 0 });
});

test("separates shared media outcomes, worker acceptance and cancellation without guessing from timing", () => {
  const replay = (outcome, accepted) => summarizeTrace(trace(
    "request id=base-full-1 level=Thumbnail priority=Loupe",
    "enqueue id=base-full-1 job=1",
    "start job=1 level=Thumbnail priority=Loupe",
    "request id=grid-0-1 level=Thumbnail priority=Visible",
    "join_active id=grid-0-1 job=1",
    "media_return job=1 decode_ms=None wait_ms=None " + outcome,
    "end job=1 cancelled=false consumers=2 " + accepted,
  )).groups;
  const failed = replay("outcome=decode", "accepted=false");
  assert.deepEqual(failed.selected.mediaOutcomes, { decode: 1 });
  assert.deepEqual(failed.selected.workerResults, { accepted: 0, rejected: 1 });
  assert.equal(failed.selected.cancelled, 0);
  assert.equal(failed.visible.mediaOutcomes, null);
  const stale = replay("outcome=ok", "accepted=false");
  assert.deepEqual(stale.selected.mediaOutcomes, { ok: 1 });
  assert.equal(stale.selected.workerResults.rejected, 1);
  assert.equal(replay("outcome=cancelled", "").selected.mediaOutcomes.cancelled, 1);
  assert.equal(replay("outcome=unknown-text", "accepted=true").selected.mediaOutcomes, null);
  assert.equal(replay("", "").selected.mediaOutcomes, null);
  assert.equal(replay("", "").selected.workerResults, null);
});

test("reports people pipeline stages separately, including empty claims and receive waits", () => {
  const lines = [
    ...trace("request id=grid-1 level=Thumbnail priority=Preload"),
    "analysis_timing stage=prepare_admission ms=301.123",
    "analysis_timing stage=prepare_claim ms=3.750",
    "analysis_timing stage=prepare_send_wait ms=0.000",
    "analysis_timing stage=infer_receive_wait ms=0.250",
    "analysis_timing stage=infer ms=10.500",
    "analysis_timing stage=infer_send_wait ms=1.001",
    "analysis_timing stage=save ms=2.000",
    "analysis_timing stage=prepare_claim ms=0.125",
    "analysis_timing stage=infer_receive_wait ms=0.500",
    "jpeg_timing metadata_ms=0.200 decode_ms=12.000 resize_ms=2.010 orient_ms=0.009",
    "preview_trace dropped=0",
  ];
  const [report] = summarizeReport(lines.join("\r\n"));
  assert.deepEqual(Object.keys(report.groups), ["folder"]);
  assert.equal(report.groups.folder.starts, 0);
  assert.equal(report.groups.folder.decodeMs, null);
  const stages = report.peopleAnalysisMs;
  assert.equal(stages.prepare_admission.max, 301.123);
  assert.deepEqual(stages.prepare_claim, { count: 2, p50: 0.125, p95: 3.75, max: 3.75 });
  assert.equal(stages.prepare_send_wait.p50, 0);
  assert.equal(stages.infer_receive_wait.count, 2);
  assert.equal(stages.infer.p50, 10.5);
  assert.equal(stages.infer_send_wait.p50, 1.001);
  assert.equal(stages.save.count, 1);
});

test("analysis-only logs, missing stages and per-process GPUI traces do not invent preview work", () => {
  const line = "analysis_timing stage=infer ms=1.001";
  const [analysis] = summarizeReport([line, "analysis_timing stage=save ms=NaN",
    "analysis_timing stage=infer ms=-1", "analysis_timing stage=infer ms=1.2 trailing",
    "analysis_timing stage=unknown ms=9.000"].join("\n"));
  assert.deepEqual(Object.keys(analysis), ["peopleAnalysisMs"]);
  assert.equal(analysis.peopleAnalysisMs.infer.count, 1);
  assert.equal(analysis.peopleAnalysisMs.prepare_admission, null);
  assert.equal(analysis.peopleAnalysisMs.save, null);
  assert.equal(analysis.peopleAnalysisMs.unknown, undefined);
  const preview = ["preview_trace dropped=0"];
  const [first, second, third] = summarizeReport(JSON.stringify({ samples: [
    { trace: [...preview, line] },
    { trace: [...preview, "analysis_timing stage=save ms=7.000"] },
    { trace: preview },
  ] }));
  assert.deepEqual(first.peopleAnalysisMs, analysis.peopleAnalysisMs);
  assert.equal(second.peopleAnalysisMs.infer, null);
  assert.equal(second.peopleAnalysisMs.save.p50, 7);
  assert.equal(third.peopleAnalysisMs, null);
});

test("a promoted neighbor has one producer, separate waiters and a later cache hit", () => {
  const report = summarizeTrace([
    ...trace("request id=neighbor-1-0 level=Full priority=Loupe",
      "start job=7 level=Full priority=Loupe",
      "enqueue id=neighbor-1-0 job=7",
      "request id=loupe-2 level=Full priority=Loupe",
      "join_active id=loupe-2 job=7",
      "media_return job=7 read_bytes=Some(2048) decode_ms=Some(17) wait_ms=Some(0)",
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
  assert.equal(report.groups.neighbor.consumersAtEnd.max, 2);
  assert.equal(report.groups.neighbor.workerUs.max, 5);
  assert.equal(report.slowestThumbnailWorker, null);
  assert.equal(report.groups.neighbor.decodeMs.max, 17);
  assert.equal(report.groups.neighbor.decodeGateWaitMs.max, 0);
  assert.deepEqual(report.groups.neighbor.startPriorities, { Loupe: 1 });
  assert.equal(report.groups.neighbor.queueWaitUs, null);
  assert.equal(report.groups.neighbor.mediaCallUs.count, 1);
  assert.equal(report.groups.selected.requests, 2);
  assert.equal(report.groups.selected.starts, 0);
  assert.equal(report.groups.selected.joins, 1);
  assert.equal(report.groups.selected.activeJoins, 1);
  assert.equal(report.groups.selected.pendingJoins, 0);
  assert.equal(report.groups.selected.hits, 1);
  assert.equal(report.groups.selected.readBytes, null);
  assert.equal(report.groups.selected.workerUs, null);
  assert.equal(report.groups.selected.decodeMs, null);
});

test("keeps a promoted thumbnail's queue, media and gate waits with its original producer", () => {
  const report = summarizeTrace([
    "preview_trace us=10 event=request id=grid-1 level=Thumbnail priority=Visible",
    "preview_trace us=90 event=start job=7 level=Thumbnail priority=Loupe",
    "preview_trace us=105 event=enqueue id=grid-1 job=7 queued_us=31",
    "preview_trace us=124 event=request id=grid-2 level=Thumbnail priority=Loupe",
    "preview_trace us=128 event=join_active id=grid-2 job=7",
    "preview_trace us=84090 event=media_return job=7 read_bytes=Some(900) decode_ms=None wait_ms=Some(51)",
    "preview_trace us=90090 event=end job=7 consumers=2 cancelled=false",
    "jpeg_timing metadata_ms=1.234 decode_ms=56.7 resize_ms=0.5 orient_ms=0.3",
    "preview_trace dropped=0",
  ]);
  const { visible, selected } = report.groups;
  assert.deepEqual(visible.startPriorities, { Loupe: 1 });
  assert.deepEqual(visible.queueWaitUs, { count: 1, p50: 59, p95: 59, max: 59 });
  assert.equal(visible.mediaCallUs.max, 84000);
  assert.equal(visible.workerUs.max, 90000);
  assert.equal(visible.decodeGateWaitMs.max, 51);
  assert.equal(visible.decodeMs, null);
  assert.equal(selected.activeJoins, 1);
  assert.equal(selected.queueWaitUs, null);
  assert.equal(selected.mediaCallUs, null);
  assert.equal(selected.startPriorities, null);
  assert.deepEqual(report.slowestThumbnailWorker, {
    job: "7", origin: "visible", startPriority: "Loupe", cancelled: false, tailUs: null,
    workerUs: 90000, queueWaitUs: 59, mediaCallUs: 84000, decodeGateWaitMs: 51,
  });
});

test("source and decoder times stay within one native call without imputing missing phases", () => {
  const calls = [
    "source_us=Some(101) decode_us=Some(107)",
    "source_us=Some(102) decode_us=None",
    "source_us=None decode_us=Some(105)",
    "source_us=Some(99) decode_us=Some(111)",
    "source_us=Some(109) decode_us=Some(100)",
    "",
  ];
  const rows = calls.flatMap((fields, job) => [
    `preview_trace us=100 event=start job=${job} level=Thumbnail priority=Visible`,
    `preview_trace us=110 event=media_return job=${job} ${fields}`,
    `preview_trace us=112 event=end job=${job}`,
  ]);
  const stats = summarizeTrace(rows).groups.unknown;
  assert.equal(stats.mediaCallUs.count, 6);
  assert.deepEqual(stats.startToSourceUs, { count: 3, p50: 2, p95: 9, max: 9 });
  assert.deepEqual(stats.startToDecodeUs, { count: 3, p50: 5, p95: 7, max: 7 });
  assert.deepEqual(stats.sourceToDecodeUs, { count: 1, p50: 6, p95: 6, max: 6 });
});

test("counts the first decode after an interim only inside the same worker", () => {
  const rows = [
    ["None", "Some(114)"], ["Some(105)", "Some(105)"], ["None", "Some(109)"],
    ["None", "Some(125)"], ["None", "None"], ["None", "Some(110)"],
  ].flatMap(([first, final], job) => [
    `preview_trace us=100 event=start job=${job} level=Full`,
    `preview_trace us=110 event=media_return job=${job} decode_us=${first}`,
    `preview_trace us=120 event=end job=${job} first_decode_us=${final}`,
  ]);
  const { startToDecodeUs, interimToDecodeUs } = summarizeTrace(rows).groups.unknown;
  assert.deepEqual(startToDecodeUs, { count: 1, p50: 5, p95: 5, max: 5 });
  assert.deepEqual(interimToDecodeUs, { count: 2, p50: 0, p95: 4, max: 4 });
});

test("ranks completed thumbnail workers by occupancy alone and never echoes request IDs or paths", () => {
  const report = summarizeTrace([
    "preview_trace us=1 event=request id=private-id level=Thumbnail priority=Preload path=/private/photo",
    "preview_trace us=2 event=enqueue id=private-id job=12 queued_us=1",
    "preview_trace us=3 event=start job=12 level=Thumbnail priority=private",
    "preview_trace us=4 event=start job=13 level=Full priority=Loupe",
    "preview_trace us=5 event=start job=14 level=Thumbnail priority=Visible",
    "preview_trace us=9 event=media_return job=12 wait_ms=Some(0)",
    "preview_trace us=80 event=end job=12 cancelled=true tail_us=Some(31)",
    "preview_trace us=85 event=enqueue id=other job=15 queued_us=84",
    "preview_trace us=250 event=start job=15 level=Thumbnail priority=Visible",
    "preview_trace us=290 event=end job=15 cancelled=false",
    "preview_trace us=310 event=end job=13 cancelled=false",
    "preview_trace us=320 event=start job=/private/name level=Thumbnail",
    "preview_trace us=850 event=end job=/private/name",
  ]);
  assert.deepEqual(report.slowestThumbnailWorker, {
    job: "12", origin: "folder", startPriority: null, cancelled: true, tailUs: 31,
    workerUs: 77, queueWaitUs: 2, mediaCallUs: 6, decodeGateWaitMs: 0,
  });
  assert.equal(report.openAtSnapshot, 1);
  assert.ok(!JSON.stringify(report).includes("private"));
});

test("a pending join and departed waiters do not multiply shared work", () => {
  const report = summarizeTrace(trace(
    "request id=grid-1 level=Thumbnail priority=Preload",
    "enqueue id=grid-1 job=8",
    "request id=grid-2 level=Thumbnail priority=Visible",
    "join_pending id=grid-2 job=8",
    "start job=8 level=Thumbnail priority=Visible",
    "media_return job=8 decode_ms=None wait_ms=None",
    "end job=8 consumers=0 cancelled=false",
    "request id=grid-3 level=Thumbnail priority=Preload",
    "enqueue id=grid-3 job=9",
    "start job=9 level=Thumbnail priority=Preload",
  ));
  const { visible, folder } = report.groups;
  assert.deepEqual(folder.startPriorities, { Visible: 1, Preload: 1 });
  assert.equal(visible.joins, 1);
  assert.equal(visible.pendingJoins, 1);
  assert.equal(visible.activeJoins, 0);
  assert.equal(visible.consumersAtEnd, null);
  assert.deepEqual(folder.consumersAtEnd, { count: 1, p50: 0, p95: 0, max: 0 });
  assert.deepEqual(folder.workerUs, { count: 1, p50: 2, p95: 2, max: 2 });
  assert.equal(folder.decodeMs, null);
  assert.equal(folder.decodeGateWaitMs, null);
  assert.equal(report.openAtSnapshot, 1);
});

test("does not assign work to the last of two conflicting admission records", () => {
  const report = summarizeTrace(trace(
    "request id=grid-1 level=Thumbnail priority=Preload",
    "request id=grid-2 level=Thumbnail priority=Visible",
    "enqueue id=grid-1 job=4 queued_us=1",
    "enqueue id=grid-2 job=4 queued_us=2",
    "start job=4 level=Thumbnail priority=Visible",
    "media_return job=4 wait_ms=Some(0)",
  ));
  assert.equal(report.ambiguous, 1);
  assert.equal(report.groups.visible.starts, 0);
  assert.equal(report.groups.folder.starts, 0);
  assert.equal(report.groups.unknown.starts, 1);
  assert.equal(report.groups.unknown.queueWaitUs, null);
  assert.equal(report.groups.unknown.mediaCallUs.count, 1);
  assert.equal(report.slowestThumbnailWorker, null);
});

test("keeps missing timings unknown on older thumbnail traces", () => {
  const report = summarizeTrace(trace("start job=11 level=Thumbnail", "end job=11"));
  assert.deepEqual(report.slowestThumbnailWorker, {
    job: "11", origin: "unknown", startPriority: null, cancelled: null, tailUs: null,
    workerUs: 1, queueWaitUs: null, mediaCallUs: null, decodeGateWaitMs: null,
  });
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
  assert.equal(report.groups.neighbor.workerUs.count, 1);
  assert.equal(report.groups.neighbor.consumersAtEnd, null);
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

const occupied = [
  "us=0 event=request id=neighbor-1-0 level=Full priority=Preload",
  "us=1 event=enqueue id=neighbor-1-0 job=1 queued_us=1",
  "us=2 event=start job=1 level=Full slots=2",
  "us=3 event=heif_request id=full-1 purpose=Selected",
  "us=4 event=session_start id=full-1 slots=2",
  "us=5 event=session_enqueue id=full-1 queued_us=3",
  "us=8 event=request id=full-2 level=Full priority=Loupe",
  "us=9 event=enqueue id=full-2 job=2 queued_us=9",
  "us=18 event=session_end id=full-1 cancelled=true cancelled_us=Some(12)",
  "us=21 event=start job=2 level=Full slots=2",
  "us=24 event=end job=1 cancelled=true cancelled_us=Some(6)",
  "us=30 event=end job=2 cancelled=false cancelled_us=None",
].map(row => "preview_trace " + row);

test("only time shared by both cancelled Full workers counts against a new selection", () => {
  const footer = "preview_trace dropped=0";
  const report = summarizeTrace([...occupied, footer]);
  assert.equal(report.groups.selected.startPriorities, null);
  assert.equal(report.groups.selected.mediaCallUs, null);
  assert.deepEqual(report.groups.selected.queueWaitUs, { count: 2, p50: 1, p95: 12, max: 12 });
  assert.deepEqual(report.fullWaits, {
    slots: 2, censored: 0, cancelledBeforeStart: 0, affected: 1,
    queuedUs: { count: 2, p50: 1, p95: 12, max: 12 },
    saturatedUs: { count: 2, p50: 0, p95: 6, max: 6 },
  });
  const one = occupied.map(row => row.replace("job=1 level=Full slots=2", "job=1 level=Thumbnail slots=8"));
  const separate = summarizeTrace([...one, footer]).fullWaits;
  assert.deepEqual(separate.queuedUs, report.fullWaits.queuedUs);
  assert.equal(separate.affected, 0);
  const clipped = occupied.map(row => row.replace("queued_us=9", "queued_us=15"));
  assert.equal(summarizeTrace([...clipped, footer]).fullWaits.saturatedUs.max, 3);
});

test("excludes already cancelled starts and does not invent idle time from missing rows", () => {
  const footer = "preview_trace dropped=0";
  const stale = occupied.map(row => row.replace("cancelled=false cancelled_us=None",
    "cancelled=true cancelled_us=Some(12)"));
  const waits = summarizeTrace([...stale, footer]).fullWaits;
  assert.equal(waits.cancelledBeforeStart, 1);
  assert.equal(waits.queuedUs.count, 1);
  assert.equal(waits.affected, 0);
  assert.equal(summarizeTrace(occupied).fullWaits, null);
  assert.equal(summarizeTrace([...occupied, "preview_trace dropped=1"]).fullWaits, null);
  for (const field of ["queued_us=9", "cancelled_us=Some(6)", "slots=2"]) {
    assert.equal(summarizeTrace([...occupied.map(row => row.replace(field, "")), footer]).fullWaits, null);
  }
});

test("keeps known waits before the first open Full and excludes all later starts", () => {
  const footer = "preview_trace dropped=0";
  const partial = summarizeTrace([...occupied.slice(0, -1), footer]);
  assert.equal(partial.openAtSnapshot, 1);
  assert.equal(partial.fullWaits.censored, 1);
  assert.equal(partial.fullWaits.queuedUs.count, 1);
  const early = occupied.filter(row => !row.includes("event=session_end"));
  const unknown = summarizeTrace([...early, footer]).fullWaits;
  assert.equal(unknown.censored, 2);
  assert.equal(unknown.saturatedUs, null);
  const thumbnail = "preview_trace us=1 event=start job=8 level=Thumbnail slots=8";
  const pending = summarizeTrace([thumbnail, ...occupied, footer]);
  assert.equal(pending.openAtSnapshot, 1);
  assert.deepEqual(pending.fullWaits, summarizeTrace([...occupied, footer]).fullWaits);
});

test("HEIF publication, host merge and focus use one clock, even if cleanup is cancelled", () => {
  const rows = [
    "us=100 event=loupe_stage id=full-7 stage=Selected",
    "us=200 event=heif_request id=full-7 purpose=Selected",
    "us=350 event=session_start id=full-7",
    "us=2350 event=heif_attempt id=full-7 backend=AppleImageIo",
    "us=30100 event=loupe_stage id=full-7 stage=BaseReady",
    "us=150100 event=loupe_stage id=full-7 stage=ZoomInput",
    "us=306350 event=loupe_stage id=full-7 stage=FirstTileMerged",
    "us=302350 event=heif_first_tile id=full-7",
    "us=312350 event=loupe_stage id=full-7 stage=FocusProxy",
    "us=312850 event=loupe_stage id=full-7 stage=ViewportProxy",
    "us=320000 event=heif_complete id=full-7 wait_ms=0 decode_ms=250 publish_ms=67",
    "us=780000 event=loupe_stage id=full-7 stage=FullMerged",
    "us=800000 event=session_end id=full-7 cancelled=true",
  ].map(row => "preview_trace " + row);
  const footer = "preview_trace dropped=0";
  const summary = summarizeTrace([...rows, footer]);
  assert.equal(summary.groups.selected.starts, 1);
  assert.deepEqual(summary.heifSessions, [{
    selection: 7, attempts: 1, gateWaitMs: 0, decodeMs: 250, publishMs: 67,
    selectedToBaseMs: 30, selectedToInputMs: 150, startToAttemptMs: 2,
    attemptToFirstTileMs: 300, firstTileToMergeMs: 4, inputToFocusMs: 162.25,
    mergeToFocusMs: 6, focusToViewportMs: 0.5, completeToFullMergeMs: 460, cancelled: true,
  }]);
  assert.equal(summarizeTrace([...rows, "preview_trace dropped=1"]).heifSessions, null);
  assert.deepEqual(summarizeTrace([...rows, rows[1], footer]).heifSessions, []);
});

test("HEIF fallback, incomplete sessions and WebView traces never invent host timings", () => {
  const report = summarizeTrace([
    ...trace("heif_request id=private purpose=Selected", "session_start id=private",
      "heif_attempt id=private", "heif_attempt id=private", "heif_first_tile id=private",
      "heif_request id=full-9 purpose=Selected", "session_start id=full-9",
      "heif_first_tile id=full-9", "heif_attempt id=full-9"),
    "preview_trace dropped=0",
  ]);
  assert.ok(!JSON.stringify(report).includes("private"));
  const [web, native] = report.heifSessions;
  assert.equal(web.attempts, 2);
  for (const key of ["selection", "startToAttemptMs", "attemptToFirstTileMs", "inputToFocusMs",
    "firstTileToMergeMs", "decodeMs", "cancelled"]) assert.equal(web[key], null);
  assert.equal(native.attemptToFirstTileMs, null);
  assert.equal(native.startToAttemptMs, 0.002);
});

const nativeTrace = (...events) => [...events.map(row => "preview_trace us=" + row), "preview_trace dropped=0"];

const tiffProducer = [
  "30 event=request id=loupe-3 level=Full priority=Loupe",
  "40 event=enqueue id=loupe-3 job=7 queued_us=40",
  "100 event=start job=7 level=Full",
  "110 event=media_return job=7 source_us=None decode_us=None",
  "400 event=end job=7 cancelled=false first_decode_us=None tiff_stage_us=123 tiff_wait_us=145 " +
    "tiff_source_us=167 tiff_encode_us=181 tiff_written_us=257 tiff_published_us=321",
];

test("partitions a Full TIFF producer across the interim upgrade without inferring decode", () => {
  const rows = [...tiffProducer, "170 event=request id=full-3 level=Full priority=Loupe",
    "172 event=join_active id=full-3 job=7"];
  const { full } = nativeZoomSessions(nativeTrace(...rows.toReversed()));
  const { producer } = full.get("loupe-3");
  assert.deepEqual(producer.tiff, {
    startToStageUs: 23, stagingUs: 22, admissionUs: 22, sourceUs: 14, encodeUs: 76, publishUs: 64, publishToEndUs: 79,
  });
  assert.equal(Object.values(producer.tiff).reduce((a, b) => a + b), producer.workerUs);
  assert.equal(producer.startToDecodeUs, null);
  assert.equal(producer.interimToDecodeUs, null);
  assert.deepEqual(full.get("full-3").producer.tiff, producer.tiff);
  const tied = tiffProducer.map(line => line.replace("tiff_wait_us=145", "tiff_wait_us=123"));
  assert.equal(nativeZoomSessions(nativeTrace(...tied)).full.get("loupe-3").producer.tiff.stagingUs, 0);
});

test("omits TIFF phases without a unique complete ordered Full timeline", () => {
  const read = rows => nativeZoomSessions(nativeTrace(...rows)).full.get("loupe-3")?.producer;
  const end = tiffProducer.at(-1);
  const change = replacement => tiffProducer.with(-1, replacement);
  assert.ok(!("tiff" in read(change(end.split(" tiff_stage_us")[0]))));
  for (const field of end.match(/tiff_\w+_us=\d+/g)) {
    assert.ok(!("tiff" in read(change(end.replace(" " + field, "")))));
    assert.equal(read(change(end + " " + field)), undefined);
  }
  for (const [from, to] of [["123", "99"], ["167", "182"], ["321", "401"], ["181", "-1"],
    ["257", "257.1"], ["145", "NaN"], ["321", "9007199254740992"], ["400", "4e2"]]) {
    assert.ok(!("tiff" in read(change(end.replace(from, to)))));
  }
  assert.equal(read([...tiffProducer, end]), undefined);
  assert.equal(read([...tiffProducer, tiffProducer[2]]), undefined);
  const preview = tiffProducer.map(line => line.replace("level=Full", "level=Preview"));
  assert.ok(!("tiff" in nativeZoomSessions(nativeTrace(...preview)).preview.get("loupe-3").producer));
});

test("keeps TIFF staging writes inside the encoding interval and out of the phase sum", () => {
  const read = (fields = "", end = tiffProducer.at(-1)) =>
    nativeZoomSessions(nativeTrace(...tiffProducer.with(-1, end + fields))).full.get("loupe-3").producer;
  const legacy = read();
  assert.ok(!("tiffWrites" in legacy));
  for (const us of [0, 32, 76]) {
    const producer = read(` tiff_write_us=${us} tiff_write_bytes=456`);
    assert.deepEqual(producer, { ...legacy, tiffWrites: { us, bytes: 456 } });
  }
  for (const fields of [" tiff_write_us=1", " tiff_write_bytes=456", " tiff_write_us=77 tiff_write_bytes=1",
    " tiff_write_us=-1 tiff_write_bytes=456", " tiff_write_us=1 tiff_write_bytes=0",
    " tiff_write_us=1.2 tiff_write_bytes=1", " tiff_write_us=1 tiff_write_bytes=9007199254740992"]) {
    assert.deepEqual(read(fields), legacy);
  }
  const invalid = read(" tiff_write_us=1 tiff_write_bytes=456", tiffProducer.at(-1).replace("123", "99"));
  assert.ok(!("tiff" in invalid) && !("tiffWrites" in invalid));
});

test("counts partial TIFF staging writes once under the producer's original priority", () => {
  const lines = nativeTrace(
    "10 event=request id=web level=Full priority=Preload",
    "30 event=start job=7 level=Full priority=Loupe",
    "31 event=enqueue id=web job=7 queued_us=20",
    "40 event=request id=full-2 level=Full priority=Loupe",
    "50 event=join_active id=full-2 job=7",
    "80 event=end job=7 cancelled=true tail_us=Some(1) tiff_partial_write_us=20 tiff_partial_write_bytes=456",
    "90 event=request id=neighbor-1-1-2 level=Full priority=Preload",
    "92 event=enqueue id=neighbor-1-1-2 job=8 queued_us=91",
    "93 event=start job=8 level=Full",
    "95 event=end job=8 cancelled=true tiff_partial_write_us=0 tiff_partial_write_bytes=0",
  );
  const { groups } = summarizeTrace(lines);
  assert.deepEqual(groups.neighbor.tiffPartialWrites, { jobs: 2, us: 20, bytes: 456 });
  assert.ok(!("tiffPartialWrites" in groups.selected));
  assert.ok(!("tiff" in nativeZoomSessions(lines).full.get("full-2").producer));
  assert.ok(!("tiffPartialWrites" in summarizeTrace(lines.with(-1, "preview_trace dropped=1")).groups.neighbor));
});

test("requires a complete unambiguous cancelled Full job for partial TIFF writes", () => {
  const rows = tiffProducer.slice(0, 3);
  const end = "400 event=end job=7 cancelled=true tiff_partial_write_us=300 tiff_partial_write_bytes=100";
  const read = lines => summarizeTrace(nativeTrace(...lines)).groups.selected.tiffPartialWrites;
  assert.deepEqual(read([...rows, end]), { jobs: 1, bytes: 100, us: 300 });
  for (const [from, to] of [["true", "false"], ["300", "301"], ["300", "-1"], ["=100", "=1.1"],
    ["=100", "=9007199254740992"], [" tiff_partial_write_bytes=100", ""]]) {
    assert.equal(read([...rows, end.replace(from, to)]), undefined);
  }
  for (const invalid of [[...rows, end, end], [...rows, rows[2], end], [...rows, rows[1], end],
    [rows[0], rows[2], end], [...rows, end + " tiff_partial_write_us=5"],
    [...rows, rows[1].replace("job=7", "job=9"), end], [...rows.with(1, rows[1].replace("queued_us=40", "queued_us=101")), end],
    [...rows, end + " tiff_stage_us=123"], [...rows.map(line => line.replace("level=Full", "level=Preview")), end]]) {
    assert.equal(read(invalid), undefined);
  }
  const next = [...rows, end].map(line => line.replace("loupe-3", "loupe-4").replace("job=7", "job=8"));
  assert.equal(read([...rows, end.replace("=100", "=9007199254740991"), ...next]), undefined);
});

const storeEvents = [
  "100 event=heif_request id=full-7 generation=8 purpose=Selected",
  "130 event=session_start id=full-7",
  "150 event=heif_store id=full-7 session=heif-1 generation=8 access=Take",
];
const taken = "500 event=heif_store_released session=heif-1 generation=8 reason=taken discarded=0";

test("links the exact HEIF completion clock only to a single matching taken notice", () => {
  const complete = "400 event=heif_complete id=full-7";
  const read = (...extra) => nativeZoomSessions(nativeTrace(...storeEvents, ...extra)).heif.get("full-7");
  const session = read(taken, complete);
  assert.deepEqual(session.tileCompletion, { completeUs: 400, noticeUs: 500 });
  assert.ok(!("tileCompletion" in session.timings));
  assert.deepEqual(read(taken, complete.replace("400", "500")).tileCompletion, { completeUs: 500, noticeUs: 500 });
  for (const other of [[], [complete, complete], [complete.replace("full-7", "full-8")],
    [complete.replace("400", "149")], [complete.replace("400", "501")], [complete.replace("400", "4e2")]]) {
    const invalid = read(taken, ...other);
    assert.equal(invalid.tileCompletion, undefined);
    assert.deepEqual(invalid.timings.tileStore, session.timings.tileStore);
  }
  for (const end of [taken.replace("generation=8", "generation=9"), taken.replace("heif-1", "heif-2"),
    taken.replace("taken", "cancelled"), taken.replace("taken", "replaced"), taken.replace("taken", "shutdown")]) {
    assert.equal(read(end, complete).tileCompletion, undefined);
  }
});

test("matches HEIF tile stores across reordered rows without treating worker exit as release", () => {
  const events = [...storeEvents, taken, "540 event=session_end id=full-7 cancelled=false",
    "200 event=heif_request id=private generation=8 purpose=Selected",
    "210 event=session_start id=private",
    "220 event=heif_store id=private session=heif-2 generation=8 access=Shared",
    "230 event=cancel_request id=private changed=true",
    "300 event=session_end id=private cancelled=true cancelled_us=Some(235)",
    "1800 event=heif_store_released session=heif-2 generation=8 reason=replaced discarded=9"];
  const lines = nativeTrace(...events.toReversed());
  const { heif } = nativeZoomSessions(lines);
  assert.deepEqual(heif.get("full-7").timings.tileStore, {
    access: "Take", requestToReleaseMs: 0.4, reason: "taken", discarded: 0,
  });
  const shared = heif.get("private").timings;
  assert.deepEqual(shared.tileStore, { access: "Shared", requestToReleaseMs: 1.6, reason: "replaced", discarded: 9 });
  assert.deepEqual(shared.withdrawal, { requestToWithdrawalUs: 30, changed: true });
  assert.equal(heif.get("private").cancelledUs, 235);
  const summary = summarizeTrace(lines);
  assert.deepEqual(summary.heifSessions.find(s => s.selection === null), shared);
  assert.doesNotMatch(JSON.stringify(summary), /private|full-7|heif-1|heif-2/);
  const stopped = nativeZoomSessions(nativeTrace(...storeEvents, taken.replace("taken", "shutdown")));
  assert.equal(stopped.heif.get("full-7").timings.tileStore.reason, "shutdown");
  assert.equal(nativeZoomSessions(lines.with(-1, "preview_trace dropped=1")).heif.size, 0);
});

test("keeps HEIF payload peaks with the released generation and counts one shared display frame", () => {
  const next = storeEvents.map(line => line.replace("full-7", "full-8").replace("generation=8", "generation=9"));
  const events = [...storeEvents, ...next,
    taken + " peak_tiles=12 peak_bytes=4096 discarded_bytes=0 shared_frame_bytes=4096",
    "610 event=heif_store_released session=heif-1 generation=9 reason=cancelled discarded=2" +
      " peak_tiles=4 peak_bytes=320 discarded_bytes=96 shared_frame_bytes=0"];
  const lines = nativeTrace(...events.toReversed());
  const { heif } = nativeZoomSessions(lines);
  assert.deepEqual(heif.get("full-7").timings.tileStore, {
    access: "Take", requestToReleaseMs: 0.4, reason: "taken", discarded: 0,
    peakTiles: 12, peakBytes: 4096, discardedBytes: 0, sharedFrameBytes: 4096,
  });
  assert.deepEqual(heif.get("full-8").timings.tileStore, {
    access: "Take", requestToReleaseMs: 0.51, reason: "cancelled", discarded: 2,
    peakTiles: 4, peakBytes: 320, discardedBytes: 96, sharedFrameBytes: 0,
  });
  for (const session of summarizeTrace(lines).heifSessions) {
    assert.deepEqual(session, heif.get("full-" + session.selection).timings);
  }
  const empty = nativeTrace(...storeEvents, taken.replace("taken", "shutdown") +
    " peak_tiles=0 peak_bytes=0 discarded_bytes=0 shared_frame_bytes=0");
  assert.deepEqual(summarizeTrace(empty).heifSessions[0].tileStore, {
    access: "Take", requestToReleaseMs: 0.4, reason: "shutdown", discarded: 0,
    peakTiles: 0, peakBytes: 0, discardedBytes: 0, sharedFrameBytes: 0,
  });
  // A reusable protocol store can hold independent tiles, while one
  // native consumer can still discard several crops of one Display frame.
  const retired = taken.replace("taken discarded=0", "replaced discarded=3") +
    " peak_tiles=3 peak_bytes=768 discarded_bytes=768 shared_frame_bytes=";
  for (const [access, bytes] of [["Shared", 0], ["Take", 768]]) {
    const rows = nativeTrace(...storeEvents.map(line => line.replace("Take", access)), retired + bytes);
    assert.deepEqual(summarizeTrace(rows).heifSessions[0].tileStore, {
      access, requestToReleaseMs: 0.4, reason: "replaced", discarded: 3,
      peakTiles: 3, peakBytes: 768, discardedBytes: 768, sharedFrameBytes: bytes,
    });
  }
});

test("ignores malformed HEIF store sizes without losing release timing or accepting a different store", () => {
  const release = taken.replace("taken discarded=0", "replaced discarded=3");
  const sizes = " peak_tiles=5 peak_bytes=320 discarded_bytes=96 shared_frame_bytes=0";
  const read = (...lines) => nativeZoomSessions(nativeTrace(...storeEvents, ...lines)).heif.get("full-7")?.timings.tileStore;
  const previous = read(release);
  for (const extra of [sizes.replace(" peak_tiles=5", ""), sizes.replace("=5", "=2"),
    sizes.replace("=320", "=-1"), sizes.replace("=96", "=321"), sizes.replace("=96", "=0.5"),
    sizes.replace("=0", "=321"), sizes.replace("=320", "=9007199254740992"), sizes.replace("=0", "=NaN"),
    sizes + " peak_bytes=320", sizes.replace("=5", "==5"), sizes.replace("=96", "")]) {
    assert.deepEqual(read(release + extra), previous);
    assert.deepEqual(summarizeTrace(nativeTrace(...storeEvents, release + extra)).heifSessions[0].tileStore, previous);
  }
  assert.deepEqual(read(taken + sizes), read(taken));
  assert.deepEqual(read(taken + sizes.replace("=96", "=0").replace("=5", "=0")), read(taken));
  for (const end of [release.replace("heif-1", "heif-2"), release.replace("generation=8", "generation=9")]) {
    assert.deepEqual(read(end + sizes), read());
  }
  assert.deepEqual(read(release + sizes, release + sizes), read());
  assert.equal(read(release + sizes + " generation=8 peak_bytes=320"), undefined);
});

test("omits ambiguous store bindings and leaves an unverified HEIF release unknown", () => {
  const read = (...events) => nativeZoomSessions(nativeTrace(...events)).heif.get("full-7").timings;
  const [request, start, store] = storeEvents;
  for (const bindings of [[], [store, store], [store, store.replace("full-7", "full-8")],
    [store.replace("heif-1", "other")], [store.replace("generation=8", "generation=9")],
    [store.replace("Take", "unknown")], [store.replace("150", "129")],
    [store, "90 event=request id=full-7 level=Full priority=Loupe"]]) {
    assert.ok(!("tileStore" in read(request, start, ...bindings, taken)));
  }
  for (const ends of [[], [taken, taken], [taken.replace("heif-1", "heif-2")],
    [taken.replace("generation=8", "generation=9")], [taken.replace("500", "149")],
    [taken.replace("taken", "other")], [taken + " id=full-8"], [taken.replace("discarded=0", "discarded=2")],
    [taken.replace("discarded=0", "discarded=9007199254740992")]]) {
    const row = read(...storeEvents, "290 event=session_end id=full-7 cancelled=true cancelled_us=Some(207)", ...ends);
    assert.deepEqual(row.tileStore, { access: "Take", requestToReleaseMs: null, reason: null, discarded: null });
    assert.ok(!("withdrawal" in row));
  }
  for (const reason of ["taken", "cancelled"]) {
    const row = read(request, start, store.replace("Take", "Shared"), taken.replace("taken", reason));
    assert.equal(row.tileStore.reason, null);
  }
  assert.equal(read(...storeEvents, taken.replace("taken", "cancelled")).tileStore.reason, "cancelled");
  const nativeIds = storeEvents.map(row => row.replace("generation=8", "generation=9007199254740992"));
  const matching = taken.replace("generation=8", "generation=9007199254740992");
  const mismatch = taken.replace("generation=8", "generation=9007199254740993");
  assert.equal(read(...nativeIds, mismatch).tileStore.requestToReleaseMs, null);
  assert.equal(read(...nativeIds, matching).tileStore.requestToReleaseMs, 0.4);
});

test("keeps withdrawals with unique consumers independently of producer cancellation", () => {
  const events = [
    "10 event=request id=neighbor-3-1-8 level=Full priority=Preload",
    "20 event=enqueue id=neighbor-3-1-8 job=5 queued_us=20",
    "30 event=start job=5 level=Full",
    "35 event=request id=full-4 level=Full priority=Loupe",
    "38 event=join_active id=full-4 job=5",
    "40 event=cancel_request id=neighbor-3-1-8 changed=true",
    "60 event=end job=5 cancelled=false",
    "70 event=request id=loupe-5 level=Preview priority=Loupe",
    "80 event=enqueue id=loupe-5 job=6 queued_us=80",
    "90 event=start job=6 level=Preview",
    "115 event=end job=6 cancelled=true cancelled_us=Some(110)",
  ];
  const withdraw = "51 event=cancel_request id=full-4 changed=false";
  const read = (...extra) => nativeZoomSessions(nativeTrace(...[...events, ...extra].toReversed()));
  const { full, preview, neighborProducers } = read(withdraw, "91 event=cancel_request id=loupe-5 changed=true");
  assert.deepEqual(full.get("full-4").withdrawal, { requestToWithdrawalUs: 16, changed: false });
  assert.deepEqual(preview.get("loupe-5").withdrawal, { requestToWithdrawalUs: 21, changed: true });
  assert.deepEqual(neighborProducers.get(3)[0].withdrawal, { requestToWithdrawalUs: 30, changed: true });
  assert.equal(full.get("full-4").producer.cancelled, false);
  assert.ok(!("withdrawal" in read().preview.get("loupe-5")));
  for (const extra of [[], [withdraw, withdraw], [withdraw.replace("51", "34")],
    [withdraw.replace("false", "0")], [withdraw, "31 event=heif_request id=full-4 generation=8"]]) {
    assert.ok(!("withdrawal" in read(...extra).full.get("full-4")));
  }
});

test("matches a cancelled neighbor copy to its own pin only on an unshared first read", () => {
  const token = "18446744073709551615";
  const copy = `100 event=file_read serial=8 token=${token} volume=None mapped=false bytes=300 elapsed_us=20 outcome=Cancelled`;
  const events = [
    "1 event=lease_begin",
    "10 event=request id=neighbor-3-1-8 level=Full priority=Preload",
    "20 event=enqueue id=neighbor-3-1-8 job=5 queued_us=20",
    "30 event=start job=5 level=Full",
    "40 event=lease serial=8 action=Published(14)",
    "41 event=lease serial=8 action=Unpinned(14)",
    "45 event=media_return job=5 serial=Some(8) outcome=ok",
    "60 event=end job=5 consumers=1 accepted=true serial=Some(8) cancelled=false",
    `70 event=lease serial=8 action=Read(${token})`,
    "71 event=lease serial=8 action=Released",
    copy,
    `110 event=lease serial=8 action=Unpinned(${token})`,
  ];
  const read = rows => nativeZoomSessions(nativeTrace(...rows.toReversed()))
    .neighborProducers?.get(3)?.[0]?.cancelledRead;
  const expected = { started: 70, observed: 100, unpinned: 110, bytes: 300, copiedBytes: null };
  assert.deepEqual(read(events), expected);
  const replace = (from, to) => read(events.map(row => row.replace(from, to)));
  assert.deepEqual(replace(copy, copy + " copied_bytes=0"), { ...expected, copiedBytes: 0 });
  assert.deepEqual(replace("110 event=", "100 event="), { ...expected, unpinned: 100 });
  assert.equal(read(events.slice(0, -1)), undefined);
  for (const [from, to] of [
    ["lease_begin", "untracked"], ["outcome=ok", "outcome=cancelled"],
    ["consumers=1", "consumers=2"], ["cancelled=false", "cancelled=true"],
    ["accepted=true", "accepted=false"], ["media_return job=5 serial=Some(8)", "media_return job=5 serial=Some(7)"],
    ["40 event=", "29 event="], ["70 event=", "58 event="], ["110 event=", "99 event="],
    [`token=${token}`, "token=14"], ["file_read serial=8", "file_read serial=9"],
    ["elapsed_us=20", "elapsed_us=31"], ["bytes=300", "bytes=9007199254740993"],
    ["outcome=Cancelled", "outcome=Complete"], [copy, copy + " copied_bytes=301"],
  ]) assert.equal(replace(from, to), undefined, from);
  for (const extra of [
    copy, copy.replace("Cancelled", "Complete"), copy.replace("serial=8", "serial=7"),
    "55 event=join_pending id=full-4 job=5", "56 event=join_active id=full-4 job=5",
    "69 event=hit id=full-4 job=5", "69 event=hit id=full-4 job=6 serial=Some(8)",
    "63 event=lease serial=8 action=Read(16)", "65 event=lease serial=8 action=Renewed",
    "80 event=lease serial=8 action=Read(16)", "105 event=lease serial=8 action=Refreshed",
    "67 event=lease serial=8 action=Published(16)",
  ]) assert.equal(read([...events, extra]), undefined, extra);
});

test("decode budgets distinguish reservations, separate peaks and a busy report", () => {
  const conversion = "preview_trace event=decode_budget pool=conversion slot_limit=2 byte_limit=100 active=1 active_bytes=3 peak_active=2 peak_bytes=98 active_at_peak_bytes=1";
  const analysis = "preview_trace event=decode_budget pool=pixel_input slot_limit=1 byte_limit=200 active=0 active_bytes=0 peak_active=0 peak_bytes=0 active_at_peak_bytes=0";
  const footer = "preview_trace dropped=0";
  const report = (...lines) => summarizeTrace(lines).decodeBudgets;
  assert.deepEqual(report(analysis, conversion, footer), {
    conversion: { slotLimit: 2, byteLimit: 100, active: 1, activeBytes: 3, peakActive: 2, peakBytes: 98, activeAtPeakBytes: 1 },
    pixelInput: { slotLimit: 1, byteLimit: 200, active: 0, activeBytes: 0, peakActive: 0, peakBytes: 0, activeAtPeakBytes: 0 },
  });
  const busy = "preview_trace event=decode_budget unavailable=true";
  assert.deepEqual(report(busy, footer), { unavailable: true });
  for (const bad of [conversion, busy, analysis.replace("slot_limit=1", "slot_limit=1 slot_limit=2"),
    analysis.replace("peak_active=0", "peak_active=2"), analysis.replace("active_bytes=0", "active_bytes=1"),
    analysis.replace("peak_bytes=0", "peak_bytes=201"), analysis.replace("peak_bytes=0", "peak_bytes=1"),
    analysis.replace("byte_limit=200", "byte_limit=9007199254740993")]) {
    assert.equal(report(conversion, bad, footer), undefined);
  }
  assert.equal(report(conversion, footer), undefined);
  assert.equal(report(conversion, analysis, "preview_trace dropped=1"), undefined);
  assert.equal(report(conversion, analysis), undefined);
});

test("loupe work clips crossing producers at three seconds and includes a late return after leaving", () => {
  const rows = [
    "us=10 event=start job=1",
    "us=100 event=loupe_stage id=full-1 stage=Selected",
    "us=140 event=join_active id=loupe-1 job=1",
    "us=200 event=end job=1 cancelled=false",
    "us=3000000 event=session_start id=full-1",
    "us=3000020 event=start job=2",
    "us=3000100 event=end job=2 cancelled=true",
    "us=3000140 event=loupe_stage id=full-1 stage=SelectionEnded",
    "us=3000260 event=session_end id=full-1 cancelled=true",
    "dropped=0",
  ];
  const work = parts => summarizeTrace(parts.map(row => "preview_trace " + row)).loupeWork;
  assert.deepEqual(work(rows), {
    first3s: { spanUs: 3000000, workerUs: 280, busyUs: 200, parallelUs: 80, cancelledWorkerUs: 180, completed: 2, inFlight: 1 },
    throughDrain: { spanUs: 3000160, workerUs: 440, busyUs: 360, parallelUs: 80, cancelledWorkerUs: 340, completed: 3, inFlight: 0 },
  });
  for (const index of [0, 1, 3, 4, 6, 7, 8, 9]) {
    assert.equal(work(rows.toSpliced(index, 1)), undefined);
  }
  for (const extra of [rows[1], rows[3], rows[7], "event=shutdown_timeout", "us=999 event=start job=8"]) {
    assert.equal(work(rows.toSpliced(-1, 0, extra)), undefined);
  }
  for (const [index, bad] of [[7, "us=99"], [8, "us=2999999"], [1, "us=invalid"]]) {
    assert.equal(work(rows.with(index, rows[index].replace(/^us=\d+/, bad))), undefined);
  }
  assert.equal(work(rows.with(-1, "dropped=1")), undefined);
});

test("a short loupe selection reports its actual span even when draining takes it past three seconds", () => {
  const rows = [
    "us=80 event=start job=1",
    "us=100 event=loupe_stage id=full-1 stage=Selected",
    "us=200 event=loupe_stage id=full-2 stage=Selected",
    "us=210 event=loupe_stage id=full-1 stage=SelectionEnded",
    "us=220 event=session_start id=full-2",
    "us=240 event=end job=1 cancelled=false",
    "us=3000099 event=loupe_stage id=full-2 stage=SelectionEnded",
    "us=3000120 event=session_end id=full-2 cancelled=true",
    "dropped=0",
  ];
  const work = parts => summarizeTrace(parts.map(row => "preview_trace " + row)).loupeWork;
  const throughDrain = { spanUs: 3000020, workerUs: 3000040, busyUs: 3000020, parallelUs: 20,
    cancelledWorkerUs: 2999900, completed: 2, inFlight: 0 };
  assert.deepEqual(work(rows.with(7, rows[7].replace("3000120", "260"))), {
    selectionSpanUs: 2999999,
    throughDrain: { spanUs: 2999999, workerUs: 180, busyUs: 160, parallelUs: 20,
      cancelledWorkerUs: 40, completed: 2, inFlight: 0 },
  });
  assert.deepEqual(work(rows), { selectionSpanUs: 2999999, throughDrain });
  assert.deepEqual(work(rows.with(6, rows[6].replace("3000099", "3000100"))), {
    first3s: { spanUs: 3000000, workerUs: 3000020, busyUs: 3000000, parallelUs: 20,
      cancelledWorkerUs: 2999880, completed: 1, inFlight: 1 },
    throughDrain,
  });
  for (const index of [0, 1, 2, 3, 4, 5, 6, 7, 8]) {
    assert.equal(work(rows.toSpliced(index, 1)), undefined);
  }
  for (const extra of [rows[2], rows[3], rows[7], "event=shutdown_timeout", "us=240 event=start job=1"]) {
    assert.equal(work(rows.toSpliced(-1, 0, extra)), undefined);
  }
  assert.equal(work(rows.with(3, rows[3] + " us=210")), undefined);
  assert.equal(work(rows.with(-1, "dropped=1")), undefined);
});

test("loupe wall time counts triple overlap once and skips gaps and zero-length work", () => {
  const rows = [
    "us=50 event=start job=1",
    "us=100 event=loupe_stage id=full-1 stage=Selected",
    "us=120 event=end job=1 cancelled=false",
    "us=120 event=start job=2",
    "us=130 event=end job=2 cancelled=false",
    "us=200 event=start job=3",
    "us=200 event=end job=3 cancelled=false",
    "us=3000050 event=start job=4",
    "us=3000060 event=start job=5",
    "us=3000080 event=session_start id=full-1",
    "us=3000110 event=end job=5 cancelled=true",
    "us=3000120 event=loupe_stage id=full-1 stage=SelectionEnded",
    "us=3000130 event=session_end id=full-1 cancelled=false",
    "us=3000140 event=end job=4 cancelled=false",
    "dropped=0",
  ];
  const { first3s, throughDrain } = summarizeTrace(rows.map(row => "preview_trace " + row)).loupeWork;
  assert.equal(first3s.busyUs, 80);
  assert.equal(first3s.parallelUs, 40);
  assert.equal(throughDrain.busyUs, 120);
  assert.equal(throughDrain.parallelUs, 70);
  assert.equal(throughDrain.workerUs, 220);
});
