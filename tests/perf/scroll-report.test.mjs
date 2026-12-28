import assert from "node:assert/strict";
import test from "node:test";
import { scrollReport } from "./scroll-report.mjs";

function sample(phase, step, t, scrollOffset, viewportSize = 100) {
  return { name: step ? "grid-scroll:step" : "grid-scroll:start", t,
    detail: { phase, step: step || undefined, scrollOffset, viewportSize } };
}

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
  assert.deepEqual(report.phases[0].reversals, [3]);
  assert.deepEqual(report.phases[0].viewportsPerSecond, { count: 3, p50: 10, p95: 20, max: 20 });
  assert.throws(() => scrollReport(trace + "\n" + trace), /one GPUI/);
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
