// The song list. Only the rows on screen exist in the page; the rest are
// fetched from the server a page at a time as you scroll, so a list of
// 150,000 songs scrolls as smoothly as one of 20. A fast fling does not
// ask for every page it passes: pages next to ones already shown load at
// once, others once the scrolling settles, and pages scrolled past before
// they arrived are cancelled.

import { duration, el } from './api.js';
import { ago } from './marks.js';

const GUESSED = "From the file name: the file's tags have none";

const PAGE = 200;
// How long scrolling must pause before pages far from those loaded are fetched.
const SETTLE = 150;
// A page that could not be fetched is tried again this much later.
const RETRY = 1500;

const TRACKS = 'application/x-aoede-tracks';

/// Songs being dragged when not all of them are loaded: the drag carries
/// "selection" and a drop asks this for their ids.
export const dragging = { ids: null };

/// What a dragged column heading carries.
const COLUMN = 'application/x-aoede-column';

export const COLUMNS = [
  // Only in a plain playlist's view: its order.
  { key: 'position', label: '№', width: '3.2rem', sort: 'position', num: true, auto: true, title: "The playlist's order", show: (r, i, list) => (list.sort === 'position' ? i + 1 : '') },
  { key: 'track_no', label: '#', width: '3.2rem', sort: 'album', num: true, show: (r) => r.track_no ?? '' },
  { key: 'title', label: 'Title', width: 'minmax(10rem, 3fr)', sort: 'title', guess: 1, show: (r) => r.title },
  { key: 'duration_ms', label: 'Time', width: '5.5rem', sort: 'time', num: true, show: (r) => duration(r.duration_ms) },
  { key: 'artist', label: 'Artist', width: 'minmax(8rem, 2fr)', sort: 'artist', guess: 2, show: (r) => r.artist },
  { key: 'album', label: 'Album', width: 'minmax(8rem, 2fr)', sort: 'album', guess: 4, show: (r) => r.album },
  { key: 'album_artist', label: 'Album artist', width: 'minmax(8rem, 1.5fr)', sort: 'artist', show: (r) => r.album_artist },
  { key: 'genre', label: 'Genre', width: 'minmax(5rem, 1fr)', sort: 'genre', show: (r) => r.genre },
  { key: 'year', label: 'Year', width: '4rem', sort: 'year', num: true, show: (r) => r.year ?? '' },
  { key: 'disc_no', label: 'Disc', width: '3.2rem', sort: 'album', num: true, show: (r) => r.disc_no ?? '' },
  { key: 'format', label: 'Format', width: '5rem', sort: 'format', show: (r) => r.format },
  { key: 'bitrate', label: 'Bit rate', width: '5.5rem', sort: 'format', num: true, show: (r) => (r.bitrate ? `${r.bitrate} kbps` : '') },
  { key: 'added', label: 'Added', width: '7rem', sort: 'added', show: (r) => new Date(r.added * 1000).toLocaleDateString() },
  { key: 'path', label: 'File', width: 'minmax(10rem, 2fr)', sort: null, show: (r) => r.path },
  { key: 'starred', label: '♥', width: '2rem', sort: 'starred', cell: loveCell, title: 'Loved (L)' },
  { key: 'rating', label: 'Rating', width: '6.2rem', sort: 'rating', cell: ratingCell, title: 'Rating (1–5, 0 clears)' },
  { key: 'plays', label: 'Plays', width: '4rem', sort: 'plays', num: true, show: (r) => r.plays || '' },
  { key: 'last_played', label: 'Last played', width: '7rem', sort: 'played', show: (r) => ago(r.last_played) },
  { key: 'better', label: 'Better copy', width: '7.5rem', sort: 'better', cell: betterCell, title: 'A clearly better-sounding copy of the song is elsewhere in the library (click to go to it)' },
];

/// "FLAC 24/96", "320k MP3": how a copy sounds, in short.
export function qualityText(q) {
  const f = (q.format || '').toUpperCase();
  if (['FLAC', 'ALAC', 'WAV', 'AIFF', 'APE', 'WAVPACK'].includes(f)) {
    const deep = (q.bit_depth ?? 16) > 16 || (q.sample_rate ?? 44100) > 48000;
    return deep ? `${f} ${q.bit_depth ?? '?'}/${Math.round((q.sample_rate ?? 0) / 1000)}` : f;
  }
  return q.bitrate ? `${q.bitrate}k ${f}` : f;
}

function betterCell(r) {
  if (!r.better) return el('div');
  return el('div', { class: 'better', text: `▲ ${qualityText(r.better)}`, 'data-act': 'better', title: `A better copy is in the library (${qualityText(r.better)}, this one ${qualityText(r)}): click to go to it` });
}

function loveCell(r) {
  return el('div', { class: `love${r.starred ? ' on' : ''}`, text: '♥', 'data-act': 'love', title: r.starred ? 'Loved: click to unlove' : 'Love' });
}

function ratingCell(r) {
  const cell = el('div', { class: 'rating', title: 'Click a star to rate; the same star again clears' });
  for (let n = 1; n <= 5; n++) {
    cell.append(el('span', { text: '★', class: n <= (r.rating ?? 0) ? '' : 'off', 'data-act': 'rate', 'data-n': n }));
  }
  return cell;
}

export const DEFAULT_COLUMNS = ['starred', 'track_no', 'title', 'duration_ms', 'artist', 'album', 'genre', 'year', 'rating', 'plays', 'better'];
/// Columns that came after a person may have chosen theirs: shown once.
export const NEW_COLUMNS = { 2: ['starred', 'rating', 'plays'], 3: ['better'] };

export class TrackList {
  // fetchPage(offset, limit, { signal, count }) → { total, seconds, rows };
  // total and seconds come only when count is true.
  constructor(root, { fetchPage, fetchIds, columns, widths, sort, desc, onSort, onColumns, onWidths, onCount, onActivate, onMark, onBetter, onMenu, onRemove, canReorder, onReorder }) {
    this.fetchPage = fetchPage;
    // Every song's id, in the list's order: for selections not all loaded.
    this.fetchIds = fetchIds;
    // The songs chosen: sorted, separate [first, last] index ranges.
    // `selected` is the one the keys move from (and acts alone).
    this.ranges = [];
    this.anchor = -1;
    Object.assign(this, { onSort, onColumns, onWidths, onCount, onActivate, onMark, onBetter, onMenu, onRemove, canReorder, onReorder });
    this.widths = { ...(widths ?? {}) }; // column key → pixels, for columns dragged to a size
    this.columns = columns;
    this.sort = sort;
    this.desc = desc;
    this.head = el('div', { class: 'tl-head', role: 'row' });
    this.body = el('div', { class: 'tl-body', tabIndex: 0, role: 'grid', 'aria-label': 'Songs' });
    this.spacer = el('div');
    this.rowsEl = el('div', { class: 'tl-rows' });
    this.body.append(this.spacer, this.rowsEl);
    root.replaceChildren(this.head, this.body);
    this.body.addEventListener('scroll', () => {
      // The headings scroll sideways with the rows.
      if (this.head.scrollLeft !== this.body.scrollLeft) this.head.scrollLeft = this.body.scrollLeft;
      this.render();
      this.scrolledAt = performance.now();
    });
    new ResizeObserver(() => {
      // Room for the rows' scroll bar, so the headings can scroll as far as the rows.
      this.head.style.paddingRight = `${this.body.offsetWidth - this.body.clientWidth}px`;
      this.head.scrollLeft = this.body.scrollLeft;
      this.render();
    }).observe(this.body);
    this.body.addEventListener('keydown', (e) => this.key(e));
    this.rowsEl.addEventListener('mousedown', (e) => {
      const twice = this.secondClick(e);
      this.click(e);
      if (twice) this.activateOnce();
    });
    this.rowsEl.addEventListener('click', (e) => {
      // A plain click on one of several chosen songs, not a drag: just it.
      if (this.pendingOnly != null && !e.shiftKey && !e.ctrlKey && !e.metaKey) this.select(this.pendingOnly, false);
      this.pendingOnly = null;
      this.mark(e);
    });
    this.rowsEl.addEventListener('contextmenu', (e) => {
      const row = e.target.closest('.tl-row');
      if (!row || !this.onMenu) return;
      e.preventDefault();
      const i = Number(row.dataset.i);
      if (!this.isSel(i)) this.select(i, false);
      else this.selected = i;
      this.onMenu(this.row(i), i, e.clientX, e.clientY);
    });
    this.dragging();
    // The browser's own double-click is lost when the first click redraws
    // the row (selecting it); secondClick catches those.
    this.rowsEl.addEventListener('dblclick', (e) => { if (!e.target.closest('[data-act]')) this.activateOnce(); });
    this.head.addEventListener('contextmenu', (e) => this.columnsMenu(e));
    this.drawHead();
    this.reset();
  }

  /// Forget everything loaded and start again from the top (new filter).
  reset() {
    this.generation = (this.generation ?? 0) + 1;
    this.forget();
    this.total = null;
    this.selected = -1;
    this.ranges = [];
    this.anchor = -1;
    this.body.scrollTop = 0;
    this.load(0);
  }

  /// Fetch the rows again where they are (a song moved or was removed),
  /// keeping the scroll position and selection.
  reload() {
    this.generation += 1;
    this.forget();
    this.render(true);
  }

  get rowHeight() {
    return parseFloat(getComputedStyle(this.body).getPropertyValue('--row')) || 28;
  }

  template() {
    return this.columns.map((k) => (this.widths[k] ? `${this.widths[k]}px` : COLUMNS.find((c) => c.key === k).width)).join(' ');
  }

  drawHead() {
    this.head.style.gridTemplateColumns = this.template();
    this.head.replaceChildren(...this.columns.map((key) => {
      const c = COLUMNS.find((x) => x.key === key);
      const arrow = c.sort && c.sort === this.sort ? (this.desc ? ' ▾' : ' ▴') : '';
      const cell = el('div', { text: c.label + arrow, class: `${c.num ? 'num' : ''} ${arrow ? 'sorted' : ''}`, title: `${c.title ? `${c.title}. ` : ''}Click to sort; drag to move; right-click to choose columns` });
      cell.append(this.grip(key, cell));
      if (!c.auto) this.movable(key, cell);
      if (c.sort) {
        cell.addEventListener('click', (e) => {
          if (e.target.classList.contains('grip') || this.justResized) return;
          this.desc = c.sort === this.sort ? !this.desc : false;
          this.sort = c.sort;
          this.drawHead();
          this.onSort(this.sort, this.desc);
          this.reset();
        });
      }
      return cell;
    }));
  }

  /// A heading dragged onto another goes before or after it (whichever
  /// half it is dropped on).
  movable(key, cell) {
    cell.draggable = true;
    cell.dataset.key = key;
    const side = (e) => {
      const r = cell.getBoundingClientRect();
      return e.clientX < r.left + r.width / 2 ? 'before' : 'after';
    };
    const clear = () => { for (const h of this.head.children) h.classList.remove('col-before', 'col-after', 'col-moving'); };
    cell.addEventListener('dragstart', (e) => {
      // Pressed on the edge: that sizes the column, it does not move it.
      if (this.sizing) { e.preventDefault(); return; }
      e.dataTransfer.setData(COLUMN, key);
      e.dataTransfer.effectAllowed = 'move';
      cell.classList.add('col-moving');
    });
    cell.addEventListener('dragend', clear);
    cell.addEventListener('dragover', (e) => {
      if (!e.dataTransfer.types.includes(COLUMN)) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = 'move';
      const s = side(e);
      for (const h of this.head.children) if (h !== cell) h.classList.remove('col-before', 'col-after');
      cell.classList.toggle('col-before', s === 'before');
      cell.classList.toggle('col-after', s === 'after');
    });
    cell.addEventListener('dragleave', (e) => { if (!cell.contains(e.relatedTarget)) cell.classList.remove('col-before', 'col-after'); });
    cell.addEventListener('drop', (e) => {
      const from = e.dataTransfer.getData(COLUMN);
      e.preventDefault();
      clear();
      if (from && from !== key) this.moveColumn(from, key, side(e));
    });
  }

  /// Puts column `from` before or after column `to`; kept like a choice of
  /// columns.
  moveColumn(from, to, where) {
    const rest = this.columns.filter((k) => k !== from);
    const at = rest.indexOf(to) + (where === 'after' ? 1 : 0);
    rest.splice(at, 0, from);
    this.columns = rest;
    this.onColumns(this.columns);
    this.drawHead();
    this.render(true);
  }

  /// The handle on a heading's right edge: drag to size the column,
  /// double-click to give it back its usual size.
  grip(key, cell) {
    const grip = el('span', { class: 'grip', title: 'Drag to resize; double-click for the usual width' });
    const sizing = (e) => {
      e.stopPropagation();
      this.sizing = true;
      addEventListener('pointerup', () => { this.sizing = false; }, { once: true, capture: true });
    };
    grip.addEventListener('mousedown', sizing);
    grip.addEventListener('pointerdown', (e) => {
      e.preventDefault();
      sizing(e);
      grip.setPointerCapture(e.pointerId);
      const start = e.clientX;
      const from = cell.getBoundingClientRect().width;
      const move = (ev) => {
        this.widths[key] = Math.max(28, Math.round(from + ev.clientX - start));
        this.applyWidths();
      };
      const up = () => {
        grip.removeEventListener('pointermove', move);
        grip.removeEventListener('pointerup', up);
        this.onWidths?.(this.widths);
        // The click that ends a drag must not sort.
        this.justResized = true;
        setTimeout(() => { this.justResized = false; });
      };
      grip.addEventListener('pointermove', move);
      grip.addEventListener('pointerup', up);
    });
    grip.addEventListener('dblclick', (e) => {
      e.stopPropagation();
      delete this.widths[key];
      this.applyWidths();
      this.onWidths?.(this.widths);
    });
    return grip;
  }

  /// New column sizes, without drawing the rows again.
  applyWidths() {
    const t = this.template();
    this.head.style.gridTemplateColumns = t;
    for (const row of this.rowsEl.children) row.style.gridTemplateColumns = t;
  }

  columnsMenu(e) {
    e.preventDefault();
    document.querySelector('.columns-menu')?.remove();
    const menu = el('div', { class: 'columns-menu' });
    const redo = () => {
      this.onColumns(this.columns);
      this.drawHead();
      this.render(true);
      menu.remove();
      this.columnsMenu({ preventDefault() {}, clientX: parseFloat(menu.style.left), clientY: parseFloat(menu.style.top) });
    };
    // The usual order: as new lists show them, then the rest.
    const usualOrder = [...DEFAULT_COLUMNS, ...COLUMNS.map((x) => x.key).filter((k) => !DEFAULT_COLUMNS.includes(k))];
    // Shown in the list's order, then those not shown; ◂ ▸ move one.
    const shown = this.columns.filter((k) => !COLUMNS.find((x) => x.key === k)?.auto);
    const order = [...shown, ...COLUMNS.filter((x) => !x.auto && !shown.includes(x.key)).map((x) => x.key)];
    for (const key of order) {
      const c = COLUMNS.find((x) => x.key === key);
      const on = this.columns.includes(key);
      const box = el('input', { type: 'checkbox', checked: on, disabled: key === 'title' });
      box.addEventListener('change', () => {
        // A column shown again goes back where it usually is.
        this.columns = box.checked
          ? (() => { const keys = [...this.columns]; const usual = usualOrder; const after = usual.slice(0, usual.indexOf(key)).reverse().find((k) => keys.includes(k)); keys.splice(after ? keys.indexOf(after) + 1 : keys.findIndex((k) => !COLUMNS.find((x) => x.key === k)?.auto), 0, key); return keys; })()
          : this.columns.filter((k) => k !== key);
        redo();
      });
      const row = el('div', { class: 'col-row' }, el('label', {}, box, ` ${c.label}`));
      if (on) {
        const i = shown.indexOf(key);
        const step = (by, label, title) => {
          const b = el('button', { type: 'button', class: 'quiet tiny', text: label, title, disabled: i + by < 0 || i + by >= shown.length });
          b.addEventListener('click', () => { this.moveColumn(key, shown[i + by], by < 0 ? 'before' : 'after'); redo(); });
          return b;
        };
        row.append(step(-1, '◂', `Move ${c.label} left`), step(1, '▸', `Move ${c.label} right`));
      }
      menu.append(row);
    }
    const usual = el('button', { type: 'button', class: 'quiet tiny', text: 'Usual order', title: 'The columns shown, in their usual order' });
    usual.addEventListener('click', () => {
      const auto = this.columns.filter((k) => COLUMNS.find((x) => x.key === k)?.auto);
      this.columns = [...auto, ...usualOrder.filter((k) => shown.includes(k))];
      redo();
    });
    menu.append(el('div', { class: 'col-foot' }, usual));
    menu.style.left = `${e.clientX}px`;
    menu.style.top = `${e.clientY}px`;
    document.body.append(menu);
    const close = (ev) => {
      if (!menu.contains(ev.target)) {
        menu.remove();
        document.removeEventListener('mousedown', close);
      }
    };
    setTimeout(() => document.addEventListener('mousedown', close));
  }

  /// Drops every page, cancelling those on their way; the next page
  /// fetched counts the songs again.
  forget() {
    for (const c of this.fetching?.values() ?? []) c.abort();
    clearTimeout(this.settleTimer);
    this.pages = new Map();
    this.fetching = new Map();
    this.counted = false;
  }

  async load(page) {
    if (this.pages.has(page)) return;
    const generation = this.generation;
    const control = new AbortController();
    this.pages.set(page, null); // being fetched
    this.fetching.set(page, control);
    try {
      const res = await this.fetchPage(page * PAGE, PAGE, { signal: control.signal, count: !this.counted });
      if (generation !== this.generation || control.signal.aborted) return;
      this.pages.set(page, res.rows);
      if (res.total != null) {
        this.counted = true;
        if (this.total !== res.total) {
          this.total = res.total;
          this.onCount(res.total, res.seconds);
        }
      }
      this.render(true);
    } catch (e) {
      if (generation !== this.generation || control.signal.aborted) return;
      this.pages.delete(page);
      console.error(e);
      // Try again if it is still on screen.
      setTimeout(() => { if (generation === this.generation) this.render(true); }, RETRY);
    } finally {
      if (this.fetching.get(page) === control) this.fetching.delete(page);
    }
  }

  /// Fetches the pages from `lo` to `hi`: at once those next to a page
  /// already here (scrolling along), the rest when scrolling pauses.
  /// Pages on their way that are no longer near the view are cancelled.
  want(lo, hi) {
    for (const [page, control] of this.fetching) {
      if (page < lo - 1 || page > hi + 1) {
        control.abort();
        this.fetching.delete(page);
        this.pages.delete(page);
      }
    }
    const here = (p) => Array.isArray(this.pages.get(p));
    let later = false;
    for (let p = lo; p <= hi; p++) {
      if (this.pages.has(p)) continue;
      if (this.total == null || here(p - 1) || here(p + 1) || !this.scrolling()) this.load(p);
      else later = true;
    }
    clearTimeout(this.settleTimer);
    if (later) this.settleTimer = setTimeout(() => this.render(true), SETTLE);
  }

  /// Whether the list scrolled a moment ago (and so may still be moving).
  scrolling() {
    return performance.now() - (this.scrolledAt ?? 0) < SETTLE;
  }

  row(i) {
    return this.pages.get(Math.floor(i / PAGE))?.[i % PAGE];
  }

  render(force = false) {
    if (this.total == null) return;
    const h = this.rowHeight;
    this.spacer.style.height = `${this.total * h}px`;
    const first = Math.max(0, Math.floor(this.body.scrollTop / h) - 5);
    const last = Math.min(this.total, Math.ceil((this.body.scrollTop + this.body.clientHeight) / h) + 5);
    if (!force && first === this.first && last === this.last) return;
    this.first = first;
    this.last = last;
    this.want(Math.floor(first / PAGE), Math.floor(Math.max(first, last - 1) / PAGE));
    if (this.total === 0) {
      this.rowsEl.replaceChildren(el('div', { class: 'tl-empty', text: 'No songs here.' }));
      return;
    }
    const template = this.template();
    const cols = this.columns.map((k) => COLUMNS.find((c) => c.key === k));
    const rows = [];
    for (let i = first; i < last; i++) {
      const r = this.row(i);
      const div = el('div', { class: `tl-row${r ? '' : ' loading'}${this.isSel(i) ? ' sel' : ''}${i === this.selected ? ' cur' : ''}${r && r.id === this.playing ? ' playing' : ''}`, role: 'row' });
      div.dataset.i = i;
      div.draggable = !!r;
      div.style.gridTemplateColumns = template;
      for (const c of cols) {
        // Names from the file name, not its tags, look different.
        const guessed = r && c.guess && (r.guessed & c.guess);
        if (r && c.cell) {
          div.append(c.cell(r));
          continue;
        }
        const cell = el('div', { text: r ? String(c.show(r, i, this)) : '·', class: `${c.num ? 'num' : ''}${guessed ? ' guessed' : ''}` });
        if (guessed) cell.title = GUESSED;
        // Damaged files are flagged, never hidden (see Library health).
        if (r?.damaged && c.key === 'title') {
          cell.prepend(el('span', { class: 'damaged', text: '⚠ ' }));
          cell.title = `Damaged: ${r.damaged}`;
        }
        if (r && r.id === this.playing && c.key === 'title') cell.prepend(el('span', { class: 'now-mark', 'aria-label': 'Playing: ' }));
        div.append(cell);
      }
      rows.push(div);
    }
    // Keeps even/odd striping steady while scrolling.
    if (first % 2) rows.unshift(el('div', { hidden: true }));
    this.rowsEl.style.transform = `translateY(${first * h}px)`;
    this.rowsEl.replaceChildren(...rows);
  }

  /// Whether the song at `i` is chosen.
  isSel(i) {
    return this.ranges.some(([a, b]) => i >= a && i <= b);
  }

  /// How many songs are chosen.
  get chosen() {
    return this.ranges.reduce((n, [a, b]) => n + b - a + 1, 0);
  }

  setRanges(ranges) {
    const sorted = ranges.filter(([a, b]) => a <= b).sort((x, y) => x[0] - y[0]);
    const out = [];
    for (const [a, b] of sorted) {
      const last = out[out.length - 1];
      if (last && a <= last[1] + 1) last[1] = Math.max(last[1], b);
      else out.push([a, b]);
    }
    this.ranges = out;
  }

  /// Every song in the list chosen (Ctrl+A).
  selectAll() {
    if (!this.total) return;
    this.setRanges([[0, this.total - 1]]);
    if (this.selected < 0) this.selected = 0;
    this.render(true);
  }

  /// The chosen songs' ids, in the list's order; asks for every id when
  /// some of them are not loaded.
  async selectedIds() {
    const ids = [];
    for (const [a, b] of this.ranges) {
      for (let i = a; i <= b; i++) {
        const r = this.row(i);
        if (!r) {
          const all = await this.fetchIds();
          return this.ranges.flatMap(([x, y]) => all.slice(x, y + 1));
        }
        ids.push(r.id);
      }
    }
    return ids;
  }

  /// The chosen songs that are loaded (all of them, unless many).
  selectedRows() {
    const out = [];
    for (const [a, b] of this.ranges) for (let i = a; i <= b; i++) if (this.row(i)) out.push(this.row(i));
    return out;
  }

  /// `how`: 'only' this song; 'extend' from the anchor to it (Shift);
  /// 'toggle' it in or out (Ctrl or ⌘).
  select(i, reveal = true, how = 'only') {
    if (!this.total) return;
    i = Math.max(0, Math.min(this.total - 1, i));
    if (how === 'extend') {
      if (this.anchor < 0) this.anchor = this.selected < 0 ? i : this.selected;
      this.setRanges([[Math.min(this.anchor, i), Math.max(this.anchor, i)]]);
    } else if (how === 'toggle') {
      if (this.isSel(i)) this.setRanges(this.ranges.flatMap(([a, b]) => (i < a || i > b ? [[a, b]] : [[a, i - 1], [i + 1, b]])));
      else this.setRanges([...this.ranges, [i, i]]);
      this.anchor = i;
    } else {
      this.ranges = [[i, i]];
      this.anchor = i;
    }
    this.selected = i;
    if (reveal) {
      const h = this.rowHeight;
      const top = this.selected * h;
      if (top < this.body.scrollTop) this.body.scrollTop = top;
      else if (top + h > this.body.scrollTop + this.body.clientHeight) this.body.scrollTop = top + h - this.body.clientHeight;
    }
    this.render(true);
  }

  click(e) {
    const row = e.target.closest('.tl-row');
    this.pendingOnly = null;
    if (!row) return;
    const i = Number(row.dataset.i);
    if (e.button === 2 && this.isSel(i)) return;
    if (e.shiftKey || e.ctrlKey || e.metaKey) {
      // Not the browser's text selection; the list keeps the keys.
      e.preventDefault();
      this.body.focus();
      this.select(i, false, e.shiftKey ? 'extend' : 'toggle');
    } else if (this.isSel(i) && this.chosen > 1) {
      // Kept for dragging them all; a click without a drag chooses it alone.
      this.pendingOnly = i;
      this.selected = i;
    } else {
      this.select(i, false);
    }
  }

  /// A click on a heart or a star.
  mark(e) {
    const act = e.target.closest('[data-act]');
    const row = e.target.closest('.tl-row');
    const r = row && this.row(Number(row.dataset.i));
    if (!act || !r) return;
    if (act.dataset.act === 'love') this.onMark?.(r, { starred: !r.starred });
    else if (act.dataset.act === 'better') this.onBetter?.(r);
    else {
      const n = Number(act.dataset.n);
      this.onMark?.(r, { rating: r.rating === n ? 0 : n });
    }
  }

  /// Changes loaded rows of these songs (a rating, a play counted).
  update(ids, patch) {
    let changed = false;
    for (const rows of this.pages.values()) {
      for (const r of rows ?? []) {
        if (ids.includes(r.id)) {
          Object.assign(r, typeof patch === 'function' ? patch(r) : patch);
          changed = true;
        }
      }
    }
    if (changed) this.render(true);
  }

  /// Whether this mouse press is the second of a double-click on one row.
  secondClick(e) {
    const row = e.target.closest('.tl-row');
    if (e.button !== 0 || !row || e.target.closest('[data-act]') || e.shiftKey || e.ctrlKey || e.metaKey) {
      this.lastPress = null;
      return false;
    }
    const now = performance.now();
    const i = Number(row.dataset.i);
    const twice = this.lastPress?.i === i && now - this.lastPress.at < 450;
    this.lastPress = twice ? null : { i, at: now };
    return twice;
  }

  /// Plays the selected song, once however the double-click was noticed.
  activateOnce() {
    const now = performance.now();
    if (now - (this.activated ?? -1e9) < 600) return;
    this.activated = now;
    this.activate();
  }

  activate(how = 'play') {
    const r = this.row(this.selected);
    if (r) this.onActivate?.(r, this.selected, how);
  }

  /// Marks the row of the song that is playing.
  showPlaying(id) {
    this.playing = id;
    this.render(true);
  }

  /// The playing row shows ▶ while it plays, ❚❚ while paused.
  showPaused(paused) {
    this.paused = paused;
    this.rowsEl.classList.toggle('paused', paused);
  }

  key(e) {
    if (this.moveKey(e)) {
      e.preventDefault();
      return;
    }
    const page = Math.max(1, Math.floor(this.body.clientHeight / this.rowHeight) - 1);
    const moves = {
      ArrowDown: 1, j: 1, ArrowUp: -1, k: -1, PageDown: page, PageUp: -page,
    };
    const how = e.shiftKey ? 'extend' : 'only';
    if (e.key in moves) this.select((this.selected < 0 ? -1 : this.selected) + moves[e.key], true, how);
    else if (e.key === 'Home') this.select(0, true, how);
    else if (e.key === 'End') this.select(this.total - 1, true, how);
    else if ((e.ctrlKey || e.metaKey) && (e.key === 'a' || e.key === 'A')) this.selectAll();
    else if (e.key === 'Enter') this.activate(e.shiftKey ? 'next' : 'play');
    else if (e.key === '+') this.activate('add');
    else if (e.key === 'Delete' && this.onRemove && this.row(this.selected)) this.onRemove(this.row(this.selected), this.selected);
    else if ((e.key === 'ContextMenu' || (e.shiftKey && e.key === 'F10')) && this.onMenu && this.row(this.selected)) {
      const row = this.rowsEl.querySelector('.tl-row.cur');
      const box = (row ?? this.body).getBoundingClientRect();
      this.onMenu(this.row(this.selected), this.selected, box.left + 40, box.bottom);
    } else return;
    e.preventDefault();
  }

  /// Rows drag out as songs (to a playlist in the sidebar), and, in a
  /// playlist shown in its own order, to a new place in it.
  dragging() {
    let over = null;
    const clear = () => {
      over?.classList.remove('drop-before', 'drop-after');
      over = null;
    };
    this.rowsEl.addEventListener('dragstart', (e) => {
      const row = e.target.closest('.tl-row');
      const r = row && this.row(Number(row.dataset.i));
      if (!r) return;
      // Already selected on mouse-down; drawing the rows again now would
      // take away the row being dragged, which ends the drag.
      this.pendingOnly = null;
      const i = Number(row.dataset.i);
      const many = this.isSel(i) && this.chosen > 1;
      const loaded = many ? this.selectedRows() : [r];
      if (loaded.length === (many ? this.chosen : 1)) {
        dragging.ids = null;
        e.dataTransfer.setData(TRACKS, JSON.stringify(loaded.map((x) => x.id)));
      } else {
        dragging.ids = this.selectedIds();
        e.dataTransfer.setData(TRACKS, '"selection"');
      }
      e.dataTransfer.setData('text/plain', many ? `${this.chosen} songs` : `${r.artist ? `${r.artist} - ` : ''}${r.title}`);
      e.dataTransfer.effectAllowed = 'copyMove';
    });
    this.rowsEl.addEventListener('dragover', (e) => {
      if (!e.dataTransfer.types.includes(TRACKS) || !this.canReorder?.()) return;
      const row = e.target.closest('.tl-row');
      if (!row) return;
      e.preventDefault();
      const after = e.offsetY > row.offsetHeight / 2 || e.clientY > row.getBoundingClientRect().top + row.offsetHeight / 2;
      if (over !== row) clear();
      over = row;
      row.classList.toggle('drop-before', !after);
      row.classList.toggle('drop-after', after);
    });
    this.rowsEl.addEventListener('dragleave', (e) => { if (!this.rowsEl.contains(e.relatedTarget)) clear(); });
    this.rowsEl.addEventListener('drop', (e) => {
      if (!over) return;
      e.preventDefault();
      const to = Number(over.dataset.i) + (over.classList.contains('drop-after') ? 1 : 0);
      clear();
      const ids = JSON.parse(e.dataTransfer.getData(TRACKS));
      if (ids === 'selection') dragging.ids?.then((all) => this.onReorder?.(all, to));
      else this.onReorder?.(ids, to);
    });
    this.rowsEl.addEventListener('dragend', clear);
  }

  /// Alt+↑/↓ in a playlist shown in its own order.
  moveKey(e) {
    if (!e.altKey || !(e.key === 'ArrowUp' || e.key === 'ArrowDown') || !this.canReorder?.()) return false;
    const r = this.row(this.selected);
    if (!r) return true;
    const to = e.key === 'ArrowUp' ? this.selected - 1 : this.selected + 2;
    if (to < 0 || to > this.total) return true;
    this.onReorder?.([r.id], to, e.key === 'ArrowUp' ? -1 : 1);
    return true;
  }

  focus() {
    this.body.focus();
    if (this.selected < 0) this.select(0);
  }
}
