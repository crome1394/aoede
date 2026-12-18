// The Inbox page: uploads wait here (on Aoede's own disk) until you choose a
// library and a path for each and approve a plan; only then are they copied
// into the library. Files can be dropped anywhere on the page.

import * as who from './me.js';
import { api, query, n, count, el } from './api.js';
import { confirmBox } from './playlists.js';

const $ = (id) => document.getElementById(id);
const AUDIO = ['mp3', 'flac', 'm4a', 'm4b', 'mp4', 'aac', 'ogg', 'oga', 'opus', 'wma', 'wav', 'aif', 'aiff', 'ape', 'wv', 'mpc'];
const EXTRAS = ['cue', 'jpg', 'jpeg', 'png', 'webp'];
const ext = (name) => (name.includes('.') ? name.split('.').pop().toLowerCase() : '');
const wanted = (name) => AUDIO.includes(ext(name)) || EXTRAS.includes(ext(name));

let hooks = { changed: () => {}, open: () => {} };
let data = { items: [], libraries: [] };
const chosen = new Set();
let uploading = 0;

export function size(bytes) {
  return bytes >= 1e9 ? `${(bytes / 1e9).toFixed(1)} GB` : bytes >= 1e6 ? `${(bytes / 1e6).toFixed(1)} MB` : `${Math.max(1, Math.round(bytes / 1e3))} kB`;
}

export function setup(h) {
  hooks = h;
  $('inbox-files').addEventListener('change', (e) => { upload([...e.target.files].map((f) => [f.webkitRelativePath || f.name, f])); e.target.value = ''; });
  $('inbox-folder').addEventListener('change', (e) => { upload([...e.target.files].map((f) => [f.webkitRelativePath || f.name, f])); e.target.value = ''; });
  $('inbox-add').addEventListener('click', () => makePlan([...chosen]));
  $('inbox-remove').addEventListener('click', removeChosen);
  $('inbox-all').addEventListener('change', (e) => {
    chosen.clear();
    if (e.target.checked) for (const i of data.items) chosen.add(i.id);
    draw();
  });
  $('inbox-history').addEventListener('click', showHistory);
  setupDrop();
  count_();
}

/// The number shown beside Inbox in the sidebar.
async function count_() {
  try {
    const d = await api('inbox');
    $('inbox-n').textContent = d.items.length ? n(d.items.length) : '';
  } catch { /* signed out */ }
}

export async function show() {
  try {
    data = await api('inbox');
  } catch (e) {
    $('inbox-note').textContent = `Could not load the inbox: ${e.message}`;
    return;
  }
  for (const id of [...chosen]) if (!data.items.some((i) => i.id === id)) chosen.delete(id);
  $('inbox-n').textContent = data.items.length ? n(data.items.length) : '';
  draw();
}

// ---- Drawing -------------------------------------------------------------

function notes() {
  const out = [];
  for (const l of data.libraries) {
    if (l.hidden) continue;
    if (!l.writable.ok) out.push(el('p', { class: 'warn', text: `${l.name}: ${l.writable.problem}` }));
    else if (l.writable.warning) out.push(el('p', { class: 'warn', text: `${l.name}: ${l.writable.warning}` }));
  }
  if (data.free_bytes != null) out.push(el('p', { class: 'muted', text: `${size(data.free_bytes)} free for uploads on Aoede's disk (1 GB is always kept free).` }));
  $('inbox-note').replaceChildren(...out);
}

function libraryChoice(item) {
  const s = el('select');
  s.setAttribute('aria-label', `Library for ${item.name}`);
  s.append(el('option', { value: '', text: 'Choose…' }));
  // Hidden libraries are not offered (one already chosen stays).
  for (const l of data.libraries.filter((x) => !x.hidden || x.id === item.library_id)) {
    s.append(el('option', { value: String(l.id), text: l.writable.ok ? l.name : `${l.name} (read-only)` }));
  }
  s.value = item.library_id == null ? '' : String(item.library_id);
  s.addEventListener('change', async () => {
    // A choice on a chosen row applies to every chosen row.
    const ids = chosen.has(item.id) ? [...chosen] : [item.id];
    try {
      await api('inbox/place', { method: 'PUT', body: JSON.stringify({ ids, library_id: s.value ? Number(s.value) : null }) });
    } catch (e) {
      say(`Could not choose that library: ${e.message}`);
    }
    show();
  });
  return s;
}

function pathInput(item) {
  const i = el('input', { type: 'text', value: item.target ?? '', placeholder: item.proposed ?? (item.library_id == null ? 'Choose a library first' : ''), spellcheck: false });
  i.setAttribute('aria-label', `Where ${item.name} goes`);
  i.title = 'Where it goes in the library. Leave empty for the library’s naming template.';
  i.addEventListener('change', async () => {
    try {
      await api('inbox/place', { method: 'PUT', body: JSON.stringify({ ids: [item.id], target: i.value.trim() }) });
      i.classList.remove('bad');
      show();
    } catch (e) {
      i.classList.add('bad');
      say(e.message);
    }
  });
  return i;
}

function draw() {
  notes();
  const rows = data.items.map((item) => {
    const box = el('input', { type: 'checkbox', checked: chosen.has(item.id) });
    box.setAttribute('aria-label', `Choose ${item.name}`);
    box.addEventListener('change', () => {
      if (box.checked) chosen.add(item.id);
      else chosen.delete(item.id);
      drawButtons();
    });
    const m = item.meta ?? {};
    const what = item.kind === 'audio'
      ? [m.title ?? '', [m.artist ?? m.album_artist, m.album].filter(Boolean).join(' — ')]
      : [item.name.split('/').pop(), ext(item.name) === 'cue' ? 'cue sheet' : 'picture'];
    const badges = el('div', { class: 'badges' });
    const name = el('td', { class: 'path' }, el('div', { text: item.name }), badges);
    if (item.duplicate) {
      badges.append(el('span', {
        class: `badge ${item.duplicate.exact ? 'dup' : ''}`,
        text: item.duplicate.exact ? 'already in the library' : 'maybe in the library',
        title: `${item.duplicate.exact ? 'The same file' : 'Same artist, title and length'}: ${item.duplicate.library} › ${item.duplicate.path}`,
      }));
    }
    if (item.problem) badges.append(el('span', { class: 'badge dup', text: 'cannot be read', title: item.problem }));
    return el('tr', { class: chosen.has(item.id) ? 'sel' : '' },
      el('td', {}, box),
      name,
      el('td', {}, el('div', { text: what[0] }), el('div', { class: 'muted small', text: what[1] })),
      el('td', { class: 'num', text: size(item.size) }),
      el('td', {}, libraryChoice(item)),
      el('td', { class: 'goes' }, pathInput(item)));
  });
  $('inbox-list').replaceChildren(...rows);
  $('inbox-table').hidden = !data.items.length;
  $('inbox-empty').hidden = !!data.items.length || uploading > 0;
  $('inbox-all').checked = data.items.length > 0 && chosen.size === data.items.length;
  drawButtons();
  drawTemplates();
}

function drawButtons() {
  $('inbox-add').disabled = !chosen.size;
  $('inbox-remove').disabled = !chosen.size;
  $('inbox-add').textContent = chosen.size ? `Add ${count(chosen.size, 'file')} to the library…` : 'Add to the library…';
}

function say(text) {
  $('inbox-status').textContent = text;
}

function drawTemplates() {
  const rows = data.libraries.filter((l) => !l.hidden).map((l) => {
    const i = el('input', { type: 'text', value: l.template, spellcheck: false });
    i.setAttribute('aria-label', `Naming template for ${l.name}`);
    const save = el('button', { type: 'button', class: 'quiet', text: 'Save' });
    const reset = el('button', { type: 'button', class: 'quiet', text: 'Default', disabled: !l.custom_template });
    const keep = async (template) => {
      try {
        await api(`libraries/${l.id}/template`, { method: 'PUT', body: JSON.stringify({ template }) });
        say(`Saved the naming template of ${l.name}.`);
        show();
      } catch (e) {
        say(`Not saved: ${e.message}`);
      }
    };
    save.addEventListener('click', () => keep(i.value));
    i.addEventListener('keydown', (e) => { if (e.key === 'Enter') keep(i.value); });
    reset.addEventListener('click', () => keep(''));
    return el('tr', {}, el('td', { text: l.name }), el('td', { class: 'muted', text: l.kind }), el('td', { class: 'goes' }, i), el('td', {}, save, reset));
  });
  $('inbox-templates').replaceChildren(...rows);
}

// ---- Uploading -----------------------------------------------------------

function send(name, file, batch, bar) {
  return new Promise((resolve, reject) => {
    const x = new XMLHttpRequest();
    x.open('POST', `api/inbox?${query({ name, batch })}`);
    x.setRequestHeader('x-aoede', '1');
    x.upload.onprogress = (e) => { if (e.lengthComputable) bar.value = e.loaded / e.total; };
    x.onload = () => {
      let body = null;
      try { body = JSON.parse(x.responseText); } catch { /* none */ }
      if (x.status === 401) dispatchEvent(new Event('aoede-signed-out'));
      if (x.status >= 200 && x.status < 300) resolve(body);
      else reject(new Error(body?.error ?? `${x.status} ${x.statusText}`));
    };
    x.onerror = () => reject(new Error('the connection was lost'));
    x.send(file);
  });
}

/// Uploads [name, File] pairs, two at a time, showing each.
export async function upload(pairs) {
  const skipped = pairs.filter(([name]) => !wanted(name));
  const files = pairs.filter(([name]) => wanted(name));
  hooks.open();
  if (!files.length) {
    say(skipped.length ? `Nothing to upload: only music files, cue sheets and pictures are taken (${count(skipped.length, 'file')} left out).` : 'Nothing to upload.');
    return;
  }
  const batch = crypto.randomUUID?.() ?? String(Math.random()).slice(2);
  const list = $('inbox-uploads');
  const jobs = files.map(([name, file]) => {
    const bar = el('progress', { max: 1, value: 0 });
    const line = el('li', {}, el('span', { class: 'name', text: name }), bar, el('span', { class: 'muted', text: size(file.size) }));
    list.append(line);
    return { name, file, bar, line };
  });
  uploading += jobs.length;
  $('inbox-empty').hidden = true;
  let ok = 0;
  let failed = 0;
  const next = async () => {
    for (let job = jobs.shift(); job; job = jobs.shift()) {
      try {
        await send(job.name, job.file, batch, job.bar);
        ok += 1;
        job.line.remove();
      } catch (e) {
        failed += 1;
        job.line.classList.add('failed');
        job.bar.replaceWith(el('span', { class: 'warn', text: e.message }));
      } finally {
        uploading -= 1;
      }
      say(`Uploaded ${n(ok)} of ${n(files.length)}${failed ? `, ${n(failed)} failed` : ''}…`);
    }
  };
  await Promise.all([next(), next()]);
  say(`Uploaded ${count(ok, 'file')}${failed ? `; ${n(failed)} failed (listed above)` : ''}${skipped.length ? `; ${count(skipped.length, 'file')} that are not music left out` : ''}.`);
  show();
}

/// Files dragged in from the computer, anywhere on the page.
function setupDrop() {
  const cover = $('drop');
  const fromComputer = (e) => e.dataTransfer?.types.includes('Files');
  let depth = 0;
  addEventListener('dragenter', (e) => { if (fromComputer(e)) { depth += 1; cover.hidden = false; } });
  addEventListener('dragleave', (e) => { if (fromComputer(e) && --depth <= 0) { depth = 0; cover.hidden = true; } });
  addEventListener('dragover', (e) => { if (fromComputer(e)) e.preventDefault(); });
  addEventListener('drop', async (e) => {
    if (!fromComputer(e)) return;
    e.preventDefault();
    depth = 0;
    cover.hidden = true;
    // Folders are walked for their files, keeping their paths.
    const entries = [...e.dataTransfer.items].map((i) => i.webkitGetAsEntry?.()).filter(Boolean);
    const pairs = entries.length ? (await Promise.all(entries.map(walk))).flat() : [...e.dataTransfer.files].map((f) => [f.name, f]);
    upload(pairs);
  });
}

async function walk(entry) {
  if (entry.isFile) return [[entry.fullPath.replace(/^\//, ''), await new Promise((ok, no) => entry.file(ok, no))]];
  const reader = entry.createReader();
  const all = [];
  for (;;) {
    const some = await new Promise((ok, no) => reader.readEntries(ok, no));
    if (!some.length) break;
    all.push(...some);
  }
  return (await Promise.all(all.map(walk))).flat();
}

// ---- Removing, plans -----------------------------------------------------

async function removeChosen() {
  const ids = [...chosen];
  if (!ids.length || !await confirmBox(`Delete ${count(ids.length, 'upload')} from the inbox? Nothing in any library changes.`)) return;
  try {
    const r = await api('inbox/remove', { method: 'POST', body: JSON.stringify({ ids }) });
    say(`Deleted ${count(r.removed, 'upload')} from the inbox.`);
  } catch (e) {
    say(`Could not delete them: ${e.message}`);
  }
  chosen.clear();
  show();
}

const dialog = () => $('plan');

const LABELS = {
  title: 'Title', artist: 'Artist', album_artist: 'Album artist', album: 'Album', composer: 'Composer', genre: 'Genre',
  comment: 'Comment', year: 'Year', track_no: 'Track', track_total: 'Tracks on the disc', disc_no: 'Disc', disc_total: 'Discs', compilation: 'Compilation',
};
const shown = (v) => (v == null ? '(none)' : v === true ? 'yes' : v === false ? 'no' : typeof v === 'string' ? `“${v}”` : String(v));

/// A tag edit in words: "Year: 1998 → 1999; Genre: (none) → “Rock”".
export function describeEdit(edit) {
  return Object.entries(edit?.set ?? {}).map(([k, v]) => `${LABELS[k] ?? k}: ${shown(edit.before?.[k])} → ${shown(v)}`).join('; ');
}

function stepRow(s) {
  const mark = { planned: '', done: '✓', failed: '✗' }[s.status] ?? '';
  const note = s.error ?? (s.op === 'trash' ? `to the library’s .aoede-trash folder, ${size(s.size)}`
    : s.op === 'retag' ? describeEdit(s.edit)
    : `from “${s.name}”, ${size(s.size)}`);
  return el('li', { class: s.status },
    el('span', { class: 'mark', text: mark }),
    el('span', {}, el('b', { text: s.library }), ' › ', s.path, el('div', { class: 'muted small', text: note })));
}

function makePlan(ids) {
  if (!ids.length) return;
  runPlan(() => api('plans', { method: 'POST', body: JSON.stringify({ ids }) }), {
    refused: 'These files cannot be added yet',
    title: (k) => `Add ${count(k, 'file')} to the library?`,
    text: 'Each file is copied into place, read back and checked against the upload, and never put over an existing file. The uploads leave the inbox once their copies are checked and indexed.',
    ok: 'Add them',
    doing: 'Adding…',
    done: (k) => `Added ${count(k, 'file')}. They are in the library now.`,
    after: () => { chosen.clear(); hooks.changed(); show(); },
  });
}

/// Shows a change plan made by `create` for approval, applies it, and
/// follows it to the end. `words` holds the wording and what to do after.
export async function runPlan(create, words) {
  const d = dialog();
  let plan;
  try {
    plan = await create();
  } catch (e) {
    $('plan-title').textContent = words.refused;
    $('plan-text').textContent = 'Nothing was changed. Fix these and try again:';
    $('plan-steps').replaceChildren(...(e.body?.problems ?? [{ name: '', problem: e.message }]).map((p) =>
      el('li', { class: 'failed' }, el('span', { class: 'mark', text: '!' }), el('span', {}, el('b', { text: p.name }), el('div', { class: 'small', text: p.problem })))));
    $('plan-ok').hidden = true;
    $('plan-cancel').textContent = 'Close';
    d.onclose = null;
    d.showModal();
    return;
  }
  $('plan-title').textContent = words.title(plan.steps.length);
  $('plan-text').textContent = words.text;
  $('plan-steps').replaceChildren(...plan.warnings.map((w) => el('li', { class: 'failed' }, el('span', { class: 'mark', text: '!' }), el('span', { text: w }))), ...plan.steps.map(stepRow));
  $('plan-ok').hidden = false;
  $('plan-ok').disabled = false;
  $('plan-ok').textContent = words.ok;
  $('plan-cancel').textContent = 'Cancel';
  let applying = false;
  $('plan-ok').onclick = async (e) => {
    e.preventDefault();
    applying = true;
    $('plan-ok').disabled = true;
    $('plan-cancel').disabled = true;
    try {
      await api(`plans/${plan.id}/apply`, { method: 'POST' });
    } catch (err) {
      $('plan-text').textContent = `Not started: ${err.message}`;
      $('plan-cancel').disabled = false;
      return;
    }
    let last = null;
    for (;;) {
      await new Promise((r) => setTimeout(r, 400));
      const p = await api(`plans/${plan.id}`).catch(() => null);
      if (!p) continue;
      last = p;
      $('plan-steps').replaceChildren(...p.steps.map(stepRow));
      const done = p.steps.filter((s) => s.status === 'done').length;
      $('plan-text').textContent = p.status === 'applying' ? `${words.doing} ${n(done)} of ${n(p.steps.length)}`
        : p.status === 'done' ? words.done(done)
        : `Stopped: ${p.error}. ${done ? `${count(done, 'step')} done and kept; the rest were left as they were.` : 'Nothing was changed.'}`;
      if (p.status !== 'applying') break;
    }
    $('plan-ok').hidden = true;
    $('plan-cancel').disabled = false;
    $('plan-cancel').textContent = 'Close';
    // `last.status`: done, or failed (some steps may be done).
    words.after(plan, last);
  };
  d.onclose = () => {
    if (!applying) api(`plans/${plan.id}`, { method: 'DELETE' }).catch(() => {});
  };
  d.showModal();
}

/// Plans writing back what a tag edit changed, for approval.
export function undoEdit(planId, after = () => {}) {
  runPlan(() => api(`plans/${planId}/undo`, { method: 'POST' }), {
    refused: 'This edit cannot be undone',
    title: (k) => `Put back the details of ${count(k, 'file')}?`,
    text: 'Writes back what each file had before the edit, checked the same way as the edit was. Files changed since then are left alone.',
    ok: 'Put them back',
    doing: 'Writing…',
    done: (k) => `Put back the details of ${count(k, 'file')}.`,
    after: () => { hooks.changed(); after(); },
  });
}

async function showHistory() {
  const box = $('inbox-log');
  if (!box.hidden) {
    box.hidden = true;
    return;
  }
  const log = await api('changes').catch(() => []);
  const what = { add: 'Added', folder: 'Made folder', failed: 'Failed', trash: 'To the trash', retag: 'Details edited', repair: 'Repaired', unrepair: 'Original put back' };
  // One Undo per tag edit plan, on its newest line.
  const offered = new Set();
  $('inbox-log-rows').replaceChildren(...log.map((l) => {
    const op = el('td', { text: what[l.op] ?? l.op });
    if ((l.op === 'retag' || l.op === 'repair') && l.plan_id != null && !offered.has(l.plan_id) && who.may('fix_library')) {
      offered.add(l.plan_id);
      const b = el('button', { type: 'button', class: 'quiet small', text: 'Undo…', title: 'Write back what these files had before this edit' });
      b.addEventListener('click', () => undoEdit(l.plan_id, () => { box.hidden = true; showHistory(); }));
      op.append(' ', b);
    }
    return el('tr', {},
      el('td', { text: new Date(l.at * 1000).toLocaleString() }),
      op,
      el('td', { text: l.library }),
      el('td', { class: 'path', text: l.path }),
      el('td', { class: 'muted small path', text: l.detail }));
  }));
  $('inbox-log-empty').hidden = log.length > 0;
  box.hidden = false;
}
