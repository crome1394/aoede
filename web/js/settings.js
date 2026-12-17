// The settings window. Everything here belongs to this browser (kept in
// localStorage), so a phone and a desktop can each look their own way.

import { api, count, el } from './api.js';
import { confirmBox } from './playlists.js';
import { signOut } from './signin.js';
import * as visual from './visual.js';
import { tabs } from './tabs.js';
import * as player from './player.js';

const $ = (id) => document.getElementById(id);
const look = window.AoedeLook;
let tabber;
let changedHook = null; // after an import made playlists

function chips(container, options, selected, onPick) {
  container.replaceChildren(...options.map(([value, label, swatch]) => {
    const b = el('button', { type: 'button', class: `chip${value === selected ? ' on' : ''}`, role: 'radio' });
    b.setAttribute('aria-checked', value === selected);
    if (swatch) b.append(swatch);
    b.append(label);
    b.addEventListener('click', () => onPick(value));
    return b;
  }));
}

/// Three dots: the palette's background, accent and alert, in the current mode.
function dots(id) {
  const dark = document.documentElement.style.colorScheme === 'dark';
  const c = look.colors(id, dark);
  return el('span', { class: 'dots' }, ...[c.bg, c.accent, c.warn].map((color) => {
    const d = el('span');
    d.style.background = color;
    return d;
  }));
}

function draw() {
  const now = look.read();
  chips($('set-mode'), [['system', 'System'], ['light', 'Light'], ['dark', 'Dark']], now.mode, (mode) => { look.set({ mode }); draw(); });
  chips($('set-palette'), Object.entries(look.PALETTES).map(([id, p]) => [id, p.label, dots(id)]), now.palette,
    (palette) => { look.set({ palette }); draw(); });
  chips($('set-bar'), [['bottom', 'Bottom'], ['top', 'Top']], now.bar, (bar) => { look.set({ bar }); draw(); });
  const vis = player.visualizer();
  chips($('set-visual'), visual.STYLES, vis.style, (style) => { player.setVisualizer(style); draw(); });
  chips($('set-visual-place'), visual.PLACES, vis.place, (place) => { player.setVisualizer(vis.style === 'off' ? 'bars' : vis.style, place); draw(); });
  chips($('set-seekbar'), [['wave', 'Waveform'], ['plain', 'Plain bar']], player.seekbar(), (kind) => { player.setSeekbar(kind); draw(); });
  chips($('set-level'), player.LEVELLING, player.levelling(), (mode) => { player.setLevelling(mode); draw(); });
  $('set-saver').checked = player.saver();
}

// ---- Network tab --------------------------------------------------------

let net = null;
let changingTo = null;
let watching = null;

function facts(dl, rows) {
  dl.replaceChildren(...rows.flatMap(([k, v]) => [el('dt', { text: k }), el('dd', { text: v })]));
}

async function drawNetwork() {
  try {
    net = await api('network');
  } catch (e) {
    $('net-you').replaceChildren(el('dd', { text: `Could not ask the server: ${e.message}` }));
    return;
  }
  const you = net.you;
  facts($('net-you'), [
    ['Address', you.address ?? 'unknown'],
    ['Reached as', `${location.protocol}//${you.host ?? location.host}`],
    ['Secure (HTTPS)', you.https || location.protocol === 'https:' ? 'Yes' : 'No: passwords and listening could be seen on the network'],
    ['Through a proxy', you.via_proxy ? `Yes, ${you.proxy}` : 'No, directly'],
  ]);
  const none = (v) => (v.length ? v.join(', ') : 'not set');
  facts($('net-server'), [
    ['Listening on', net.open.map((p) => p.address).join(', ')],
    ['Allowed from', net.allow_from.length ? none(net.allow_from) : 'anywhere that can reach the port'],
    ['Trusted proxies', none(net.trusted_proxies)],
    ['Host names', net.hosts.length ? none(net.hosts) : 'any'],
  ]);
  $('net-file').textContent = `These are set in ${net.settings_file} on the server: they decide who can reach Aoede, so they are changed there, as root.`;
  if (document.activeElement !== $('net-port')) $('net-port').value = net.port;
  $('net-port-from').textContent = net.port_from === 'page'
    ? `Changed here; the settings file says ${net.file_port}.`
    : 'From the settings file.';
  const pending = net.open.find((p) => p.port !== net.port);
  changingTo = pending?.port ?? null;
  $('net-change').hidden = !changingTo;
  $('net-port-change').disabled = !!changingTo;
  if (changingTo) {
    $('net-upstream').textContent = `${net.address === '0.0.0.0' || net.address === '::' ? '<this server>' : net.address}:${changingTo}`;
    $('net-arrived').textContent = pending.arrived
      ? `✓ ${pending.arrived} connection${pending.arrived === 1 ? '' : 's'} on port ${changingTo}: safe to finish.`
      : `Waiting for a first connection on port ${changingTo}…`;
    $('net-arrived').className = pending.arrived ? 'small ok' : 'small';
    $('net-finish').disabled = !pending.arrived;
    // Without a proxy, opening the new address is the first connection.
    const direct = !you.via_proxy;
    $('net-direct').hidden = !direct;
    if (direct) $('net-direct').href = `${location.protocol}//${location.hostname}:${changingTo}/`;
  }
  clearTimeout(watching);
  if (changingTo && $('settings').open) watching = setTimeout(drawNetwork, 2000);
}

async function changePort() {
  const port = Number($('net-port').value);
  if (!Number.isInteger(port) || port < 1024 || port > 65535) {
    $('net-port-from').textContent = 'A port is a whole number from 1024 to 65535.';
    return;
  }
  if (port === net?.port) return;
  try {
    await api('network/port', { method: 'POST', body: JSON.stringify({ port }) });
  } catch (e) {
    $('net-port-from').textContent = e.message;
    return;
  }
  drawNetwork();
}

async function finishPort(cancel) {
  try {
    await api(`network/port/${cancel ? 'cancel' : 'finish'}`, { method: 'POST', body: JSON.stringify({ port: changingTo }) });
  } catch (e) {
    $('net-arrived').textContent = e.message;
    return;
  }
  drawNetwork();
}

/// Latency from three tiny requests, speed from 4 MB, and what that means
/// for playing.
async function checkSpeed() {
  const out = $('net-speed');
  $('net-check').disabled = true;
  out.textContent = 'Checking…';
  try {
    const pings = [];
    for (let i = 0; i < 3; i++) {
      const t = performance.now();
      await fetch('api/health', { cache: 'no-store' });
      pings.push(performance.now() - t);
    }
    const bytes = 4 << 20;
    const t = performance.now();
    const res = await fetch(`api/speed?bytes=${bytes}`, { cache: 'no-store' });
    await res.arrayBuffer();
    const mbit = (bytes * 8) / ((performance.now() - t) / 1000) / 1e6;
    const advice = mbit < 0.4 ? 'too slow even for data saver'
      : mbit < 2 ? 'turn on data saver'
      : mbit < 8 ? 'fine for MP3 and data saver; lossless files may stall'
      : 'plenty, even for lossless (FLAC)';
    out.textContent = `${mbit >= 100 ? Math.round(mbit) : mbit.toFixed(1)} Mbit/s, ${Math.round(Math.min(...pings))} ms: ${advice}.`;
  } catch (e) {
    out.textContent = `The check failed: ${e.message}`;
  } finally {
    $('net-check').disabled = false;
  }
}

// ---- Account tab --------------------------------------------------------

const WHAT = {
  'signed-in': 'Signed in',
  'signed-out': 'Signed out',
  'wrong-password': 'Wrong password',
  'wrong-setup-code': 'Wrong setup code',
  'password-set': 'Password set',
  'password-changed': 'Password changed',
  'setup-code-made': 'Setup code made',
  'device-signed-out': 'A device signed out',
  'devices-signed-out': 'Other devices signed out',
};
const BAD = new Set(['wrong-password', 'wrong-setup-code']);
const when = (secs) => new Date(secs * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });

/// "Firefox on Linux" from a user agent, roughly.
function device(agent) {
  if (!agent) return 'Unknown browser';
  if (agent.startsWith('aoede ')) return 'On the server';
  const browser = /Edg\//.test(agent) ? 'Edge' : /Firefox\//.test(agent) ? 'Firefox' : /Chrome\//.test(agent) ? 'Chrome'
    : /Safari\//.test(agent) ? 'Safari' : agent.split(/[ /]/)[0];
  const os = /Android/.test(agent) ? 'Android' : /iPhone|iPad/.test(agent) ? 'iOS' : /Windows/.test(agent) ? 'Windows'
    : /Mac OS/.test(agent) ? 'macOS' : /Linux/.test(agent) ? 'Linux' : '';
  return os ? `${browser} on ${os}` : browser;
}

async function drawAccount() {
  let a;
  try {
    a = await api('account');
  } catch (e) {
    $('acct-sessions').replaceChildren(el('li', { text: e.message }));
    return;
  }
  $('acct-sessions').replaceChildren(...a.sessions.map((s) => {
    const here = s.id === a.current;
    const li = el('li', {},
      el('span', { class: 'grow' }, el('strong', { text: device(s.agent) }), here ? ' (this browser)' : '',
        el('div', { class: 'muted small', text: `${s.ip} · last used ${when(s.last_seen)} · ${s.long ? 'kept signed in' : 'until the browser closes'}` })));
    if (!here) {
      const b = el('button', { type: 'button', class: 'quiet', text: 'Sign out' });
      b.addEventListener('click', async () => {
        await api(`account/sessions/${s.id}`, { method: 'DELETE' }).catch(() => {});
        drawAccount();
      });
      li.append(b);
    }
    return li;
  }));
  $('acct-others').disabled = a.sessions.length < 2;
  $('acct-activity').replaceChildren(...(a.activity.length ? a.activity.map((x) => el('li', { class: BAD.has(x.what) ? 'bad' : '' },
    el('span', { text: when(x.at) }),
    el('span', { text: WHAT[x.what] ?? x.what }),
    el('span', { class: 'muted', text: [x.detail, x.ip, x.agent && device(x.agent)].filter(Boolean).join(' · ') }))) : [el('li', { text: 'Nothing yet.' })]));
}

async function changePassword(e) {
  e.preventDefault();
  const msg = $('acct-password-msg');
  msg.className = 'small';
  if ($('acct-new').value !== $('acct-again').value) {
    msg.textContent = 'The two new passwords differ.';
    return;
  }
  try {
    await api('account/password', { method: 'POST', body: JSON.stringify({ current: $('acct-current').value, new: $('acct-new').value }), signingIn: true });
    $('acct-password').reset();
    msg.textContent = '✓ Changed. Other devices are signed out.';
    msg.className = 'small ok';
    drawAccount();
  } catch (err) {
    msg.textContent = err.message;
  }
}

export function open() {
  draw();
  $('settings').showModal();
  if (tabber.current() === 'network') drawNetwork();
  if (tabber.current() === 'account') drawAccount();
  if (tabber.current() === 'about') drawAbout();
  if (tabber.current() === 'backups') drawBackups();
  $('settings').querySelector(`[role="tab"][aria-selected="true"]`)?.focus();
}

// ---- Backups tab --------------------------------------------------------

const KINDS = { manual: 'made here', daily: 'daily', 'before-upgrade': 'before an upgrade', 'before-restore': 'replaced by a restore' };
const megabytes = (b) => (b >= 1e9 ? `${(b / 1e9).toFixed(1)} GB` : `${Math.max(1, Math.round(b / 1e6))} MB`);

async function drawBackups() {
  let got;
  try {
    got = await api('backups');
  } catch (e) {
    $('bk-list').replaceChildren(el('li', { class: 'muted', text: `Could not list them: ${e.message}` }));
    return;
  }
  if (!got.backups.length) {
    $('bk-list').replaceChildren(el('li', { class: 'muted', text: 'No backups yet.' }));
    return;
  }
  $('bk-list').replaceChildren(...got.backups.map((b) => {
    const del = el('button', { type: 'button', class: 'quiet tiny', text: 'Delete', title: 'Delete this backup' });
    del.addEventListener('click', async () => {
      if (!await confirmBox(`Delete the backup ${b.name}?`)) return;
      await api(`backups/${encodeURIComponent(b.name)}`, { method: 'DELETE' }).catch((e) => { $('bk-msg').textContent = e.message; });
      drawBackups();
    });
    return el('li', {},
      el('span', { class: 'when', text: new Date(b.made * 1000).toLocaleString() }),
      el('span', { class: 'muted small', text: `${KINDS[b.kind] ?? b.kind} · ${megabytes(b.size)}` }),
      el('span', { class: 'grow' }),
      el('a', { href: `api/backups/${encodeURIComponent(b.name)}`, download: b.name, text: 'Download', class: 'small' }),
      del);
  }));
}

async function backUp() {
  $('bk-now').disabled = true;
  $('bk-msg').textContent = 'Backing up…';
  try {
    const b = await api('backups', { method: 'POST' });
    $('bk-msg').textContent = `Done: ${megabytes(b.size)}.`;
  } catch (e) {
    $('bk-msg').textContent = `Could not back up: ${e.message}`;
  } finally {
    $('bk-now').disabled = false;
  }
  drawBackups();
}

async function importFile(e) {
  const file = e.target.files[0];
  e.target.value = '';
  if (!file) return;
  $('bk-import-msg').textContent = 'Importing…';
  try {
    const done = await api('import', { method: 'POST', body: await file.text() });
    const lost = done.songs_missing + done.playlist_songs_missing;
    $('bk-import-msg').textContent = `${count(done.songs_changed, 'song')} updated, ${count(done.playlists_made, 'playlist')} made`
      + `${done.playlists_kept.length ? `, ${done.playlists_kept.length} already here` : ''}`
      + `${lost ? `; ${lost} not found in the library` : ''}.`;
    if (done.playlists_made) changedHook?.();
  } catch (err) {
    $('bk-import-msg').textContent = err.message;
  }
}

async function drawAbout() {
  const about = await api('health').catch(() => null);
  $('about-version').textContent = about ? `${about.version} (database schema ${about.schema})` : 'unknown';
}

export function setup(hooks = {}) {
  changedHook = hooks.changed;
  tabber = tabs($('settings'), {
    initial: localStorage.getItem('aoede.settings-tab'),
    onChange: (tab) => {
      localStorage.setItem('aoede.settings-tab', tab);
      if (tab === 'network') drawNetwork();
      if (tab === 'account') drawAccount();
      if (tab === 'about') drawAbout();
      if (tab === 'backups') drawBackups();
    },
  });
  $('acct-signout').addEventListener('click', signOut);
  $('acct-password').addEventListener('submit', changePassword);
  $('acct-others').addEventListener('click', async () => {
    await api('account/sessions/others', { method: 'POST' }).catch(() => {});
    drawAccount();
  });
  $('net-port-change').addEventListener('click', changePort);
  $('net-port').addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); changePort(); } });
  $('net-finish').addEventListener('click', () => finishPort(false));
  $('net-cancel').addEventListener('click', () => finishPort(true));
  $('net-check').addEventListener('click', checkSpeed);
  $('settings-button').addEventListener('click', open);
  $('bk-now').addEventListener('click', backUp);
  $('bk-import').addEventListener('change', importFile);
  $('set-saver').addEventListener('change', (e) => player.setSaver(e.target.checked));
  return tabber;
}
