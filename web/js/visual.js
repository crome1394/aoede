// The visualizer: the sound of what is playing, drawn as it plays.
//
// It reads the analyser on the way to the speakers (see sound.js), which
// exists once something has been played. Switching it off stops the drawing.

import * as sound from './sound.js';

const $ = (id) => document.getElementById(id);

export const STYLES = [['off', 'Off'], ['bars', 'Bars'], ['mirror', 'Mirror'], ['scope', 'Scope']];
export const PLACES = [['behind', 'Behind the play bar'], ['above', 'Above the play bar']];

let playing = () => false;
let analyser = null;
let style = 'off';
let frame = 0;
let bins = null;
let peaks = null;

/// `style`: one of STYLES; `place`: one of PLACES.
export function set(newStyle, place) {
  style = newStyle;
  const c = $('np-vis');
  c.hidden = style === 'off';
  c.classList.toggle('above', place === 'above');
  document.getElementById('player').classList.toggle('vis-above', style !== 'off' && place === 'above');
  run();
}

/// `els`: the audio elements; `isPlaying`: whether a song is playing.
export function attach(els, isPlaying) {
  playing = isPlaying;
  for (const a of els) {
    a.addEventListener('play', run);
    a.addEventListener('pause', run);
  }
  document.addEventListener('visibilitychange', run);
  addEventListener('aoede-look', () => draw(true));
}

function ready() {
  if (analyser) return true;
  analyser = sound.analyser();
  if (analyser) bins = new Uint8Array(analyser.frequencyBinCount);
  return !!analyser;
}

/// Draws while something plays and the page can be seen; otherwise lets the
/// bars fall and stops, so nothing runs in the background.
function run() {
  cancelAnimationFrame(frame);
  if (style === 'off' || !ready() || document.hidden) return;
  const tick = () => {
    const still = draw(false);
    if (playing() || !still) frame = requestAnimationFrame(tick);
  };
  frame = requestAnimationFrame(tick);
}

/// Returns true once nothing is left moving.
function draw(clearOnly) {
  const c = $('np-vis');
  const dpr = devicePixelRatio || 1;
  const w = Math.round(c.clientWidth * dpr);
  const h = Math.round(c.clientHeight * dpr);
  if (!w || !h) return true;
  if (c.width !== w || c.height !== h) Object.assign(c, { width: w, height: h });
  const g = c.getContext('2d');
  g.clearRect(0, 0, w, h);
  if (clearOnly || !analyser) return true;
  const accent = getComputedStyle(document.documentElement).getPropertyValue('--accent').trim() || '#be185d';
  g.fillStyle = accent;
  g.strokeStyle = accent;
  if (style === 'scope') {
    analyser.getByteTimeDomainData(bins);
    g.lineWidth = 2 * dpr;
    g.beginPath();
    const n = bins.length;
    for (let i = 0; i < n; i++) {
      const x = (i / (n - 1)) * w;
      const y = (bins[i] / 255) * h;
      if (i) g.lineTo(x, y);
      else g.moveTo(x, y);
    }
    g.stroke();
    return !playing();
  }
  analyser.getByteFrequencyData(bins);
  // Bars on a log scale from ~40 Hz to ~16 kHz, as ears hear it.
  const count = Math.max(16, Math.min(96, Math.floor(w / (9 * dpr))));
  if (peaks?.length !== count) peaks = new Float32Array(count);
  const nyquist = sound.sampleRate() / 2;
  const lo = Math.log(40);
  const hi = Math.log(16000);
  const gap = Math.max(1, Math.round(2 * dpr));
  const bw = w / count;
  let moving = false;
  for (let b = 0; b < count; b++) {
    const from = Math.floor((Math.exp(lo + ((hi - lo) * b) / count) / nyquist) * bins.length);
    const to = Math.max(from + 1, Math.floor((Math.exp(lo + ((hi - lo) * (b + 1)) / count) / nyquist) * bins.length));
    let v = 0;
    for (let i = from; i < to && i < bins.length; i++) v = Math.max(v, bins[i]);
    v /= 255;
    // Fall slowly, so the bars do not flicker.
    peaks[b] = Math.max(v, peaks[b] - 0.03);
    if (peaks[b] > 0.005) moving = true;
    const bh = peaks[b] * h;
    const x = b * bw + gap / 2;
    if (style === 'mirror') g.fillRect(x, (h - bh) / 2, bw - gap, bh);
    else g.fillRect(x, h - bh, bw - gap, bh);
  }
  return !moving;
}
