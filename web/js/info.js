// The info window (I): a song's tags, picture, sort names and file, laid
// out like iTunes' "Get Info". Someone who may fix the library can edit
// the details: the change is shown as a plan and written into the file
// (and, if asked, every song of its album) only when approved.

import { api, count, duration, el, query } from './api.js';
import * as who from './me.js';
import { runPlan, undoEdit } from './inbox.js';
import * as lookup from './lookup.js';
import * as genre from './genre.js';
import { tabs } from './tabs.js';
import * as marks from './marks.js';
import * as player from './player.js';

const $ = (id) => document.getElementById(id);
let nav = null;  // { step(+1|-1) → id or null }
let showing = null;
let generation = 0;
let track = null; // the stored details of the song shown
let hooks = { changed: () => {} };

const date = (secs) => (secs ? new Date(secs * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }) : '');
const kb = (bytes) => {
  if (bytes == null) return '';
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(2)} GB`;
  if (bytes >= 1e6) return `${(bytes / 1e6).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(bytes / 1e3))} KB`;
};
const of = (n, total) => (n == null ? '' : total ? `${n} of ${total}` : String(n));

function field(label, value, { wide = false, copy = false, guess = null } = {}) {
  // No tag, but a name from the file name: shown, marked as a guess.
  const guessed = (value == null || value === '') && guess;
  if (guessed) value = guess;
  // Long values (paths) wrap onto more lines, so all of them can be read.
  const long = wide && String(value ?? '').length > 60;
  const input = long
    ? el('textarea', { readOnly: true, value: value ?? '', spellcheck: false, rows: Math.min(4, Math.ceil(String(value).length / 64)) })
    : el('input', { type: 'text', readOnly: true, value: value ?? '', spellcheck: false });
  if (guessed) {
    input.classList.add('guessed');
    input.title = "From the file name: the file's tags have none";
  }
  const wrap = el('label', { class: `field${wide ? ' wide' : ''}` }, el('span', { text: label }), input);
  if (copy && value) {
    const b = el('button', { type: 'button', class: 'quiet copy', text: 'Copy', title: `Copy the ${label.toLowerCase()}` });
    b.addEventListener('click', async (e) => {
      e.preventDefault();
      await navigator.clipboard?.writeText(value).catch(() => { input.select(); document.execCommand('copy'); });
      b.textContent = 'Copied';
      setTimeout(() => { b.textContent = 'Copy'; }, 1500);
    });
    wrap.append(b);
  }
  return wrap;
}

function details(t) {
  return [
    field('Title', t.title, { wide: true, guess: t.guess_title }),
    field('Artist', t.artist, { wide: true, guess: t.guess_artist }),
    field('Album artist', t.album_artist, { wide: true }),
    field('Album', t.album, { wide: true, guess: t.guess_album }),
    field('Composer', t.composer, { wide: true }),
    field('Genre', t.genre),
    field('Year', t.date ?? t.year ?? ''),
    field('Track', of(t.track_no, t.track_total)),
    field('Disc', of(t.disc_no, t.disc_total)),
    field('Compilation', t.compilation ? 'Yes' : 'No'),
    field('Comment', t.comment, { wide: true }),
  ];
}

/// Rating and loved, which can be changed here, and what has been played.
function yours(id, st) {
  const stars = el('span', { class: 'info-rating', role: 'group', 'aria-label': 'Rating' });
  for (let n = 1; n <= 5; n++) {
    const b = el('button', { type: 'button', text: '★', class: n <= (st.rating ?? 0) ? '' : 'off', title: `${n} star${n > 1 ? 's' : ''} (${n})` });
    b.addEventListener('click', () => marks.rate([id], st.rating === n ? 0 : n));
    stars.append(b);
  }
  const love = el('button', { type: 'button', class: `quiet${st.starred ? ' on' : ''}`, text: st.starred ? '♥ Loved' : '♡ Love', title: 'L' });
  love.addEventListener('click', () => marks.love([id], !st.starred));
  const heard = st.recent.map(([at, secs, counted]) => `${date(at)}: ${duration(secs * 1000)}${counted ? '' : ' (not counted)'}`);
  return [
    el('label', { class: 'field' }, el('span', { text: 'Rating' }), stars),
    el('label', { class: 'field' }, el('span', { text: 'Loved' }), el('span', { class: 'loved' }, love, st.starred ? el('span', { class: 'muted small', text: ` since ${new Date(st.starred * 1000).toLocaleDateString()}` }) : '')),
    field('Plays', String(st.plays)),
    field('Skips', String(st.skips)),
    field('Last played', date(st.last_played)),
    field('Recent listens', heard.join('\n'), { wide: true }),
  ];
}

function sorting(t) {
  return [
    field('Sort title', t.sort_title, { wide: true }),
    field('Sort artist', t.sort_artist, { wide: true }),
    field('Sort album artist', t.sort_album_artist, { wide: true }),
    field('Sort album', t.sort_album, { wide: true }),
    el('p', { class: 'muted wide', text: 'How Aoede files this song:' }),
    field('Listed under', t.group_artist, { wide: true }),
    field('As the album', t.group_album, { wide: true }),
  ];
}

function file(t, f) {
  const p = f.probe ?? {};
  const audio = (p.streams ?? []).find((s) => s.codec_type === 'audio') ?? {};
  const picture = (p.streams ?? []).find((s) => s.attached_picture);
  const rate = audio.sample_rate ? `${(Number(audio.sample_rate) / 1000).toFixed(1)} kHz` : '';
  const bits = audio.bits_per_raw_sample || t.bit_depth;
  const gain = (g, peak) => (g == null ? '' : `${g.toFixed(2)} dB${peak != null ? `, peak ${peak.toFixed(3)}` : ''}`);
  return [
    field('Location', f.full_path, { wide: true, copy: true }),
    field('File name', f.file_name, { wide: true, copy: true }),
    field('Library', `${t.library_name} (${t.library_path})`, { wide: true }),
    field('Kind', [p.format_long_name, audio.codec_long_name].filter(Boolean).join(' — '), { wide: true }),
    field('Codec', [audio.codec_name, audio.profile].filter(Boolean).join(', ')),
    field('Container', p.format_name),
    field('Duration', duration(t.duration_ms)),
    field('Bit rate', t.bitrate ? `${t.bitrate} kbit/s` : ''),
    field('Sample rate', rate),
    field('Channels', audio.channel_layout || (t.channels ?? '')),
    field('Bit depth', bits ? `${bits}-bit` : ''),
    field('Sample format', audio.sample_fmt),
    field('Size', `${kb(t.size)}${f.exists ? '' : ' (file not found now)'}`),
    field('Encoder', p.encoder, { wide: true }),
    field('Modified', date(f.modified_now ?? Math.floor(t.mtime / 1e9))),
    field('Added', date(t.added)),
    field('Embedded picture', picture ? `${picture.width}×${picture.height} ${picture.codec_name}` : 'None'),
    field('Tags in file', String(p.tag_count ?? '')),
    field('Track gain', gain(t.rg_track_gain, t.rg_track_peak)),
    field('Album gain', gain(t.rg_album_gain, t.rg_album_peak)),
    field('Measured', t.level?.source === 'measured'
      ? `track ${gain(t.level.track, t.level.track_peak)}${t.level.album != null ? `; album ${gain(t.level.album, t.level.album_peak)}` : ''}`
      : '', { wide: true }),
    field('Levelling now', player.currentId() === t.id ? player.levelNote() : ''),
    field('Damage check', t.check ? (t.check.ok ? 'Plays through cleanly' : `⚠ ${t.check.problem}`) : 'Not checked yet', { wide: true }),
    field('MusicBrainz recording', t.mb_recording_id, { wide: true }),
    field('Status', t.status === 'ok' ? 'OK' : `${t.status}${t.problem ? `: ${t.problem}` : ''}`, { wide: true }),
  ];
}

// ---- Editing the details ----------------------------------------------------

// The fields, in the form's order; `own`: each song's own, never set on
// the whole album (with the album box ticked, every other changed field is).
const EDITABLE = [
  { key: 'title', label: 'Title', wide: true, own: true },
  { key: 'artist', label: 'Artist', wide: true },
  { key: 'album_artist', label: 'Album artist', wide: true },
  { key: 'album', label: 'Album', wide: true },
  { key: 'composer', label: 'Composer', wide: true },
  { key: 'genre', label: 'Genre' },
  { key: 'year', label: 'Year', number: true },
  { key: 'track_no', label: 'Track', number: true, own: true },
  { key: 'track_total', label: 'of', number: true },
  { key: 'disc_no', label: 'Disc', number: true, own: true },
  { key: 'disc_total', label: 'of', number: true },
  { key: 'compilation', label: 'Compilation', check: true },
  { key: 'comment', label: 'Comment', wide: true },
];

const asText = (v) => (v == null ? '' : String(v));

function editForm(t) {
  const inputs = {};
  // Fields typed in (a value guessed from this file's name is not set on
  // the album's other songs unless it was).
  const touched = new Set();
  const input = (f) => {
    // An empty tag shows the name guessed from the file name, marked as a
    // guess: saved, it is written into the file like a typed value.
    const guess = t[f.key] == null ? t[`guess_${f.key}`] : null;
    const i = f.check
      ? el('input', { type: 'checkbox', checked: !!t.compilation })
      : el('input', { type: f.number ? 'number' : 'text', value: asText(t[f.key] ?? guess), spellcheck: false, min: 1, ...(f.number ? { inputMode: 'numeric' } : {}) });
    i.dataset.field = f.key;
    i.addEventListener(f.check ? 'change' : 'input', () => touched.add(f.key));
    if (guess) {
      i.classList.add('guessed');
      i.title = 'Guessed from the file name; saving writes it into the file';
      i.addEventListener('input', () => { i.classList.remove('guessed'); i.removeAttribute('title'); }, { once: true });
    }
    inputs[f.key] = i;
    // The genre: a box of the library's genres, once they are known (the
    // text box stands in until then).
    if (f.key === 'genre') {
      genre.picker(t.genre).then((box) => {
        if (!i.isConnected || touched.has('genre')) return;
        box.dataset.field = f.key;
        box.addEventListener('input', () => touched.add(f.key));
        i.replaceWith(box);
        inputs[f.key] = box;
      });
    }
    return i;
  };
  const row = (f) => el('label', { class: `field${f.wide ? ' wide' : ''}` }, el('span', { text: f.label }), input(f));
  const pair = (a, b, label) => el('label', { class: 'field' }, el('span', { text: label }),
    el('span', { class: 'row pair' }, input(a), el('span', { class: 'muted', text: 'of' }), input(b)));
  const by = Object.fromEntries(EDITABLE.map((f) => [f.key, f]));
  const whole = el('input', { type: 'checkbox', id: 'info-whole' });
  const wholeLabel = el('label', { class: 'check wide' }, whole, el('span', { id: 'info-whole-text', text: ' Apply my changes to every song of this album' }));
  const note = el('p', { class: 'muted small wide', text: `With the box above ticked, every field you change is set on all the album’s songs, except Title, Track and Disc, which stay this song’s. An empty field is taken out of the file.${t.guess_title || t.guess_artist || t.guess_album ? ' Slanted, colored values are guessed from the file name, for fields the file has no tag for; they are written in when you save, unless you clear them.' : ''}` });
  // Save and Cancel sit in the window's foot, beside Close (Save still
  // belongs to the form, so Enter in a box saves).
  const save = el('button', { type: 'submit', text: 'Save…' });
  save.setAttribute('form', 'info-edit-form');
  const cancel = el('button', { type: 'button', class: 'quiet', text: 'Cancel' });
  const msg = el('span', { class: 'small', 'aria-live': 'polite' });
  const form = el('form', { id: 'info-edit-form', class: 'fields info-edit', autocomplete: 'off' },
    row(by.title), row(by.artist), row(by.album_artist), row(by.album), row(by.composer),
    row(by.genre), row(by.year), pair(by.track_no, by.track_total, 'Track'), pair(by.disc_no, by.disc_total, 'Disc'),
    row(by.compilation), row(by.comment), wholeLabel, note);
  $('info-actions').replaceChildren(msg, save, cancel);
  // The totals are marked beside their box (the row's label is the song's number).
  // How many songs the album has (as Aoede groups it).
  let albumIds = [t.id];
  if (t.group_album) {
    api(`tracks/ids?${query({ artist: t.group_artist ?? '', album: t.group_album })}`).then((ids) => {
      albumIds = ids.includes(t.id) ? ids : [t.id, ...ids];
      $('info-whole-text').textContent = ` Apply my changes to all ${count(albumIds.length, 'song')} of “${t.group_album}”`;
      if (albumIds.length < 2) wholeLabel.hidden = true;
    }).catch(() => { wholeLabel.hidden = true; });
  } else {
    wholeLabel.hidden = true;
  }
  // Back to the details as they are, without editing (until the next song).
  cancel.addEventListener('click', () => show(t.id, { view: true }).then(refocus));
  form.addEventListener('submit', async (e) => {
    e.preventDefault();
    const mine = {};
    const album = {};
    for (const f of EDITABLE) {
      const i = inputs[f.key];
      const now = f.check ? i.checked : i.value.trim();
      const was = f.check ? !!t.compilation : asText(t[f.key]);
      if (now === was) continue;
      const v = f.check ? now : now === '' ? null : f.number ? Number(now) : now;
      (whole.checked && !f.own && touched.has(f.key) ? album : mine)[f.key] = v;
    }
    if (!Object.keys(mine).length && !Object.keys(album).length) {
      msg.textContent = 'Nothing changed.';
      return;
    }
    const edits = [];
    if (Object.keys(mine).length) edits.push({ tracks: [t.id], set: mine });
    if (Object.keys(album).length) edits.push({ tracks: albumIds, set: album });
    const keep = await api('settings/tags').then((s) => s.keep_originals).catch(() => true);
    runPlan(() => api('tags', { method: 'POST', body: JSON.stringify({ edits }) }), {
      refused: 'These details cannot be written',
      title: (k) => `Write the new details into ${count(k, 'file')}?`,
      text: `Each file is copied and the copy gets the new details; only if its audio is exactly the same as the original’s and the details read back right does it take the original’s place. ${keep
        ? 'The originals are kept in the library’s .aoede-trash folder until you empty it.'
        : 'No copy of the originals is kept (Settings → Editing); Undo can still write the old details back.'}`,
      ok: 'Write them',
      doing: 'Writing…',
      done: (k) => `Wrote the new details into ${count(k, 'file')}.`,
      after: (plan, last) => {
        hooks.changed();
        const written = last?.steps.filter((s) => s.status === 'done').length ?? 0;
        // Written: the window closes and the song is shown chosen in the
        // list, to check it there; Undo is on the note in the play bar.
        if (written && hooks.saved && revealAfterSave()) {
          genre.forget();
          $('info').close();
          hooks.saved(t);
          player.toast(`✓ Saved to ${count(written, 'file')}.`, 'Undo…', () => undoEdit(plan.id, () => hooks.changed()));
          return;
        }
        show(t.id).then(() => { if (written) saved(plan, written); refocus(); });
      },
    });
  });
  return form;
}

/// Back into the window after the plan's own window closed (what had the
/// focus was drawn again, so keys would go nowhere).
function refocus() {
  $('info').querySelector('[role="tab"][aria-selected="true"]')?.focus();
}

/// After an edit: a note in the window's foot, with Undo.
function saved(plan, written) {
  genre.forget();
  const undo = el('button', { type: 'button', class: 'quiet', text: 'Undo…' });
  undo.addEventListener('click', () => undoEdit(plan.id, () => { hooks.changed(); if (showing != null) show(showing).then(refocus); }));
  $('info-note').replaceChildren(`✓ Saved to ${count(written, 'file')}${written < plan.steps.length ? ` of ${plan.steps.length}` : ''}. `, undo);
}

/// Whether the info window opens in the editor (for whoever may edit);
/// this browser's choice, on by default.
/// Copies text: the clipboard where the browser allows it, else by
/// selecting it in a hidden box.
async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const box = el('textarea', { value: text });
    box.style.position = 'fixed';
    box.style.opacity = '0';
    document.body.append(box);
    box.select();
    document.execCommand('copy');
    box.remove();
  }
}

/// The Copy button beside the file's path: copies the file's name alone.
function setupPathCopy() {
  const b = $('info-path-copy');
  b.addEventListener('click', async () => {
    await copyText($('info-path').textContent.split('/').pop());
    b.textContent = 'Copied';
    setTimeout(() => { b.textContent = 'Copy name'; }, 1500);
  });
}

export const editFirst = () => localStorage.getItem('aoede.infoEdits') !== 'off';
export const setEditFirst = (on) => localStorage.setItem('aoede.infoEdits', on ? 'on' : 'off');
/// After saving, the window closes and the song is chosen in its list
/// (on unless turned off); off, the window stays on the song.
export const revealAfterSave = () => localStorage.getItem('aoede.revealSaved') !== 'off';
export const setRevealAfterSave = (on) => localStorage.setItem('aoede.revealSaved', on ? 'on' : 'off');

/// The details as a form. `own`: asked for (Edit details…), so the Details
/// tab comes forward and the first box has the keys; drawn on opening, the
/// tab shown stays and so does the focus.
function startEditing(own = true) {
  if (!track) return;
  if (own) $('info').querySelector('[role="tab"][data-tab="details"]')?.click();
  $('info-guessed').hidden = true;
  $('info-details').replaceChildren(editForm(track));
  if (own || !$('info-details').closest('[hidden]')) $('info-details').querySelector('input')?.focus();
  $('info-edit').hidden = true;
}

/// `view`: the details as they are, even when the window opens in the
/// editor (after Cancel).
export async function show(id, { view = false } = {}) {
  if (id == null) return;
  showing = id;
  const mine = ++generation;
  const d = $('info');
  if (!d.open) {
    d.showModal();
    // The open tab, not whichever tab comes first.
    d.querySelector('[role="tab"][aria-selected="true"]')?.focus();
  }
  d.classList.add('loading');
  let info;
  let stats;
  try {
    [info, stats] = await Promise.all([api(`tracks/${id}/info`), api(`tracks/${id}/stats`)]);
  } catch (e) {
    if (mine === generation) $('info-title').textContent = `Could not load this song: ${e.message}`;
    return;
  }
  if (mine !== generation) return;
  d.classList.remove('loading');
  const t = info.track;
  track = t;
  $('info-note').replaceChildren();
  $('info-actions').replaceChildren();
  // Editing: whoever may fix the library, a song whose file is there.
  $('info-edit').hidden = !who.may('fix_library') || t.status !== 'ok';
  $('info-lookup').hidden = $('info-edit').hidden;
  const title = t.title ?? t.guess_title ?? info.file.file_name;
  $('info-title').textContent = title;
  $('info-sub').textContent = [t.artist ?? t.guess_artist, t.album ?? t.guess_album].filter(Boolean).join(' — ');
  $('info-title').classList.toggle('guessed', !t.title);
  const anyGuess = t.guess_title || t.guess_artist || t.guess_album;
  $('info-guessed').hidden = !anyGuess;
  $('info-thumb').replaceChildren(el('img', { src: `api/art/${id}?size=200`, alt: '', onerror: (e) => e.target.replaceWith(el('span', { text: '♪' })) }));
  $('info-details').replaceChildren(...yours(id, stats), ...details(t));
  $('info-sorting').replaceChildren(...sorting(t));
  $('info-file').replaceChildren(...file(t, info.file));
  $('info-path').textContent = info.file.full_path ?? '';
  $('info-path-copy').hidden = !info.file.full_path;
  $('info-art').replaceChildren(
    el('img', { src: `api/art/${id}?size=600`, alt: `Picture for ${title}`, onerror: (e) => e.target.replaceWith(el('p', { class: 'muted', text: 'No picture in the file or its folder.' })) }),
    el('p', { class: 'muted', text: t.has_art ? 'Embedded in the file.' : 'From the folder, if there is one.' }),
  );
  $('info-prev').disabled = !nav;
  $('info-next').disabled = !nav;
  if (!view && editFirst() && !$('info-edit').hidden) startEditing(false);
}

/// Opens the window for a song; `navigate(step)` gives the id of the song
/// before (-1) or after (+1) it, for the Previous and Next buttons.
export function open(id, navigate = null) {
  nav = navigate;
  show(id);
}

async function step(by) {
  if (!nav) return;
  const id = await nav(by);
  if (id != null) show(id);
}

export function setup(h = {}) {
  hooks = { ...hooks, ...h };
  setupPathCopy();
  $('info-edit').addEventListener('click', startEditing);
  lookup.setup();
  $('info-lookup').addEventListener('click', () => {
    if (!track) return;
    const id = track.id;
    lookup.open(track, (plan, last) => {
      hooks.changed();
      const written = last?.steps.filter((st) => st.status === 'done').length ?? 0;
      show(id).then(() => { if (written) saved(plan, written); refocus(); });
    });
  });
  tabs($('info'), {
    initial: localStorage.getItem('aoede.info-tab'),
    onChange: (tab) => localStorage.setItem('aoede.info-tab', tab),
  });
  $('info-prev').addEventListener('click', () => step(-1));
  $('info-next').addEventListener('click', () => step(1));
  $('info').addEventListener('keydown', (e) => {
    const typing = e.target.matches('input:not([readonly]), textarea:not([readonly])');
    if (!typing && showing != null && /^[0-5]$/.test(e.key)) marks.rate([showing], Number(e.key));
    if (!typing && showing != null && (e.key === 'l' || e.key === 'L')) {
      api(`tracks/${showing}/stats`).then((st) => marks.love([showing], !st.starred));
    }
    if (e.key === 'PageUp' || e.key === 'PageDown') {
      e.preventDefault();
      step(e.key === 'PageUp' ? -1 : 1);
    }
  });
  $('info').addEventListener('close', () => { showing = null; });
  // A rating or love changed anywhere: draw the open song again.
  // (Not over what is being typed into the editor.)
  marks.follow(() => showing, () => { if (!$('info-details').querySelector('form.info-edit')) show(showing); });
}

export const current = () => showing;
