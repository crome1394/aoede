// Tabs inside a dialog: buttons with role="tab" and data-tab, panels with
// data-panel. Arrow keys move between tabs, as screen readers expect.

export function tabs(root, { onChange, initial } = {}) {
  const list = [...root.querySelectorAll('[role="tab"]')];
  const panels = [...root.querySelectorAll('[data-panel]')];
  function show(name, focus = false) {
    const tab = list.find((t) => t.dataset.tab === name) ?? list[0];
    for (const t of list) {
      const on = t === tab;
      t.setAttribute('aria-selected', on);
      t.tabIndex = on ? 0 : -1;
    }
    for (const p of panels) p.hidden = p.dataset.panel !== tab.dataset.tab;
    if (focus) tab.focus();
    onChange?.(tab.dataset.tab);
  }
  for (const t of list) {
    t.addEventListener('click', () => show(t.dataset.tab));
    t.addEventListener('keydown', (e) => {
      const i = list.indexOf(t);
      const to = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: list.length - 1 }[e.key];
      if (to == null) return;
      e.preventDefault();
      e.stopPropagation();
      show(list[(to + list.length) % list.length].dataset.tab, true);
    });
  }
  show(initial ?? list[0].dataset.tab);
  return { show, current: () => list.find((t) => t.getAttribute('aria-selected') === 'true')?.dataset.tab };
}
