// Step 1: libraries and scans. The library browser replaces most of this.
const $ = (id) => document.getElementById(id);

async function api(path, options = {}) {
  const res = await fetch(`api/${path}`, {
    ...options,
    headers: options.body ? { 'content-type': 'application/json' } : {},
  });
  const body = res.status === 204 ? null : await res.json().catch(() => null);
  if (!res.ok) throw new Error(body?.error ?? res.statusText);
  return body;
}

function cell(text, cls) {
  const td = document.createElement('td');
  td.textContent = text;
  if (cls) td.className = cls;
  return td;
}

const n = (x) => x.toLocaleString();
const when = (t) => (t ? new Date(t * 1000).toLocaleString() : 'never');

function size(bytes) {
  return bytes >= 1e12 ? `${(bytes / 1e12).toFixed(2)} TB`
    : bytes >= 1e9 ? `${(bytes / 1e9).toFixed(1)} GB`
    : `${Math.round(bytes / 1e6)} MB`;
}

async function showLibraries() {
  const list = await api('libraries');
  const body = $('libraries').tBodies[0];
  body.replaceChildren(...list.map((l) => {
    const tr = document.createElement('tr');
    tr.append(
      cell(l.name), cell(l.kind), cell(l.path, 'path'),
      cell(n(l.tracks), 'num'), cell((l.seconds / 3600).toFixed(1), 'num'), cell(size(l.bytes), 'num'),
      cell(n(l.missing), l.missing ? 'num warn' : 'num'),
      cell(n(l.unreadable), l.unreadable ? 'num warn' : 'num'),
      cell(when(l.last_scan)),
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
  if (p.running) return `${p.full ? 'Full scan' : 'Scanning'} ${p.library}… ${counts}${p.current ? ` (${p.current})` : ''}`;
  if (p.error) return `The scan stopped: ${p.error}`;
  if (!p.finished) return '';
  const secs = p.finished - p.started;
  return `${p.stopped ? 'Scan stopped' : 'Last scan'} (${when(p.finished)}, ${secs} s): ${counts}`;
}

let polling = false;
async function watchScan() {
  if (polling) return;
  polling = true;
  try {
    for (;;) {
      const p = await api('scan');
      $('progress').textContent = describe(p);
      $('stop').hidden = !p.running;
      $('scan').hidden = $('full').hidden = p.running;
      if (!p.running) break;
      await new Promise((r) => setTimeout(r, 1000));
    }
  } finally {
    polling = false;
  }
  await showLibraries();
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

$('scan').addEventListener('click', () => start(false));
$('full').addEventListener('click', () => start(true));
$('stop').addEventListener('click', () => api('scan/stop', { method: 'POST' }));

try {
  const h = await api('health');
  $('version').textContent = `version ${h.version}`;
  await showLibraries();
  await watchScan();
} catch (e) {
  $('progress').textContent = `The server did not answer (${e.message}).`;
}
