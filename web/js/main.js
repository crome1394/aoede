// The library view: sidebar, search, column browser, songs and albums.

import { api, query, n, count, longDuration, el, reveal } from './api.js';
import { TrackList, DEFAULT_COLUMNS, NEW_COLUMNS } from './tracklist.js';
import * as marks from './marks.js';
import { ready } from './signin.js';
import * as who from './me.js';
import * as pl from './playlists.js';
import { menu } from './menu.js';
import * as libraries from './libraries.js';
import * as inbox from './inbox.js';
import * as health from './health.js';
import * as trash from './trash.js';
import * as player from './player.js';
import * as info from './info.js';
import * as multi from './multiedit.js';
import { confirmBox } from './playlists.js';
import * as settings from './settings.js';
import * as touch from './touch.js';
import * as goto from './goto.js';
import * as movable from './movable.js';
import { eye } from './eye.js';

touch.setup();

const $ = (id) => document.getElementById(id);
const LEVELS = ['genre', 'artist', 'album'];
export const GUESSED = "From the file name: the file's tags have none";
const UNKNOWN = { genre: 'No genre', artist: 'Unknown artist', album: 'No album' };

// What the page shows; kept between visits. A filter level that is null
// means "all"; an empty string means "has no value".
const saved = JSON.parse(localStorage.getItem('aoede.ui') || '{}');
const state = {
  page: 'music',
  library: null,
  genre: null,
  artist: null,
  album: null,
  q: '',
  view: 'songs',
  browser: true,
  guessed: false,
  sort: 'artist',
  desc: false,
  columns: DEFAULT_COLUMNS,
  playlist: null,
  // The library and plain playlists each keep their own sorting.
  sorts: {},
  ...saved,
};
// Columns added since the columns were chosen are shown once; hiding them
// again sticks.
for (const [version, keys] of Object.entries(NEW_COLUMNS)) {
  if ((state.columnsVersion ?? 1) < Number(version)) {
    state.columns = [...new Set([...keys.filter((k) => k === 'starred'), ...state.columns, ...keys.filter((k) => k !== 'starred')])];
    state.columnsVersion = Number(version);
  }
}
const save = () => localStorage.setItem('aoede.ui', JSON.stringify(state));

// ---- The sidebar: shown or folded away -----------------------------------
//
// On a narrow screen (a phone) it starts folded and opens over the page,
// folding again once something in it is chosen.

const narrow = matchMedia('(max-width: 50rem)');
state.side ??= !narrow.matches;
if (narrow.matches) state.side = false;

function showSide() {
  document.querySelector('.shell').classList.toggle('no-side', !state.side);
  $('toggle-side').classList.toggle('on', state.side);
  $('toggle-side').setAttribute('aria-expanded', String(state.side));
}

function toggleSide(on = !state.side) {
  state.side = on;
  save();
  showSide();
}
showSide();
$('toggle-side').addEventListener('click', () => toggleSide());
narrow.addEventListener('change', () => toggleSide(!narrow.matches));
// A choice made in it, or a tap beside it, folds it on a phone.
$('side').addEventListener('click', (e) => {
  if (narrow.matches && e.target.closest('li') && !e.target.closest('button')) toggleSide(false);
});
document.addEventListener('pointerdown', (e) => {
  if (narrow.matches && state.side && !e.target.closest('#side, #toggle-side, dialog, .menu')) toggleSide(false);
});
save();

who.set(await ready());

const filter = () => ({
  library: state.library, genre: state.genre, artist: state.artist, album: state.album, q: state.q || null,
  playlist: state.playlist, guessed: state.guessed || null,
});

// ---- Songs -------------------------------------------------------------

/// A plain playlist is being shown (it has an order of its own).
const inList = () => pl.byId(state.playlist)?.kind === 'list';
const sortContext = () => (inList() ? 'list' : 'library');
const viewColumns = () => (inList() ? ['position', ...state.columns] : state.columns);

const list = new TrackList($('songs'), {
  columns: state.columns,
  sort: state.sort,
  desc: state.desc,
  fetchPage: (offset, limit, { signal, count }) => api(`tracks?${query({ ...filter(), sort: state.sort, desc: state.desc, offset, limit, count })}`, { signal }),
  fetchIds: () => api(`tracks/ids?${query({ ...filter(), sort: state.sort, desc: state.desc })}`),
  onSort: (sort, desc) => {
    Object.assign(state, { sort, desc });
    state.sorts[sortContext()] = { sort, desc };
    save();
  },
  onColumns: (columns) => { state.columns = columns.filter((k) => k !== 'position'); save(); },
  widths: state.widths,
  onWidths: (widths) => { state.widths = { ...widths }; save(); },
  onCount: (total, seconds) => {
    if (state.view === 'songs') $('count').textContent = `${count(total, 'song')}${state.guessed ? ' with guessed names' : ''}, ${longDuration(seconds)}`;
  },
  onActivate: (row, index, how) => playFromList(row, index, how),
  onMark: (row, change) => markSongs([row.id], change),
  // The Better copy column: to that copy, in the song list.
  onBetter: async (row) => {
    const [b] = await api(`tracks/by-id?ids=${row.better.id}`).catch(() => []);
    if (b) revealSong({ id: b.id, library_id: b.library });
  },
  onMenu: (row, index, x, y) => menu(x, y, songItems(row, index)),
  onRemove: (row, index) => {
    if (!inList()) return;
    if (several(index)) removeChosen();
    else removeFromList(row);
  },
  // Dragging and Alt+arrows reorder only a whole playlist in its own order.
  canReorder: () => inList() && list.sort === 'position' && !list.desc && !state.q && state.genre == null && state.artist == null && state.album == null,
  onReorder: (ids, to, step) => reorder(ids, to, step),
});

// ---- Playlists -------------------------------------------------------------

pl.setup({
  open: (id) => openPlaylist(id),
  changed: () => { pl.header(state.playlist); showSidebarMarks(); },
  toast: (text) => player.toast(text),
  play: (id, shuffle) => playPlaylist(id, shuffle),
});

/// Shows a playlist, a library, or an artist or album in the library;
/// `where` replaces the playlist, library and column-browser choices.
function goTo(where) {
  Object.assign(state, { playlist: null, library: null, genre: null, artist: null, album: null, ...where });
  if (state.playlist != null && !pl.byId(state.playlist)) state.playlist = null;
  const s = state.sorts[sortContext()] ?? (inList() ? { sort: 'position', desc: false } : { sort: 'artist', desc: false });
  Object.assign(state, s);
  Object.assign(list, { sort: state.sort, desc: state.desc, columns: viewColumns() });
  list.drawHead();
  pl.select(state.playlist);
  showPage('music');
  refresh();
}

const openPlaylist = (id) => goTo({ playlist: id });

async function playPlaylist(id, shuffle) {
  const p = pl.byId(id);
  const ids = await api(`tracks/ids?${query({ playlist: id, sort: p?.kind === 'list' ? 'position' : 'artist' })}`);
  if (!ids.length) return player.toast('This playlist is empty.');
  if (shuffle && !$('np-shuffle').classList.contains('on')) $('np-shuffle').click();
  player.start(ids, shuffle ? Math.floor(Math.random() * ids.length) : 0);
}

async function reorder(ids, to, step) {
  try {
    await api(`playlists/${state.playlist}/move`, { method: 'POST', body: JSON.stringify({ ids, at: to }) });
  } catch (e) {
    return player.toast(e.message);
  }
  // The moved song stays selected where it went.
  const from = list.selected;
  const now = step ? from + step : (to > from ? to - 1 : to);
  list.reload();
  list.select(now);
}

async function removeFromList(row) {
  const name = pl.byId(state.playlist)?.name;
  try {
    await api(`playlists/${state.playlist}/remove`, { method: 'POST', body: JSON.stringify({ ids: [row.id] }) });
  } catch (e) {
    return player.toast(e.message);
  }
  player.toast(`Took “${row.title}” out of “${name}”`);
  // The page fetched again brings the new total (and the footer's count).
  const at = list.selected;
  list.reload();
  list.select(at >= list.total - 1 ? at - 1 : at);
  pl.load().then(() => pl.header(state.playlist));
}

/// Several songs are chosen in the list, this one among them.
const several = (index) => state.page === 'music' && state.view === 'songs' && list.chosen > 1 && (index == null || list.isSel(index));

/// Takes the chosen songs out of the playlist shown.
async function removeChosen() {
  const name = pl.byId(state.playlist)?.name;
  const ids = await list.selectedIds();
  if (!await confirmBox(`Take ${count(ids.length, 'song')} out of “${name}”? The songs stay in the library.`, 'Take out')) return;
  try {
    await api(`playlists/${state.playlist}/remove`, { method: 'POST', body: JSON.stringify({ ids }) });
  } catch (e) {
    return player.toast(e.message);
  }
  player.toast(`Took ${count(ids.length, 'song')} out of “${name}”`);
  const at = list.ranges[0]?.[0] ?? 0;
  list.reload();
  list.select(Math.min(at, Math.max(0, list.total - ids.length - 1)));
  pl.load().then(() => pl.header(state.playlist));
}

/// What can be done with several chosen songs at once.
function chosenItems() {
  const n = list.chosen;
  const label = count(n, 'song');
  const withIds = (f) => async () => f(await list.selectedIds());
  return [
    { label: `Play ${label} next`, action: withIds((ids) => player.playNext(ids)) },
    { label: `Add ${label} to the queue`, action: withIds((ids) => player.add(ids)) },
    '-',
    { label: `Add ${label} to a playlist…`, action: withIds((ids) => pl.addTo(ids, label)) },
    inList() && { label: `Take ${label} out of this playlist`, action: () => removeChosen() },
    '-',
    { label: `Love ${label}`, action: withIds((ids) => markMany(ids, { starred: true })) },
    who.may('fix_library') && { label: `Edit details of ${label}…`, action: () => showInfo() },
  ];
}

/// Everything that can be done with a song in the list.
function songItems(row, index) {
  if (several(index)) return chosenItems();
  return [
    { label: 'Play', action: () => playFromList(row, index, 'play') },
    { label: 'Play next', action: () => player.playNext([row.id]) },
    { label: 'Add to the queue', action: () => player.add([row.id]) },
    '-',
    { label: 'Add to a playlist…', action: () => pl.addTo([row.id], row.title) },
    inList() && { label: 'Take out of this playlist', action: () => removeFromList(row) },
    '-',
    { label: row.starred ? 'Stop loving' : 'Love', action: () => markSongs([row.id], { starred: !row.starred }) },
    { label: 'Get info', action: () => showInfo() },
    { label: 'Download the file', action: () => el('a', { href: `api/tracks/${row.id}/download`, download: '' }).click() },
    '-',
    row.artist && { label: `Show “${row.album_artist || row.artist}”`, action: () => showIn({ artist: row.album_artist || row.artist }) },
    row.album && { label: `Show the album “${row.album}”`, action: () => showIn({ artist: row.album_artist, album: row.album }) },
  ];
}

/// Leaves any playlist or search to show an artist or album in the library.
function showIn(where) {
  state.q = '';
  $('q').value = '';
  goTo(where);
}

// Playlist song counts follow ratings, loves and plays (smart playlists).
let countsTimer;
const recount = () => {
  clearTimeout(countsTimer);
  countsTimer = setTimeout(() => pl.load().then(() => pl.header(state.playlist)), 1500);
};
addEventListener('aoede-track', recount);

/// Loves or rates songs; every view of them follows (see marks.js).
async function markSongs(ids, change) {
  try {
    if ('starred' in change) await marks.love(ids, change.starred);
    else await marks.rate(ids, change.rating);
  } catch (e) {
    player.toast(`Could not save that: ${e.message}`);
  }
}
addEventListener('aoede-track', (e) => list.update(e.detail.ids, e.detail.patch));
player.onCounted((id) => {
  list.update([id], (r) => ({ plays: r.plays + 1, last_played: Math.floor(Date.now() / 1000) }));
  recount();
});

/// Rates or loves songs, asking first when there are many.
async function markMany(ids, change) {
  if (ids.length > 100) {
    const what = 'starred' in change ? (change.starred ? 'Love' : 'Stop loving') : change.rating ? `Rate ${change.rating} ${change.rating === 1 ? 'star' : 'stars'}:` : 'Take the rating off';
    if (!await confirmBox(`${what} ${count(ids.length, 'song')}?`, 'Yes', { danger: false })) return;
  }
  markSongs(ids, change);
}

/// P: the selected song, or album (album view), or the one playing.
async function addToPlaylist() {
  if (several()) return pl.addTo(await list.selectedIds(), count(list.chosen, 'song'));
  if (state.page === 'music' && state.view === 'albums' && albumAt >= 0) {
    const a = albumCards[albumAt].album;
    return pl.addTo(await albumIds(a), a.album || 'this album');
  }
  const t = markTarget();
  const row = state.view === 'songs' && list.selected >= 0 ? list.row(list.selected) : player.current();
  if (t) pl.addTo([t.id], row?.title ?? 'this song');
}

/// The song the keys 1–5, 0 and L act on: the selected one in the list,
/// else the one playing.
function markTarget() {
  const row = state.page === 'music' && state.view === 'songs' && list.selected >= 0 ? list.row(list.selected) : null;
  return row ?? (player.current() ? { id: player.current().id, starred: player.current().starred } : null);
}

/// Enter plays every song in the view, in its order, from the chosen one;
/// Shift+Enter and + queue just the chosen song.
async function playFromList(row, index, how) {
  if (how === 'next') return player.playNext([row.id]);
  if (how === 'add') return player.add([row.id]);
  const ids = await api(`tracks/ids?${query({ ...filter(), sort: state.sort, desc: state.desc })}`);
  const at = ids[index] === row.id ? index : ids.indexOf(row.id);
  player.start(ids, Math.max(0, at));
}

/// Every song of an album, in album order.
const albumIds = (a) => api(`tracks/ids?${query({ library: state.library, playlist: state.playlist, artist: a.artist, album: a.album, sort: 'album' })}`);
player.onChange((id) => list.showPlaying(id));
player.onPlaying((on) => list.showPaused(!on));

/// Info for the selected song, stepping through the list with Previous and
/// Next; or for the song playing, when no song is selected.
function showInfo() {
  if (several() && who.may('fix_library')) {
    if (list.chosen > 5000) return player.toast('At most 5,000 songs can be edited at once.');
    return list.selectedIds().then((ids) => multi.open(ids, () => { showSidebar(); pl.load(); showBrowser(); list.reload(); }));
  }
  const row = state.page === 'music' && state.view === 'songs' && list.selected >= 0 ? list.row(list.selected) : null;
  if (!row) return info.open(player.currentId(), null);
  info.open(row.id, async (by) => {
    list.select(list.selected + by);
    for (let i = 0; i < 20 && !list.row(list.selected); i++) await new Promise((r) => setTimeout(r, 100));
    return list.row(list.selected)?.id ?? null;
  });
}

// ---- Column browser ----------------------------------------------------

let browseGeneration = 0;

async function showBrowser() {
  if (!state.browser) return;
  const generation = ++browseGeneration;
  const cols = await api(`browse?${query(filter())}`);
  if (generation !== browseGeneration) return;
  fill('genre', cols.genres.map((g) => ({ value: g.name, label: g.name, n: g.tracks })));
  fill('artist', cols.artists.map((a) => ({ value: a.name, label: a.name, n: a.tracks, guessed: a.guessed })));
  fill('album', cols.albums.map((a) => ({
    value: a.album, artist: a.artist, n: a.tracks,
    label: state.artist == null && a.album ? `${a.album} — ${a.artist || UNKNOWN.artist}` : a.album,
  })));
}

function fill(level, entries) {
  const ul = document.querySelector(`ul[data-level="${level}"]`);
  const plural = { genre: 'genres', artist: 'artists', album: 'albums' }[level];
  const items = [{ value: null, label: `All (${count(entries.length, level, plural)})` }, ...entries];
  ul.replaceChildren(...items.map((e) => {
    const li = el('li', { tabIndex: -1 }, e.guessed ? el('span', { class: 'guessed', title: GUESSED, text: e.label }) : e.label || UNKNOWN[level]);
    if (e.n != null) li.append(el('span', { class: 'n', text: n(e.n) }));
    li.entry = e;
    if (e.value === state[level] && (level !== 'album' || e.value == null || e.artist === state.artist || state.artist == null)) li.classList.add('sel');
    return li;
  }));
  reveal(ul, ul.querySelector('.sel'));
}

function choose(level, entry) {
  state[level] = entry.value;
  // Levels below the one chosen start again from "all".
  for (const lower of LEVELS.slice(LEVELS.indexOf(level) + 1)) state[lower] = null;
  // An album is found by its name and its artist.
  if (level === 'album' && entry.value != null) state.artist = entry.artist;
  save();
  refresh();
}

let chooseTimer;
for (const ul of document.querySelectorAll('.browser ul')) {
  const level = ul.dataset.level;
  ul.addEventListener('mousedown', (e) => {
    const li = e.target.closest('li');
    if (!li) return;
    e.preventDefault();
    ul.focus();
    mark(ul, li);
    choose(level, li.entry);
  });
  ul.addEventListener('keydown', (e) => {
    const items = [...ul.children];
    const at = items.findIndex((li) => li.classList.contains('sel'));
    const step = { ArrowDown: 1, j: 1, ArrowUp: -1, k: -1, PageDown: 15, PageUp: -15, Home: -1e9, End: 1e9 }[e.key];
    if (step != null) {
      const li = items[Math.max(0, Math.min(items.length - 1, (at < 0 ? 0 : at) + step))];
      mark(ul, li);
      // Wait for the keys to settle before asking the server.
      clearTimeout(chooseTimer);
      chooseTimer = setTimeout(() => choose(level, li.entry), 150);
    } else if (e.key === 'ArrowRight' || e.key === 'Enter') {
      const next = LEVELS.indexOf(level) + 1;
      if (next < LEVELS.length && e.key === 'ArrowRight') document.querySelector(`ul[data-level="${LEVELS[next]}"]`).focus();
      else focusMain();
    } else if (e.key === 'ArrowLeft' && level !== 'genre') {
      document.querySelector(`ul[data-level="${LEVELS[LEVELS.indexOf(level) - 1]}"]`).focus();
    } else return;
    e.preventDefault();
  });
}

function mark(ul, li) {
  ul.querySelector('.sel')?.classList.remove('sel');
  li.classList.add('sel');
  reveal(ul, li);
}

// ---- Albums ------------------------------------------------------------

let albumGeneration = 0;
let albumCards = [];
let albumAt = -1;

async function showAlbums() {
  const generation = ++albumGeneration;
  const albums = await api(`albums?${query(filter())}`);
  if (generation !== albumGeneration) return;
  $('count').textContent = count(albums.length, 'album');
  albumAt = -1;
  albumCards = albums.map((a, i) => {
    const img = el('img', { class: 'art', loading: 'lazy', alt: '', src: `api/art/${a.art}?size=200` });
    img.addEventListener('error', () => img.replaceWith(el('div', { class: 'art placeholder-art', text: '♪' })), { once: true });
    const card = el('div', { class: 'album', title: `${a.album || UNKNOWN.album} — ${a.artist || UNKNOWN.artist}` },
      img,
      el('div', { class: `name${a.guessed_album ? ' guessed' : ''}`, text: a.album || UNKNOWN.album }),
      el('div', { class: 'by' },
        el('span', { class: a.guessed_artist ? 'guessed' : '', text: a.artist || UNKNOWN.artist }),
        a.year ? ` · ${a.year}` : ''));
    card.album = a;
    card.addEventListener('click', () => pickAlbum(i));
    card.addEventListener('dblclick', () => openAlbum(a));
    return card;
  });
  $('albums').replaceChildren(...albumCards);
  $('albums').scrollTop = 0;
}

function pickAlbum(i) {
  albumCards[albumAt]?.classList.remove('sel');
  albumAt = Math.max(0, Math.min(albumCards.length - 1, i));
  albumCards[albumAt]?.classList.add('sel');
  reveal($('albums'), albumCards[albumAt]);
}

function openAlbum(a) {
  Object.assign(state, { album: a.album, artist: a.artist, view: 'songs' });
  save();
  showView();
  refresh();
}

$('albums').addEventListener('keydown', (e) => {
  if (!albumCards.length) return;
  const grid = $('albums');
  const perRow = Math.max(1, Math.round(grid.clientWidth / (albumCards[0].offsetWidth + 16)));
  const step = { ArrowRight: 1, l: 1, ArrowLeft: -1, h: -1, ArrowDown: perRow, j: perRow, ArrowUp: -perRow, k: -perRow, Home: -1e9, End: 1e9 }[e.key];
  if (step != null) pickAlbum((albumAt < 0 ? 0 : albumAt) + step);
  else if (e.key === 'Enter' && e.shiftKey && albumAt >= 0) albumIds(albumCards[albumAt].album).then(player.playNext);
  else if (e.key === 'Enter' && albumAt >= 0) openAlbum(albumCards[albumAt].album);
  else if (e.key === '+' && albumAt >= 0) albumIds(albumCards[albumAt].album).then(player.add);
  else return;
  e.preventDefault();
});

// ---- Wiring ------------------------------------------------------------

function refresh() {
  pl.header(state.playlist);
  showBrowser();
  if (state.view === 'songs') list.reset();
  else showAlbums();
}

function showView() {
  for (const b of document.querySelectorAll('.views button')) b.setAttribute('aria-selected', b.dataset.view === state.view);
  $('songs').hidden = state.view !== 'songs';
  $('albums').hidden = state.view !== 'albums';
  $('browser').hidden = !state.browser;
  $('toggle-browser').classList.toggle('on', state.browser);
  $('toggle-guessed').classList.toggle('on', state.guessed);
  $('toggle-guessed').setAttribute('aria-pressed', state.guessed);
}

function focusMain() {
  if (state.view === 'songs') list.focus();
  else {
    $('albums').focus();
    if (albumAt < 0) pickAlbum(0);
  }
}

function showSidebarMarks() {
  for (const li of document.querySelectorAll('#libs li, .side li[data-page]')) {
    li.classList.toggle('sel', state.page !== 'music' ? li.dataset.page === state.page
      : state.playlist == null && li.dataset.page == null && String(li.entry ?? '') === String(state.library ?? ''));
  }
}

function showPage(page) {
  // A page this person may not use (remembered from someone else, say).
  const needs = { inbox: 'add_music', health: 'fix_library', trash: 'admin' }[page];
  if (needs && !who.may(needs)) page = 'music';
  state.page = page;
  save();
  $('page-music').hidden = page !== 'music';
  $('page-libraries').hidden = page !== 'libraries';
  $('page-inbox').hidden = page !== 'inbox';
  $('page-health').hidden = page !== 'health';
  $('page-trash').hidden = page !== 'trash';
  showSidebarMarks();
  if (page !== 'music') pl.select(null);
  if (page === 'libraries') libraries.show();
  if (page === 'inbox') inbox.show();
  if (page === 'health') health.show();
  if (page === 'trash') trash.show();
}

let knownLibs = [];

async function showSidebar() {
  const libs = await api('libraries');
  knownLibs = libs;
  const items = [{ id: null, name: 'All music' }, ...libs].map((l) => {
    const li = el('li', { tabIndex: -1, class: l.hidden ? 'lib hidden' : 'lib' }, el('span', { class: 'name', text: l.name }));
    if (l.id != null) li.append(eye(l));
    li.entry = l.id;
    li.addEventListener('click', () => goTo({ library: l.id }));
    return li;
  });
  $('libs').replaceChildren(...items);
  if (state.library != null && !libs.some((l) => l.id === state.library)) state.library = null;
}

document.querySelector('[data-page="libraries"]').addEventListener('click', () => showPage('libraries'));
document.querySelector('[data-page="inbox"]').addEventListener('click', () => showPage('inbox'));
document.querySelector('[data-page="health"]').addEventListener('click', () => showPage('health'));
document.querySelector('[data-page="trash"]').addEventListener('click', () => showPage('trash'));
health.setup({ changed: () => { showSidebar(); pl.load(); refresh(); } });
// The trash's size beside Manage › Trash (read a little after the page).
if (who.may('admin')) setTimeout(() => trash.badge(), 3000);
if (who.may('add_music')) inbox.setup({
  open: () => { if (state.page !== 'inbox') showPage('inbox'); },
  // Files were added to a library: its lists and counts change.
  changed: () => { showSidebar(); pl.load(); },
});

for (const b of document.querySelectorAll('.views button')) {
  b.addEventListener('click', () => {
    state.view = b.dataset.view;
    save();
    showView();
    refresh();
  });
}

$('toggle-browser').addEventListener('click', () => toggleBrowser());
$('toggle-guessed').addEventListener('click', () => toggleGuessed());
/// Only songs with guessed names, or all of them again.
function toggleGuessed() {
  state.guessed = !state.guessed;
  save();
  showView();
  refresh();
}

function toggleBrowser() {
  state.browser = !state.browser;
  save();
  showView();
  showBrowser();
}

let searchTimer;
$('q').value = state.q;
$('q').addEventListener('input', () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => {
    state.q = $('q').value.trim();
    save();
    // Searching shows the music; clearing the box leaves you where you are.
    if (state.page !== 'music' && !state.q) return;
    if (state.page !== 'music') showPage('music');
    refresh();
  }, 200);
});
$('q').addEventListener('keydown', (e) => {
  if (e.key === 'Escape') {
    $('q').value = '';
    $('q').dispatchEvent(new Event('input'));
    focusMain();
  } else if (e.key === 'Enter' || e.key === 'ArrowDown') {
    e.preventDefault();
    focusMain();
  }
});

$('help-button').addEventListener('click', () => $('help').showModal());

/// Where Go to (Ctrl+K) can take you, in sidebar order.
function places() {
  const out = [{ name: 'All music', where: 'Library', go: () => { goTo({ library: null }); focusMain(); } }];
  for (const l of knownLibs) out.push({ name: l.name, where: 'Library', go: () => { goTo({ library: l.id }); focusMain(); } });
  for (const p of pl.everything()) {
    if (p.kind === 'folder') continue;
    out.push({ name: p.name, where: ['Playlists', ...p.path].join(' › '), go: () => { openPlaylist(p.id); focusMain(); } });
  }
  for (const li of document.querySelectorAll('#manage li[data-page]')) {
    if (li.hidden || getComputedStyle(li).display === 'none') continue;
    out.push({ name: li.firstChild.textContent.trim(), where: 'Manage', go: () => li.click() });
  }
  return out;
}
goto.setup(places);
// A library hidden or shown again: the sidebar, and All music, change.
document.addEventListener('aoede:libraries', (e) => {
  // Hiding the library being looked at: on to All music, without it.
  if (e.detail?.hidden && state.page === 'music' && state.library === e.detail.id) {
    showSidebar().then(() => goTo({ library: null }));
    return;
  }
  showSidebar();
  if (state.page === 'health') health.show();
  else if (state.page === 'inbox') inbox.show();
  else if (state.page === 'music' && state.library == null && state.playlist == null) refresh();
});
movable.all();

document.addEventListener('keydown', (e) => {
  // Go to, from anywhere but another window.
  if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && (e.key === 'k' || e.key === 'K')) {
    if (document.querySelector('dialog[open]:not(#goto)')) return;
    e.preventDefault();
    if ($('goto').open) $('goto').close();
    else goto.open();
    return;
  }
  const typing = e.target.matches('input, textarea, select');
  // An open window (settings, info, help) keeps its keys to itself.
  if (typing || e.ctrlKey || e.metaKey || e.altKey || document.querySelector('dialog[open], .menu')) return;
  if (e.key === '/') {
    e.preventDefault();
    $('q').focus();
    $('q').select();
  } else if (e.key === '?') {
    $('help').showModal();
  } else if (e.key === 'b' || e.key === 'B') {
    toggleBrowser();
  } else if (e.key === 'g' || e.key === 'G') {
    toggleGuessed();
  } else if (e.key === '\\') {
    toggleSide();
  } else if (e.key === 'v' || e.key === 'V') {
    state.view = state.view === 'songs' ? 'albums' : 'songs';
    save();
    showView();
    refresh();
  } else if (e.key === ' ') {
    // Always play or pause, even when a button has focus after a click
    // (Enter still presses a focused button).
    e.preventDefault();
    player.toggle();
  } else if (e.key === ']') {
    player.next();
  } else if (e.key === '[') {
    player.previous();
  } else if (e.shiftKey && (e.key === 'ArrowRight' || e.key === 'ArrowLeft')) {
    e.preventDefault();
    player.skip(e.key === 'ArrowRight' ? 10 : -10);
  } else if (e.key === 's' || e.key === 'S') {
    $('np-shuffle').click();
  } else if (e.key === 'r' || e.key === 'R') {
    $('np-repeat').click();
  } else if (e.key === 'm' || e.key === 'M') {
    player.toggleMute();
  } else if (e.key === 'i' || e.key === 'I') {
    showInfo();
  } else if (e.key === ',') {
    settings.open();
  } else if (/^[0-5]$/.test(e.key) && several()) {
    list.selectedIds().then((ids) => markMany(ids, { rating: Number(e.key) }));
  } else if ((e.key === 'l' || e.key === 'L') && several()) {
    const on = !list.row(list.selected)?.starred;
    list.selectedIds().then((ids) => markMany(ids, { starred: on }));
  } else if (/^[0-5]$/.test(e.key) && markTarget()) {
    markSongs([markTarget().id], { rating: Number(e.key) });
  } else if ((e.key === 'l' || e.key === 'L') && markTarget()) {
    markSongs([markTarget().id], { starred: !markTarget().starred });
  } else if (e.key === 'p' || e.key === 'P') {
    // Not typed into the picker's search box, which it opens.
    e.preventDefault();
    addToPlaylist();
  } else if (e.key === 'q' || e.key === 'Q') {
    player.toggleQueue();
  } else if (e.key === 'ArrowLeft' && state.browser && (e.target === list.body || e.target === $('albums'))) {
    document.querySelector('ul[data-level="album"]').focus();
    e.preventDefault();
  }
});

libraries.setup(() => { showSidebar(); refresh(); pl.load(); });
player.setup();
player.setInfo((id) => info.open(id, null));
multi.setup();
/// Shows a song chosen in the song list, in the middle: in the list as it
/// is, if it is there; else in All music (or its own library, if that is
/// hidden), without search or filters.
async function revealSong(t) {
  const listed = () => list.fetchIds().catch(() => []);
  const settled = async () => {
    for (let n = 0; n < 50 && list.total == null; n++) await new Promise((r) => setTimeout(r, 100));
  };
  if (state.page !== 'music') showPage('music');
  if (state.view !== 'songs') {
    state.view = 'songs';
    save();
    showView();
    refresh();
  }
  let i = (await listed()).indexOf(t.id);
  if (i < 0) {
    state.q = '';
    $('q').value = '';
    state.guessed = false;
    showView();
    const hidden = knownLibs.find((l) => l.id === t.library_id)?.hidden;
    goTo({ library: hidden ? t.library_id : null });
    i = (await listed()).indexOf(t.id);
  }
  if (i < 0) return;
  await settled();
  list.body.scrollTop = Math.max(0, i * list.rowHeight - list.body.clientHeight / 2);
  list.select(i, true);
  // The plan's window, closing, would give the keys back to what had them
  // before it opened (in the info window, gone): the list keeps them.
  if ($('plan').open) $('plan').addEventListener('close', () => setTimeout(() => list.focus()), { once: true });
  list.focus();
}

info.setup({ saved: (t) => revealSong(t), changed: () => { showSidebar(); pl.load(); if (state.view === 'songs') { showBrowser(); list.reload(); } else refresh(); } });
settings.setup({ changed: () => { pl.load(); refresh(); } });
showView();
await Promise.all([showSidebar(), pl.load()]);
// A playlist deleted elsewhere: back to all music.
if (state.playlist != null && !pl.byId(state.playlist)) state.playlist = null;
Object.assign(list, { columns: viewColumns() });
list.drawHead();
pl.select(state.playlist);
showPage(state.page);
refresh();
