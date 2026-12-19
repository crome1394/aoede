// Playing: the queue, the now-playing bar, media keys and the queue panel.
//
// The queue lives on the server (track ids and the place in it), so a
// reload or another browser carries on where you left off. A song the
// browser cannot play is converted by the server as it streams; such a
// stream cannot be jumped about in, so seeking asks for a new stream that
// starts at the chosen time (`?start=`), and `offset` remembers where
// that stream began.
//
// Gapless: near the end of a song the next one is fetched into a second
// audio element (sound.js) and starts the moment this one ends; the two
// then swap roles. Volume levelling sets each element's gain from the
// song's ReplayGain (from its tags or Aoede's own measuring).

import { api, duration, el, reveal } from './api.js';
import * as marks from './marks.js';
import * as visual from './visual.js';
import { menu, at as menuAt } from './menu.js';
import * as sound from './sound.js';

const $ = (id) => document.getElementById(id);
let [audio, spare] = sound.elements; // playing, and getting the next song ready

const prefs = JSON.parse(localStorage.getItem('aoede.player') || '{}');
const savePrefs = () => localStorage.setItem('aoede.player', JSON.stringify(prefs));
prefs.volume ??= 1;
prefs.shuffle ??= false;
prefs.repeat ??= 'off'; // off | all | one
prefs.saver ??= false;
prefs.seekbar ??= 'wave'; // wave | plain
prefs.muted ??= false;
prefs.visual ??= 'off'; // see visual.STYLES
prefs.visualPlace ??= 'behind';
prefs.timeLeft ??= false; // the right-hand time: the length, or what is left
prefs.level ??= 'auto'; // volume levelling: auto | album | track | off
sound.setVolume(prefs.volume, prefs.muted);

let queue = [];        // track ids, in play order
let unshuffled = null; // the order before shuffling, while shuffle is on
let at = -1;           // index in queue of the current song
let track = null;      // the current song's details
let converted = false;
let url = '';           // where the current song streams from
let offset = 0;        // seconds into the song where the current stream starts
let pendingStart = 0;  // a place to start from once play is pressed (after a reload)
let loaded = false;    // whether audio.src is the current song
let failures = 0;
let lastSaved = 0;
const listeners = new Set();

/// Called with the current track id whenever it changes.
export const onChange = (f) => listeners.add(f);
export const currentId = () => track?.id ?? null;
export const current = () => track;
const counted = new Set();
/// Called with a track id when a listen of it counts as a play.
export const onCounted = (f) => counted.add(f);
export const saver = () => prefs.saver;
export const seekbar = () => prefs.seekbar;

/// The seek bar as a waveform or a plain bar.
export const visualizer = () => ({ style: prefs.visual, place: prefs.visualPlace });
export function setVisualizer(style, place = prefs.visualPlace) {
  Object.assign(prefs, { visual: style, visualPlace: place });
  savePrefs();
  if (style !== 'off' && loaded) {
    sound.connect();
    sound.resume();
  }
  visual.set(style, place);
}

// ---- Volume levelling ----------------------------------------------------

sound.setup(() => prefs.level !== 'off' || prefs.visual !== 'off');

export const LEVELLING = [['auto', 'Automatic'], ['album', 'Album'], ['track', 'Song'], ['off', 'Off']];
export const levelling = () => prefs.level;
export function setLevelling(mode) {
  prefs.level = mode;
  savePrefs();
  if (mode !== 'off' && loaded) {
    sound.connect();
    sound.resume();
  }
  if (track) sound.setLevel(audio, factor(track.gain));
  if (ready) sound.setLevel(spare, factor(ready.info.gain));
}

/// How much to turn a song up or down: its album's gain (keeping an
/// album's quiet songs quiet) or its own; Automatic uses the album's
/// unless shuffling. Never so far up that its loudest moment clips.
function factor(gain) {
  if (!gain || prefs.level === 'off') return 1;
  const album = prefs.level === 'album' || (prefs.level === 'auto' && !prefs.shuffle);
  const db = album ? (gain.album ?? gain.track) : gain.track;
  const peak = album ? (gain.album_peak ?? gain.track_peak) : gain.track_peak;
  if (db == null) return 1;
  let f = 10 ** (db / 20);
  if (f > 1 && peak > 0) f = Math.max(1, Math.min(f, 1 / peak));
  return Math.min(f, 4);
}

/// Something to say about the current song's level, for the info window.
export function levelNote() {
  if (!track?.gain?.source) return 'Not measured yet (Library health → Check for damage measures it)';
  const f = factor(track.gain);
  const db = 20 * Math.log10(f);
  const how = track.gain.source === 'tags' ? 'from its ReplayGain tags' : 'measured by Aoede';
  return prefs.level === 'off' ? `Off (${how})` : `${db >= 0 ? '+' : '−'}${Math.abs(db).toFixed(1)} dB, ${how}`;
}

function toggleTimeLeft() {
  prefs.timeLeft = !prefs.timeLeft;
  savePrefs();
  drawTime();
}

export function setSeekbar(kind) {
  prefs.seekbar = kind;
  savePrefs();
  $('np-wave').parentElement.classList.toggle('plain', kind === 'plain');
  if (track) loadWave(track.id);
}

export function toggleMute() {
  prefs.muted = !prefs.muted;
  sound.setVolume(prefs.volume, prefs.muted);
  savePrefs();
  drawVolume();
}

function drawVolume() {
  const v = Math.round(prefs.volume * 100);
  $('np-volume').value = prefs.volume;
  $('np-volume').title = prefs.muted ? `Muted (volume ${v}%)` : `Volume ${v}%`;
  $('np-mute').textContent = prefs.muted || v === 0 ? '🔇' : v < 50 ? '🔉' : '🔊';
  $('np-mute').title = prefs.muted ? 'Unmute (M)' : 'Mute (M)';
}

function setVolume(v) {
  prefs.volume = Math.round(Math.max(0, Math.min(1, v)) * 100) / 100;
  if (prefs.muted && v > 0) prefs.muted = false;
  sound.setVolume(prefs.volume, prefs.muted);
  savePrefs();
  drawVolume();
}

/// One wheel notch, however the device reports it (lines, pixels, pages).
const notches = (e) => -Math.sign(e.deltaY || e.deltaX);
let onInfo = null;
/// What the bar's info button opens.
export const setInfo = (f) => { onInfo = f; };

export function setSaver(on) {
  if (on === prefs.saver) return;
  prefs.saver = on;
  savePrefs();
  drawControls();
  toast(prefs.saver ? 'Data saver on: songs stream as 128 kbit/s Opus' : 'Data saver off: songs stream as they are');
  // Switches the song that is playing too, carrying on from the same place.
  if (track && loaded) load(at, now(), !audio.paused);
  else if (track) load(at, pendingStart, false);
}

const now = () => offset + (audio.currentTime || 0);
/// Where the song is, playing or not (after a reload it waits, paused).
const place = () => (loaded ? now() : pendingStart);
const length = () => (track?.duration_ms ? track.duration_ms / 1000 : (Number.isFinite(audio.duration) ? audio.duration : 0));

// ---- Queue ---------------------------------------------------------------

function saveQueue() {
  api('queue', { method: 'PUT', body: JSON.stringify({ tracks: queue, current: Math.max(at, 0), position_ms: Math.round(now() * 1000) }) })
    .catch((e) => console.error(e));
}

function savePlace(keepalive = false) {
  lastSaved = Date.now();
  remember(place(), keepalive);
  const body = JSON.stringify({ current: Math.max(at, 0), position_ms: Math.round((loaded ? now() : pendingStart) * 1000) });
  api('queue/position', { method: 'PUT', body, keepalive }).catch(() => {});
}

function shuffled(ids) {
  const a = ids.slice();
  for (let i = a.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    [a[i], a[j]] = [a[j], a[i]];
  }
  return a;
}

/// Plays `ids` from `index`, replacing the queue.
export function start(ids, index) {
  unshuffled = null;
  queue = ids.slice();
  at = Math.max(0, Math.min(index, queue.length - 1));
  if (prefs.shuffle) shuffleUpcoming();
  saveQueue();
  load(at, 0, true);
}

/// Puts songs right after the current one.
export function playNext(ids) {
  if (!queue.length) return start(ids, 0);
  queue.splice(at + 1, 0, ...ids);
  unshuffled?.push(...ids);
  saveQueue();
  drawQueue();
  toast(ids.length === 1 ? 'Plays next' : `${ids.length} songs play next`);
}

/// Puts songs at the end of the queue.
export function add(ids) {
  if (!queue.length) return start(ids, 0);
  queue.push(...ids);
  unshuffled?.push(...ids);
  saveQueue();
  drawQueue();
  toast(ids.length === 1 ? 'Added to the queue' : `${ids.length} songs added to the queue`);
}

function shuffleUpcoming() {
  unshuffled = queue.slice();
  queue = [...queue.slice(0, at + 1), ...shuffled(queue.slice(at + 1))];
}

function setShuffle(on) {
  prefs.shuffle = on;
  savePrefs();
  if (on) shuffleUpcoming();
  else if (unshuffled) {
    // Back to the order the songs were queued in, carrying on from the current one.
    const id = queue[at];
    queue = unshuffled;
    unshuffled = null;
    at = Math.max(0, queue.indexOf(id));
  }
  saveQueue();
  drawControls();
  drawQueue();
}

function cycleRepeat() {
  prefs.repeat = { off: 'all', all: 'one', one: 'off' }[prefs.repeat];
  savePrefs();
  drawControls();
}

// ---- Playing -------------------------------------------------------------

// ---- Counting plays ------------------------------------------------------
//
// Only time really played counts: the seconds between time updates while
// playing, ignoring jumps (seeks). The server is told every 30 seconds and
// at the end, and decides what counts (see src/stats.rs).

let listen = null; // { id, play, heard, last, told, counted }

function hear() {
  if (!listen || audio.paused || listen.id !== track?.id) return;
  const t = now();
  if (listen.last != null && t > listen.last && t - listen.last < 2) listen.heard += t - listen.last;
  listen.last = t;
  if (listen.heard - listen.told >= 30) tell(false, false);
}

function tell(done, skipped, keepalive = false) {
  const l = listen;
  if (!l || (done && l.heard < 2 && !l.play)) return;
  l.told = l.heard;
  const body = JSON.stringify({ track: l.id, play: l.play, heard: Math.floor(l.heard), done, skipped });
  api('plays', { method: 'POST', body, keepalive })
    .then((res) => {
      l.play = res.play ?? l.play;
      if (res.counted && !l.counted) {
        l.counted = true;
        for (const f of counted) f(l.id);
      }
    })
    .catch(() => {});
}

/// Ends the listen in progress; `skipped` when moved on by hand.
function endListen(skipped, keepalive = false) {
  if (!listen) return;
  hear();
  tell(true, skipped, keepalive);
  listen = null;
}

/// `prepared`: the song's details, when it was got ready ahead and is
/// already playing (gapless).
async function load(index, startAt, play, prepared = null) {
  const id = queue[index];
  if (id == null) return;
  if (!prepared) {
    if (track?.resumes && loaded) remember(now());
    endListen(true);
  }
  at = index;
  let info = prepared;
  try {
    info ??= await api(`play/${id}${prefs.saver ? '?quality=saver' : ''}`);
  } catch (e) {
    const message = `This song is no longer in the library (${e.message}).`;
    // After a reload nothing plays by itself, not even the next song.
    return play ? failed(message) : toast(message);
  }
  if (queue[at] !== id) return; // something else was chosen meanwhile
  track = info.track;
  track.resumes = info.resumes;
  track.gain = info.gain;
  converted = info.converted;
  url = info.url;
  chapters = info.chapters ?? [];
  chapterAt = null;
  loaded = false;
  // A mix starts where you stopped it, on whichever device.
  const resumed = !startAt && !prepared && info.resume_ms ? info.resume_ms / 1000 : 0;
  if (resumed) {
    startAt = resumed;
    if (play) toast(`Carrying on from ${duration(info.resume_ms)}`, 'Start over', () => seek(0));
  }
  pendingStart = startAt;
  drawTrack();
  drawQueue();
  loadWave(track.id);
  for (const f of listeners) f(track.id);
  if (prepared) begin(0, true);
  else if (play) begin(startAt);
  else {
    audio.removeAttribute('src');
    audio.load();
    drawTime();
  }
}

/// Points the audio element at the song, from `t` seconds; `started`:
/// it is already playing (handed over from the spare element).
function begin(t, started = false) {
  loaded = true;
  if (listen?.id !== track.id) listen = { id: track.id, play: null, heard: 0, last: null, told: 0, counted: false };
  listen.last = null;
  if (prefs.level !== 'off' || prefs.visual !== 'off') sound.connect();
  sound.resume();
  sound.setLevel(audio, factor(track.gain));
  if (started) {
    offset = 0;
    return;
  }
  if (converted) {
    offset = t;
    audio.src = t > 0 ? `${url}${url.includes('?') ? '&' : '?'}start=${t.toFixed(3)}` : url;
  } else {
    offset = 0;
    audio.src = url;
    const a = audio;
    if (t > 0) a.addEventListener('loadedmetadata', () => { a.currentTime = t; }, { once: true });
  }
  audio.play().catch((e) => { if (e.name !== 'AbortError') console.error(e); });
}

export function toggle() {
  if (!track) {
    if (queue.length) load(Math.max(at, 0), 0, true);
    return;
  }
  if (!loaded) begin(pendingStart);
  else if (audio.paused) audio.play();
  else audio.pause();
}

export function seek(t) {
  if (!track) return;
  t = Math.max(0, Math.min(length() || t, t));
  if (!loaded) {
    pendingStart = t;
    drawTime();
  } else if (converted) {
    const playing = !audio.paused;
    begin(t);
    if (!playing) audio.pause();
  } else {
    audio.currentTime = t;
  }
  if (listen) listen.last = null;
}

export const skip = (seconds) => seek(now() + seconds);

export function next(auto = false) {
  if (!auto && chapters.length) {
    const i = chapterIndex(place());
    if (i + 1 < chapters.length) return seek(chapters[i + 1].start_ms / 1000);
  }
  const i = upcoming(auto);
  if (i != null && handOver(i, !auto)) return;
  if (i != null) return load(i, 0, true);
  if (auto) {
    // The end of the queue: stop on the last song, ready to play it again.
    audio.pause();
    loaded = false;
    pendingStart = 0;
    drawControls();
    drawTime();
    savePlace();
  }
}

export function previous() {
  if (chapters.length) {
    // The start of this chapter; once there, the one before.
    const t = place();
    const i = chapterIndex(t);
    if (i >= 0 && t - chapters[i].start_ms / 1000 > 3) return seek(chapters[i].start_ms / 1000);
    if (i > 0) return seek(chapters[i - 1].start_ms / 1000);
  }
  if (place() > 3 || at <= 0) return seek(0);
  load(at - 1, 0, true);
}

/// The song that plays after this one: `auto`, when this one ends.
function upcoming(auto = true) {
  if (auto && prefs.repeat === 'one') return at;
  if (at + 1 < queue.length) return at + 1;
  if (prefs.repeat === 'all' && queue.length) return 0;
  return null;
}

// ---- Gapless -------------------------------------------------------------

let ready = null;     // { id, saver, info } once the spare element holds the next song
let preparing = null; // the id being got ready

/// Near the end of a song, gets the next one ready in the spare element.
async function prepare() {
  const i = upcoming();
  const id = i == null ? null : queue[i];
  if (id == null || !loaded || length() - now() > 20) return;
  if ((ready?.id === id && ready.saver === prefs.saver) || preparing === id) return;
  preparing = id;
  try {
    const info = await api(`play/${id}${prefs.saver ? '?quality=saver' : ''}`);
    // A mix that carries on from where it stopped starts the ordinary way.
    if (preparing !== id || info.resume_ms) return;
    ready = { id, saver: prefs.saver, info };
    spare.src = info.url;
    spare.load();
    sound.setLevel(spare, factor(info.gain));
  } catch { /* it loads the ordinary way */ } finally {
    if (preparing === id) preparing = null;
  }
}

/// Starts the prepared song at queue index `i` at once, if it is ready.
function handOver(i, skipped) {
  const r = ready;
  if (!r || queue[i] !== r.id || r.saver !== prefs.saver || spare.error || spare.readyState < 2) return false;
  ready = null;
  if (track?.resumes && loaded) remember(now());
  endListen(skipped);
  const old = audio;
  old.pause();
  [audio, spare] = [spare, audio];
  audio.play().catch((e) => { if (e.name !== 'AbortError') console.error(e); });
  old.removeAttribute('src');
  old.load();
  load(i, 0, true, r.info);
  return true;
}

function failed(message) {
  failures += 1;
  toast(message);
  // Moves on, unless every song tried in a row has failed: then something is
  // wrong with the server, and trying the whole queue would not help.
  if (failures < 5) setTimeout(() => next(true), 1500);
}

/// Events of the element playing; the spare's are its own business.
const on = (type, f) => {
  for (const a of sound.elements) a.addEventListener(type, (e) => { if (e.target === audio) f(e); });
};
on('ended', () => {
  const i = upcoming();
  if (i != null && handOver(i, false)) return;
  endListen(false);
  next(true);
});
on('playing', () => { failures = 0; });
on('error', () => {
  if (!loaded || !audio.getAttribute('src')) return;
  loaded = false;
  failed(`Could not play “${track?.title ?? 'this song'}”.`);
});
// ---- Telling the server what plays (Settings → Activity, for admins) -----

let nowSaid = 0;
function sayNow(keepalive = false, nothing = false) {
  nowSaid = Date.now();
  const body = JSON.stringify(nothing || !track ? { track: null } : { track: track.id, position: audio.currentTime || 0, paused: audio.paused });
  api('now', { method: 'POST', body, keepalive }).catch(() => {});
}

on('timeupdate', () => {
  hear();
  if (!audio.paused && Date.now() - nowSaid > 20000) sayNow();
  drawTime();
  if (!audio.paused) prepare();
  if (Date.now() - lastSaved > 15000) savePlace();
});
for (const e of ['play', 'pause']) {
  on(e, () => {
    drawControls();
    savePlace();
    sayNow();
  });
}
addEventListener('pagehide', () => {
  sayNow(true, true);
  if (track) savePlace(true);
  endListen(false, true);
});

// ---- Now-playing bar -----------------------------------------------------

function drawTrack() {
  // A new song (gapless ones start without a play event).
  setTimeout(() => sayNow(), 500);
  $('np-title').textContent = track.title;
  $('np-artist').textContent = [track.artist, track.album].filter(Boolean).join(' — ');
  $('np-title').classList.toggle('guessed', !!(track.guessed & 1));
  $('np-artist').classList.toggle('guessed', !!(track.guessed & 2));
  $('np-art').replaceChildren(track.has_art
    ? el('img', { src: `api/art/${track.id}?size=64`, alt: '' })
    : el('span', { text: '♪' }));
  drawLove();
  $('np-conv').hidden = !converted;
  $('np-conv').textContent = prefs.saver ? 'data saver' : 'converted';
  document.title = `${track.title}${track.artist ? ` — ${track.artist}` : ''} · Aoede`;
  setMetadata();
  drawChapter();
  drawControls();
}

/// What the lock screen and media keys show: in a mix, the chapter playing.
function setMetadata() {
  if ('mediaSession' in navigator && track) {
    const c = chapters[chapterAt];
    navigator.mediaSession.metadata = new MediaMetadata({
      title: c?.title ?? track.title,
      artist: c?.performer ?? track.artist,
      album: c ? track.title : track.album,
      artwork: track.has_art ? [200, 400, 600].map((s) => ({ src: new URL(`api/art/${track.id}?size=${s}`, location.href).href, sizes: `${s}x${s}`, type: 'image/jpeg' })) : [],
    });
  }
}

// ---- Chapters ------------------------------------------------------------
//
// A mix or a whole-album file with a cue sheet (or chapters inside it)
// shows the chapter playing in place of the artist line; clicking it lists
// them all. Previous and next move between chapters, then on to the next
// song. The seek bar marks where each starts.

let chapters = [];    // { start_ms, end_ms, title, performer }
let chapterAt = null; // index of the chapter drawn, -1 before the first

function chapterIndex(t) {
  let i = -1;
  for (let k = 0; k < chapters.length; k++) if (chapters[k].start_ms / 1000 <= t + 0.25) i = k;
  return i;
}

const chapterName = (c, i) => `${c.title ?? `Part ${i + 1}`}${c.performer && c.performer !== track?.artist ? ` — ${c.performer}` : ''}`;

function drawChapter() {
  const i = chapters.length ? Math.max(0, chapterIndex(place())) : -1;
  if (i === chapterAt) return;
  chapterAt = i;
  const b = $('np-chapter');
  b.hidden = i < 0;
  $('np-artist').hidden = i >= 0;
  if (i >= 0) b.replaceChildren(el('span', { class: 'of', text: `${i + 1}/${chapters.length}` }), chapterName(chapters[i], i));
  setMetadata();
}

function chooseChapter() {
  const here = Math.max(0, chapterIndex(place()));
  menu(...menuAt($('np-chapter')), chapters.map((c, i) => ({
    label: `${duration(c.start_ms)}  ${chapterName(c, i)}`,
    current: i === here,
    action: () => {
      seek(c.start_ms / 1000);
      if (!loaded) toggle();
    },
  })));
}

/// Keeps where a mix was stopped (the server decides which songs resume,
/// and forgets places near either end).
function remember(t, keepalive = false) {
  if (!track?.resumes) return;
  const body = JSON.stringify({ track: track.id, position_ms: Math.round(t * 1000) });
  api('resume', { method: 'PUT', body, keepalive }).catch(() => {});
}

function drawLove() {
  $('np-love').classList.toggle('on', !!track?.starred);
  $('np-love').title = track?.starred ? 'Loved (L): click to unlove' : 'Love (L)';
  $('np-love').setAttribute('aria-pressed', String(!!track?.starred));
}

const stateListeners = new Set();
/// Called with whether a song is playing (not paused), when that changes.
export const onPlaying = (f) => stateListeners.add(f);
let wasPlaying = null;

function drawControls() {
  const playing = loaded && !audio.paused;
  if (playing !== wasPlaying) {
    wasPlaying = playing;
    for (const f of stateListeners) f(playing);
  }
  $('np-play').textContent = playing ? '❚❚' : '▶';
  $('np-play').title = playing ? 'Pause (Space)' : 'Play (Space)';
  $('np-shuffle').classList.toggle('on', prefs.shuffle);
  $('np-repeat').classList.toggle('on', prefs.repeat !== 'off');
  $('np-repeat').textContent = prefs.repeat === 'one' ? '↻1' : '↻';
  $('np-repeat').title = { off: 'Repeat: off', all: 'Repeat: the whole queue', one: 'Repeat: this song' }[prefs.repeat];
  $('player').classList.toggle('idle', !track);
  $('np-saver').classList.toggle('on', prefs.saver);
  $('np-saver').title = prefs.saver
    ? 'Data saver is on in this browser: songs stream as 128 kbit/s Opus. Click for the original files.'
    : 'Data saver (for slow or metered connections): stream songs as 128 kbit/s Opus in this browser';
  if ('mediaSession' in navigator) navigator.mediaSession.playbackState = playing ? 'playing' : 'paused';
}

let dragging = false;

function drawTime() {
  const t = loaded ? now() : pendingStart;
  const len = length();
  $('np-now').textContent = duration(t * 1000);
  // The length, or (clicked) the time left: −1:23.
  $('np-len').textContent = len ? (prefs.timeLeft ? `−${duration(Math.max(0, len - t) * 1000)}` : duration(len * 1000)) : '';
  $('np-len').title = prefs.timeLeft ? 'Time left: click for the length' : 'Length: click for the time left';
  if (!dragging) {
    $('np-seek').max = len || 0;
    $('np-seek').value = t;
  }
  drawWave();
  drawChapter();
  if ('mediaSession' in navigator && len && loaded) {
    try {
      navigator.mediaSession.setPositionState({ duration: len, position: Math.min(t, len), playbackRate: 1 });
    } catch { /* position briefly past a rounded length */ }
  }
}

/// A short note over the play bar, with a button when `label` is given.
export function toast(text, label, action) {
  const t = $('np-toast');
  t.replaceChildren(text);
  if (label) {
    const b = el('button', { type: 'button', text: label });
    b.addEventListener('click', () => { t.hidden = true; action(); });
    t.append(b);
  }
  t.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => { t.hidden = true; }, label ? 8000 : 3000);
}

// ---- Waveform ------------------------------------------------------------
//
// The seek bar is a canvas drawing the song's waveform (fetched from the
// server, which measures each song once), the played part in the accent
// color. A see-through range input lies over it, so dragging, clicking and
// screen readers work as with any slider. Until the waveform arrives, or
// if it cannot be made, a plain bar is drawn.

const wave = { canvas: null, bars: null, id: null, abort: null };

async function loadWave(id) {
  if (prefs.seekbar === 'plain') {
    wave.abort?.abort();
    wave.id = null;
    wave.bars = null;
    drawWave();
    return;
  }
  if (wave.id === id) return;
  wave.abort?.abort();
  wave.id = id;
  wave.bars = null;
  drawWave();
  const abort = new AbortController();
  wave.abort = abort;
  try {
    const res = await fetch(`api/wave/${id}`, { signal: abort.signal });
    if (!res.ok || wave.id !== id) return;
    wave.bars = new Uint8Array(await res.arrayBuffer());
    drawWave();
  } catch { /* moved on, or no waveform: the plain bar stays */ }
}

function drawWave() {
  const c = wave.canvas;
  if (!c) return;
  const dpr = devicePixelRatio || 1;
  const w = Math.round(c.clientWidth * dpr);
  const h = Math.round(c.clientHeight * dpr);
  if (!w || !h) return;
  if (c.width !== w || c.height !== h) Object.assign(c, { width: w, height: h });
  const g = c.getContext('2d');
  const css = getComputedStyle(document.documentElement);
  const played = css.getPropertyValue('--accent').trim() || '#be185d';
  const rest = css.getPropertyValue('--muted').trim() || '#888';
  const len = length();
  const bar = $('np-seek');
  const t = dragging ? Number(bar.value) : (loaded ? now() : pendingStart);
  const split = len ? Math.min(1, t / len) * w : 0;
  g.clearRect(0, 0, w, h);
  if (!wave.bars) {
    const y = h / 2 - 2 * dpr;
    g.globalAlpha = 0.35;
    g.fillStyle = rest;
    g.fillRect(0, y, w, 4 * dpr);
    g.globalAlpha = 1;
    g.fillStyle = played;
    g.fillRect(0, y, split, 4 * dpr);
    drawMarks(g, w, h, len, dpr);
    return;
  }
  const step = 3 * dpr;
  const width = 2 * dpr;
  const n = Math.max(1, Math.floor(w / step));
  for (let i = 0; i < n; i++) {
    // The loudest of the bars this column covers.
    const from = Math.floor((i * wave.bars.length) / n);
    const to = Math.max(from + 1, Math.floor(((i + 1) * wave.bars.length) / n));
    let v = 0;
    for (let k = from; k < to; k++) v = Math.max(v, wave.bars[k]);
    const bh = Math.max(2 * dpr, (v / 255) * h);
    const x = i * step;
    g.fillStyle = x < split ? played : rest;
    g.globalAlpha = x < split ? 1 : 0.45;
    g.fillRect(x, (h - bh) / 2, width, bh);
  }
  g.globalAlpha = 1;
  drawMarks(g, w, h, len, dpr);
}

/// A thin line where each chapter starts.
function drawMarks(g, w, h, len, dpr) {
  if (!len || chapters.length < 2) return;
  g.fillStyle = getComputedStyle(document.documentElement).getPropertyValue('--fg').trim() || '#000';
  g.globalAlpha = 0.55;
  for (const c of chapters.slice(1)) {
    const x = Math.round((c.start_ms / 1000 / len) * w);
    g.fillRect(x, 0, Math.max(1, dpr), h);
  }
  g.globalAlpha = 1;
}

// ---- Queue panel ---------------------------------------------------------

const SHOWN = 200;

export function toggleQueue() {
  $('queue').hidden = !$('queue').hidden;
  prefs.queueOpen = !$('queue').hidden;
  savePrefs();
  drawQueue();
  if (!$('queue').hidden) $('queue-list').focus();
}

let queueGeneration = 0;

async function drawQueue() {
  if ($('queue').hidden) return;
  const generation = ++queueGeneration;
  const ids = queue.slice(Math.max(at, 0), Math.max(at, 0) + SHOWN);
  const rows = ids.length ? await api(`tracks/by-id?ids=${ids.join(',')}`).catch(() => []) : [];
  if (generation !== queueGeneration) return;
  const byId = new Map(rows.map((r) => [r.id, r]));
  const ul = $('queue-list');
  ul.replaceChildren(...ids.map((id, k) => {
    const r = byId.get(id);
    const li = el('li', { tabIndex: -1, class: k === 0 && track ? 'current' : '' },
      el('span', { class: 'q-title', text: r?.title ?? 'Not in the library' }),
      el('span', { class: 'q-by', text: r ? `${r.artist}${r.duration_ms ? ` · ${duration(r.duration_ms)}` : ''}` : '' }),
      el('button', { type: 'button', class: 'quiet q-remove', title: 'Remove from the queue (Delete)', text: '×' }));
    li.dataset.at = Math.max(at, 0) + k;
    return li;
  }));
  const rest = queue.length - Math.max(at, 0) - ids.length;
  $('queue-more').textContent = rest > 0 ? `and ${rest.toLocaleString()} more` : '';
  $('queue-count').textContent = queue.length ? `${(queue.length - Math.max(at, 0)).toLocaleString()} to play` : 'Empty';
}

function remove(index) {
  if (index === at) return; // the playing song stays; skip it instead
  const [id] = queue.splice(index, 1);
  if (unshuffled) unshuffled.splice(unshuffled.indexOf(id), 1);
  if (index < at) at -= 1;
  saveQueue();
  drawQueue();
}

function clearUpcoming() {
  const kept = queue.slice(0, at + 1);
  if (unshuffled) unshuffled = unshuffled.filter((id) => kept.includes(id));
  queue = kept;
  saveQueue();
  drawQueue();
}

// ---- Setup ---------------------------------------------------------------

export async function setup() {
  $('np-play').addEventListener('click', toggle);
  $('np-next').addEventListener('click', () => next());
  $('np-prev').addEventListener('click', previous);
  $('np-shuffle').addEventListener('click', () => setShuffle(!prefs.shuffle));
  $('np-repeat').addEventListener('click', cycleRepeat);
  $('np-queue').addEventListener('click', toggleQueue);
  $('np-saver').addEventListener('click', () => setSaver(!prefs.saver));
  $('np-info').addEventListener('click', () => onInfo?.(track?.id));
  $('np-len').addEventListener('click', toggleTimeLeft);
  $('np-chapter').addEventListener('click', chooseChapter);
  visual.attach(sound.elements, () => loaded && !audio.paused);
  visual.set(prefs.visual, prefs.visualPlace);
  $('np-love').addEventListener('click', () => {
    if (track) marks.love([track.id], !track.starred).catch((e) => toast(`Could not save that: ${e.message}`));
  });
  marks.follow(currentId, (patch) => {
    Object.assign(track, patch);
    drawLove();
  });
  wave.canvas = $('np-wave');
  new ResizeObserver(drawWave).observe(wave.canvas);
  addEventListener('aoede-look', drawWave);
  const bar = $('np-seek');
  bar.addEventListener('input', () => { dragging = true; $('np-now').textContent = duration(bar.value * 1000); drawWave(); });
  bar.addEventListener('change', () => { dragging = false; seek(Number(bar.value)); });
  const vol = $('np-volume');
  vol.addEventListener('input', () => setVolume(Number(vol.value)));
  vol.addEventListener('wheel', (e) => {
    e.preventDefault();
    setVolume(prefs.volume + notches(e) * 0.05);
    toast(`Volume ${Math.round(prefs.volume * 100)}%`);
  }, { passive: false });
  $('np-mute').addEventListener('click', toggleMute);
  drawVolume();
  // The wheel over the seek bar: 5 seconds a notch, 30 with Shift.
  bar.parentElement.addEventListener('wheel', (e) => {
    if (!track) return;
    e.preventDefault();
    skip(notches(e) * (e.shiftKey ? 30 : 5));
  }, { passive: false });
  bar.parentElement.classList.toggle('plain', prefs.seekbar === 'plain');
  // Hovering the seek bar tells the time there, and the chapter.
  bar.addEventListener('mousemove', (e) => {
    const len = length();
    if (!len) return;
    const t = Math.max(0, Math.min(len, (e.offsetX / bar.clientWidth) * len));
    const i = chapterIndex(t);
    bar.title = i >= 0 ? `${duration(t * 1000)} · ${chapterName(chapters[i], i)}` : duration(t * 1000);
  });

  const ul = $('queue-list');
  ul.addEventListener('click', (e) => {
    const li = e.target.closest('li');
    if (!li) return;
    if (e.target.closest('.q-remove')) remove(Number(li.dataset.at));
    else li.focus();
  });
  ul.addEventListener('dblclick', (e) => {
    const li = e.target.closest('li');
    if (li && !e.target.closest('.q-remove')) load(Number(li.dataset.at), 0, true);
  });
  ul.addEventListener('keydown', (e) => {
    const items = [...ul.children];
    const i = items.indexOf(document.activeElement);
    const move = { ArrowDown: 1, j: 1, ArrowUp: -1, k: -1 }[e.key];
    if (move) {
      const li = items[Math.max(0, Math.min(items.length - 1, (i < 0 ? -1 : i) + move))];
      li?.focus();
      if (li) reveal(ul, li);
    } else if (e.key === 'Enter' && i >= 0) load(Number(items[i].dataset.at), 0, true);
    else if ((e.key === 'Delete' || e.key === 'Backspace') && i >= 0) {
      remove(Number(items[i].dataset.at));
      setTimeout(() => (ul.children[i] ?? ul.lastElementChild)?.focus(), 50);
    } else return;
    e.preventDefault();
  });
  $('queue-clear').addEventListener('click', clearUpcoming);

  if ('mediaSession' in navigator) {
    const actions = {
      play: toggle, pause: toggle, nexttrack: () => next(), previoustrack: previous,
      seekbackward: () => skip(-10), seekforward: () => skip(10), seekto: (d) => seek(d.seekTime),
    };
    for (const [action, f] of Object.entries(actions)) {
      try { navigator.mediaSession.setActionHandler(action, f); } catch { /* not supported here */ }
    }
  }

  $('queue').hidden = !prefs.queueOpen;
  drawControls();
  // Carry on from the last visit, paused at the same place.
  const saved = await api('queue').catch(() => null);
  if (saved?.tracks?.length) {
    queue = saved.tracks;
    at = Math.min(saved.current, queue.length - 1);
    await load(at, saved.position_ms / 1000, false);
  }
}
