// Go to (Ctrl+K): jump to All music, a library, a playlist or a Manage
// page by typing part of its name; the song list then has the keyboard.

import { el } from './api.js';

const $ = (id) => document.getElementById(id);

let places = () => [];

/// `list()` gives the places: [{ name, where, go() }], in sidebar order.
export function setup(list) {
  places = list;
  const input = $('goto-filter');
  input.addEventListener('input', draw);
  input.addEventListener('keydown', (e) => {
    const items = [...$('goto-list').children];
    let i = items.findIndex((li) => li.classList.contains('sel'));
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      i = Math.max(0, Math.min(items.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1)));
      items.forEach((li, j) => li.classList.toggle('sel', j === i));
      items[i]?.scrollIntoView({ block: 'nearest' });
    } else if (e.key === 'Enter') {
      e.preventDefault();
      items[i]?.click();
    }
  });
}

export function open() {
  $('goto-filter').value = '';
  draw();
  $('goto').showModal();
  $('goto-filter').focus();
}

function draw() {
  const words = $('goto-filter').value.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const found = places().filter((p) => words.every((w) => `${p.name} ${p.where}`.toLowerCase().includes(w)));
  $('goto-list').replaceChildren(...found.map((p) => {
    const li = el('li', {}, el('span', { text: p.name }), el('span', { class: 'n', text: p.where }));
    li.addEventListener('click', () => { $('goto').close(); p.go(); });
    li.addEventListener('mousemove', () => {
      for (const o of $('goto-list').children) o.classList.toggle('sel', o === li);
    });
    return li;
  }));
  if (!found.length) $('goto-list').append(el('li', { class: 'muted', text: 'Nothing by that name' }));
  else $('goto-list').firstElementChild.classList.add('sel');
}
