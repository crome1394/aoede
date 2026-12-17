// The Libraries & scans page.

import * as who from './me.js';
import { api, el, n } from './api.js';
import { confirmBox } from './playlists.js';

const $ = (id) => document.getElementById(id);
const when = (t) => (t ? new Date(t * 1000).toLocaleString() : 'never');

function size(bytes) {
  return bytes >= 1e12 ? `${(bytes / 1e12).toFixed(2)} TB`
    : bytes >= 1e9 ? `${(bytes / 1e9).toFixed(1)} GB`
    : `${Math.round(bytes / 1e6)} MB`;
}

function cell(text, cls) {
  const td = document.createElement('td');
  td.textContent = text;
  if (cls) td.className = cls;
  return td;
}

/// Whether scans work out this library's waveforms ahead of time.
function waveSwitch(l) {
  const td = document.createElement('td');
  const box = Object.assign(document.createElement('input'), { type: 'checkbox', checked: l.waveforms });
  box.title = 'Scans also work out seek-bar waveforms, one song at a time at low priority. Without, each is made the first time its song plays.';
  box.setAttribute('aria-label', `Waveforms for ${l.name}`);
  // Only an admin changes this (the server checks too).
  box.disabled = !who.may('admin');
  box.addEventListener('change', async () => {
    try {
      await api(`libraries/${l.id}/waveforms`, { method: 'PUT', body: JSON.stringify({ on: box.checked }) });
    } catch (e) {
      box.checked = !box.checked;
      $('progress').textContent = `Could not change it: ${e.message}`;
    }
  });
  td.append(box);
  return td;
}

// ---- Adding and changing libraries (admins) --------------------------------

let editing = null; // the library being changed; null when adding one
let here = '/';     // the folder the picker shows

function actions(l) {
  const change = el('button', { type: 'button', class: 'quiet', text: 'Change…' });
  change.addEventListener('click', () => openForm(l));
  const remove = el('button', { type: 'button', class: 'quiet', text: 'Remove…' });
  remove.addEventListener('click', async () => {
    const ok = await confirmBox(`Take ${l.name} out of Aoede?`, 'Remove', {
      note: `Its ${n(l.tracks)} songs leave Aoede, with everyone's plays, ratings and loved marks for them and their places in playlists. The files in ${l.path} are not touched; adding the folder again brings the songs back, but not those.`,
      danger: true,
    });
    if (!ok) return;
    try {
      await api(`libraries/${l.id}`, { method: 'DELETE' });
      $('progress').textContent = `✓ ${l.name} removed; its files were not touched.`;
      if (editing?.id === l.id) closeForm();
    } catch (e) {
      $('progress').textContent = e.message;
    }
    await showLibraries();
    afterScan();
  });
  return el('td', { class: 'actions' }, change, remove);
}

const inside = (path, root) => path === root || path.startsWith(root.endsWith('/') ? root : `${root}/`);

async function browse(path) {
  try {
    const got = await api(`folders?path=${encodeURIComponent(path)}`);
    here = got.path;
    $('lib-here').textContent = got.path;
    $('lib-up').disabled = !got.parent;
    $('lib-up').onclick = () => got.parent && browse(got.parent);
    $('lib-subs').replaceChildren(...got.folders.map((name) => {
      const b = el('button', { type: 'button', text: `📁 ${name}` });
      b.addEventListener('click', () => browse(`${got.path.replace(/\/$/, '')}/${name}`));
      b.addEventListener('dblclick', () => { $('lib-path').value = `${got.path.replace(/\/$/, '')}/${name}`; });
      return el('li', {}, b);
    }));
    if (!got.folders.length) $('lib-subs').append(el('li', { class: 'muted small', text: 'No folders in here.' }));
    // Inside the library being changed: its folders may be left out of scans.
    const root = editing?.path;
    $('lib-skip-here').hidden = !(root && here !== root && inside(here, root) && $('lib-path').value.trim() === root);
  } catch (e) {
    $('lib-msg').textContent = e.message;
  }
}

function drawSkips() {
  $('lib-skips-box').hidden = !editing;
  if (!editing) return;
  $('lib-skips').replaceChildren(...(editing.skip.length ? editing.skip.map((f) => {
    const back = el('button', { type: 'button', class: 'quiet', text: 'Scan it again' });
    back.addEventListener('click', () => setSkip(f, false));
    return el('li', {}, el('code', { text: f }), back);
  }) : [el('li', { class: 'muted small', text: 'Nothing; every folder is scanned.' })]));
}

async function setSkip(folder, skip) {
  try {
    editing = await api(`libraries/${editing.id}/skip`, { method: 'PUT', body: JSON.stringify({ folder, skip }) });
    $('lib-msg').className = 'small ok';
    $('lib-msg').textContent = skip ? `✓ ${folder} is left out from the next scan on.` : `✓ ${folder} is scanned again from the next scan on.`;
    drawSkips();
    browse(here);
    showLibraries();
  } catch (e) {
    $('lib-msg').className = 'small';
    $('lib-msg').textContent = e.message;
  }
}

function openForm(l) {
  editing = l;
  $('lib-form-title').textContent = l ? `Change ${l.name}` : 'Add a library';
  $('lib-name').value = l ? l.name : '';
  $('lib-path').value = l ? l.path : '';
  $('lib-kind-row').hidden = !!l;
  $('lib-kind').value = 'music';
  $('lib-note').textContent = l
    ? 'If you choose another folder, the next scan looks for each song there: one found (the same file, by size and content) keeps its plays, ratings and playlist places; one not found shows as missing until Library health forgets it.'
    : 'Aoede only reads the folder until someone adds music or fixes the library. A folder may not lie inside another library or hold one. Scan afterwards to bring its songs in.';
  $('lib-msg').textContent = '';
  drawSkips();
  $('lib-form').hidden = false;
  browse(l ? l.path : (here === '/' ? '/mnt' : here));
  $('lib-name').focus();
}

function closeForm() {
  $('lib-form').hidden = true;
  editing = null;
}

async function save(e) {
  e.preventDefault();
  const name = $('lib-name').value.trim();
  const path = $('lib-path').value.trim();
  $('lib-msg').className = 'small';
  try {
    if (editing) {
      const moved = path !== editing.path;
      if (moved && !(await confirmBox(`Point ${editing.name} at ${path}?`, 'Change the folder', {
        note: 'Its songs are looked for in the new folder on the next scan. Those not found there show as missing (nothing is deleted).',
        danger: false,
      }))) return;
      const l = await api(`libraries/${editing.id}`, { method: 'PUT', body: JSON.stringify({ name, path }) });
      $('progress').textContent = moved ? `✓ ${l.name} now uses ${l.path}. Scan to find its songs there.` : `✓ ${l.name} saved.`;
    } else {
      const l = await api('libraries', { method: 'POST', body: JSON.stringify({ name, path, kind: $('lib-kind').value }) });
      $('progress').textContent = `✓ Added ${l.name} (${l.path}). Scan to bring its songs in.`;
    }
    closeForm();
    await showLibraries();
  } catch (err) {
    $('lib-msg').textContent = err.message;
  }
}

async function showLibraries() {
  const list = await api('libraries');
  $('libraries').tBodies[0].replaceChildren(...list.map((l) => {
    const tr = document.createElement('tr');
    tr.append(
      cell(l.name), cell(l.kind), cell(l.path, 'path'),
      cell(n(l.tracks), 'num'), cell((l.seconds / 3600).toFixed(1), 'num'), cell(size(l.bytes), 'num'),
      cell(n(l.missing), l.missing ? 'num warn' : 'num'),
      cell(n(l.unreadable), l.unreadable ? 'num warn' : 'num'),
      cell(when(l.last_scan)),
      waveSwitch(l),
    );
    if (who.may('admin')) tr.append(actions(l));
    return tr;
  }));
  $('libraries').hidden = list.length === 0;
  $('empty').hidden = list.length > 0;
  $('scan').disabled = $('full').disabled = list.length === 0;
}

function describe(p) {
  const counts = `${n(p.folders)} folders, ${n(p.files)} files checked, ${n(p.files_read)} read: `
    + `${n(p.added)} new, ${n(p.updated)} changed, ${n(p.moved)} moved, ${n(p.missing)} missing, `
    + `${n(p.unreadable)} unreadable${p.errors ? `, ${n(p.errors)} could not be opened` : ''}`;
  const waves = p.waves_total
    ? `; waveforms ${n(p.waves_done)} of ${n(p.waves_total)}${p.waves_failed ? ` (${n(p.waves_failed)} could not be measured)` : ''}`
    : '';
  if (p.running && p.waves_total) return `Waveforms for ${p.library}: ${n(p.waves_done)} of ${n(p.waves_total)}${p.current ? ` (${p.current})` : ''}`;
  if (p.running) return `${p.full ? 'Full scan' : 'Scanning'} ${p.library}… ${counts}${p.current ? ` (${p.current})` : ''}`;
  if (p.error) return `The scan stopped: ${p.error}`;
  if (!p.finished) return '';
  return `${p.stopped ? 'Scan stopped' : 'Last scan'} (${when(p.finished)}, ${p.finished - p.started} s): ${counts}${waves}`;
}

let polling = false;
let afterScan = () => {};

async function watchScan() {
  if (polling) return;
  polling = true;
  let ran = false;
  try {
    for (;;) {
      const p = await api('scan');
      $('progress').textContent = describe(p);
      $('stop').hidden = !p.running;
      $('scan').hidden = $('full').hidden = p.running;
      if (!p.running) break;
      ran = true;
      await new Promise((r) => setTimeout(r, 1000));
    }
  } finally {
    polling = false;
  }
  await showLibraries();
  if (ran) afterScan();
}

async function start(full) {
  try {
    await api('scan', { method: 'POST', body: JSON.stringify({ full }) });
  } catch (e) {
    $('progress').textContent = `Could not start a scan: ${e.message}`;
    return;
  }
  watchScan();
}

/// `onScanned` runs after a scan finishes, so the music view can refresh.
export function setup(onScanned) {
  afterScan = onScanned;
  $('scan').addEventListener('click', () => start(false));
  $('full').addEventListener('click', () => start(true));
  $('stop').addEventListener('click', () => api('scan/stop', { method: 'POST' }));
  $('lib-new').addEventListener('click', () => openForm(null));
  $('lib-cancel').addEventListener('click', closeForm);
  $('lib-form').addEventListener('submit', save);
  $('lib-use').addEventListener('click', () => { $('lib-path').value = here; browse(here); });
  $('lib-skip-here').addEventListener('click', () => setSkip(here.slice(editing.path.length + 1), true));
  $('lib-path').addEventListener('change', () => browse($('lib-path').value.trim() || '/'));
}

export async function show() {
  await showLibraries();
  await watchScan();
}
