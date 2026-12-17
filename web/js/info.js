// The info window (I): a song's tags, picture, sort names and file, laid
// out like iTunes' "Get Info". The fields are form fields, ready for
// editing in a later step; for now they can be read and copied.

import { api, duration, el } from './api.js';
import { tabs } from './tabs.js';
import * as marks from './marks.js';
import * as player from './player.js';

const $ = (id) => document.getElementById(id);
let nav = null;  // { step(+1|-1) → id or null }
let showing = null;
let generation = 0;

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

export async function show(id) {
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
  $('info-art').replaceChildren(
    el('img', { src: `api/art/${id}?size=600`, alt: `Picture for ${title}`, onerror: (e) => e.target.replaceWith(el('p', { class: 'muted', text: 'No picture in the file or its folder.' })) }),
    el('p', { class: 'muted', text: t.has_art ? 'Embedded in the file.' : 'From the folder, if there is one.' }),
  );
  $('info-prev').disabled = !nav;
  $('info-next').disabled = !nav;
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

export function setup() {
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
  marks.follow(() => showing, () => show(showing));
}

export const current = () => showing;
