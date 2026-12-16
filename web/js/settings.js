// The settings window. Everything here belongs to this browser (kept in
// localStorage), so a phone and a desktop can each look their own way.

import { el } from './api.js';
import { tabs } from './tabs.js';
import * as player from './player.js';

const $ = (id) => document.getElementById(id);
const look = window.AoedeLook;
let tabber;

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
  chips($('set-seekbar'), [['wave', 'Waveform'], ['plain', 'Plain bar']], player.seekbar(), (kind) => { player.setSeekbar(kind); draw(); });
  $('set-saver').checked = player.saver();
}

export function open() {
  draw();
  $('settings').showModal();
  $('settings').querySelector(`[role="tab"][aria-selected="true"]`)?.focus();
}

export function setup() {
  tabber = tabs($('settings'), {
    initial: localStorage.getItem('aoede.settings-tab'),
    onChange: (tab) => localStorage.setItem('aoede.settings-tab', tab),
  });
  $('settings-button').addEventListener('click', open);
  $('set-saver').addEventListener('change', (e) => player.setSaver(e.target.checked));
  return tabber;
}
