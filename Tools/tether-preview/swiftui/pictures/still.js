// Runs in the page before the app, so that the same app always gives the same picture (take.py).
//
// - Time stands still. It moves on when `tetherPass` is called, one frame after the other, and the
//   next frame waits for the images that the app is loading. An animation is then always as far.
// - Random numbers are the same ones each time. Swift also orders sets and dictionaries by them.
(() => {
  const START = Date.UTC(2027, 0, 5, 9, 41), FRAME = 1000 / 60, IMAGE_MS = 5000;
  const later = window.setTimeout.bind(window);
  let now = 0, count = 0, seed = 1, open = false;
  /** What waits for a time, and what waits for the next frame, by their identifiers. */
  const timers = new Map();
  let frames = new Map();
  const images = new Set();

  window.Date = class extends Date {
    constructor(...parts) {
      if (parts.length) super(...parts);
      else super(START + now);
    }
    static now() { return START + now; }
  };
  performance.now = () => now;

  const wait = repeats => (run, delay = 0, ...values) => {
    const every = Math.max(Number(delay) || 0, repeats ? 1 : 0);
    timers.set(++count, { at: now + every, every: repeats && every, run: () => run(...values) });
    return count;
  };
  window.setTimeout = wait(false);
  window.setInterval = wait(true);
  window.clearTimeout = window.clearInterval = id => { timers.delete(id); };
  window.requestAnimationFrame = run => { frames.set(++count, run); return count; };
  window.cancelAnimationFrame = id => { frames.delete(id); };

  const random = () => (seed = seed * 48271 % 2147483647) / 2147483647;
  Math.random = random;
  crypto.getRandomValues = values => {
    const bytes = new Uint8Array(values.buffer, values.byteOffset, values.byteLength);
    for (let at = 0; at < bytes.length; at++) bytes[at] = random() * 256;
    return values;
  };

  window.Image = class extends Image {
    constructor(...size) {
      super(...size);
      const loaded = new Promise(done => { this.addEventListener('load', done); this.addEventListener('error', done); });
      images.add(loaded);
      loaded.then(() => images.delete(loaded));
    }
  };

  /** An app that stops in one of these is shown as stopped, as it would be without all this. */
  function call(run, ...values) {
    try { run(...values); } catch (error) { window.reportError(error); }
  }

  function frame() {
    const due = [...timers].filter(([, { at }]) => at <= now).sort(([a, one], [b, other]) => one.at - other.at || a - b);
    for (const [id, timer] of due) {
      if (!timers.has(id)) continue;
      if (timer.every) timer.at += timer.every;
      else timers.delete(id);
      call(timer.run);
    }
    const running = frames;
    frames = new Map();
    for (const run of running.values()) call(run, now);
  }

  // The app needs frames to open, and how many depends on the computer. So none of them takes time.
  document.addEventListener('swiftuiwebready', () => { open = true; }, { once: true });
  const opening = () => {
    if (open) return;
    frame();
    later(opening);
  };
  later(opening);

  /** Lets this much time pass for the app. */
  window.tetherPass = async time => {
    for (const end = now + time; now < end;) {
      now += FRAME;
      frame();
      await new Promise(done => later(done));
      if (images.size) await Promise.race([Promise.all(images), new Promise(done => later(done, IMAGE_MS))]);
    }
  };
})();
