// Looking an album up on MusicBrainz, like a media server's "Identify":
// the releases that could be it, then one release's details beside the
// songs' own, field by field. Writing them is a tag edit plan, shown and
// approved like any other; nothing is written here.

import { api, count, el, query } from './api.js';
import { describeEdit, runPlan } from './inbox.js';

const $ = (id) => document.getElementById(id);

// What a release can give, in groups that are switched on or off together.
const GROUPS = [
  { key: 'title', label: 'Titles', fields: ['title'] },
  { key: 'artist', label: 'Artists', fields: ['artist'] },
  { key: 'album', label: 'Album', fields: ['album'] },
  { key: 'album_artist', label: 'Album artist', fields: ['album_artist'] },
  { key: 'year', label: 'Year', fields: ['year'] },
  { key: 'genre', label: 'Genre', fields: ['genre'] },
  { key: 'numbers', label: 'Track and disc numbers', fields: ['track_no', 'track_total', 'disc_no', 'disc_total'] },
  { key: 'compilation', label: 'Compilation', fields: ['compilation'] },
  { key: 'ids', label: 'MusicBrainz IDs', fields: ['mb_recording_id', 'mb_track_id', 'mb_album_id', 'mb_artist_id', 'mb_album_artist_id'] },
];

let ids = [];          // the album's songs
let titles = new Map(); // song id → title shown
let candidates = [];
let chosen = null;
let after = () => {};
// Per group: 'empty' (only where the song has none), 'replace' or 'off'.
const modes = {};
let yearKind = 'original';
let genre = null;    // the genre chosen among the release's, if not its first

const blank = (v) => v == null || v === '' || v === false;

function reset() {
  for (const g of GROUPS) modes[g.key] = 'empty';
  yearKind = 'original';
  genre = null;
}

/// Opens the window for the album of a song (`t`: its stored details): the
/// songs of its album, or of its folder when it has no album name.
export async function open(t, done = () => {}) {
  after = done;
  reset();
  candidates = [];
  chosen = null;
  ids = [t.id];
  titles = new Map([[t.id, t.title ?? t.guess_title ?? '']]);
  $('lookup-title').textContent = 'Look up';
  $('lookup-sub').textContent = 'on MusicBrainz';
  $('lookup-album').value = '';
  $('lookup-artist').value = '';
  $('lookup-song').value = '';
  $('lookup-results').replaceChildren();
  $('lookup-msg').textContent = '';
  showList();
  // Not modal: the info window under it can still be used (moved, read,
  // edited). It lives inside that window, which as a modal window would
  // otherwise shut out everything else.
  const host = $('info').open ? $('info') : document.body;
  if ($('lookup').parentElement !== host) host.append($('lookup'));
  $('lookup').classList.toggle('floating', host !== document.body);
  if (host === document.body) $('lookup').showModal();
  else $('lookup').show();
  $('lookup-album').focus();
  try {
    const start = await api(`lookup/start?${query({ track: t.id })}`);
    ids = start.tracks.length ? start.tracks : [t.id];
    $('lookup-album').value = start.album;
    $('lookup-artist').value = start.artist;
    $('lookup-title').textContent = start.album ? `Look up “${start.album}”` : 'Look up';
    $('lookup-sub').textContent = `${count(ids.length, 'song')}${start.by === 'folder' ? ' in its folder' : ''}, on MusicBrainz`;
  } catch (e) {
    $('lookup-msg').textContent = e.message;
    return;
  }
  if ($('lookup-album').value.trim() || $('lookup-artist').value.trim()) search();
  else $('lookup-msg').textContent = 'Type the album’s name, or only its artist, then Search.';
}

function showList() {
  $('lookup-form').hidden = false;
  $('lookup-results').hidden = false;
  $('lookup-compare').hidden = true;
  $('lookup-back').hidden = true;
  $('lookup-write').hidden = true;
  $('lookup-summary').textContent = '';
}

let searches = 0; // the newest search; an older one's answer is dropped

/// "Searching…" with a spinner and the seconds so far, until `stop()`.
function busy(text) {
  const started = Date.now();
  const secs = el('span', { class: 'muted' });
  const words = el('span', { text });
  $('lookup-msg').replaceChildren(el('span', { class: 'spinner', 'aria-hidden': 'true' }), words, ' ', secs);
  $('lookup-msg').classList.add('busy');
  $('lookup-go').textContent = 'Searching…';
  const tick = setInterval(() => {
    const s = Math.round((Date.now() - started) / 1000);
    secs.textContent = `${s} s`;
    if (s >= 12) words.textContent = 'MusicBrainz is busy; still trying…';
  }, 1000);
  return () => {
    clearInterval(tick);
    $('lookup-msg').classList.remove('busy');
    $('lookup-go').textContent = 'Search';
  };
}

async function search() {
  const album = $('lookup-album').value.trim();
  const artist = $('lookup-artist').value.trim();
  const song = $('lookup-song').value.trim();
  if (!album && !artist && !song) {
    $('lookup-msg').textContent = 'Type the album’s name, its artist, or a song’s title, then Search.';
    return;
  }
  const mine = ++searches;
  $('lookup-go').disabled = true;
  $('lookup-results').replaceChildren();
  const stop = busy(song ? `Searching MusicBrainz for “${song}”…` : album ? 'Searching MusicBrainz…' : `Searching MusicBrainz for these songs by ${artist}…`);
  try {
    const r = await api('lookup/album', { method: 'POST', body: JSON.stringify({ tracks: ids, album, artist, title: song }) });
    if (mine !== searches) return;
    stop();
    candidates = r.candidates;
    for (const c of candidates) for (const s of c.songs) titles.set(s.track, s.current.title || s.title);
    $('lookup-msg').textContent = candidates.length
      ? 'Choose the release you have. Those whose tracks all match your songs come first.'
      : song
        ? `MusicBrainz has no song called “${song}”${artist ? ` by ${artist}` : ''}${album ? ` on “${album}”` : ''}. Try another spelling, or leave the artist or album empty.`
        : album
        ? 'MusicBrainz knows no release by that name. Try the name without extras like "(Deluxe)", another spelling, or leave the album empty to find it by its songs.'
        : `MusicBrainz has none of these songs' titles by ${artist}. Try another spelling of the artist, or the album's name.`;
    $('lookup-results').replaceChildren(...candidates.map(row));
  } catch (e) {
    if (mine !== searches) return;
    stop();
    $('lookup-msg').textContent = `Could not look it up: ${e.message}`;
  } finally {
    if (mine === searches) {
      stop();
      $('lookup-go').disabled = false;
    }
  }
}

function fit(c) {
  if (c.exact) return el('span', { class: 'fit exact', text: `✓ All ${c.track_count} tracks match` });
  return el('span', { class: 'fit', text: `${c.matched} of your ${count(ids.length, 'song')} match` });
}

function row(c, i) {
  const year = c.original_year && c.year && c.original_year !== c.year ? `${c.year} (first out ${c.original_year})` : (c.year ?? c.original_year ?? 'no date');
  const b = el('button', { type: 'button', class: 'quiet' },
    el('span', { class: 'what', text: `${c.title} — ${c.artist}` }),
    fit(c),
    el('span', { class: 'facts', text: [year, c.country, c.label, c.format, count(c.track_count, 'track'), c.genres.slice(0, 3).join(', ')].filter(Boolean).join(' · ') }));
  b.dataset.index = i;
  b.addEventListener('click', () => choose(c));
  return el('li', {}, b);
}

// ---- One release, field by field ---------------------------------------

function choose(c) {
  chosen = c;
  genre = null;
  $('lookup-form').hidden = true;
  $('lookup-results').hidden = true;
  $('lookup-compare').hidden = false;
  $('lookup-back').hidden = false;
  $('lookup-write').hidden = false;
  $('lookup-msg').textContent = `${c.title} — ${c.artist}: ${[c.year, c.country, c.label, c.format].filter(Boolean).join(' · ')}. `
    + 'By default only details your songs lack are filled in; choose Replace to use MusicBrainz’s for a field.';
  drawFields();
  drawRows();
}

function drawFields() {
  const c = chosen;
  const controls = GROUPS.filter((g) => c.songs.some((s) => g.fields.some((f) => f in s.set))).map((g) => {
    const sel = el('select', { 'aria-label': g.label },
      el('option', { value: 'empty', text: 'Fill in where empty' }),
      el('option', { value: 'replace', text: 'Replace' }),
      el('option', { value: 'off', text: 'Leave alone' }));
    sel.value = modes[g.key];
    sel.dataset.group = g.key;
    sel.addEventListener('change', () => { modes[g.key] = sel.value; drawRows(); });
    const parts = [el('span', { text: g.label }), sel];
    if (g.key === 'genre' && c.genres.length > 1) {
      const which = el('select', { 'aria-label': 'Which genre' }, ...c.genres.map((name) => el('option', { value: name, text: name })));
      which.value = genre ?? c.genres[0];
      which.addEventListener('change', () => { genre = which.value; drawRows(); });
      parts.push(which);
    }
    if (g.key === 'year' && c.original_year && c.year && c.original_year !== c.year) {
      const which = el('select', { 'aria-label': 'Which year' },
        el('option', { value: 'original', text: `first out (${c.original_year})` }),
        el('option', { value: 'release', text: `this release (${c.year})` }));
      which.value = yearKind;
      which.addEventListener('change', () => { yearKind = which.value; drawRows(); });
      parts.push(which);
    }
    return el('label', {}, ...parts);
  });
  $('lookup-fields').replaceChildren(...controls);
}

/// What the chosen release would change in one song, as an edit's `set`.
function changes(s) {
  const out = {};
  const before = {};
  for (const g of GROUPS) {
    if (modes[g.key] === 'off') continue;
    for (const f of g.fields) {
      if (!(f in s.set)) continue;
      let v = s.set[f];
      if (f === 'year' && yearKind === 'original' && chosen.original_year) v = chosen.original_year;
      if (f === 'genre' && genre && chosen.genres.includes(genre)) v = genre;
      const now = s.current[f];
      if (v === now || (blank(v) && blank(now))) continue;
      if (modes[g.key] === 'empty' && !blank(now)) continue;
      out[f] = v;
      before[f] = now;
    }
  }
  return { set: out, before };
}

const length = (ms) => `${ms < 0 ? '−' : '+'}${Math.round(Math.abs(ms) / 1000)} s`;

function drawRows() {
  let files = 0;
  const rows = chosen.songs.map((s) => {
    const title = titles.get(s.track) || s.current.title || '';
    if (!Object.keys(s.set).length) {
      return el('tr', { class: 'off' }, el('td', { class: 'n', text: '' }), el('td', { text: title }),
        el('td', { class: 'none', text: 'Not on this release: left as it is' }));
    }
    const { set, before } = changes(s);
    const n = Object.keys(set).length;
    if (n) files += 1;
    const notes = [];
    if (!s.title_ok) notes.push(el('div', { class: 'warn small', text: `⚠ Its title differs from the release’s “${s.set.title}”: check it is the same song.` }));
    if (s.length_diff_ms != null && Math.abs(s.length_diff_ms) > 3000) notes.push(el('div', { class: 'warn small', text: `⚠ ${length(s.length_diff_ms)} longer than the release’s track` }));
    // MusicBrainz IDs in short: their values mean nothing to read.
    const ids = Object.keys(set).filter((k) => k.startsWith('mb_'));
    const shown = Object.fromEntries(Object.entries(set).filter(([k]) => !k.startsWith('mb_')));
    const text = [describeEdit({ set: shown, before }), ids.length ? `${count(ids.length, 'MusicBrainz ID')} added` : ''].filter(Boolean).join('; ');
    return el('tr', { class: n ? '' : 'off' },
      el('td', { class: 'n', text: String(s.set.track_no ?? '') }),
      el('td', { text: title }),
      el('td', {}, el('span', { text: text || 'Nothing to change' }), ...notes));
  });
  $('lookup-rows').replaceChildren(...rows);
  $('lookup-summary').textContent = files ? `Would write to ${count(files, 'file')}.` : 'Nothing to change with these choices.';
  $('lookup-write').disabled = !files;
}

function write() {
  const edits = chosen.songs.map((s) => ({ tracks: [s.track], set: changes(s).set })).filter((e) => Object.keys(e.set).length);
  if (!edits.length) return;
  runPlan(() => api('tags', { method: 'POST', body: JSON.stringify({ edits }) }), {
    refused: 'These details cannot be written',
    title: (k) => `Write MusicBrainz’s details into ${count(k, 'file')}?`,
    text: 'Each file is copied and the copy gets the new details; it takes the original’s place only if its audio is exactly the same and the details read back right. Undo is on each edit in “Changes made to files” and in the info window.',
    ok: 'Write them',
    doing: 'Writing…',
    done: (k) => `Wrote the details into ${count(k, 'file')}.`,
    after: (plan, last) => {
      if (last?.steps.some((st) => st.status === 'done')) {
        $('lookup').close();
        after(plan, last);
      }
    },
  });
}

export function setup() {
  reset();
  // Its keys are its own: Esc closes it, not the info window around it;
  // the info window's keys (ratings, Page Down) are not pressed through it.
  $('lookup').addEventListener('keydown', (e) => {
    e.stopPropagation();
    if (e.key === 'Escape' && !$('lookup').matches(':modal')) {
      e.preventDefault();
      $('lookup').close();
    }
  });
  // The info window closing takes it along.
  $('info').addEventListener('close', () => { if ($('lookup').open) $('lookup').close(); });
  $('lookup-form').addEventListener('submit', (e) => { e.preventDefault(); showList(); search(); });
  $('lookup-back').addEventListener('click', () => { showList(); $('lookup-msg').textContent = ''; });
  $('lookup-write').addEventListener('click', write);
}
