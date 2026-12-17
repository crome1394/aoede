// Talking to the server.

/// Every request carries `x-aoede`, which another site's page cannot add:
/// the server refuses changes without it. A 401 means the session has
/// ended (signed out elsewhere, or the password changed): the page then
/// asks for the password again.
export async function api(path, options = {}) {
  const headers = { 'x-aoede': '1', ...(options.body ? { 'content-type': 'application/json' } : {}) };
  const res = await fetch(`api/${path}`, { ...options, headers });
  const body = res.status === 204 ? null : await res.json().catch(() => null);
  if (res.status === 401 && !options.signingIn) dispatchEvent(new Event('aoede-signed-out'));
  if (!res.ok) {
    const e = new Error(body?.error ?? res.statusText);
    e.status = res.status;
    e.body = body;
    throw e;
  }
  return body;
}

/// A query string from an object, leaving out undefined and null values
/// (an empty string is kept: it means "has no value").
export function query(params) {
  const q = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null) q.set(k, v);
  }
  return q.toString();
}

export const n = (x) => x.toLocaleString();

/// "1 song", "2 songs".
export const count = (x, one, many = `${one}s`) => `${n(x)} ${x === 1 ? one : many}`;

export function duration(ms) {
  if (ms == null) return '';
  const s = Math.round(ms / 1000);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = String(s % 60).padStart(2, '0');
  return h ? `${h}:${String(m).padStart(2, '0')}:${sec}` : `${m}:${sec}`;
}

export function longDuration(seconds) {
  if (seconds >= 86400) return `${(seconds / 86400).toFixed(1)} days`;
  if (seconds >= 3600) return `${(seconds / 3600).toFixed(1)} hours`;
  const m = Math.round(seconds / 60);
  return m === 1 ? '1 minute' : `${m} minutes`;
}

/// Scrolls `container` just enough to show `child`. Unlike scrollIntoView it
/// never moves anything else, such as the whole page.
export function reveal(container, child) {
  if (!child) return;
  const top = child.offsetTop - container.offsetTop;
  if (top < container.scrollTop) container.scrollTop = top;
  else if (top + child.offsetHeight > container.scrollTop + container.clientHeight) {
    container.scrollTop = top + child.offsetHeight - container.clientHeight;
  }
}

export function el(tag, attrs = {}, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === 'class') e.className = v;
    else if (k === 'text') e.textContent = v;
    else if (k.startsWith('data-') || k.startsWith('aria-')) e.setAttribute(k, v);
    else e[k] = v;
  }
  e.append(...children);
  return e;
}
