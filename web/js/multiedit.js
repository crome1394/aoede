// Editing several songs at once, like iTunes' "Multiple Item Information":
// each field shows what the songs share, or Mixed; only the fields changed
// are written, into all of them, through a plan approved as any other.

import { api, count, el } from './api.js';
import { runPlan } from './inbox.js';
import * as genre from './genre.js';

const $ = (id) => document.getElementById(id);

const FIELDS = [
  { key: 'artist', label: 'Artist', wide: true },
  { key: 'album_artist', label: 'Album artist', wide: true },
  { key: 'album', label: 'Album', wide: true },
  { key: 'composer', label: 'Composer', wide: true },
  { key: 'genre', label: 'Genre' },
  { key: 'year', label: 'Year', number: true },
  { key: 'track_total', label: 'Tracks on the disc', number: true },
  { key: 'disc_no', label: 'Disc', number: true },
  { key: 'disc_total', label: 'Discs', number: true },
  { key: 'compilation', label: 'Compilation', check: true },
  { key: 'comment', label: 'Comment', wide: true },
];

let ids = [];
let fields = {};
let touched = new Set();
let after = () => {};

async function input(f) {
  const info = fields[f.key] ?? { value: null };
  const mixed = !!info.mixed;
  let i;
  if (f.key === 'genre') {
    i = await genre.picker(mixed ? '' : info.value, { mixed });
  } else if (f.check) {
    i = el('input', { type: 'checkbox', checked: !mixed && !!info.value });
    i.indeterminate = mixed;
  } else {
    i = el('input', { type: f.number ? 'number' : 'text', min: 1, spellcheck: false, value: mixed || info.value == null ? '' : String(info.value), placeholder: mixed ? 'Mixed' : '' });
  }
  i.dataset.field = f.key;
  i.addEventListener(f.check ? 'change' : 'input', () => {
    // Emptying a Mixed field again: left as each song has it.
    if (!f.check && mixed && (i.keep ?? i.value.trim() === '')) touched.delete(f.key);
    else touched.add(f.key);
    i.closest('.field').classList.toggle('changed', touched.has(f.key));
    $('multi-msg').textContent = touched.size ? `${count(touched.size, 'field')} to change` : '';
  });
  return el('label', { class: `field${f.wide ? ' wide' : ''}` }, el('span', { text: f.label }), i);
}

/// Opens the editor for these songs (ids); `done` runs once written.
export async function open(songIds, done = () => {}) {
  ids = songIds;
  after = done;
  touched = new Set();
  $('multi-title').textContent = `Edit ${count(ids.length, 'song')}`;
  $('multi-sub').textContent = '';
  $('multi-msg').textContent = '';
  $('multi-form').replaceChildren();
  $('multi').showModal();
  try {
    const s = await api('tags/summary', { method: 'POST', body: JSON.stringify({ tracks: ids }) });
    fields = s.fields;
    $('multi-form').replaceChildren(...await Promise.all(FIELDS.map(input)));
    $('multi-form').querySelector('input')?.focus();
  } catch (e) {
    $('multi-msg').textContent = `Could not read them: ${e.message}`;
  }
}

function save() {
  const set = {};
  for (const key of touched) {
    const f = FIELDS.find((x) => x.key === key);
    const i = $('multi-form').querySelector(`[data-field="${key}"]`);
    set[key] = f.check ? i.checked : i.value.trim() === '' ? null : f.number ? Number(i.value) : i.value.trim();
  }
  if (!Object.keys(set).length) {
    $('multi-msg').textContent = 'Nothing changed.';
    return;
  }
  runPlan(() => api('tags', { method: 'POST', body: JSON.stringify({ edits: [{ tracks: ids, set }] }) }), {
    refused: 'These details cannot be written',
    title: (k) => `Write the new details into ${count(k, 'file')}?`,
    text: 'Each file is copied and the copy gets the new details; it takes the original’s place only if its audio is exactly the same and the details read back right. Songs that have these details already are left out. Undo is on the edit in “Changes made to files”.',
    ok: 'Write them',
    doing: 'Writing…',
    done: (k) => `Wrote the new details into ${count(k, 'file')}.`,
    after: (plan, last) => {
      if (last?.steps.some((st) => st.status === 'done')) {
        genre.forget();
        $('multi').close();
        after(plan, last);
      }
    },
  });
}

export function setup() {
  $('multi-save').addEventListener('click', save);
  $('multi-form').addEventListener('submit', (e) => { e.preventDefault(); save(); });
}
