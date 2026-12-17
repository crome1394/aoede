// The song list. Only the rows on screen exist in the page; the rest are
// fetched from the server a page at a time as you scroll, so a list of
// 150,000 songs scrolls as smoothly as one of 20.

import { duration, el } from './api.js';
import { ago } from './marks.js';

const GUESSED = "From the file name: the file's tags have none";

const PAGE = 200;

const TRACKS = 'application/x-aoede-tracks';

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
];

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

export const DEFAULT_COLUMNS = ['starred', 'track_no', 'title', 'duration_ms', 'artist', 'album', 'genre', 'year', 'rating', 'plays'];
/// Columns that came after a person may have chosen theirs: shown once.
export const NEW_COLUMNS = { 2: ['starred', 'rating', 'plays'] };

export class TrackList {
  // fetchPage(offset, limit) → { total, seconds, rows }
  constructor(root, { fetchPage, columns, widths, sort, desc, onSort, onColumns, onWidths, onCount, onActivate, onMark, onMenu, onRemove, canReorder, onReorder }) {
    this.fetchPage = fetchPage;
    Object.assign(this, { onSort, onColumns, onWidths, onCount, onActivate, onMark, onMenu, onRemove, canReorder, onReorder });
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
    this.body.addEventListener('scroll', () => this.render());
    new ResizeObserver(() => this.render()).observe(this.body);
    this.body.addEventListener('keydown', (e) => this.key(e));
    this.rowsEl.addEventListener('mousedown', (e) => {
      const twice = this.secondClick(e);
      this.click(e);
      if (twice) this.activateOnce();
    });
    this.rowsEl.addEventListener('click', (e) => this.mark(e));
    this.rowsEl.addEventListener('contextmenu', (e) => {
      const row = e.target.closest('.tl-row');
      if (!row || !this.onMenu) return;
      e.preventDefault();
      this.select(Number(row.dataset.i), false);
      this.onMenu(this.row(this.selected), this.selected, e.clientX, e.clientY);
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
    this.pages = new Map();
    this.total = null;
    this.selected = -1;
    this.body.scrollTop = 0;
    this.load(0);
  }

  /// Fetch the rows again where they are (a song moved or was removed),
  /// keeping the scroll position and selection.
  reload() {
    this.generation += 1;
    this.pages = new Map();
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
      const cell = el('div', { text: c.label + arrow, class: `${c.num ? 'num' : ''} ${arrow ? 'sorted' : ''}`, title: `${c.title ? `${c.title}. ` : ''}Click to sort; right-click to choose columns` });
      cell.append(this.grip(key, cell));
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

  /// The handle on a heading's right edge: drag to size the column,
  /// double-click to give it back its usual size.
  grip(key, cell) {
    const grip = el('span', { class: 'grip', title: 'Drag to resize; double-click for the usual width' });
    grip.addEventListener('pointerdown', (e) => {
      e.preventDefault();
      e.stopPropagation();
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
    for (const c of COLUMNS.filter((x) => !x.auto)) {
      const box = el('input', { type: 'checkbox', checked: this.columns.includes(c.key), disabled: c.key === 'title' });
      box.addEventListener('change', () => {
        this.columns = box.checked
          ? COLUMNS.map((x) => x.key).filter((k) => k === c.key || this.columns.includes(k))
          : this.columns.filter((k) => k !== c.key);
        this.onColumns(this.columns);
        this.drawHead();
        this.render(true);
      });
      menu.append(el('label', {}, box, ` ${c.label}`));
    }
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

  async load(page) {
    if (this.pages.has(page)) return;
    const generation = this.generation;
    this.pages.set(page, null); // being fetched
    try {
      const res = await this.fetchPage(page * PAGE, PAGE);
      if (generation !== this.generation) return;
      this.pages.set(page, res.rows);
      if (this.total !== res.total) {
        this.total = res.total;
        this.onCount(res.total, res.seconds);
      }
      this.render(true);
    } catch (e) {
      if (generation === this.generation) this.pages.delete(page);
      console.error(e);
    }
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
    for (let p = Math.floor(first / PAGE); p <= Math.floor(Math.max(first, last - 1) / PAGE); p++) this.load(p);
    if (this.total === 0) {
      this.rowsEl.replaceChildren(el('div', { class: 'tl-empty', text: 'No songs here.' }));
      return;
    }
    const template = this.template();
    const cols = this.columns.map((k) => COLUMNS.find((c) => c.key === k));
    const rows = [];
    for (let i = first; i < last; i++) {
      const r = this.row(i);
      const div = el('div', { class: `tl-row${r ? '' : ' loading'}${i === this.selected ? ' sel' : ''}${r && r.id === this.playing ? ' playing' : ''}`, role: 'row' });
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

  select(i, reveal = true) {
    if (!this.total) return;
    this.selected = Math.max(0, Math.min(this.total - 1, i));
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
    if (row) this.select(Number(row.dataset.i), false);
  }

  /// A click on a heart or a star.
  mark(e) {
    const act = e.target.closest('[data-act]');
    const row = e.target.closest('.tl-row');
    const r = row && this.row(Number(row.dataset.i));
    if (!act || !r) return;
    if (act.dataset.act === 'love') this.onMark?.(r, { starred: !r.starred });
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
    if (e.key in moves) this.select((this.selected < 0 ? -1 : this.selected) + moves[e.key]);
    else if (e.key === 'Home') this.select(0);
    else if (e.key === 'End') this.select(this.total - 1);
    else if (e.key === 'Enter') this.activate(e.shiftKey ? 'next' : 'play');
    else if (e.key === '+') this.activate('add');
    else if (e.key === 'Delete' && this.onRemove && this.row(this.selected)) this.onRemove(this.row(this.selected), this.selected);
    else if ((e.key === 'ContextMenu' || (e.shiftKey && e.key === 'F10')) && this.onMenu && this.row(this.selected)) {
      const row = this.rowsEl.querySelector('.tl-row.sel');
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
      e.dataTransfer.setData(TRACKS, JSON.stringify([r.id]));
      e.dataTransfer.setData('text/plain', `${r.artist ? `${r.artist} - ` : ''}${r.title}`);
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
      this.onReorder?.(JSON.parse(e.dataTransfer.getData(TRACKS)), to);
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
