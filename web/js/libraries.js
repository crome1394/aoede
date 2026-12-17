// The Libraries & scans page.

import * as who from './me.js';
import { api, n } from './api.js';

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
}

export async function show() {
  await showLibraries();
  await watchScan();
}
