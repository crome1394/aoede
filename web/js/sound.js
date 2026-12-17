// Where the sound goes. Two audio elements take turns: one plays while the
// other gets the next song ready, so it can start the moment this one ends
// (gapless). Once something has been played (Web Audio needs a click
// first), each element runs through its own gain, for volume levelling,
// then the volume, then an analyser the visualizer reads, then the
// speakers. Before that, or if Web Audio is missing, the elements' own
// volume is used, and levelling can only turn songs down.

export const elements = [new Audio(), new Audio()];
for (const a of elements) a.preload = 'auto';

let ctx = null;
let master = null;
let analyserNode = null;
const gains = new Map(); // element -> GainNode
const levels = new Map(); // element -> factor (1 = as it is)
let volume = 1;
let muted = false;

let wanted = () => false;

/// `want`: whether Web Audio is needed (levelling or the visualizer on).
/// Browsers, phones above all, only start it during a tap, click or key
/// press, and starting a song first fetches its details: by then that
/// moment has passed. So it is started on any tap or key press, at once.
export function setup(want) {
  if (want) wanted = want;
  const unlock = () => {
    if (wanted()) connect();
    resume();
  };
  for (const type of ['pointerdown', 'keydown']) document.addEventListener(type, unlock, true);
}

/// Builds the graph, on the first play (a click or key press).
export function connect() {
  if (ctx || connect.failed) return ctx;
  try {
    ctx = new AudioContext();
    master = ctx.createGain();
    analyserNode = ctx.createAnalyser();
    analyserNode.fftSize = 2048;
    analyserNode.smoothingTimeConstant = 0.75;
    for (const a of elements) {
      const g = ctx.createGain();
      ctx.createMediaElementSource(a).connect(g);
      g.connect(master);
      gains.set(a, g);
    }
    master.connect(analyserNode);
    analyserNode.connect(ctx.destination);
  } catch (e) {
    console.warn('No Web Audio: volume levelling can only turn songs down.', e);
    connect.failed = true;
    ctx = null;
  }
  apply();
  return ctx;
}

export function resume() {
  if (ctx?.state === 'suspended') ctx.resume().catch(() => {});
}

export const analyser = () => analyserNode;
export const sampleRate = () => ctx?.sampleRate ?? 48000;

export function setVolume(v, mute) {
  volume = v;
  muted = mute;
  apply();
}

/// `factor`: how much to turn this element's song up or down.
export function setLevel(a, factor) {
  levels.set(a, factor);
  apply();
}

function apply() {
  for (const a of elements) {
    const level = levels.get(a) ?? 1;
    if (ctx) {
      a.volume = 1;
      a.muted = false;
      gains.get(a).gain.value = level;
    } else {
      a.volume = Math.min(1, volume * level);
      a.muted = muted;
    }
  }
  if (master) master.gain.value = muted ? 0 : volume;
}
