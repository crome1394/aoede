// The eye beside a library: open when it shows in All music, crossed out
// when this person has hidden it. Clicking it switches.

import { api, el } from './api.js';

const SVG = 'http://www.w3.org/2000/svg';

function icon(hidden) {
  const svg = document.createElementNS(SVG, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('aria-hidden', 'true');
  svg.classList.add('eye-icon');
  const paths = hidden
    ? ['M3 3l18 18', 'M10.6 5.1A10.4 10.4 0 0 1 12 5c5 0 9 4.5 10 7-.4 1-1.3 2.4-2.6 3.7M6.6 6.6C4.3 8 2.6 10.2 2 12c1 2.5 5 7 10 7 1.9 0 3.6-.6 5.1-1.5', 'M9.9 9.9a3 3 0 0 0 4.2 4.2']
    : ['M2 12c1-2.5 5-7 10-7s9 4.5 10 7c-1 2.5-5 7-10 7S3 14.5 2 12z', 'M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z'];
  for (const d of paths) {
    const p = document.createElementNS(SVG, 'path');
    p.setAttribute('d', d);
    svg.append(p);
  }
  return svg;
}

/// A button for library `l` ({ id, name, hidden }).
export function eye(l) {
  const say = (h) => (h ? `${l.name} is hidden from All music: click to show it` : `${l.name} shows in All music: click to hide it`);
  const b = el('button', { type: 'button', class: `eye${l.hidden ? ' off' : ''}`, title: say(l.hidden), 'aria-label': say(l.hidden), 'aria-pressed': String(!l.hidden) });
  b.append(icon(l.hidden));
  b.addEventListener('click', async (e) => {
    e.stopPropagation();
    b.disabled = true;
    try {
      await api(`libraries/${l.id}/hidden`, { method: 'PUT', body: JSON.stringify({ hidden: !l.hidden }) });
      document.dispatchEvent(new CustomEvent('aoede:libraries', { detail: { id: l.id, hidden: !l.hidden } }));
    } finally {
      b.disabled = false;
    }
  });
  return b;
}
