// The settings window. Everything here belongs to this browser (kept in
// localStorage), so a phone and a desktop can each look their own way.

import { api, count, duration, el, n } from './api.js';
import { confirmBox } from './playlists.js';
import * as pl from './playlists.js';
import { signOut } from './signin.js';
import * as visual from './visual.js';
import { tabs } from './tabs.js';
import * as player from './player.js';
import * as who from './me.js';
import * as info from './info.js';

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

// ---- Activity tab (admins): who is signed in, what they play ---------------

let activityTimer = null;

async function drawActivity() {
  clearTimeout(activityTimer);
  const who = $('activity-who').value;
  let a;
  try {
    a = await api(`activity?limit=100${who ? `&user=${who}` : ''}`);
  } catch (e) {
    $('activity-msg').textContent = e.message;
    return;
  }
  $('activity-msg').textContent = '';
  const pick = $('activity-who');
  if (pick.options.length !== a.people.length + 1) {
    pick.replaceChildren(el('option', { value: '', text: 'Everyone' }), ...a.people.map((p) => el('option', { value: String(p.id), text: p.name })));
    pick.value = who;
  }
  const clock = (s) => duration(Math.max(0, Math.round(s * 1000)));
  $('activity-devices').tBodies[0].replaceChildren(...(a.devices.length ? a.devices.map((d) => {
    const p = d.playing;
    const playing = p
      ? el('td', {}, el('span', { class: 'np-state', text: p.paused ? '❚❚ ' : '▶ ', title: p.paused ? 'Paused' : 'Playing' }),
        el('strong', { text: p.title }), el('div', { class: 'muted small', text: [p.artist, p.album].filter(Boolean).join(' — ') }),
        el('div', { class: 'muted small', text: `${clock(p.position)}${p.duration_ms ? ` of ${duration(p.duration_ms)}` : ''}` }))
      : el('td', { class: 'muted', text: '—' });
    const out = el('td');
    if (!d.current) {
      const b = el('button', { type: 'button', class: 'quiet small', text: 'Sign out' });
      b.addEventListener('click', async () => {
        if (!(await confirmBox(`Sign out ${d.user}’s ${device(d.agent)}?`, 'Sign out', { note: 'That device has to sign in again to play anything.' }))) return;
        try {
          await api(`activity/sessions/${d.id}`, { method: 'DELETE' });
        } catch (e) {
          $('activity-msg').textContent = e.message;
        }
        drawActivity();
      });
      out.append(b);
    }
    return el('tr', { class: p ? 'playing' : '' },
      el('td', { text: d.user }),
      el('td', {}, device(d.agent), d.current ? ' (this browser)' : '', el('div', { class: 'muted small', text: `${d.ip} · signed in ${when(d.created)}` })),
      playing,
      el('td', { text: ago(d.last_seen) }),
      out);
  }) : [el('tr', {}, el('td', { colspan: 5, class: 'muted', text: 'No one is signed in.' }))]));
  $('activity-plays').tBodies[0].replaceChildren(...(a.plays.length ? a.plays.map((p) => el('tr', {},
    el('td', { text: when(p.at) }),
    el('td', { text: p.user }),
    el('td', {}, el('strong', { text: p.title }), el('div', { class: 'muted small', text: [p.artist, p.album].filter(Boolean).join(' — ') })),
    el('td', { class: 'num', title: p.counted ? 'Counted as a play' : 'Not long enough to count as a play', text: `${clock(p.heard)}${p.duration_ms ? ` of ${duration(p.duration_ms)}` : ''}${p.counted ? ' ✓' : ''}` }),
  )) : [el('tr', {}, el('td', { colspan: 4, class: 'muted', text: 'Nothing played yet.' }))]));
  // Kept up to date while it is open.
  activityTimer = setTimeout(() => {
    if ($('settings').open && !document.querySelector('#settings [data-panel="activity"]').hidden) drawActivity();
  }, 10000);
}

/// "2 minutes ago", "just now".
function ago(secs) {
  const d = Math.max(0, Date.now() / 1000 - secs);
  if (d < 90) return 'just now';
  if (d < 3600) return `${Math.round(d / 60)} minutes ago`;
  if (d < 86400) return `${Math.round(d / 3600)} hours ago`;
  return when(secs);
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
  'user-added': 'Person added',
  'user-changed': 'Permissions changed',
  'user-removed': 'Person removed',
  imported: 'Imported',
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
  $('acct-name').textContent = a.user.name;
  $('acct-username').value = a.user.name;
  $('acct-may').textContent = mayText(a.user);
  $('acct-activity').replaceChildren(...(a.activity.length ? a.activity.map((x) => el('li', { class: BAD.has(x.what) ? 'bad' : '' },
    el('span', { text: when(x.at) }),
    el('span', { text: WHAT[x.what] ?? x.what }),
    el('span', { class: 'muted', text: [who.me().admin && x.who, x.detail, x.ip, x.agent && device(x.agent)].filter(Boolean).join(' · ') }))) : [el('li', { text: 'Nothing yet.' })]));
}

/// "may add music and fix the library", in words.
function mayText(u) {
  if (u.admin) return 'an admin: may do everything';
  const may = [u.add_music && 'add music', u.fix_library && 'fix the library'].filter(Boolean);
  return may.length ? `may ${may.join(' and ')}` : 'may listen and keep playlists';
}

// ---- Editing tab (whoever may fix the library; admins change it) -----------

/// Every smart playlist: shown in the sidebar or not, its rules, and
/// for the built-in ones their usual rules again.
async function drawOneCopy() {
  try {
    const o = await api('settings/one-copy');
    $('set-one-copy').checked = o.on;
    $('one-copy-msg').className = 'muted small';
    $('one-copy-msg').textContent = `${n(o.songs_with_copies)} songs have another copy; on, ${n(o.left_out)} of them are left out of the song list.`;
  } catch (e) {
    $('one-copy-msg').textContent = e.message;
  }
}

async function drawSmart() {
  drawOneCopy();
  await pl.load();
  const msg = $('smartlists-msg');
  const act = async (work, done) => {
    msg.textContent = '';
    try {
      await work();
      if (done) msg.textContent = done;
    } catch (e) { msg.textContent = e.message; }
    drawSmart();
  };
  const rows = pl.everything().filter((p) => p.kind === 'smart').map((p) => {
    const show = el('input', { type: 'checkbox', checked: !p.hidden, 'aria-label': `Show ${p.name} in the sidebar` });
    show.addEventListener('change', () => act(() => api(`playlists/${p.id}`, { method: 'PUT', body: JSON.stringify({ hidden: !show.checked }) })));
    const edit = el('button', { type: 'button', class: 'quiet', text: 'Edit rules…' });
    edit.addEventListener('click', async () => {
      await pl.editSmart(p.id);
      $('smart').addEventListener('close', () => drawSmart(), { once: true });
    });
    const actions = el('td', { class: 'actions' }, edit);
    if (p.starter) {
      const back = el('button', { type: 'button', class: 'quiet', text: 'Back to the default', title: 'The rules it came with' });
      back.addEventListener('click', async () => {
        if (await confirmBox(`Give “${p.name}” its usual rules back?`, 'Back to the default', { danger: false, note: 'Your own rules for it are replaced.' })) {
          act(() => api(`playlists/${p.id}/default`, { method: 'POST' }), `“${p.name}” has its usual rules again.`);
        }
      });
      actions.append(back);
    }
    return el('tr', {},
      el('td', { text: [...p.path, p.name].join(' › ') }),
      el('td', { class: 'num', text: count(p.count, 'song') }),
      el('td', { class: 'show' }, show),
      actions);
  });
  $('smartlists').tBodies[0].replaceChildren(...rows);
}

async function drawEditing() {
  $('set-info-edits').checked = info.editFirst();
  $('set-reveal-saved').checked = info.revealAfterSave();
  const box = $('set-keep-originals');
  box.disabled = !who.may('admin');
  try {
    box.checked = (await api('settings/tags')).keep_originals;
  } catch (e) {
    $('set-keep-msg').textContent = e.message;
  }
}

function setupEditing() {
  $('set-info-edits').addEventListener('change', (e) => info.setEditFirst(e.target.checked));
  $('set-reveal-saved').addEventListener('change', (e) => info.setRevealAfterSave(e.target.checked));
  $('set-keep-originals').addEventListener('change', async (e) => {
    const on = e.target.checked;
    try {
      await api('settings/tags', { method: 'PUT', body: JSON.stringify({ keep_originals: on }) });
      $('set-keep-msg').className = 'small ok';
      $('set-keep-msg').textContent = on ? '✓ Originals are kept from the next edit on.' : '✓ Originals are no longer kept.';
    } catch (err) {
      e.target.checked = !on;
      $('set-keep-msg').className = 'small';
      $('set-keep-msg').textContent = err.message;
    }
  });
}

// ---- Users tab (admins) ----------------------------------------------------

async function drawUsers() {
  let got;
  try {
    got = await api('users');
  } catch (e) {
    $('users-msg').textContent = e.message;
    return;
  }
  const say = (text, ok = false) => { $('users-msg').textContent = text; $('users-msg').className = ok ? 'small ok' : 'small'; };
  $('users-list').replaceChildren(...got.users.map((u) => {
    const box = (field, label) => {
      const b = el('input', { type: 'checkbox', 'aria-label': `${label} for ${u.name}` });
      b.checked = u[field];
      // An admin may do everything: the other two follow.
      if (field !== 'admin' && u.admin) b.disabled = true;
      b.addEventListener('change', async () => {
        try {
          await api(`users/${u.id}`, { method: 'PUT', body: JSON.stringify({ [field]: b.checked }) });
          say(`✓ ${u.name}: changed.`, true);
          drawUsers();
        } catch (e) {
          b.checked = !b.checked;
          say(e.message);
        }
      });
      return el('td', {}, b);
    };
    const rename = el('button', { type: 'button', class: 'quiet', text: 'Rename…' });
    rename.addEventListener('click', () => renamePerson(u, say));
    const reset = el('button', { type: 'button', class: 'quiet', text: 'New password…' });
    reset.addEventListener('click', () => newPassword(u, say));
    const remove = el('button', { type: 'button', class: 'quiet', text: 'Remove…' });
    remove.disabled = u.id === who.me().id;
    if (remove.disabled) remove.title = 'You cannot remove yourself';
    remove.addEventListener('click', async () => {
      const ok = await confirmBox(`Remove ${u.name}?`, 'Remove', {
        note: 'Their playlists, ratings, play counts and queue are deleted with them, and their devices are signed out. The music is not touched.',
        danger: true,
      });
      if (!ok) return;
      try {
        await api(`users/${u.id}`, { method: 'DELETE' });
        say(`✓ ${u.name} removed.`, true);
      } catch (e) {
        say(e.message);
      }
      drawUsers();
    });
    const you = u.id === who.me().id ? ' (you)' : '';
    return el('tr', {},
      el('td', {}, el('strong', { text: u.name }), you, u.has_password ? '' : el('div', { class: 'muted small', text: 'no password yet' })),
      box('add_music', 'May add music'), box('fix_library', 'May fix the library'), box('admin', 'Admin'),
      el('td', { class: 'actions' }, rename, reset, remove));
  }));
}

/// Renames someone: an inline form in the message line. They sign in
/// with the new name from then on.
function renamePerson(u, say) {
  const input = el('input', { type: 'text', value: u.name, maxLength: 40, required: true, spellcheck: false, 'aria-label': `New name for ${u.name}` });
  const go = el('button', { type: 'submit', text: 'Rename' });
  const cancel = el('button', { type: 'button', class: 'quiet', text: 'Cancel' });
  const form = el('form', { class: 'row' }, el('span', { text: `New name for ${u.name}:` }), input, go, cancel);
  cancel.addEventListener('click', () => $('users-msg').replaceChildren());
  form.addEventListener('submit', async (e) => {
    e.preventDefault();
    try {
      const done = await api(`users/${u.id}`, { method: 'PUT', body: JSON.stringify({ name: input.value.trim() }) });
      say(`✓ ${u.name} is now ${done.name}; they sign in with that name.`, true);
      if (u.id === who.me().id) who.me().name = done.name;
      drawUsers();
    } catch (err) {
      say(err.message);
    }
  });
  $('users-msg').className = 'small';
  $('users-msg').replaceChildren(form);
  input.select();
}

/// Sets someone's password: an inline form in the message line.
function newPassword(u, say) {
  const input = el('input', { type: 'password', autocomplete: 'new-password', minLength: 10, required: true, 'aria-label': `New password for ${u.name}` });
  const go = el('button', { type: 'submit', text: 'Set' });
  const cancel = el('button', { type: 'button', class: 'quiet', text: 'Cancel' });
  const form = el('form', { class: 'row' }, el('span', { text: `New password for ${u.name}:` }), input, go, cancel);
  cancel.addEventListener('click', () => $('users-msg').replaceChildren());
  form.addEventListener('submit', async (e) => {
    e.preventDefault();
    try {
      await api(`users/${u.id}/password`, { method: 'POST', body: JSON.stringify({ password: input.value }) });
      say(`✓ ${u.name}'s password is set; their devices were signed out.`, true);
    } catch (err) {
      say(err.message);
    }
  });
  $('users-msg').className = 'small';
  $('users-msg').replaceChildren(form);
  input.focus();
}

async function addUser(e) {
  e.preventDefault();
  const body = {
    name: $('users-name').value.trim(),
    password: $('users-password').value,
    add_music: $('users-add-music').checked,
    fix_library: $('users-fix').checked,
    admin: $('users-admin').checked,
  };
  try {
    const u = await api('users', { method: 'POST', body: JSON.stringify(body) });
    $('users-add').reset();
    $('users-msg').className = 'small ok';
    $('users-msg').textContent = `✓ Added ${u.name}. They sign in with that name and password.`;
  } catch (err) {
    $('users-msg').className = 'small';
    $('users-msg').textContent = err.message;
  }
  drawUsers();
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
  if (tabber.current() === 'users') drawUsers();
  $('settings').querySelector(`[role="tab"][aria-selected="true"]`)?.focus();
}

// ---- Backups tab --------------------------------------------------------

const KINDS = { manual: 'made here', daily: 'daily', 'before-upgrade': 'before an upgrade', 'before-restore': 'replaced by a restore' };
const megabytes = (b) => (b >= 1e9 ? `${(b / 1e9).toFixed(1)} GB` : `${Math.max(1, Math.round(b / 1e6))} MB`);

async function drawBackups() {
  if (!who.may('admin')) return;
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
      if (tab === 'users') drawUsers();
      if (tab === 'activity') drawActivity();
      if (tab === 'editing') drawEditing();
      if (tab === 'smartlists') drawSmart();
    },
  });
  $('users-add').addEventListener('submit', addUser);
  setupEditing();
  $('activity-who').addEventListener('change', () => drawActivity());
  $('set-one-copy').addEventListener('change', async (e) => {
    try {
      await api('settings/one-copy', { method: 'PUT', body: JSON.stringify({ on: e.target.checked }) });
      changedHook?.();
    } catch (err) {
      e.target.checked = !e.target.checked;
      $('one-copy-msg').textContent = err.message;
    }
  });
  // Without backups, that tab holds only your own export.
  if (!who.may('admin')) $('tab-backups').textContent = 'Export';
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
