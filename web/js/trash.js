// Manage › Trash: what the libraries' .aoede-trash folders hold, and
// emptying them (an admin only; it cannot be undone).

import { api, count, el } from './api.js';
import { size } from './inbox.js';
import { confirmBox } from './playlists.js';

const $ = (id) => document.getElementById(id);

const WHAT = {
  edited: 'Originals kept when details were edited (the songs are still in the library)',
  removed: 'Songs or files taken out of the library (this may be their only copy)',
  other: 'Other',
};
const SHORT = { edited: 'edited originals', removed: 'taken out', other: 'other' };

/// The sidebar's figure: the trash's size, when there is anything.
export async function badge() {
  try {
    const bins = await api('trash');
    const bytes = bins.reduce((a, b) => a + b.bytes, 0);
    $('trash-n').textContent = bytes ? size(bytes) : '';
    return bins;
  } catch { return []; }
}

export async function show() {
  const body = $('trash-body');
  $('trash-msg').textContent = 'Reading the trash folders…';
  const bins = await badge();
  $('trash-msg').textContent = '';
  const total = bins.reduce((a, b) => a + b.bytes, 0);
  $('trash-all').hidden = !bins.length;
  $('trash-all').onclick = () => emptyAll(bins);
  $('trash-sum').textContent = bins.length ? `${count(bins.reduce((a, b) => a + b.files, 0), 'file')}, ${size(total)}` : '';
  if (!bins.length) {
    body.replaceChildren(el('p', { class: 'muted', text: 'The trash is empty.' }));
    return;
  }
  body.replaceChildren(...bins.map(binBox));
}

function binBox(b) {
  const kinds = {};
  for (const p of b.plans) {
    const k = (kinds[p.what] ??= { files: 0, bytes: 0 });
    k.files += p.files;
    k.bytes += p.bytes;
  }
  const empty = el('button', { type: 'button', class: 'quiet', text: 'Empty…' });
  empty.addEventListener('click', () => emptyBin(b));
  const rows = b.plans.map((p) => {
    const one = el('button', { type: 'button', class: 'quiet tiny', text: 'Delete…', title: `Delete ${p.name} from the trash` });
    one.addEventListener('click', async () => {
      if (await confirmBox(`Delete ${p.name} from the trash of ${b.library}?`, 'Delete for good', { note: `${count(p.files, 'file')}, ${size(p.bytes)}: ${WHAT[p.what]}. This cannot be undone.` })) {
        run({ path: b.path, name: p.name });
      }
    });
    return el('tr', {},
      el('td', { text: p.name }),
      el('td', { text: p.at ? new Date(p.at * 1000).toLocaleString() : '' }),
      el('td', { text: SHORT[p.what], title: WHAT[p.what] }),
      el('td', { class: 'num', text: count(p.files, 'file') }),
      el('td', { class: 'num', text: size(p.bytes) }),
      el('td', { class: 'actions' }, one));
  });
  const details = el('details', {}, el('summary', { text: `${count(b.plans.length, 'batch', 'batches')} of changes` }),
    el('table', { class: 'libraries' },
      el('thead', {}, el('tr', {}, ...['Folder', 'When', 'What', 'Files', 'Size', ''].map((t, i) => el('th', { text: t, class: i === 3 || i === 4 ? 'num' : '' })))),
      el('tbody', {}, ...rows)));
  return el('div', { class: 'trash-bin' },
    el('div', { class: 'row' }, el('h3', { text: b.library }), el('span', { class: 'grow' }),
      el('span', { class: 'muted', text: `${count(b.files, 'file')}, ${size(b.bytes)}` }), empty),
    el('p', { class: 'muted small path', text: b.path }),
    el('ul', { class: 'small' }, ...Object.entries(kinds).map(([k, v]) => el('li', { text: `${WHAT[k]}: ${count(v.files, 'file')}, ${size(v.bytes)}` }))),
    details);
}

function warning(bins) {
  const removed = bins.flatMap((b) => b.plans).filter((p) => p.what !== 'edited').reduce((a, p) => a + p.files, 0);
  return removed
    ? `${count(removed, 'file')} in it were taken out of a library and may have no other copy. This cannot be undone.`
    : 'All of it is originals kept when details were edited; the edited songs stay, and edits can still be undone. This cannot be undone.';
}

async function emptyBin(b) {
  if (await confirmBox(`Empty the trash of ${b.library}? ${count(b.files, 'file')}, ${size(b.bytes)} will be deleted for good.`, 'Empty for good', { note: warning([b]) })) {
    run({ path: b.path });
  }
}

async function emptyAll(bins) {
  const files = bins.reduce((a, b) => a + b.files, 0);
  const bytes = bins.reduce((a, b) => a + b.bytes, 0);
  if (!(await confirmBox(`Empty every trash folder? ${count(files, 'file')}, ${size(bytes)} will be deleted for good.`, 'Empty all for good', { note: warning(bins) }))) return;
  let deleted = 0;
  for (const b of bins) deleted += await run({ path: b.path }, false);
  const msg = $('trash-msg').textContent;
  await show();
  $('trash-msg').textContent = /^Deleted/.test(msg) ? `Deleted ${count(deleted, 'file')}.` : msg;
}

/// Empties a trash folder or one batch; returns the files deleted.
async function run(body, again = true) {
  $('trash-msg').textContent = 'Deleting…';
  let files = 0;
  try {
    files = (await api('trash/empty', { method: 'POST', body: JSON.stringify(body) })).files;
    $('trash-msg').textContent = `Deleted ${count(files, 'file')}.`;
  } catch (e) {
    $('trash-msg').textContent = e.message;
  }
  if (again) {
    const msg = $('trash-msg').textContent;
    await show();
    $('trash-msg').textContent = msg;
  }
  return files;
}
