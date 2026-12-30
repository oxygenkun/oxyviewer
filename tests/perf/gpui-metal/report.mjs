// Decode only the optional instrumented macOS zoom replay. Keep the ordinary
// callbacks and both snapshots intact, including frames without a timestamp.

function check(condition) {
  if (!condition) throw new Error("Invalid Metal zoom capture");
}

const positive = n => Number.isFinite(n) && n > 0;
const ms = seconds => Math.round(seconds * 1e6) / 1000;
const names = ["response", "focus", "viewport"];

function snapshot(data, proxies, previous) {
  const { scenes, frames, cutoff, late } = data;
  check(positive(cutoff) && late === Boolean(previous) &&
    Array.isArray(scenes) && scenes.length > 0 && scenes.length <= 4096 &&
    Array.isArray(frames) && frames.length <= 4096);
  if (previous) {
    check(cutoff >= previous.cutoff && JSON.stringify(scenes) === JSON.stringify(previous.scenes)
      && frames.length === previous.frames.length);
  }

  const selections = proxies.map(({ selection, response, focus, viewport }) => ({
    selection, proxyMs: { response, focus, viewport }, response: null, focus: null, viewport: null,
  }));
  const inputs = new Map();
  for (const scene of scenes) {
    check(Array.isArray(scene) && scene.length === 4);
    const [id, level, input, drawn] = scene;
    check(Number.isInteger(id) && id >= 1 && id <= selections.length &&
      Number.isInteger(level) && level >= 0 && level <= 3 &&
      positive(input) && input <= drawn && drawn <= cutoff && positive(drawn) &&
      (!inputs.has(id) || inputs.get(id) === input));
    inputs.set(id, input);
  }
  const sent = new Set();
  let pendingGPU = 0, pendingPresentation = 0, zeroGPU = 0, zeroPresentation = 0;
  for (const [index, frame] of frames.entries()) {
    check(Array.isArray(frame));
    const [key, submit, gpu, shown] = frame;
    check(frame.length === 4 && Number.isInteger(key) && scenes[key] && positive(submit) && submit <= cutoff);
    const [id, level, input, drawn] = scenes[key];
    check(submit >= drawn);
    if (previous) check(previous.frames[index].every((n, i) => n === null || n === frame[i]));
    for (const stamp of [gpu, shown]) {
      check(stamp === null || stamp === 0 || (positive(stamp) && stamp >= submit && stamp <= cutoff));
    }
    sent.add(key);
    if (gpu === null) pendingGPU++;
    if (gpu === 0) zeroGPU++;
    if (shown === null) pendingPresentation++;
    if (shown === 0) zeroPresentation++;
    if (!shown) continue;
    check(!gpu || gpu <= shown);
    const result = selections[id - 1];
    for (const name of names.slice(0, level)) {
      if (result[name] && frames[result[name].frame][3] <= shown) continue;
      result[name] = { frame: index, layerMs: ms(drawn - input), submitMs: ms(submit - input),
        gpuEndMs: gpu ? ms(gpu - input) : null, presentedMs: ms(shown - input) };
    }
  }
  return { late, afterFirstSnapshotMs: previous ? ms(cutoff - previous.cutoff) : 0,
    scenes: scenes.length, submissions: frames.length, unsubmitted: scenes.length - sent.size,
    repeated: frames.length - sent.size, pendingGPU, zeroGPU, pendingPresentation, zeroPresentation,
    selections };
}

export function metalZoomReport(measurements, results) {
  const samples = measurements.filter(row => "metal_zoom" in row).map(row => JSON.parse(row.metal_zoom));
  if (!samples.length) return;
  check(samples.length <= 2);
  return samples.map((data, i) => snapshot(data, results, samples[i - 1]));
}
