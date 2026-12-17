// Windows that can be moved: drag a dialog by its heading (its .dialog-head,
// or else its first title) or by its empty edge. Where it was put is kept
// while the page is open, and pulled back if the window shrinks.
// Double-clicking the heading puts it back in the middle.

const spots = new Map();
const HANDLE = '.dialog-head, h2, h3';

function place(d, x, y) {
  const r = d.getBoundingClientRect();
  // Keep at least a corner of it on screen.
  const left = Math.max(-r.width + 120, Math.min(window.innerWidth - 120, x));
  const top = Math.max(0, Math.min(window.innerHeight - 48, y));
  Object.assign(d.style, { margin: '0', left: `${left}px`, top: `${top}px`, right: 'auto', bottom: 'auto' });
  spots.set(d, { x: left, y: top });
}

function reset(d) {
  spots.delete(d);
  Object.assign(d.style, { margin: '', left: '', top: '', right: '', bottom: '' });
}

/// Where a press on `d` may start a move: its heading, or the dialog's own
/// edge (inside it: a press on the dimmed page around it also lands on it).
function grips(d, e) {
  if (e.target.closest('button, input, select, textarea, a, label, [contenteditable], ul, ol, table')) return false;
  const r = d.getBoundingClientRect();
  if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom) return false;
  if (e.target === d) return true;
  const handle = e.target.closest(HANDLE);
  return !!handle && d.contains(handle) && handle.closest('dialog') === d;
}

/// Lets `d` be moved.
export function movable(d) {
  for (const h of d.querySelectorAll(HANDLE)) h.classList.add('handle');
  d.addEventListener('pointerdown', (e) => {
    if (e.button !== 0 || !grips(d, e)) return;
    const r = d.getBoundingClientRect();
    const dx = e.clientX - r.left;
    const dy = e.clientY - r.top;
    d.setPointerCapture(e.pointerId);
    const move = (m) => place(d, m.clientX - dx, m.clientY - dy);
    const up = () => {
      d.removeEventListener('pointermove', move);
      d.removeEventListener('pointerup', up);
      d.removeEventListener('pointercancel', up);
    };
    d.addEventListener('pointermove', move);
    d.addEventListener('pointerup', up);
    d.addEventListener('pointercancel', up);
    e.preventDefault();
  });
  d.addEventListener('dblclick', (e) => { if (grips(d, e)) reset(d); });
  // Opened again: where it was last put.
  new MutationObserver(() => {
    const s = spots.get(d);
    if (d.open && s) requestAnimationFrame(() => place(d, s.x, s.y));
  }).observe(d, { attributes: true, attributeFilter: ['open'] });
}

/// Every window on the page, now and any added later.
export function all() {
  const seen = new WeakSet();
  const add = () => {
    for (const d of document.querySelectorAll('dialog')) {
      if (!seen.has(d)) {
        seen.add(d);
        movable(d);
      }
    }
  };
  add();
  new MutationObserver(add).observe(document.body, { childList: true, subtree: true });
}

window.addEventListener('resize', () => {
  for (const [d, s] of spots) if (d.open) place(d, s.x, s.y);
});
