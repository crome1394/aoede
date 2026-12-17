// Touch screens. Phones do not reliably turn two taps into a double-click,
// which is how songs and albums are opened and played; this does, for any
// element, and drops the browser's own when it sends one as well.

const TAPS_MS = 400;   // the most between the two taps
const NEAR_PX = 24;    // how far apart they may land
let last = null;       // { at, x, y } of the last tap
let made = 0;          // when a double-click was last made here

export function setup() {
  document.addEventListener('pointerup', (e) => {
    if (e.pointerType !== 'touch') return;
    const now = performance.now();
    // Where, not which element: the first tap may redraw what it lands on
    // (selecting a song redraws its row).
    if (last && now - last.at < TAPS_MS && Math.hypot(e.clientX - last.x, e.clientY - last.y) < NEAR_PX) {
      last = null;
      made = now;
      const { clientX, clientY } = e;
      // After the second tap's click, as a mouse double-click comes.
      setTimeout(() => (document.elementFromPoint(clientX, clientY) ?? e.target).dispatchEvent(new MouseEvent('dblclick', {
        bubbles: true, cancelable: true, clientX, clientY, view: window,
      })));
      return;
    }
    last = { at: now, x: e.clientX, y: e.clientY };
  }, true);
  document.addEventListener('dblclick', (e) => {
    if (e.isTrusted && performance.now() - made < 700) e.stopPropagation();
  }, true);
}
