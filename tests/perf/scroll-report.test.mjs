import assert from "node:assert/strict";
import test from "node:test";
import { completedGridExit, scrollReport } from "./scroll-report.mjs";
import { checkRetention, computeMetrics, parseArgs } from "./perf-e2e.mjs";

test("GPUI short grid visits require the first frame, deadline and clean shutdown in sequence", () => {
  const frame = { grid_first_ms: 180, rows: 1 };
  const exit = { grid_exit_ms: 3000, errors: 0, pending: 4 };
  const join = { grid_join_ms: 70, leases: 0, reads: 0 };
  const rows = [frame, exit, join];
  assert.equal(completedGridExit(rows), true);
  const start = "preview_trace us=5 event=start job=1 level=Thumbnail priority=Visible";
  const end = "preview_trace us=9 event=end job=1 cancelled=true";
  const footer = "preview_trace dropped=0";
  assert.equal(completedGridExit(rows, [start, end, footer]), true);
  for (const trace of [[], [start, footer], [end, footer], [footer, footer], ["preview_trace dropped=1"],
    [start, end, footer, "preview_trace event=shutdown_timeout"]]) {
    assert.equal(completedGridExit(rows, trace), false);
  }
  for (const i of [0, 1, 2]) {
    assert.equal(completedGridExit(rows.toSpliced(i, 1)), false);
    assert.equal(completedGridExit([...rows, rows[i]]), false);
  }
  assert.equal(completedGridExit([frame, join, exit]), false);
  for (const [i, change] of [[0, { rows: 0 }], [0, { grid_first_ms: 3001 }], [1, { errors: 1 }],
    [1, { grid_exit_ms: 2999.99 }], [2, { leases: 1 }], [2, { reads: 1 }], [2, { grid_join_ms: NaN }]]) {
    assert.equal(completedGridExit(rows.with(i, { ...rows[i], ...change })), false);
  }
});

test("a short retention run requires an explicit folder and exact count", () => {
  const args = ["--folder", "photos", "--retain-thumbnails"];
  assert.equal(parseArgs([...args, "30", "--cold-cache"]).retain, 30);
  assert.throws(() => parseArgs(["--retain-thumbnails", "30"]), /retain-thumbnails/);
  for (const suffix of [[], ["0"], ["2.5"], ["30", "--grid-scroll"], ["30", "--select-name", "x"],
    ["30", "--runs", "0"], ["30", "--await-mark", "start"], ["30", "--update-baseline"]]) {
    assert.throws(() => parseArgs([...args, ...suffix]), /retain-thumbnails/);
  }
});

test("all four jumps must preserve the decoded set without errors or native requests", () => {
  const warmed = { name: "folder-thumbnails:warmed", detail: { count: 30, unavailable: 0, elapsedMs: 871 } };
  const done = { name: "resource:stress-complete", detail: { mode: "folder-thumbnails", count: 30,
    unavailable: 0, nativeRequestsOnWarmScroll: 0, viewportWaitsMs: [44, 41, 50, 45] } };
  const marks = [warmed, done];
  assert.deepEqual(checkRetention(marks, 30), { folderWarmMs: 871, warmJumpMaxMs: 50 });
  assert.throws(() => checkRetention(marks, 29));
  assert.throws(() => checkRetention([done], 30));
  assert.throws(() => checkRetention([...marks, { name: "image:error" }], 30));
  for (const change of [{ count: 29 }, { unavailable: 1 }, { nativeRequestsOnWarmScroll: 1 },
    { viewportWaitsMs: [40, 40] }, { viewportWaitsMs: [10, 20, 30, null] }]) {
    assert.throws(() => checkRetention([warmed, { ...done, detail: { ...done.detail, ...change } }], 30));
  }
});

test("folder-only stops time the viewport without reporting a zero-latency photo", () => {
  const marks = [{ name: "grid-scroll:ready", detail: { folders: 2, count: 0, firstReadyMs: null, allReadyMs: 75 } }];
  assert.deepEqual(computeMetrics({ marks }), { completed: 0, gridScrollAllMs: 75 });
  marks.push({ name: "grid-scroll:ready", detail: { folders: 1, count: 2, firstReadyMs: 25, allReadyMs: 50 } });
  assert.deepEqual(computeMetrics({ marks }), { completed: 0, gridScrollFirstMs: 25, gridScrollAllMs: 75 });
});

function sample(phase, step, t, scrollOffset, viewportSize = 100) {
  return { name: step ? "grid-scroll:step" : "grid-scroll:start", t,
    detail: { phase, step: step || undefined, scrollOffset, viewportSize } };
}

test("coverage separates a blank stop from polling delay, folders and missing observations", () => {
  const run = (count, displayed, ready = true, extraStep = false) => {
    const marks = [
      sample(0, 0, 0, 0), sample(0, 1, 20, 100),
      { name: "grid-scroll:moving", detail: { phase: 0, step: 1, count: 3, displayed: 0 } },
      sample(0, 2, 40, 200),
      { name: "grid-scroll:moving", detail: { phase: 0, step: 2, count, displayed, folders: 1 } },
    ];
    if (extraStep) marks.push(sample(0, 3, 60, 300));
    if (ready) marks.push({ name: "grid-scroll:ready", detail: {
      phase: 0, count, firstReadyMs: count ? 51 : null, allReadyMs: 76, assets: ["private"],
    } });
    return scrollReport(JSON.stringify({ marks })).phases[0].coverage;
  };
  assert.deepEqual(run(3, 0), { photoSamples: 2, emptyPhotoSamples: 2, noImageAfterStopMs: 51 });
  assert.deepEqual(run(3, 1), { photoSamples: 2, emptyPhotoSamples: 1, noImageAfterStopMs: 0 });
  assert.deepEqual(run(0, 0), { photoSamples: 1, emptyPhotoSamples: 1, noImageAfterStopMs: null });
  assert.equal(run(3, 0, false).noImageAfterStopMs, null);
  assert.equal(run(3, 0, true, true).noImageAfterStopMs, null);
  assert.throws(() => run(1, 2), /coverage sample/);
});

test("WebView uses observed intervals and viewport sizes without counting readiness pauses", () => {
  const marks = [
    sample(0, 0, 10, 20), sample(0, 1, 30, 30), sample(0, 2, 70, 230, 200),
    { name: "grid-scroll:ready", t: 800, detail: { assets: ["private"] } },
    sample(1, 0, 900, 230, 200), sample(1, 1, 920, 210, 200),
  ];
  for (const surface of ["grid-scroll", "filmstrip-scroll"]) {
    const report = scrollReport(JSON.stringify({ marks }).replaceAll("grid-scroll", surface));
    assert.deepEqual(report, {
      host: "webview", surface, phases: [
        { phase: 0, startOffset: 20, endOffset: 230, elapsedMs: 60, jumps: 1, reversals: [],
          viewportsPerSecond: { count: 2, p50: 5, p95: 25, max: 25 } },
        { phase: 1, startOffset: 230, endOffset: 210, elapsedMs: 20, jumps: 0, reversals: [1],
          viewportsPerSecond: { count: 1, p50: 5, p95: 5, max: 5 } },
      ],
    });
  }
});

test("GPUI finds one trace in a text log and keeps direction through a stationary step", () => {
  const marks = [sample(0, 0, 0, 0), sample(0, 1, 20, 20), sample(0, 2, 40, 20), sample(0, 3, 50, 0)];
  const trace = "scroll_trace=" + JSON.stringify({ marks });
  const report = scrollReport(["scroll_p50_ms=30", trace, "leases=0"].join("\r\n"));
  assert.equal(report.host, "gpui");
  assert.equal(report.loading, undefined);
  assert.throws(() => scrollReport(trace + "\nleases=0 reads=1"), /did not drain/);
  assert.throws(() => scrollReport(trace + "\noffscreen_finished=12 leases=1 reads=0"), /did not drain/);
  assert.deepEqual(report.phases[0].reversals, [3]);
  assert.deepEqual(report.phases[0].viewportsPerSecond, { count: 3, p50: 10, p95: 20, max: 20 });
  assert.throws(() => scrollReport(trace + "\n" + trace), /one GPUI/);
});

test("loading reports thumbnail callbacks separately from startup and the hot sweep", () => {
  const marks = [sample(0, 0, 205, 0), sample(0, 1, 220, 20)];
  const read = (loading, loadingDropped = 0) =>
    scrollReport("scroll_trace=" + JSON.stringify({ marks, loading, loadingDropped }));
  const start = { tUs: 100000, replies: 1, workUs: 390, longestUs: 390 };
  const idle = { tUs: 150000, replies: 0, workUs: 0, longestUs: 0 };
  const burst = { tUs: 205000, replies: 3, workUs: 630, longestUs: 300 };
  const report = read([start, idle, burst]);
  assert.deepEqual(report.loading, {
    firstCallbackMs: 100,
    intervalsMs: { count: 2, p50: 50, p95: 55, max: 55 },
    longestInterval: { endMs: 205, durationMs: 55, replies: 3, workUs: 630 },
    overTwoFrames60Hz: 2, over50Ms: 1,
    replies: 4, mostReplies: 3, longestReplyUs: 390, mostWorkUs: 630,
  });
  assert.equal(report.phases[0].elapsedMs, 15);
  assert.equal(read([start]).loading.intervalsMs, null);
  assert.throws(() => read([start], 1), /Incomplete/);
  assert.throws(() => read([]), /Incomplete/);
  for (const invalid of [start, null, { ...idle, workUs: 1 }, { ...burst, longestUs: 631 },
    { ...burst, tUs: 100100 }, { ...burst, replies: 1.5 }]) {
    assert.throws(() => read([start, invalid]), /Invalid/);
  }
});

test("incomplete, out-of-order or mixed samples cannot produce speeds", () => {
  const start = sample(0, 0, 0, 0);
  const first = sample(0, 1, 16, 10);
  const read = (...marks) => scrollReport(JSON.stringify({ marks }));
  assert.throws(() => read({ name: "grid-scroll:start", detail: { phase: 0 }, t: 0 }), /invalid/);
  assert.throws(() => read(start), /Missing scroll steps/);
  assert.throws(() => read(start, sample(0, 1, 16, 10, 0)), /invalid/);
  assert.throws(() => read(first), /Inconsistent/);
  assert.throws(() => read(start, first, first), /Inconsistent/);
  assert.throws(() => read(start, first, sample(1, 0, 14, 10)), /Inconsistent/);
  assert.throws(() => read(start, first, sample(0, 2, 16, 20)), /Inconsistent/);
  assert.throws(() => read(start, { ...first, name: "filmstrip-scroll:step" }), /Inconsistent/);
});

test("GPUI separates each jump from the hot sweep after the folder drains", () => {
  const marks = [
    sample(0, 0, 0, 0), sample(0, 1, 20, 250),
    sample(1, 0, 400, 250), sample(1, 1, 420, 500),
    sample(2, 0, 420, 500), sample(2, 1, 440, 100),
    sample(3, 0, 5500, 100), sample(3, 1, 5520, 110), sample(3, 2, 5540, 90),
  ];
  const { phases } = scrollReport("scroll_trace=" + JSON.stringify({ marks }));
  assert.deepEqual(phases.map(p => p.elapsedMs), [20, 20, 20, 40]);
  assert.deepEqual(phases.map(p => p.jumps), [1, 1, 1, 0]);
  assert.deepEqual(phases.map(p => p.reversals), [[], [], [1], [1, 2]]);
});

test("matches native starts to the submitting phase without mixing clocks or exposing paths", () => {
  const submit = (requestId, priority) => ({ name: "preview:queued", t: 7,
    detail: { requestId, priority, level: "thumbnail", assetName: "private.jpg" } });
  const marks = [sample(0, 0, 5, 0), submit("private-1", "nearby"), submit("private-2", "visible"),
    submit("private-3", "visible"), sample(0, 1, 10, 200), { name: "grid-scroll:ready", detail: { phase: 0 } }];
  const trace = [
    "us=3000000 event=request id=private-1 level=Thumbnail priority=Nearby",
    "us=3000001 event=request id=private-2 level=Thumbnail priority=Visible",
    "us=3000002 event=request id=private-3 level=Thumbnail priority=Visible",
    "us=3000003 event=join_pending id=private-3 job=7",
    "us=3000123 event=start job=7 level=Thumbnail priority=Visible",
    "us=3000130 event=enqueue id=private-2 job=7 queued_us=3000010",
    "us=3000200 event=enqueue id=private-1 job=8 queued_us=3000190",
    "us=3000300 event=start job=8 level=Thumbnail priority=Visible",
    "us=3012300 event=media_return job=8 outcome=ok wait_ms=Some(8)",
    "dropped=0",
  ].map(row => "preview_trace " + row).join("\r\n");
  const read = (log, entries = marks) => scrollReport(JSON.stringify({ marks: entries }), log);
  assert.deepEqual(read(trace).phases[0].dispatch, {
    submitted: 3, matchedRequests: 3, matchedStarts: 2, visibleInFirstEight: 2, visibleInFirstEightStarts: 2,
    visibleQueueWaitUs: { count: 1, p50: 113, p95: 113, max: 113 },
    visibleAtStart: {
      count: 2,
      queueWaitUs: { count: 2, p50: 110, p95: 113, max: 113 },
      mediaCallUs: { count: 1, p50: 12000, p95: 12000, max: 12000 },
      decodeGateWaitMs: { count: 1, p50: 8, p95: 8, max: 8 },
    },
  });
  assert.ok(!JSON.stringify(read(trace)).includes("private"));
  const hit = "preview_trace us=1 event=request id=private-2 level=Thumbnail priority=Visible\n"
    + "preview_trace us=2 event=hit id=private-2\npreview_trace dropped=0";
  assert.equal(read(hit).phases[0].dispatch.visibleQueueWaitUs, null);
  assert.deepEqual(read(hit).phases[0].dispatch.visibleAtStart,
    { count: 0, queueWaitUs: null, mediaCallUs: null, decodeGateWaitMs: null });
  assert.throws(() => read(trace.replace("dropped=0", "dropped=1")), /Incomplete/);
  assert.throws(() => read(trace.replaceAll("private", "unrelated")), /No matching/);
  assert.throws(() => read(trace, marks.slice(0, -1)), /Missing final/);
  assert.throws(() => read(trace, [marks[0], marks[1], ...marks.slice(1)]), /repeated/);
});
