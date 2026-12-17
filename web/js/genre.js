// The genre box in the edit windows: a list of the genres already in the
// library, so the same one is chosen again, and "New genre…" for another.
// A new one typed with another case ("rock") is saved as the library has
// it ("Rock").

import { api, el } from './api.js';

const NEW = '\u0000new';
const MIXED = '\u0000mixed';

let cache = null; // { at, list }

/// The library's genres (asked again after a minute, or after `forget`).
async function known() {
  if (!cache || Date.now() - cache.at > 60_000) {
    const list = await api('genres').catch(() => []);
    cache = { at: Date.now(), list: list.map((g) => g.name) };
  }
  return cache.list;
}

export function forget() {
  cache = null;
}

/// A genre box holding `value`; `mixed`: the songs differ (kept unless
/// another is chosen). Reads like an input: `.value`, and an `input` event
/// on every change; `.keep` is true while Mixed is chosen.
export async function picker(value, { mixed = false } = {}) {
  const list = await known();
  const now = (value ?? '').trim();
  const select = el('select', { 'aria-label': 'Genre' });
  const typed = el('input', { type: 'text', spellcheck: false, placeholder: 'The new genre', hidden: true, 'aria-label': 'New genre' });
  if (mixed) select.append(el('option', { value: MIXED, text: 'Mixed: keep each song’s' }));
  select.append(el('option', { value: '', text: '(none)' }));
  // This song's own spelling, if the library writes it another way.
  if (now && !list.includes(now)) select.append(el('option', { value: now, text: `${now} (as in this file)` }));
  for (const g of list) select.append(el('option', { value: g, text: g }));
  select.append(el('option', { value: NEW, text: 'New genre…' }));
  select.value = mixed ? MIXED : now;
  const box = el('span', { class: 'genre-pick' }, select, typed);
  const changed = () => box.dispatchEvent(new Event('input', { bubbles: true }));
  select.addEventListener('change', () => {
    typed.hidden = select.value !== NEW;
    if (!typed.hidden) typed.focus();
    changed();
  });
  // The select's own input event would say "changed" before `typed` shows.
  select.addEventListener('input', (e) => e.stopPropagation());
  typed.addEventListener('input', (e) => { e.stopPropagation(); changed(); });
  Object.defineProperties(box, {
    value: {
      get() {
        if (select.value === MIXED) return '';
        if (select.value !== NEW) return select.value;
        const t = typed.value.trim();
        return list.find((g) => g.toLowerCase() === t.toLowerCase()) ?? t;
      },
    },
    keep: { get: () => select.value === MIXED },
  });
  box.focus = () => select.focus();
  return box;
}
