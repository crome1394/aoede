// The Libraries & scans page.

import * as who from './me.js';
import { api, count, el, n } from './api.js';
import { confirmBox } from './playlists.js';
import { eye } from './eye.js';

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
  const again = el('button', { type: 'button', class: 'quiet', text: 'Scan a folder…', title: 'Read one folder of this library again, or forget it and read it again' });
  again.addEventListener('click', () => openRescan(l));
  if (!who.may('admin')) return el('td', { class: 'actions' }, again);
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
  return el('td', { class: 'actions' }, again, change, remove);
}

// ---- Scanning one folder again (whoever may fix the library) ---------------

let rescanning = null; // { library, path }

async function rescanBrowse(path) {
  const l = rescanning.library;
  try {
    const got = await api(`libraries/${l.id}/subfolders?path=${encodeURIComponent(path)}`);
    rescanning.path = got.path;
    $('rescan-here').textContent = `${l.path.replace(/\/$/, '')}${got.path ? `/${got.path}` : ''}`;
    $('rescan-up').disabled = got.parent == null;
    $('rescan-up').onclick = () => got.parent != null && rescanBrowse(got.parent);
    $('rescan-subs').replaceChildren(...got.folders.map((name) => {
      const b = el('button', { type: 'button', text: `📁 ${name}` });
      b.addEventListener('click', () => rescanBrowse(got.path ? `${got.path}/${name}` : name));
      return el('li', {}, b);
    }));
    if (!got.folders.length) $('rescan-subs').append(el('li', { class: 'muted small', text: 'No folders in here.' }));
    $('rescan-msg').textContent = '';
    const c = await api(`libraries/${l.id}/counts?path=${encodeURIComponent(got.path)}`);
    if (rescanning?.path !== got.path) return;
    rescanning.counts = c;
    $('rescan-counts').textContent = `${count(c.songs, 'song')} here`
      + (c.songs ? `; ${n(c.marked)} rated, loved or played; ${n(c.listed)} in playlists.` : '.');
  } catch (e) {
    $('rescan-msg').textContent = e.message;
  }
}

function openRescan(l) {
  closeForm();
  rescanning = { library: l, path: '' };
  $('rescan-title').textContent = `Scan a folder of ${l.name}`;
  $('rescan-form').hidden = false;
  rescanBrowse('');
  $('rescan-form').scrollIntoView({ block: 'nearest' });
}

function closeRescan() {
  $('rescan-form').hidden = true;
  rescanning = null;
}

async function rescan(forget) {
  const { library: l, path, counts } = rescanning;
  const where = path ? `“${path}”` : `all of ${l.name}`;
  if (forget) {
    const ok = await confirmBox(`Forget the ${count(counts?.songs ?? 0, 'song')} in ${where}, then read them again?`, 'Forget and read again', {
      note: `${counts?.marked ? `${n(counts.marked)} of them have plays, ratings or loved marks, and ${n(counts.listed)} are in playlists: those go, for everyone. ` : ''}The files are not touched; the songs come back as new.`,
      danger: true,
    });
    if (!ok) return;
  }
  try {
    await api(`libraries/${l.id}/rescan`, { method: 'POST', body: JSON.stringify({ path, forget }) });
  } catch (e) {
    $('rescan-msg').textContent = e.message;
    return;
  }
  closeRescan();
  watchScan();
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
    tr.classList.toggle('hidden-lib', !!l.hidden);
    tr.append(
      cell(l.name), cell(l.kind), cell(l.path, 'path'),
      cell(n(l.tracks), 'num'), cell((l.seconds / 3600).toFixed(1), 'num'), cell(size(l.bytes), 'num'),
      cell(n(l.missing), l.missing ? 'num warn' : 'num'),
      cell(n(l.unreadable), l.unreadable ? 'num warn' : 'num'),
      cell(when(l.last_scan)),
      el('td', { class: 'show' }, eye(l)),
      waveSwitch(l),
    );
    if (who.may('fix_library')) tr.append(actions(l));
    return tr;
  }));
  // Every library added up (hidden ones too: this is all of Aoede).
  const sum = (k) => list.reduce((a, l) => a + (l[k] ?? 0), 0);
  const total = el('tr', { class: 'total' },
    el('th', { scope: 'row', text: list.length > 1 ? `All ${list.length}` : 'All' }), cell(''), cell(''),
    cell(n(sum('tracks')), 'num'), cell((sum('seconds') / 3600).toFixed(1), 'num'), cell(size(sum('bytes')), 'num'),
    cell(n(sum('missing')), sum('missing') ? 'num warn' : 'num'),
    cell(n(sum('unreadable')), sum('unreadable') ? 'num warn' : 'num'));
  total.append(el('td', { colSpan: $('libraries').tHead.rows[0].cells.length - total.cells.length }));
  $('libraries').tFoot.replaceChildren(total);
  $('libraries').hidden = list.length === 0;
  $('empty').hidden = list.length > 0;
  $('scan').disabled = $('full').disabled = list.length === 0 || list.every((l) => l.hidden);
  const hiddenNames = list.filter((l) => l.hidden).map((l) => l.name);
  $('scan').title = hiddenNames.length ? `Scan the libraries you have not hidden (not ${hiddenNames.join(', ')})` : 'Look at folders that changed since the last scan';
}

function describe(p) {
  const counts = `${n(p.folders)} folders, ${n(p.files)} files checked, ${n(p.files_read)} read: `
    + `${n(p.added)} new, ${n(p.updated)} changed, ${n(p.moved)} moved, ${n(p.missing)} missing, `
    + `${n(p.unreadable)} unreadable${p.errors ? `, ${n(p.errors)} could not be opened` : ''}`;
  const waves = p.waves_total
    ? `; waveforms ${n(p.waves_done)} of ${n(p.waves_total)}${p.waves_failed ? ` (${n(p.waves_failed)} could not be measured)` : ''}`
    : '';
  if (p.running && p.waves_total) return `Waveforms for ${p.library}: ${n(p.waves_done)} of ${n(p.waves_total)}${p.current ? ` (${p.current})` : ''}`;
  const what = p.scope ? `“${p.scope}” in ${p.library}` : p.library;
  const forgot = p.forgotten ? `forgot ${count(p.forgotten, 'song')}, then ` : '';
  if (p.running) return `${p.scope ? 'Reading again' : p.full ? 'Full scan' : 'Scanning'} ${what}… ${forgot}${counts}${p.current ? ` (${p.current})` : ''}`;
  if (p.error) return `The scan stopped: ${p.error}`;
  if (!p.finished) return '';
  return `${p.stopped ? 'Scan stopped' : p.scope ? `Last scan, of ${what}` : 'Last scan'} (${when(p.finished)}, ${p.finished - p.started} s): ${forgot}${counts}${waves}`;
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
document.addEventListener('aoede:libraries', () => { if (!document.getElementById('page-libraries').hidden) showLibraries(); });

export function setup(onScanned) {
  afterScan = onScanned;
  $('scan').addEventListener('click', () => start(false));
  $('full').addEventListener('click', () => start(true));
  $('stop').addEventListener('click', () => api('scan/stop', { method: 'POST' }));
  $('lib-new').addEventListener('click', () => { closeRescan(); openForm(null); });
  $('rescan-read').addEventListener('click', () => rescan(false));
  $('rescan-forget').addEventListener('click', () => rescan(true));
  $('rescan-cancel').addEventListener('click', closeRescan);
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
