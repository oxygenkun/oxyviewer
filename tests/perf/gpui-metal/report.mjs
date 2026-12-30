// Decode only the optional instrumented macOS zoom replay. Keep the ordinary
// callbacks and both snapshots intact, including frames without a timestamp.

function check(condition) {
  if (!condition) throw new Error("Invalid Metal zoom capture");
}

const positive = n => Number.isFinite(n) && n > 0;
const ms = seconds => Math.round(seconds * 1e6) / 1000;
const names = ["response", "focus", "viewport"];
const fitted = ["response", null, "preview"];

// IDs 1–5 follow LoupeView. During timed navigation, several visits can
// share one producer. Never borrow its earlier frame for a second click.
function targets({ results, navigation }, detail) {
  function coverage(keys) {
    const values = {};
    const missing = {};
    for (const key of keys) {
      if (!key) continue;
      values[key] = null;
      if (detail) missing[key] = { drawn: 0, submitted: 0, pending: 0, zero: 0 };
    }
    return detail ? { ...values, missing } : values;
  }
  const visits = navigation?.steps.map(({ selection, reselect, leave, after }, i) => ({
    visit: i + 1, selection: selection ?? reselect, dwellMs: leave ?? after, ...coverage(fitted),
  }));
  const selections = results.map(({ selection, response, focus, viewport, panOut, panBack, fit, fitPreview, rezoom }) => {
    const result = { selection, proxyMs: { response, focus, viewport }, ...coverage(names) };
    const motion = duration => ({ proxyMs: { viewport: duration }, ...coverage(names) });
    if (panOut !== undefined) {
      result.panOut = motion(panOut);
      result.panBack = motion(panBack);
    }
    if (fit !== undefined) {
      result.fit = { proxyMs: { response: fit, preview: fitPreview }, ...coverage(fitted) };
      result.rezoom = motion(rezoom);
    }
    return result;
  });
  return { selections, ...(visits && { visits }) };
}

function matchScenes({ scenes, cutoff }, { selections, visits }) {
  const legacy = scenes[0]?.length === 4;
  if (legacy) check(!visits && !selections[0].panOut);
  let last;
  return scenes.map(scene => {
    check(Array.isArray(scene) && scene.length === (legacy ? 4 : 6));
    const [id, level, input, drawn, view = 1, visit = 0] = scene;
    check(Number.isInteger(id) && id >= 1 && Number.isInteger(view) && view >= 0 && view <= 5 &&
      Number.isInteger(visit) && visit >= 0 &&
      Number.isInteger(level) && level >= 0 && level <= 3 &&
      positive(input) && input <= drawn && drawn <= cutoff && positive(drawn));
    let result;
    if (view === 0) {
      result = visits?.[visit - 1];
      check(result?.selection === id);
    } else {
      const step = visits ? selections[0] : selections[id - 1];
      check(step?.selection === id && visit === (visits ? visits.length + 1 : 0));
      result = [step, step.panOut, step.panBack, step.fit, step.rezoom][view - 1];
    }
    const keys = view === 0 || view === 4 ? fitted : names;
    check(result && !(keys === fitted && level === 2));
    if (last) {
      const difference = visit - last.visit || id - last.id || view - last.view;
      check(difference === 0 ? input === last.input && drawn >= last.drawn : difference > 0 && input >= last.drawn);
    }
    last = { visit, id, view, input, drawn };
    const covered = keys.slice(0, level).filter(Boolean);
    if (result.missing) for (const key of covered) result.missing[key].drawn++;
    return { result, covered, input, drawn };
  });
}

function snapshot(data, session, previous) {
  const { scenes, frames, cutoff, late } = data;
  check(positive(cutoff) && late === Boolean(previous) &&
    Array.isArray(scenes) && scenes.length > 0 && scenes.length <= 4096 &&
    Array.isArray(frames) && frames.length <= 4096);
  if (previous) {
    check(cutoff >= previous.cutoff && JSON.stringify(scenes) === JSON.stringify(previous.scenes)
      && frames.length === previous.frames.length);
  }

  const report = targets(session, scenes[0]?.length === 6);
  const targetsByScene = matchScenes(data, report);
  const sent = new Set();
  let pendingGPU = 0, pendingPresentation = 0, zeroGPU = 0, zeroPresentation = 0;
  for (const [index, frame] of frames.entries()) {
    check(Array.isArray(frame));
    const [key, submit, gpu, shown] = frame;
    check(frame.length === 4 && Number.isInteger(key) && scenes[key] && positive(submit) && submit <= cutoff);
    const { result, covered, input, drawn } = targetsByScene[key];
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
    if (shown && gpu) check(gpu <= shown);
    for (const name of covered) {
      if (!shown) {
        const missing = result.missing?.[name];
        if (missing) {
          missing.submitted++;
          if (shown === null) missing.pending++;
          else missing.zero++;
        }
        continue;
      }
      if (result[name] && frames[result[name].frame][3] <= shown) continue;
      if (result.missing) {
        delete result.missing[name];
        if (!Object.keys(result.missing).length) delete result.missing;
      }
      result[name] = { frame: index, layerMs: ms(drawn - input), submitMs: ms(submit - input),
        gpuEndMs: gpu ? ms(gpu - input) : null, presentedMs: ms(shown - input) };
    }
  }
  return { late, afterFirstSnapshotMs: previous ? ms(cutoff - previous.cutoff) : 0,
    scenes: scenes.length, submissions: frames.length, unsubmitted: scenes.length - sent.size,
    repeated: frames.length - sent.size, pendingGPU, zeroGPU, pendingPresentation, zeroPresentation,
    ...report };
}

export function metalZoomReport(measurements, session) {
  const samples = measurements.filter(row => "metal_zoom" in row).map(row => JSON.parse(row.metal_zoom));
  if (!samples.length) return;
  check(samples.length <= 2);
  return samples.map((data, i) => snapshot(data, session, samples[i - 1]));
}
