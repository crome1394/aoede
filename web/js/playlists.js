// Playlists in the page: the sidebar tree (folders open and close), the
// header above a playlist's songs, the "add to playlist" picker (P), the
// smart playlist editor, and the little ask/confirm windows they use.

import { api, count, el, longDuration } from './api.js';
import { menu, at } from './menu.js';
import { dragging } from './tracklist.js';

const $ = (id) => document.getElementById(id);
const TRACKS = 'application/x-aoede-tracks';
const PLAYLIST = 'application/x-aoede-playlist';
const ICON = { list: '♫', smart: '✦', folder: '▤' };

let all = [];
let selected = null;
let hooks = {};
const openFolders = new Set(JSON.parse(localStorage.getItem('aoede.folders') || '[]'));

export const byId = (id) => all.find((p) => p.id === id) ?? null;
export const plain = () => all.filter((p) => p.kind === 'list');

// ---- Asking ------------------------------------------------------------------

/// A one-line question; resolves to the text, or null when cancelled.
export function ask(title, value = '', ok = 'OK') {
  return new Promise((resolve) => {
    const d = $('ask');
    $('ask-title').textContent = title;
    $('ask-text').hidden = false;
    $('ask-text').value = value;
    $('ask-ok').textContent = ok;
    $('ask-ok').classList.remove('danger');
    d.returnValue = '';
    d.addEventListener('close', () => resolve(d.returnValue === 'ok' ? $('ask-text').value.trim() || null : null), { once: true });
    d.showModal();
    $('ask-text').select();
  });
}

/// Yes or no; resolves to true for yes.
/// `note`: more to say under the question; `danger`: OK is a red button.
export function confirmBox(title, ok = 'Delete', { note = '', danger = true } = {}) {
  return new Promise((resolve) => {
    const d = $('ask');
    $('ask-title').textContent = title;
    $('ask-note').textContent = note;
    $('ask-note').hidden = !note;
    d.addEventListener('close', () => { $('ask-note').hidden = true; }, { once: true });
    $('ask-text').hidden = true;
    $('ask-ok').textContent = ok;
    $('ask-ok').classList.toggle('danger', danger);
    d.returnValue = '';
    d.addEventListener('close', () => resolve(d.returnValue === 'ok'), { once: true });
    d.showModal();
    $('ask-ok').focus();
  });
}

// ---- Sidebar -------------------------------------------------------------------

/// hooks: { open(id), changed(), toast(text), play(id, shuffle) }
export function setup(h) {
  hooks = h;
  $('pl-new').addEventListener('click', (e) => {
    const r = e.target.getBoundingClientRect();
    menu(r.left, r.bottom, newItems(null));
  });
  // Dropping a playlist on the heading takes it out of its folder.
  const head = $('pl-new').parentElement;
  head.addEventListener('dragover', (e) => { if (e.dataTransfer.types.includes(PLAYLIST)) e.preventDefault(); });
  head.addEventListener('drop', (e) => {
    const id = Number(e.dataTransfer.getData(PLAYLIST));
    if (id) moveTo(id, null);
  });
  setupPicker();
  setupEditor();
  // Enter means OK (the form's first button is Cancel).
  $('ask').addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !e.target.matches('button')) {
      e.preventDefault();
      $('ask').close('ok');
    }
  });
}

function newItems(parent) {
  return [
    { label: 'New playlist…', action: () => newPlaylist('list', parent) },
    { label: 'New smart playlist…', action: () => editSmart(null, parent) },
    { label: 'New folder…', action: () => newPlaylist('folder', parent) },
    '-',
    { label: 'Import an .m3u file…', action: () => importFile(parent) },
  ];
}

export async function load() {
  all = await api('playlists');
  draw();
  return all;
}

/// Every playlist and folder, in sidebar order, with its folders' names.
export function everything() {
  const out = [];
  const walk = (parent, path) => {
    for (const p of all.filter((x) => (x.parent ?? null) === parent)) {
      out.push({ ...p, path });
      if (p.kind === 'folder') walk(p.id, [...path, p.name]);
    }
  };
  walk(null, []);
  return out;
}

export function select(id) {
  selected = id;
  // The folders holding it open, so it can be seen.
  for (let p = byId(id); p?.parent != null; p = byId(p.parent)) openFolders.add(p.parent);
  draw();
}

function draw() {
  const ul = $('playlists');
  const items = [];
  const walk = (parent, depth) => {
    // Those hidden from the sidebar (Settings › Smart playlists) are left out.
    for (const p of all.filter((x) => (x.parent ?? null) === parent && !x.hidden)) {
      items.push(item(p, depth));
      if (p.kind === 'folder' && openFolders.has(p.id)) walk(p.id, depth + 1);
    }
  };
  walk(null, 0);
  if (!items.length) items.push(el('li', { class: 'muted small empty', text: 'None yet: + makes one' }));
  ul.replaceChildren(...items);
}

function item(p, depth) {
  const folder = p.kind === 'folder';
  const open = openFolders.has(p.id);
  const caret = folder ? el('span', { class: 'caret', text: open ? '▾' : '▸', title: open ? 'Close' : 'Open' }) : el('span', { class: 'caret' });
  const li = el('li', { tabIndex: -1, class: `pl ${p.id === selected ? 'sel' : ''}`, title: `${p.name}: ${count(p.count, 'song')}` },
    caret, el('span', { class: 'icon', text: ICON[p.kind] }), el('span', { class: 'name', text: p.name }),
    el('span', { class: 'n', text: p.count ? String(p.count) : '' }));
  li.style.paddingLeft = `${1 + depth * 0.9}rem`;
  li.dataset.id = p.id;
  li.draggable = true;
  li.addEventListener('click', (e) => {
    if (folder && e.target === caret) return toggle(p.id);
    hooks.open(p.id);
  });
  li.addEventListener('keydown', (e) => {
    if (folder && (e.key === 'ArrowRight' || e.key === 'ArrowLeft')) {
      if ((e.key === 'ArrowRight') !== open) toggle(p.id);
      e.preventDefault();
    } else if (e.key === 'Enter') hooks.open(p.id);
    else if (e.key === 'F2') rename(p);
    else if (e.key === 'Delete') remove(p);
    else if (e.key === 'ContextMenu' || (e.shiftKey && e.key === 'F10')) {
      e.preventDefault();
      menu(...at(li), playlistItems(p));
    }
  });
  li.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    menu(e.clientX, e.clientY, playlistItems(p));
  });
  // Songs dropped on a plain playlist are added; playlists dropped on a
  // folder go into it.
  li.addEventListener('dragstart', (e) => {
    e.dataTransfer.setData(PLAYLIST, String(p.id));
    e.dataTransfer.effectAllowed = 'move';
  });
  li.addEventListener('dragover', (e) => {
    const songs = e.dataTransfer.types.includes(TRACKS) && p.kind === 'list';
    const into = e.dataTransfer.types.includes(PLAYLIST) && folder;
    if (songs || into) {
      e.preventDefault();
      e.dataTransfer.dropEffect = songs ? 'copy' : 'move';
      if (!li.classList.contains('drop')) {
        clearDrop();
        li.dataset.drop = songs ? '＋ Add here' : 'Move in';
        li.classList.add('drop');
      }
    }
  });
  // Moving over the name or icon inside it is not leaving it.
  li.addEventListener('dragleave', (e) => { if (!li.contains(e.relatedTarget)) li.classList.remove('drop'); });
  li.addEventListener('drop', (e) => {
    clearDrop();
    e.preventDefault();
    if (e.dataTransfer.types.includes(TRACKS)) {
      const ids = JSON.parse(e.dataTransfer.getData(TRACKS));
      // Many songs, not all loaded: their ids come once asked for.
      if (ids === 'selection') dragging.ids?.then((all) => addSongs(p.id, all));
      else addSongs(p.id, ids);
    }
    else moveTo(Number(e.dataTransfer.getData(PLAYLIST)), p.id);
  });
  return li;
}

function clearDrop() {
  for (const o of document.querySelectorAll('#playlists li.drop')) o.classList.remove('drop');
}
document.addEventListener('dragend', clearDrop);
document.addEventListener('drop', clearDrop);

function toggle(id) {
  if (openFolders.has(id)) openFolders.delete(id);
  else openFolders.add(id);
  localStorage.setItem('aoede.folders', JSON.stringify([...openFolders]));
  draw();
  document.querySelector(`#playlists li[data-id="${id}"]`)?.focus();
}

function playlistItems(p) {
  const folders = all.filter((f) => f.kind === 'folder' && f.id !== p.id);
  return [
    p.kind !== 'folder' && { label: 'Play', action: () => hooks.play(p.id, false) },
    p.kind !== 'folder' && { label: 'Shuffle', action: () => hooks.play(p.id, true) },
    p.kind === 'smart' && { label: 'Edit rules…', action: () => editSmart(p.id) },
    { label: 'Rename…', action: () => rename(p) },
    ...(p.kind === 'folder' ? ['-', ...newItems(p.id)] : []),
    '-',
    p.parent != null && { label: 'Move out of the folder', action: () => moveTo(p.id, null) },
    ...folders.filter((f) => f.id !== p.parent).slice(0, 12).map((f) => ({ label: `Move into “${f.name}”`, action: () => moveTo(p.id, f.id) })),
    p.kind !== 'folder' && { label: 'Download for a phone…', action: () => download(p) },
    p.kind !== 'folder' && { label: 'Save as .m3u', action: () => { location.href = `api/playlists/${p.id}/m3u`; } },
    '-',
    { label: 'Delete…', danger: true, action: () => remove(p) },
  ];
}

async function changed(text) {
  await load();
  hooks.changed?.();
  if (text) hooks.toast(text);
}

/// The answer, `true` for an empty one (204), or null after showing what
/// went wrong.
async function attempt(work) {
  try {
    return (await work()) ?? true;
  } catch (e) {
    hooks.toast(e.message);
    return null;
  }
}

async function newPlaylist(kind, parent, tracks = []) {
  const name = await ask(kind === 'folder' ? 'New folder' : 'New playlist', kind === 'folder' ? 'New folder' : 'New playlist', 'Make');
  if (!name) return null;
  const made = await attempt(() => api('playlists', { method: 'POST', body: JSON.stringify({ name, kind, parent, tracks }) }));
  if (!made) return null;
  if (parent != null) openFolders.add(parent);
  await changed(tracks.length ? `Made “${name}” with ${count(tracks.length, 'song')}` : null);
  if (kind !== 'folder') hooks.open(made.id);
  return made.id;
}

async function rename(p) {
  const name = await ask(`Rename “${p.name}”`, p.name, 'Rename');
  if (name && name !== p.name && await attempt(() => api(`playlists/${p.id}`, { method: 'PUT', body: JSON.stringify({ name }) })) !== null) changed();
}

async function remove(p) {
  const what = p.kind === 'folder' ? `Delete the folder “${p.name}”? What is in it moves up a level.` : `Delete the playlist “${p.name}”? The songs stay in the library.`;
  if (!await confirmBox(what)) return;
  if (await attempt(() => api(`playlists/${p.id}`, { method: 'DELETE' })) === null) return;
  if (selected === p.id) hooks.open(null);
  changed(`Deleted “${p.name}”`);
}

async function moveTo(id, parent) {
  if (!id || byId(id)?.parent === parent) return;
  if (await attempt(() => api(`playlists/${id}`, { method: 'PUT', body: JSON.stringify({ parent }) })) === null) return;
  if (parent != null) openFolders.add(parent);
  changed();
}

export async function addSongs(id, ids) {
  const res = await attempt(() => api(`playlists/${id}/add`, { method: 'POST', body: JSON.stringify({ ids }) }));
  if (!res) return;
  const name = byId(id)?.name ?? 'the playlist';
  const text = res.added
    ? `Added ${count(res.added, 'song')} to “${name}”${res.already ? ` (${res.already} there already)` : ''}`
    : `Already in “${name}”`;
  changed(text);
}

async function importFile(parent) {
  const input = el('input', { type: 'file', accept: '.m3u,.m3u8,audio/x-mpegurl' });
  input.addEventListener('change', async () => {
    const file = input.files[0];
    if (!file) return;
    const bytes = new Uint8Array(await file.arrayBuffer());
    // UTF-8 when it is; otherwise Windows' own encoding, as old players wrote.
    let text;
    try {
      text = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
    } catch {
      text = new TextDecoder('windows-1252').decode(bytes);
    }
    const name = file.name.replace(/\.m3u8?$/i, '');
    const res = await attempt(() => api('playlists/import', { method: 'POST', body: JSON.stringify({ name, text, parent }) }));
    if (!res) return;
    await changed(`Imported “${name}”: ${count(res.added, 'song')}${res.missing.length ? `, ${res.missing.length} not found` : ''}`);
    if (res.missing.length) console.info('Not found in the libraries:', res.missing);
    hooks.open(res.id);
  });
  input.click();
}

// ---- Header ------------------------------------------------------------------------

/// The bar above a playlist's songs: its name and what can be done with it.
export function header(id) {
  const head = $('pl-head');
  const p = byId(id);
  head.hidden = !p;
  if (!p) return;
  const kind = { list: 'Playlist', smart: 'Smart playlist', folder: 'Folder' }[p.kind];
  const button = (text, action, title = '') => {
    const b = el('button', { type: 'button', class: 'quiet', text, title });
    b.addEventListener('click', action);
    return b;
  };
  const random = p.kind === 'smart' && p.rules?.limit?.by === 'random';
  head.replaceChildren(
    el('div', { class: 'pl-title' },
      el('h2', { text: p.name }),
      el('span', { class: 'muted small', text: `${kind} · ${count(p.count, 'song')}, ${longDuration(p.seconds)}` })),
    el('span', { class: 'grow' }),
    p.kind !== 'folder' && p.count ? button('▶ Play', () => hooks.play(p.id, false)) : '',
    p.kind !== 'folder' && p.count ? button('⤨ Shuffle', () => hooks.play(p.id, true)) : '',
    p.kind === 'smart' ? button('Edit rules', () => editSmart(p.id)) : '',
    random ? button('Pick again', () => repick(p), 'Choose other songs at random') : '',
    p.kind === 'smart' && p.count ? button('Save as playlist', () => snapshot(p), 'A plain playlist of these songs as they are now') : '',
    p.kind !== 'folder' && p.count ? button('⤓ Download', () => download(p), 'A zip of the songs and a playlist file, to copy to a phone') : '',
    button('⋯', (e) => {
      const r = e.target.getBoundingClientRect();
      menu(r.left, r.bottom, playlistItems(p));
    }, 'More'),
  );
}

/// A zip of the playlist's files, numbered in order, with an .m3u8: copied
/// to a phone, its music player lists the playlist. Only copies.
async function download(p) {
  const s = await attempt(() => api(`playlists/${p.id}/download/size`));
  if (!s) return;
  if (!s.songs) {
    await confirmBox(`“${p.name}” has no songs to download.`, 'OK', { danger: false });
    return;
  }
  const size = s.bytes >= 1e9 ? `${(s.bytes / 1e9).toFixed(1)} GB` : `${Math.max(1, Math.round(s.bytes / 1e6))} MB`;
  const ok = await confirmBox(`Download “${p.name}”? ${count(s.songs, 'song')}, about ${size}.`, 'Download', {
    danger: false,
    note: `One zip file of the original files, numbered in the playlist's order, with a playlist file (.m3u8).
      Unzip it and copy the folder to your phone's Music folder: its music player shows the playlist.
      This only copies; nothing is moved or removed from the server.`,
  });
  if (!ok) return;
  el('a', { href: `api/playlists/${p.id}/download`, download: '' }).click();
}

async function repick(p) {
  const rules = { ...p.rules, seed: Math.floor(Math.random() * 1e9) };
  if (await attempt(() => api(`playlists/${p.id}`, { method: 'PUT', body: JSON.stringify({ rules }) })) !== null) changed();
}

async function snapshot(p) {
  const ids = await api(`tracks/ids?playlist=${p.id}`);
  const name = await ask('Save these songs as a playlist', `${p.name} (${new Date().toLocaleDateString()})`, 'Save');
  if (!name) return;
  const made = await attempt(() => api('playlists', { method: 'POST', body: JSON.stringify({ name, kind: 'list', parent: p.parent, tracks: ids }) }));
  if (made) {
    await changed(`Saved “${name}”`);
    hooks.open(made.id);
  }
}

// ---- Add to playlist (P) -------------------------------------------------------------

let picking = [];

function setupPicker() {
  const input = $('pick-filter');
  input.addEventListener('input', drawPicker);
  input.addEventListener('keydown', (e) => {
    const items = [...$('pick-list').querySelectorAll('li')];
    let i = items.findIndex((li) => li.classList.contains('sel'));
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      i = Math.max(0, Math.min(items.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1)));
      items.forEach((li, j) => li.classList.toggle('sel', j === i));
      items[i]?.scrollIntoView({ block: 'nearest' });
      e.preventDefault();
    } else if (e.key === 'Enter') {
      e.preventDefault();
      items[Math.max(0, i)]?.click();
    }
  });
}

function drawPicker() {
  const q = $('pick-filter').value.trim().toLowerCase();
  const lists = plain().filter((p) => p.name.toLowerCase().includes(q));
  const make = el('li', { class: 'new', text: q ? `New playlist “${$('pick-filter').value.trim()}”` : 'New playlist…' });
  make.addEventListener('click', async () => {
    $('pick').close();
    if (q) {
      const name = $('pick-filter').value.trim();
      const made = await attempt(() => api('playlists', { method: 'POST', body: JSON.stringify({ name, kind: 'list', tracks: picking }) }));
      if (made) changed(`Made “${name}” with ${count(picking.length, 'song')}`);
    } else newPlaylist('list', null, picking);
  });
  const items = lists.map((p) => {
    const li = el('li', {}, el('span', { text: p.name }), el('span', { class: 'n', text: String(p.count) }));
    li.addEventListener('click', () => {
      $('pick').close();
      addSongs(p.id, picking);
    });
    return li;
  });
  $('pick-list').replaceChildren(...items, make);
  ($('pick-list').firstElementChild)?.classList.add('sel');
}

/// Asks which plain playlist the songs go in.
export function addTo(ids, what) {
  if (!ids.length) return;
  picking = ids;
  $('pick-what').textContent = what;
  $('pick-filter').value = '';
  drawPicker();
  $('pick').showModal();
  $('pick-filter').focus();
}

// ---- Smart playlist editor --------------------------------------------------------------

const FIELDS = [
  ['title', 'Title', 'text'], ['artist', 'Artist', 'text'], ['album_artist', 'Album artist', 'text'], ['album', 'Album', 'text'],
  ['genre', 'Genre', 'text'], ['composer', 'Composer', 'text'], ['comment', 'Comment', 'text'], ['path', 'File path', 'text'],
  ['format', 'Format', 'text'],
  ['year', 'Year', 'number'], ['track_no', 'Track number', 'number'], ['minutes', 'Length (minutes)', 'number'],
  ['bitrate', 'Bit rate (kbit/s)', 'number'], ['size_mb', 'Size (MB)', 'number'],
  ['rating', 'Rating (stars)', 'number'], ['plays', 'Plays', 'number'], ['skips', 'Skips', 'number'],
  ['loved', 'Loved', 'bool'], ['compilation', 'Compilation', 'bool'],
  ['unfinished', 'Stopped part way', 'bool'], ['chapters', 'Chapters', 'number'],
  ['added', 'Date added', 'date'], ['last_played', 'Last played', 'date'], ['loved_on', 'Date loved', 'date'],
  ['library', 'Library', 'library'], ['library_kind', 'Library kind', 'libkind'], ['playlist', 'Playlist', 'playlist'],
];
const LIB_KINDS = [['music', 'music'], ['mixes', 'mixes'], ['audiobooks', 'audiobooks']];
const OPS = {
  text: [['contains', 'contains'], ['not_contains', 'does not contain'], ['is', 'is'], ['is_not', 'is not'], ['starts', 'starts with'], ['ends', 'ends with']],
  number: [['is', 'is'], ['is_not', 'is not'], ['gt', 'is more than'], ['lt', 'is less than'], ['between', 'is between']],
  date: [['in_last', 'is in the last'], ['not_in_last', 'is not in the last'], ['before', 'is before'], ['after', 'is after'], ['ever', 'is set (ever)'], ['never', 'is not set (never)']],
  bool: [['is', 'is']],
  library: [['is', 'is'], ['is_not', 'is not']],
  libkind: [['is', 'is'], ['is_not', 'is not']],
  playlist: [['is', 'is in'], ['is_not', 'is not in']],
};
const LIMIT_BY = [
  ['random', 'at random'], ['most_played', 'most played'], ['least_played', 'least played'], ['highest_rated', 'highest rated'],
  ['lowest_rated', 'lowest rated'], ['most_recently_added', 'most recently added'], ['least_recently_added', 'least recently added'],
  ['most_recently_played', 'most recently played'], ['least_recently_played', 'least recently played'],
  ['title', 'title'], ['artist', 'artist'], ['album', 'album'],
];
const UNITS = [['songs', 'songs'], ['minutes', 'minutes'], ['hours', 'hours'], ['MB', 'MB'], ['GB', 'GB']];

let editing = null; // { id, parent }
let libraries = [];
let checkTimer;

function choice(options, value, label) {
  const s = el('select', { 'aria-label': label });
  for (const [v, text] of options) s.append(el('option', { value: v, text, selected: String(v) === String(value) }));
  return s;
}

/// One rule, or a group of rules, as editable rows.
function ruleRow(rule) {
  if (rule.rules) return groupBox(rule, false);
  const row = el('div', { class: 'rule' });
  const kindOf = (f) => FIELDS.find((x) => x[0] === f)?.[2] ?? 'text';
  const fieldSel = choice(FIELDS.map(([k, l]) => [k, l]), rule.field ?? 'artist', 'Field');
  const draw = () => {
    const kind = kindOf(fieldSel.value);
    const ops = OPS[kind];
    const op = ops.some(([k]) => k === rule.op) ? rule.op : ops[0][0];
    const opSel = choice(ops, op, 'Test');
    const values = [];
    if (kind === 'bool') values.push(choice([['true', 'yes'], ['false', 'no']], String(rule.value ?? true), 'Value'));
    else if (kind === 'libkind') values.push(choice(LIB_KINDS, rule.value ?? 'mixes', 'Library kind'));
    else if (kind === 'library') values.push(choice(libraries.map((l) => [l.id, l.name]), rule.value ?? libraries[0]?.id, 'Library'));
    else if (kind === 'playlist') {
      values.push(choice(all.filter((p) => p.id !== editing?.id && p.kind !== 'folder').map((p) => [p.id, p.name]), rule.value, 'Playlist'));
    } else if (kind === 'date') {
      if (op === 'in_last' || op === 'not_in_last') {
        values.push(el('input', { type: 'number', min: 0, value: rule.value ?? 30, 'aria-label': 'How many', class: 'short' }));
        values.push(choice([['days', 'days'], ['weeks', 'weeks'], ['months', 'months'], ['hours', 'hours']], rule.value2 ?? 'days', 'Unit'));
      } else if (op === 'before' || op === 'after') {
        values.push(el('input', { type: 'date', value: rule.value ?? '', 'aria-label': 'Date' }));
      }
    } else if (kind === 'number') {
      values.push(el('input', { type: 'number', value: rule.value ?? 0, 'aria-label': 'Value', class: 'short', step: 'any' }));
      if (op === 'between') values.push(el('span', { text: 'and' }), el('input', { type: 'number', value: rule.value2 ?? 0, 'aria-label': 'Second value', class: 'short', step: 'any' }));
    } else {
      values.push(el('input', { type: 'text', value: rule.value ?? '', 'aria-label': 'Value', spellcheck: false }));
    }
    const remove = el('button', { type: 'button', class: 'quiet tiny', text: '×', title: 'Remove this rule' });
    remove.addEventListener('click', () => { row.remove(); check(); });
    row.replaceChildren(fieldSel, opSel, ...values, remove);
    opSel.addEventListener('change', () => { rule.op = opSel.value; read(); draw(); check(); });
  };
  // What the row says now, kept in `rule` so redrawing keeps the values.
  const read = () => {
    const [, opSel, ...rest] = row.children;
    rule.field = fieldSel.value;
    rule.op = opSel?.value;
    const inputs = rest.filter((x) => x.matches('input, select'));
    rule.value = inputs[0]?.value;
    rule.value2 = inputs[1]?.value;
  };
  row.rule = () => {
    read();
    const kind = kindOf(rule.field);
    const out = { field: rule.field, op: rule.op };
    if (kind === 'bool') out.value = rule.value === 'true';
    else if (kind === 'number' || kind === 'library' || kind === 'playlist') {
      out.value = Number(rule.value);
      if (rule.op === 'between') out.value2 = Number(rule.value2);
    } else if (kind === 'date' && (rule.op === 'in_last' || rule.op === 'not_in_last')) {
      out.value = Number(rule.value);
      out.value2 = rule.value2;
    } else out.value = rule.value ?? '';
    return out;
  };
  fieldSel.addEventListener('change', () => { rule.field = fieldSel.value; rule.op = null; rule.value = undefined; rule.value2 = undefined; draw(); check(); });
  row.addEventListener('input', check);
  row.addEventListener('change', check);
  draw();
  return row;
}

/// "Match all/any of:" and its rules; the top one, or one nested in it.
function groupBox(group, top) {
  const box = el('div', { class: top ? 'group top' : 'group' });
  const matchSel = choice([['all', 'all'], ['any', 'any']], group.match ?? 'all', 'Match');
  const rows = el('div', { class: 'rules' });
  for (const r of group.rules ?? []) rows.append(ruleRow(r));
  const addRule = el('button', { type: 'button', class: 'quiet', text: '+ Rule' });
  addRule.addEventListener('click', () => {
    const row = ruleRow({ field: 'artist', op: 'contains', value: '' });
    rows.append(row);
    row.querySelector('input, select:last-of-type')?.focus();
    check();
  });
  const addGroup = el('button', { type: 'button', class: 'quiet', text: '+ Group', title: 'Rules matched together, such as "any of" inside "all of"' });
  addGroup.addEventListener('click', () => {
    rows.append(groupBox({ match: 'any', rules: [{ field: 'genre', op: 'is', value: '' }] }, false));
    check();
  });
  const head = el('div', { class: 'group-head' }, el('span', { text: top ? 'Songs that match' : 'Match' }), matchSel, el('span', { text: 'of these rules:' }));
  if (!top) {
    const remove = el('button', { type: 'button', class: 'quiet tiny', text: '×', title: 'Remove this group' });
    remove.addEventListener('click', () => { box.remove(); check(); });
    head.append(remove);
  }
  box.append(head, rows, el('div', { class: 'row' }, addRule, addGroup));
  box.rule = () => ({ match: matchSel.value, rules: [...rows.children].map((r) => r.rule()) });
  matchSel.addEventListener('change', check);
  return box;
}

function rulesNow() {
  const top = $('smart-rules').firstElementChild.rule();
  const limit = $('smart-limit-on').checked
    ? { count: Number($('smart-limit-count').value), unit: $('smart-limit-unit').value, by: $('smart-limit-by').value }
    : null;
  return { match: top.match, rules: top.rules, limit, seed: editing?.seed ?? 0 };
}

function check() {
  clearTimeout(checkTimer);
  checkTimer = setTimeout(async () => {
    const out = $('smart-count');
    try {
      const res = await api('playlists/check', { method: 'POST', body: JSON.stringify(rulesNow()) });
      out.textContent = `${count(res.count, 'song')} ${res.count === 1 ? 'matches' : 'match'} now`;
      out.className = 'small';
      $('smart-save').disabled = false;
    } catch (e) {
      out.textContent = e.message;
      out.className = 'small error';
      $('smart-save').disabled = true;
    }
  }, 250);
}

function setupEditor() {
  $('smart-limit-on').addEventListener('change', () => {
    for (const id of ['smart-limit-count', 'smart-limit-unit', 'smart-limit-by']) $(id).disabled = !$('smart-limit-on').checked;
    check();
  });
  for (const id of ['smart-limit-count', 'smart-limit-unit', 'smart-limit-by']) $(id).addEventListener('input', check);
  $('smart-limit-unit').replaceChildren(...UNITS.map(([v, t]) => el('option', { value: v, text: t })));
  $('smart-limit-by').replaceChildren(...LIMIT_BY.map(([v, t]) => el('option', { value: v, text: t })));
  $('smart-form').addEventListener('submit', async (e) => {
    e.preventDefault();
    const name = $('smart-name').value.trim();
    if (!name) {
      $('smart-name').focus();
      return;
    }
    const rules = rulesNow();
    const body = editing.id ? { name, rules } : { name, kind: 'smart', parent: editing.parent, rules };
    const res = await attempt(() => api(editing.id ? `playlists/${editing.id}` : 'playlists', { method: editing.id ? 'PUT' : 'POST', body: JSON.stringify(body) }));
    if (res === null) return;
    $('smart').close();
    await changed();
    hooks.open(editing.id ?? res.id);
  });
  $('smart-cancel').addEventListener('click', () => $('smart').close());
}

/// Opens the editor for a smart playlist, or for a new one (id null).
export async function editSmart(id, parent = null) {
  libraries = await api('libraries');
  const p = id ? byId(id) : null;
  const rules = p?.rules ?? { match: 'all', rules: [{ field: 'genre', op: 'is', value: '' }] };
  editing = { id, parent, seed: rules.seed ?? 0 };
  $('smart-heading').textContent = p ? `Edit “${p.name}”` : 'New smart playlist';
  $('smart-name').value = p?.name ?? 'New smart playlist';
  $('smart-rules').replaceChildren(groupBox(structuredClone(rules), true));
  const limit = rules.limit;
  $('smart-limit-on').checked = !!limit;
  $('smart-limit-count').value = limit?.count ?? 25;
  $('smart-limit-unit').value = limit?.unit ?? 'songs';
  $('smart-limit-by').value = limit?.by ?? 'random';
  $('smart-limit-on').dispatchEvent(new Event('change'));
  $('smart').showModal();
  $('smart-name').select();
  check();
}
