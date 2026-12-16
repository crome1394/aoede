// A right-click menu: a list of actions at the pointer, worked with the
// mouse or the keyboard (arrows, Enter, Esc). Also opened from the keyboard
// with the Menu key or Shift+F10, at the selected row.

import { el } from './api.js';

let open = null;

/// items: [{ label, action, disabled, danger }] or '-' for a line.
export function menu(x, y, items) {
  close();
  const box = el('div', { class: 'menu', role: 'menu' });
  const buttons = [];
  for (const item of items) {
    if (item === '-') {
      box.append(el('hr'));
      continue;
    }
    if (!item) continue;
    const b = el('button', { type: 'button', role: 'menuitem', class: [item.danger && 'danger', item.current && 'current'].filter(Boolean).join(' '), text: item.label, disabled: !!item.disabled });
    if (item.hint) b.title = item.hint;
    b.addEventListener('click', () => {
      close();
      item.action();
    });
    box.append(b);
    if (!item.disabled) buttons.push(b);
  }
  document.body.append(box);
  // Kept on screen.
  const r = box.getBoundingClientRect();
  box.style.left = `${Math.max(4, Math.min(x, innerWidth - r.width - 4))}px`;
  box.style.top = `${Math.max(4, Math.min(y, innerHeight - r.height - 4))}px`;
  const back = document.activeElement;
  box.addEventListener('keydown', (e) => {
    const i = buttons.indexOf(document.activeElement);
    if (e.key === 'ArrowDown') buttons[(i + 1) % buttons.length]?.focus();
    else if (e.key === 'ArrowUp') buttons[(i - 1 + buttons.length) % buttons.length]?.focus();
    else if (e.key === 'Escape' || e.key === 'Tab') {
      close();
      back?.focus?.();
    } else return;
    e.preventDefault();
    e.stopPropagation();
  });
  const outside = (e) => { if (!box.contains(e.target)) close(); };
  setTimeout(() => document.addEventListener('mousedown', outside));
  open = { box, outside };
  // Opens on the current item (a long list of chapters scrolls to it).
  const current = buttons.find((b) => b.classList.contains('current')) ?? buttons[0];
  current?.focus();
  current?.scrollIntoView({ block: 'nearest' });
}

export function close() {
  if (!open) return;
  open.box.remove();
  document.removeEventListener('mousedown', open.outside);
  open = null;
}

/// Where to open a menu for an element (keyboard use).
export function at(element) {
  const r = element.getBoundingClientRect();
  return [r.left + 24, r.top + r.height];
}
