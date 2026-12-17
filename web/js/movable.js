// Windows that can be moved: drag a dialog by its heading. Where it was put
// is kept while the page is open, and pulled back if the window shrinks.

const spots = new Map();

function place(d, x, y) {
  const r = d.getBoundingClientRect();
  // Keep at least the heading on screen.
  const left = Math.max(-r.width + 120, Math.min(window.innerWidth - 120, x));
  const top = Math.max(0, Math.min(window.innerHeight - 48, y));
  Object.assign(d.style, { margin: '0', left: `${left}px`, top: `${top}px`, right: 'auto', bottom: 'auto' });
  spots.set(d.id, { x: left, y: top });
}

/// Lets `d` be dragged by `handle` (its heading, by default).
export function movable(d, handle = d.querySelector('.dialog-head')) {
  if (!handle) return;
  handle.classList.add('handle');
  handle.title ||= 'Drag to move this window; double-click to put it back';
  handle.addEventListener('pointerdown', (e) => {
    if (e.button !== 0 || e.target.closest('button, input, select, textarea, a')) return;
    const r = d.getBoundingClientRect();
    const dx = e.clientX - r.left;
    const dy = e.clientY - r.top;
    handle.setPointerCapture(e.pointerId);
    const move = (m) => place(d, m.clientX - dx, m.clientY - dy);
    const up = () => {
      handle.removeEventListener('pointermove', move);
      handle.removeEventListener('pointerup', up);
      handle.removeEventListener('pointercancel', up);
    };
    handle.addEventListener('pointermove', move);
    handle.addEventListener('pointerup', up);
    handle.addEventListener('pointercancel', up);
    e.preventDefault();
  });
  handle.addEventListener('dblclick', () => {
    spots.delete(d.id);
    Object.assign(d.style, { margin: '', left: '', top: '', right: '', bottom: '' });
  });
  // Opened again: where it was last put.
  new MutationObserver(() => {
    const s = spots.get(d.id);
    if (d.open && s) requestAnimationFrame(() => place(d, s.x, s.y));
  }).observe(d, { attributes: true, attributeFilter: ['open'] });
}

window.addEventListener('resize', () => {
  for (const id of spots.keys()) {
    const d = document.getElementById(id);
    if (d?.open) place(d, spots.get(id).x, spots.get(id).y);
  }
});
