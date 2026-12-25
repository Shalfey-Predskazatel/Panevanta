const seconds = (value) => value * 1000;
// Keep the selectable and reusable rates in sync with the native cadence detector.
export const inputRates = Object.freeze([24, 25, 30, 48, 50, 60, 72, 75, 90, 100, 120, 144, 165, 180]);

function check(signal) {
  if (signal.aborted) throw signal.reason;
}

function wait(signal, ms) {
  check(signal);
  return new Promise((resolve, reject) => {
    function cancel() {
      clearTimeout(timer);
      reject(signal.reason);
    }
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", cancel);
      resolve();
    }, ms);
    signal.addEventListener("abort", cancel, { once: true });
  });
}

async function readStatus(invoke, signal) {
  check(signal);
  const status = await invoke("status");
  check(signal);
  return status;
}

async function poll(invoke, signal, limit, accept) {
  const end = performance.now() + limit;
  do {
    const status = await readStatus(invoke, signal);
    if (accept(status)) return status;
    await wait(signal, 240);
  } while (performance.now() < end);
  check(signal);
  return null;
}

const settled = (status) => status.phase === "idle" || status.phase === "error";
const nrUnavailable = "Для автоподбора с DLSS 5 требуется доступная модель NR. Проверьте комплект или отключите DLSS 5.";
const cadenceUnavailable = "Авто-FPS не подтвердил частоту. Запустите сцену с движением или выберите входную частоту вручную.";

function confirmedAutoInput(status) {
  return status.autoInput === true && status.cadenceLocked === true && inputRates.includes(status.input);
}

function ready(status, settings) {
  if (status.phase === "idle" || status.phase === "stopping") {
    throw Error("Захват остановлен. Повторите автоподбор.");
  }
  if (settings.input === 0 && status.cadenceError) throw Error(cadenceUnavailable);
  if (status.phase !== "running") return false;
  // Changing resolution cannot enable HDR in Windows or install a missing NR runtime.
  if (settings.hdr && (status.waitingForHdr || status.displayHdr === false)) {
    throw Error("Включите HDR в Windows для экрана вывода или отключите RTX HDR в автоподборе.");
  }
  if (settings.hdr && (!status.hdrOutput || !status.rtxHdrActive
      || !Number.isFinite(status.hdrPeakNits) || status.hdrPeakNits <= 0)) {
    throw Error("RTX HDR не работает в выбранном окне. Проверьте режим вывода или отключите HDR в автоподборе.");
  }
  if (status.bypassed) throw Error(status.message || "Обработка приостановлена. Проверьте выбранные эффекты.");
  if (settings.nr && status.nrLoading === false && status.nrHeight === 0) throw Error(nrUnavailable);
  // Provisional 30 FPS and stale frames from a previous profile cannot count.
  if (settings.input === 0) {
    if (status.cadenceLocked && !inputRates.includes(status.input)) throw Error(cadenceUnavailable);
    if (!confirmedAutoInput(status)) return false;
  } else if (status.autoInput || status.input !== settings.input) return false;
  return status.factor === settings.multiplier && Boolean(status.streamer) === Boolean(settings.streamer)
    && (status.streamer ? status.preview : status.overlay)
    && Number.isFinite(status.presentFps) && status.presentFps > 0
    && Number.isFinite(status.captureFps) && status.captureFps > 0
    && (!settings.nr || (!status.nrLoading && status.nrHeight > 0));
}

// Each restart gets its own log. Cadence can also lock without restarting the engine.
const runFields = ["log", "resets", "input", "factor", "cadenceLocked", "hz", "width", "height",
  "nrWidth", "nrHeight", "hdrPeakNits"];
const sameRun = (a, b) => runFields.every((key) => a[key] === b[key]);

function median(items) {
  const sorted = items.filter(Number.isFinite).sort((a, b) => a - b);
  if (!sorted.length) return null;
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
}

function requiredFactor(goal, input) {
  return Math.max(2, Math.min(6, Math.ceil(goal / (Math.max(input, 1) * 1.02))));
}

function profiles(base, factor) {
  const multiplier = base.multiplier === 1 ? 1 : factor;
  function candidate(label, height, quality, nrResolution, nrPasses = base.nrPasses, scale = base.scale) {
    const settings = { ...base, multiplier, height };
    if (multiplier !== 1) settings.quality = quality;
    if (base.nr) Object.assign(settings, { nrResolution, nrPasses });
    if (base.sr) settings.scale = scale;
    return { label, settings };
  }
  return [
    { label: "Текущие параметры", settings: { ...base, multiplier } },
    candidate("Качество", 1080, 2, 720),
    candidate("Баланс", 1080, 1, 480, 1),
    candidate("Производительность", 900, 1, 480, 1, 1.25),
    candidate("Минимальная нагрузка", 720, 0, 480, 1, 1.25),
  ];
}

function profileKey(s) {
  return [s.height, s.multiplier, s.multiplier === 1 ? 0 : s.quality, s.sr ? s.scale : 0,
    s.nr ? s.nrResolution : 0, s.nr ? s.nrPasses : 0].join("/");
}

function qualityScore(s) {
  return (s.height || 2160) * 4 + (s.multiplier === 1 ? 0 : s.quality * 380)
    + (s.sr ? s.scale * 280 : 0) + (s.nr ? (s.nrResolution || 2160) * .65 + s.nrPasses * 60 : 0);
}

async function measure(invoke, signal, profile, lockedInput) {
  // A locked rate is temporary. Preserve the user's Auto choice in the recommendation.
  const settings = lockedInput ? { ...profile.settings, input: lockedInput } : profile.settings;
  const failed = (s) => s.phase === "error" || (settings.nr && s.nrError);
  check(signal);
  await invoke("test_profile", { settings });
  // The detector can take 20 s. Allow it to restart the pipeline at the confirmed rate.
  let awaitingRate = false;
  function usable(s) {
    awaitingRate = settings.input === 0 && s.phase === "running" && !confirmedAutoInput(s);
    return ready(s, settings);
  }
  const status = await poll(invoke, signal, seconds(settings.input === 0 ? 28 : 23), (s) => failed(s) || usable(s));
  if (!status && awaitingRate) throw Error(cadenceUnavailable);
  if (!status || failed(status)) {
    return { ...profile, error: status?.nrError || status?.message || "Кадры не поступают. Проверьте, что окно открыто и видео или игра продолжаются." };
  }
  const samples = [];
  // Allow a short recovery, but never combine measurements from either side of a gap.
  for (let i = 0; i < 12 && samples.length < 8; i += 1) {
    await wait(signal, 480);
    const sample = await readStatus(invoke, signal);
    if (failed(sample)) return { ...profile, error: sample.nrError || sample.message };
    if (!usable(sample)) {
      samples.length = 0;
      continue;
    }
    if (samples.length && !sameRun(samples[0], sample)) samples.length = 0;
    samples.push(sample);
  }
  const output = samples.map((sample) => sample.presentFps);
  if (output.length < 6) {
    if (awaitingRate) throw Error(cadenceUnavailable);
    return { ...profile, error: "Слишком мало кадров для замера. Держите исходное окно открытым и запустите движущуюся сцену." };
  }
  const last = samples.at(-1);
  return {
    ...profile,
    fps: median(output),
    low: Math.min(...output),
    capture: median(samples.map((sample) => sample.captureFps)),
    delay: median(samples.map((sample) => sample.latencyMs)),
    hz: last.hz,
    input: last.input,
    cadenceLocked: last.cadenceLocked,
  };
}

export async function tuneWindow({ invoke, source, settings, goal, effects, signal, progress, nrAvailable }) {
  check(signal);
  if (effects.nr && nrAvailable === false) throw Error(nrUnavailable);
  const base = { ...settings, sr: effects.sr, hdr: effects.hdr, nr: effects.nr,
    multiplier: effects.vfg ? requiredFactor(goal, settings.input || 30) : 1 };
  const results = [];
  const tried = new Set();
  let factor = base.multiplier;
  let lockedInput = 0;
  let started = false;
  async function tryProfile(profile) {
    check(signal);
    const key = profileKey(profile.settings);
    if (tried.has(key)) return;
    tried.add(key);
    const previous = await readStatus(invoke, signal);
    if (!settled(previous)) {
      await invoke("stop");
      if (!await poll(invoke, signal, seconds(10), settled)) throw Error("Предыдущий тест ещё завершает работу.");
    }
    check(signal);
    progress(profile.label, results.length + 1);
    const trial = await measure(invoke, signal, profile, lockedInput);
    check(signal);
    results.push(trial);
  }
  const displaySupportsGoal = (r) => Number.isFinite(r.hz) && r.hz >= goal - 0.5;
  const qualifies = (r) => r.fps >= goal * 0.98 && r.low >= goal * 0.90 && displaySupportsGoal(r);
  try {
    await invoke("begin_tuning", { source });
    started = true;
    check(signal);
    await tryProfile(profiles(base, factor)[2]);
    if (results[0].error) throw Error(results[0].error);
    if (settings.input === 0) lockedInput = results[0].input;
    if (effects.vfg && results[0].input) factor = requiredFactor(goal, results[0].input);
    for (const profile of profiles(base, factor)) {
      await tryProfile(profile);
    }
    const near = results.filter((result) => result.fps >= goal * 0.66 && displaySupportsGoal(result));
    if (effects.vfg && factor < 6 && near.length && !results.some(qualifies)) {
      const closest = near.sort((a, b) => b.fps - a.fps)[0];
      const nextFactor = Math.min(6, Math.max(factor + 1, Math.ceil(closest.settings.multiplier * goal / closest.fps)));
      await tryProfile({ label: `Повышенный множитель ${nextFactor}×`, settings: { ...closest.settings, multiplier: nextFactor } });
    }
  } finally {
    if (started) await invoke("end_tuning");
  }
  check(signal);
  const measured = results.filter((result) => result.fps !== undefined);
  const reaching = measured.filter(qualifies)
    .sort((a, b) => qualityScore(b.settings) - qualityScore(a.settings) || (a.delay ?? Infinity) - (b.delay ?? Infinity));
  const fastest = measured.sort((a, b) => b.fps - a.fps || b.low - a.low);
  return { best: reaching[0] || fastest[0], reached: reaching.length > 0, results };
}
