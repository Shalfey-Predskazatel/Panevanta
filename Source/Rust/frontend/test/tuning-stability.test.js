import assert from "node:assert/strict";
import { test } from "node:test";
import { inputRates, tuneWindow } from "../src/lib/tuning.js";

const settings = Object.freeze({
  height: 1080, input: 30, multiplier: 4, quality: 2, scale: 2, nrResolution: 2160, nrPasses: 3,
});
const hdr = { vfg: false, sr: false, hdr: true, nr: false };
const nr = { ...hdr, hdr: false, nr: true };
const autoSettings = { ...settings, input: 0 };

function session(t, status = () => ({}), onCommand = () => {}) {
  const controller = new AbortController();
  const commands = [];
  const profiles = [];
  let active;
  let poll = 0;
  let now = 0;
  t.mock.method(performance, "now", () => now);
  t.mock.method(globalThis, "setTimeout", (callback, ms) => {
    now += ms;
    queueMicrotask(callback);
  });
  async function invoke(command, args) {
    commands.push(command);
    onCommand(command, controller);
    if (command === "test_profile") {
      active = args.settings;
      profiles.push(active);
      poll = 0;
    } else if (command === "end_tuning" || command === "stop") {
      active = null;
    } else if (command === "status") {
      if (!active) return { phase: "idle" };
      assert.ok(poll < 140, "profile took too long to settle");
      return {
        phase: "running", overlay: true, input: active.input || 30, hz: 180, captureFps: 30, presentFps: 120,
        autoInput: active.input === 0, cadenceLocked: false, factor: active.multiplier,
        latencyMs: 21, displayHdr: true, hdrOutput: true, rtxHdrActive: true, hdrPeakNits: 500,
        nrLoading: false, nrHeight: active.nr ? active.nrResolution : 0,
        ...status(poll++, active, profiles.length),
      };
    }
  }
  const run = (options = {}) => tuneWindow({
    invoke, source: { handle: 10, screen: false }, signal: controller.signal, progress: () => {},
    settings, effects: hdr, goal: 120, ...options,
  });
  return { run, commands, profiles, controller };
}

for (const [label, failure] of [
  ["the driver waits for Windows HDR", { waitingForHdr: true, bypassed: true, overlay: false }],
  ["other effects are active on an SDR screen", { displayHdr: false }],
  ["the output falls back to SDR", { hdrOutput: false }],
  ["the display is HDR but RTX HDR is off", { rtxHdrActive: false }],
  ["the engine did not confirm the applied HDR peak", { hdrPeakNits: null }],
  ["HDR telemetry is missing", { hdrOutput: undefined, rtxHdrActive: undefined, hdrPeakNits: undefined }],
]) {
  test("stops HDR tuning immediately when " + label, async (t) => {
    const mock = session(t, () => failure);
    await assert.rejects(mock.run(), /HDR/);
    assert.equal(mock.profiles.length, 1);
    assert.equal(mock.commands.at(-1), "end_tuning");
  });
}

test("does not recommend an earlier profile if HDR disappears during the following trial", async (t) => {
  const mock = session(t, (i, _, trial) => trial === 2 && i === 6 ? { hdrOutput: false } : {});
  await assert.rejects(mock.run(), /HDR/);
  assert.equal(mock.profiles.length, 2);
  assert.equal(mock.commands.at(-1), "end_tuning");
});

test("missing NR runtime is rejected before acquiring a capture session", async (t) => {
  const mock = session(t);
  await assert.rejects(mock.run({ effects: nr, nrAvailable: false }), /DLSS 5/);
  assert.deepEqual(mock.commands, []);
});

test("NR loading frames do not count as a successful measurement, SDR is fine without HDR", async (t) => {
  const mock = session(t, (i) => ({
    hdrOutput: false, displayHdr: false, rtxHdrActive: false, hdrPeakNits: null,
    ...(i < 3 ? { nrLoading: true, nrHeight: 0, presentFps: 240 } : { presentFps: 95 }),
  }));
  const result = await mock.run({ effects: nr });
  assert.equal(result.best.fps, 95);
  assert.equal(result.reached, false);
});

test("an inactive NR pass with no pending load cannot silently qualify", async (t) => {
  const mock = session(t, () => ({ nrHeight: 0, nrLoading: false }));
  await assert.rejects(mock.run({ effects: nr }), /DLSS 5/);
  assert.equal(mock.profiles.length, 1);
});

test("a failed NR initialization does not repeat the same failure for all profiles", async (t) => {
  const mock = session(t, () => ({ nrHeight: 0, nrError: "Модель недоступна" }));
  await assert.rejects(mock.run({ effects: nr }), /Модель недоступна/);
  assert.equal(mock.profiles.length, 1);
  assert.equal(mock.commands.at(-1), "end_tuning");
});

test("even medians use both middle samples for FPS, capture rate and latency", async (t) => {
  const mock = session(t, (i) => i % 2
    ? { presentFps: 109, captureFps: 24, latencyMs: 20 }
    : { presentFps: 120, captureFps: 30, latencyMs: 23 });
  const { best, reached } = await mock.run();
  assert.equal(best.fps, 114.5);
  assert.equal(best.capture, 27);
  assert.equal(best.delay, 21.5);
  assert.equal(best.low, 109);
  assert.equal(reached, false);
});

test("profiles preserve settings of disabled VFG, SR and NR effects", async (t) => {
  const mock = session(t);
  const result = await mock.run();
  assert.equal(mock.profiles.length, 3);
  for (const profile of [...mock.profiles, result.best.settings]) {
    assert.equal(profile.multiplier, 1);
    assert.equal(profile.quality, settings.quality);
    assert.equal(profile.scale, settings.scale);
    assert.equal(profile.nrResolution, settings.nrResolution);
    assert.equal(profile.nrPasses, settings.nrPasses);
  }
});

for (const change of [{ log: "restart.log" }, { resets: 1 }, { hz: 144 }, { cadenceLocked: true }]) {
  test("starts a fresh series after a change to " + Object.keys(change)[0], async (t) => {
    const mock = session(t, (i) => i <= 5 ? { presentFps: 180 } : { ...change, presentFps: 90 });
    const result = await mock.run();
    assert.equal(result.best.fps, 90);
    assert.equal(result.reached, false);
  });
}

test("an interruption discards earlier samples, allowing a continuous series of six", async (t) => {
  const mock = session(t, (i) => i < 6
    ? { presentFps: 180 }
    : { overlay: i !== 6, presentFps: i % 2 ? 80 : 90 });
  const result = await mock.run();
  assert.equal(result.best.fps, 85);
  assert.equal(result.best.low, 80);
});

test("six good samples followed by a lost overlay cannot qualify", async (t) => {
  const mock = session(t, (i) => ({ overlay: i <= 6 }));
  await assert.rejects(mock.run(), /мало кадров/);
  assert.equal(mock.commands.at(-1), "end_tuning");
});

test("the cadence restart can prepare HDR again and does not overwrite auto input", async (t) => {
  const mock = session(t, (i, profile) => {
    if (profile.input) return { input: profile.input };
    if (i === 0) return { autoInput: true, cadenceLocked: false };
    if (i === 1) return {
      phase: "starting", cadenceLocked: true, overlay: false, hdrOutput: false, hdrPeakNits: null,
    };
    return { input: 60, autoInput: true, cadenceLocked: true, log: "new-session.log" };
  });
  const result = await mock.run({ settings: { ...settings, input: 0 } });
  assert.equal(mock.profiles[0].input, 0);
  assert.ok(mock.profiles.slice(1).every((profile) => profile.input === 60));
  assert.equal(result.best.settings.input, 0);
  assert.equal(result.best.input, 60);
});

test("provisional FPS cannot win even if detection takes nearly the full 20 seconds", async (t) => {
  const mock = session(t, (i, profile) => {
    if (profile.input) return { presentFps: 92 };
    if (i < 82) return { input: 30, cadenceLocked: false, presentFps: 240 };
    return { input: 60, cadenceLocked: true, presentFps: 92 };
  });
  const result = await mock.run({ settings: autoSettings });
  assert.equal(result.reached, false);
  assert.equal(result.best.input, 60);
  assert.ok(result.results.every((trial) => trial.fps === 92));
  assert.ok(mock.profiles.slice(1).every((profile) => profile.input === 60));
});

for (const input of inputRates) {
  test(`the detected ${input} FPS is locked across all trials while the saved setting stays Auto`, async (t) => {
    const mock = session(t, (_, profile) => profile.input === 0 ? { input, cadenceLocked: true } : {});
    const result = await mock.run({ settings: autoSettings });
    assert.ok(mock.profiles.length > 1);
    assert.equal(mock.profiles[0].input, 0);
    assert.ok(mock.profiles.slice(1).every((profile) => profile.input === input));
    assert.ok(result.results.every((trial) => trial.input === input && trial.settings.input === 0));
  });
}

for (const [reason, signal] of [
  ["timeout", { cadenceLocked: false }],
  ["detection failure", { cadenceError: "Используется 30 FPS." }],
  ["an unknown detected rate", { input: 123, cadenceLocked: true }],
  ["missing lock telemetry", { cadenceLocked: undefined }],
  ["manual frames from a previous trial", { autoInput: false, cadenceLocked: true }],
]) {
  test("rejects provisional auto FPS on " + reason, async (t) => {
    const mock = session(t, () => signal);
    await assert.rejects(mock.run({ settings: autoSettings }), /Авто-FPS.*вручную/);
    assert.equal(mock.profiles.length, 1);
    assert.equal(mock.commands.at(-1), "end_tuning");
    if (signal.cadenceError) assert.equal(mock.commands.filter((name) => name === "status").length, 2);
  });
}

test("a lost cadence lock during the sampling interval discards the provisional series", async (t) => {
  const mock = session(t, (i) => ({ cadenceLocked: i < 6 }));
  await assert.rejects(mock.run({ settings: autoSettings }), /Авто-FPS/);
  assert.equal(mock.commands.at(-1), "end_tuning");
});

test("a changed auto rate requires another continuous series before it can be reused", async (t) => {
  const mock = session(t, (i, profile) => {
    if (profile.input) return { presentFps: 90 };
    return i < 6 ? { input: 30, cadenceLocked: true, presentFps: 180 }
      : { input: 60, cadenceLocked: true, presentFps: 90 };
  });
  const result = await mock.run({ settings: autoSettings });
  assert.equal(result.best.fps, 90);
  assert.equal(result.best.input, 60);
  assert.equal(result.reached, false);
});

for (const mismatch of [{ input: 60 }, { factor: 5 }, { streamer: true, preview: true }]) {
  test("does not mix stale telemetry when the reported " + Object.keys(mismatch)[0] + " does not match", async (t) => {
    const mock = session(t, (i) => i < 5 ? { ...mismatch, presentFps: 180 } : { presentFps: 90 });
    const result = await mock.run();
    assert.equal(result.best.fps, 90);
    assert.equal(result.reached, false);
  });
}

test("an unknown display refresh rate cannot produce a false success", async (t) => {
  const mock = session(t, () => ({ hz: 0, presentFps: 180 }));
  const result = await mock.run();
  assert.equal(result.best.fps, 180);
  assert.equal(result.reached, false);
});

test("a visible streaming preview is a valid output even without an overlay", async (t) => {
  const mock = session(t, () => ({ streamer: true, preview: true, overlay: false }));
  const result = await mock.run({ settings: { ...settings, streamer: true } });
  assert.equal(result.best.settings.streamer, true);
  assert.equal(result.reached, true);
});

test("an aborted attempt to acquire a session cleans up only a successful acquisition", async (t) => {
  const mock = session(t, undefined, (command, controller) => {
    if (command === "begin_tuning") controller.abort();
  });
  await assert.rejects(mock.run(), { name: "AbortError" });
  assert.deepEqual(mock.commands, ["begin_tuning", "end_tuning"]);
  const alreadyCancelled = new AbortController();
  alreadyCancelled.abort();
  await assert.rejects(mock.run({ signal: alreadyCancelled.signal }), { name: "AbortError" });
  assert.deepEqual(mock.commands, ["begin_tuning", "end_tuning"]);
});

test("a rejected session lock never stops someone else's capture", async (t) => {
  const mock = session(t, undefined, (command) => {
    if (command === "begin_tuning") throw Error("Захват уже идёт");
  });
  await assert.rejects(mock.run(), /Захват уже идёт/);
  assert.deepEqual(mock.commands, ["begin_tuning"]);
});

test("cancel while awaiting status never starts a new trial", async (t) => {
  const mock = session(t, undefined, (command, controller) => {
    if (command === "status") controller.abort();
  });
  await assert.rejects(mock.run(), { name: "AbortError" });
  assert.deepEqual(mock.commands, ["begin_tuning", "status", "end_tuning"]);
});

test("cancel releases the pending sample timer and ends the session exactly once", async (t) => {
  const mock = session(t);
  const pending = Symbol("sample");
  globalThis.setTimeout.mock.mockImplementation(() => {
    queueMicrotask(() => mock.controller.abort());
    return pending;
  });
  const cleared = t.mock.method(globalThis, "clearTimeout", () => {});
  await assert.rejects(mock.run(), { name: "AbortError" });
  assert.equal(cleared.mock.calls[0].arguments[0], pending);
  assert.equal(mock.commands.filter((c) => c === "end_tuning").length, 1);
  assert.equal(mock.profiles.length, 1);
});
