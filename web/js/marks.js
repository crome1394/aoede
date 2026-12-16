// Loving and rating songs, from anywhere in the page. A change is announced
// with an `aoede-track` event, so every place showing the song (list,
// player, info window) can update itself.

import { api } from './api.js';

export function announce(ids, patch) {
  dispatchEvent(new CustomEvent('aoede-track', { detail: { ids, patch } }));
}

export async function love(ids, on) {
  await api('tracks/star', { method: 'PUT', body: JSON.stringify({ ids, on }) });
  announce(ids, { starred: on });
}

/// 1–5 stars; 0 clears.
export async function rate(ids, rating) {
  await api('tracks/rating', { method: 'PUT', body: JSON.stringify({ ids, rating }) });
  announce(ids, { rating: rating || null });
}

/// Calls `f(patch)` for changes to the song `id()`.
export function follow(id, f) {
  addEventListener('aoede-track', (e) => {
    if (e.detail.ids.includes(id())) f(e.detail.patch);
  });
}

export const stars = (rating) => '★'.repeat(rating ?? 0) + '☆'.repeat(5 - (rating ?? 0));

/// "3 days ago", "2026-03-04".
export function ago(secs) {
  if (!secs) return '';
  const s = Date.now() / 1000 - secs;
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  if (s < 7 * 86400) return `${Math.floor(s / 86400)} d ago`;
  return new Date(secs * 1000).toLocaleDateString();
}
