// The Library health page: damaged files (a check you start), and a report
// worked out from the database: duplicates, missing and unreadable files,
// leftovers, and tags that disagree. Fixes go through a plan you approve
// (moving to the library's trash), or forget songs whose files are gone.

import { api, n, count, duration, el } from './api.js';
import { confirmBox } from './playlists.js';
import { runPlan, size } from './inbox.js';

const $ = (id) => document.getElementById(id);
let hooks = { changed: () => {} };
let report = null;
let timer = null;
const trash = new Set();     // track ids chosen to move to the trash
const keep = new Map();      // duplicate group index -> track id kept
const forget = new Set();    // missing track ids chosen to forget
const leftovers = new Set(); // "library_id:path"
const repairs = new Set();   // damaged M4A track ids chosen to repair

export function setup(h) {
  hooks = h;
  $('health-check').addEventListener('click', () => startCheck(false));
  $('health-again').addEventListener('click', () => startCheck(true));
  $('health-stop').addEventListener('click', () => api('health/check/stop', { method: 'POST' }).catch(() => {}));
  $('health-library').addEventListener('change', () => show());
}

export async function show() {
  const libs = await api('libraries').catch(() => []);
  const pick = $('health-library');
  const was = pick.value;
  // Hidden ones are left out of "All libraries", and can still be chosen.
  const hidden = libs.filter((l) => l.hidden).length;
  pick.replaceChildren(el('option', { value: '', text: hidden ? 'All libraries but the hidden' : 'All libraries' }),
    ...libs.map((l) => el('option', { value: String(l.id), text: l.hidden ? `${l.name} (hidden)` : l.name })));
  pick.value = libs.some((l) => String(l.id) === was) ? was : '';
  await load();
  follow();
}

let asked = 0; // the latest report asked for; older answers are dropped

async function load() {
  const library = $('health-library').value;
  const mine = ++asked;
  $('health-sections').classList.add('loading');
  let answer;
  try {
    const q = library ? `?library=${library}` : '';
    const [r, mp4] = await Promise.all([api(`health/report${q}`), api(`health/mp4${q}`).catch(() => [])]);
    answer = { ...r, mp4: { count: mp4.length, items: mp4 } };
  } catch (e) {
    if (mine === asked) $('health-progress').textContent = `Could not make the report: ${e.message}`;
    return;
  } finally {
    if (mine === asked) $('health-sections').classList.remove('loading');
  }
  if (mine !== asked) return;
  report = answer;
  for (const set of [trash, forget, leftovers, repairs]) set.clear();
  keep.clear();
  draw();
}

// ---- The damage check ------------------------------------------------------

async function startCheck(again) {
  const library = $('health-library').value;
  try {
    await api('health/check', { method: 'POST', body: JSON.stringify({ libraries: library ? [Number(library)] : [], again }) });
  } catch (e) {
    $('health-progress').textContent = e.message;
  }
  follow();
}

/// Shows the check's progress while it runs, then the new findings.
async function follow() {
  clearTimeout(timer);
  const p = await api('health/check').catch(() => null);
  if (!p) return;
  $('health-check').disabled = p.running;
  $('health-again').disabled = p.running;
  $('health-stop').hidden = !p.running;
  if (p.running) {
    $('health-progress').textContent = `Checking ${p.library}: ${n(p.done)} of ${n(p.total)} files${p.damaged ? `, ${n(p.damaged)} damaged` : ''}… ${p.current}`;
    timer = setTimeout(async () => {
      const still = await api('health/check').catch(() => null);
      if (still && !still.running) await load();
      if (!$('page-health').hidden) follow();
    }, 1500);
  } else if (p.finished) {
    const how = p.error ? `stopped by an error: ${p.error}` : p.stopped ? 'stopped' : 'finished';
    $('health-progress').textContent = `The last check ${how}: ${n(p.done)} of ${n(p.total)} files, ${count(p.damaged, 'damaged file')}.`;
  } else {
    $('health-progress').textContent = '';
  }
}

// ---- Drawing ---------------------------------------------------------------

function section(id, title, listed, body, open = false) {
  const details = el('details', { id: `health-${id}`, open: open && listed.count > 0 });
  const more = listed.count > listed.items.length ? ` (the first ${n(listed.items.length)} shown)` : '';
  details.append(el('summary', {}, el('span', { text: title }), el('span', { class: listed.count ? 'n bad' : 'n', text: listed.count ? n(listed.count) : 'none' }), more));
  if (listed.count) details.append(...body);
  return details;
}

const where = (s) => `${s.library} › ${s.path}`;

function check(set, key, label) {
  const box = el('input', { type: 'checkbox', checked: set.has(key) });
  box.setAttribute('aria-label', label);
  box.addEventListener('change', () => {
    if (box.checked) set.add(key);
    else set.delete(key);
    drawButtons();
  });
  return box;
}

function songLine(s, extra = []) {
  return el('div', { class: 'item' }, ...extra, el('span', { class: 'path', text: where(s) }),
    el('span', { class: 'muted small', text: [s.format, s.bitrate && `${s.bitrate} kbit/s`, duration(s.duration_ms), size(s.size), s.plays && count(s.plays, 'play')].filter(Boolean).join(' · ') }),
    s.damaged ? el('span', { class: 'badge dup', text: 'damaged', title: s.problem ?? '' }) : '');
}

function draw() {
  const r = report;
  $('health-summary').textContent = `${count(r.songs, 'song')}; ${n(r.checked)} checked for damage${r.checked < r.songs ? ` (${n(r.songs - r.checked)} not yet)` : ''}.`;

  const damaged = r.damaged.items.map((s) => el('div', { class: 'item' },
    el('span', { class: 'path', text: where(s) }), el('span', { class: 'warn small', text: s.problem ?? '' })));

  const dups = r.duplicates.items.map((g, gi) => {
    keep.set(gi, g.keep);
    const box = el('div', { class: 'group' }, el('div', { class: 'muted small', text: g.exact ? 'The same file:' : 'The same artist, title and length:' }));
    for (const s of g.songs) {
      const radio = el('input', { type: 'radio', name: `keep-${gi}`, checked: s.id === g.keep, title: 'Keep this copy' });
      radio.setAttribute('aria-label', `Keep ${s.path}`);
      radio.addEventListener('change', () => {
        keep.set(gi, s.id);
        trash.delete(s.id);
        draw();
      });
      const kept = keep.get(gi) === s.id;
      const parts = [el('label', { class: 'keep' }, radio, 'keep')];
      parts.push(kept ? el('span', { class: 'spacer' }) : check(trash, s.id, `Move ${s.path} to the trash`));
      const line = songLine(s, parts);
      // Which copy "Show one copy of each song" shows.
      if (s.copy_rank === 0) {
        line.append(el('span', { class: 'badge', text: 'shown', title: 'The copy shown when "Show one copy of each song" is on' }));
      } else if (s.copy_rank != null) {
        const b = button('Show this copy', () => showCopy(s), null);
        b.classList.add('small');
        b.title = 'Show this copy instead when "Show one copy of each song" is on; nothing is moved';
        line.append(b);
      }
      box.append(line);
    }
    return box;
  });
  const dupButtons = el('div', { class: 'row' },
    button('Choose every copy not kept', () => {
      r.duplicates.items.forEach((g, gi) => g.songs.forEach((s) => { if (s.id !== keep.get(gi)) trash.add(s.id); }));
      draw();
    }),
    button('Move chosen copies to the trash…', trashChosen, 'health-trash-dups'));

  const missing = r.missing.items.map((s) => songLine(s, [check(forget, s.id, `Forget ${s.path}`)]));
  const missButtons = el('div', { class: 'row' },
    button('Choose all', () => { r.missing.items.forEach((s) => forget.add(s.id)); draw(); }),
    button('Forget chosen songs…', forgetChosen, 'health-forget'));

  const mp4 = r.mp4.items.map((s) => el('div', { class: 'item' },
    check(repairs, s.id, `Repair ${s.path}`), el('span', { class: 'path', text: where(s) }), el('span', { class: 'muted small', text: size(s.size) })));
  const mp4Buttons = el('div', { class: 'row' },
    button('Choose all', () => { r.mp4.items.forEach((s) => repairs.add(s.id)); draw(); }),
    button('Repair chosen…', repairChosen, 'health-repair'));

  const unreadable = r.unreadable.items.map((s) => el('div', { class: 'item' }, el('span', { class: 'path', text: where(s) }), el('span', { class: 'warn small', text: s.problem ?? '' })));

  const left = r.leftovers.items.map((l) => el('div', { class: 'item' },
    check(leftovers, `${l.library_id}:${l.path}`, `Move ${l.path} to the trash`),
    el('span', { class: 'path', text: `${l.library} › ${l.path}` }),
    el('span', { class: 'muted small', text: `${{ junk: 'system or download leftover', archive: 'archive', other: 'not music' }[l.kind]}, ${size(l.size)}` })));
  const leftButtons = el('div', { class: 'row' },
    button('Choose all leftovers', () => { r.leftovers.items.filter((l) => l.kind !== 'other').forEach((l) => leftovers.add(`${l.library_id}:${l.path}`)); draw(); }),
    button('Move chosen to the trash…', trashChosen, 'health-trash-left'));

  const groups = (list) => list.items.map((g) => el('div', { class: 'item' }, el('span', { class: 'path', text: g.what }), el('span', { class: 'muted small', text: g.items.join(' · ') })));

  $('health-sections').replaceChildren(
    section('damaged', 'Damaged files', r.damaged, [el('p', { class: 'muted small', text: 'Flagged only: never moved or hidden, and they still play up to the damage. A good copy elsewhere (a backup) is the fix.' }), ...damaged], true),
    section('mp4', 'Damaged M4A files', r.mp4, [el('p', { class: 'muted small', text: 'Their table of contents runs over their audio (left so by another tag editor), so they play a moment, or nothing, anywhere, and their details cannot be edited. The audio is all there: a repair rebuilds the table from it, on a copy, kept only if the whole song then plays without an error; the original goes to the library’s trash, and Undo in the History puts it back.' }), ...mp4, mp4Buttons], true),
    section('duplicates', 'Duplicates', r.duplicates, [el('p', { class: 'muted small', text: 'The suggested copy to keep is not damaged and has the best quality. Copies moved to the trash give their plays, rating and playlist places to the one kept. Or leave them all: with “Show one copy of each song” (Settings › Playlists), the song list shows only the copy marked shown, and albums keep every track.' }), ...dups, dupButtons], true),
    section('missing', 'Missing files', r.missing, [el('p', { class: 'muted small', text: 'Songs whose files were not found at the last scan. A file that was moved is found again by the next scan, plays and all; forget only songs that are gone for good.' }), ...missing, missButtons]),
    section('unreadable', 'Files that cannot be read', r.unreadable, unreadable),
    section('leftovers', 'Leftovers that are not music', r.leftovers, [el('p', { class: 'muted small', text: 'Found by scans as they read each folder; a full scan lists them everywhere. Pictures, cue sheets, playlists and rip logs are not listed.' }), ...left, leftButtons]),
    section('split', 'Albums split by their tags', r.split_albums, [el('p', { class: 'muted small', text: 'Songs of one album in one folder that disagree on its artist, year or number of discs, so they show as several albums.' }), ...groups(r.split_albums)]),
    section('spellings', 'One artist, several spellings', r.spellings, groups(r.spellings)),
    section('art', 'Folders without artwork', r.no_art, groups(r.no_art)),
    section('numbers', 'Albums without track numbers or album artist', r.no_numbers, groups(r.no_numbers)),
    section('template', 'Files not where the naming template would put them', r.off_template, [el('p', { class: 'muted small', text: 'A report only: nothing is renamed.' }), ...groups(r.off_template)]),
  );
  drawButtons();
}

function button(text, action, id) {
  const b = el('button', { type: 'button', class: 'quiet', text });
  if (id) b.id = id;
  b.addEventListener('click', action);
  return b;
}

function drawButtons() {
  for (const id of ['health-trash-dups', 'health-trash-left']) {
    const b = $(id);
    if (b) b.disabled = !trash.size && !leftovers.size;
  }
  const m = $('health-repair');
  if (m) m.disabled = !repairs.size;
  const f = $('health-forget');
  if (f) f.disabled = !forget.size;
}

// ---- Fixes -------------------------------------------------------------------

function trashChosen() {
  const tracks = [];
  report.duplicates.items.forEach((g, gi) => {
    for (const s of g.songs) if (trash.has(s.id) && s.id !== keep.get(gi)) tracks.push({ id: s.id, keep: keep.get(gi) });
  });
  const left = [...leftovers].map((k) => {
    const at = k.indexOf(':');
    return { library_id: Number(k.slice(0, at)), path: k.slice(at + 1) };
  });
  if (!tracks.length && !left.length) return;
  runPlan(() => api('health/trash', { method: 'POST', body: JSON.stringify({ tracks, leftovers: left }) }), {
    refused: 'These cannot be moved',
    title: (k) => `Move ${count(k, 'file')} to the trash?`,
    text: 'Each file moves to the .aoede-trash folder of its library, keeping its path, so nothing is deleted: empty that folder yourself when you are sure. Copies of songs give their plays, rating and playlist places to the copy kept.',
    ok: 'Move them',
    doing: 'Moving…',
    done: (k) => `Moved ${count(k, 'file')} to the trash.`,
    after: () => { hooks.changed(); load(); },
  });
}

async function showCopy(s) {
  try {
    await api('health/shown', { method: 'POST', body: JSON.stringify({ track: s.id }) });
    hooks.changed();
    await load();
  } catch (e) {
    $('health-progress').textContent = e.message;
  }
}

function repairChosen() {
  if (!repairs.size) return;
  runPlan(() => api('health/repair', { method: 'POST', body: JSON.stringify({ tracks: [...repairs] }) }), {
    refused: 'These cannot be repaired',
    title: (k) => `Repair ${count(k, 'file')}?`,
    text: 'Each is rebuilt on a copy, and the copy kept only if ffmpeg plays the whole song from it without an error; the original moves to the .aoede-trash folder of its library. A file that fails is left as it was, and the rest go on. Undo in the History puts the originals back.',
    ok: 'Repair them',
    doing: 'Repairing…',
    done: (k) => `Repaired ${count(k, 'file')}.`,
    after: () => { hooks.changed(); load(); },
  });
}

async function forgetChosen() {
  const ids = [...forget];
  if (!ids.length) return;
  if (!await confirmBox(`Forget ${count(ids.length, 'song')} whose files are gone? Their plays, ratings and playlist places go too. No file is touched.`, 'Forget')) return;
  try {
    const r = await api('health/forget', { method: 'POST', body: JSON.stringify({ ids }) });
    $('health-progress').textContent = `Forgot ${count(r.forgotten, 'song')}.`;
  } catch (e) {
    $('health-progress').textContent = `Could not forget them: ${e.message}`;
  }
  hooks.changed();
  load();
}
