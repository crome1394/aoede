// Colors and layout, applied before the page is drawn so it never flashes
// the wrong theme. A plain script (not a module), loaded in <head>.
//
// The palettes are the ones in the FreshRSS Android app: each has a light
// and a dark version, chosen by the theme (system, light, dark). The
// "glass" ones come from the Quickshell bar presets: an accent, an alert
// color and a dark tint, from which the rest is worked out the same way
// as there, with an accent glow behind see-through panels.

(() => {
  const KEY = 'aoede.look';
  const hex = (n) => `#${n.toString(16).padStart(6, '0')}`;
  const rgb = (h) => [0, 2, 4].map((i) => parseInt(h.slice(1 + i, 3 + i), 16));
  const toHex = (c) => `#${c.map((v) => Math.round(Math.max(0, Math.min(255, v))).toString(16).padStart(2, '0')).join('')}`;
  const mix = (a, b, t) => toHex(rgb(a).map((v, i) => v + (rgb(b)[i] - v) * t));
  const luminance = (h) => {
    const [r, g, b] = rgb(h).map((v) => {
      const s = v / 255;
      return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const contrast = (a, b) => {
    const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
    return (x + 0.05) / (y + 0.05);
  };
  const readableOn = (c, bg, darken) => {
    for (let i = 0; i < 20 && contrast(c, bg) < 4.5; i++) c = mix(c, darken ? '#000000' : '#ffffff', 0.08);
    return c;
  };

  // Swatch fields as in FreshRSS: background, surface, surfaceVariant,
  // onSurface, muted, primary, onPrimary, primaryContainer,
  // onPrimaryContainer, error, outline.
  const sw = (bg, surface, variant, on, muted, primary, onPrimary, container, onContainer, error, outline) =>
    ({ bg, surface, variant, on, muted, primary, onPrimary, container, onContainer, error, outline });

  function quickshell(accent, alert, tint, dark, fg, mutedFg) {
    if (dark) {
      const surface = mix(mix(tint, '#ffffff', 0.05), accent, 0.03);
      const variant = mix(mix(tint, '#ffffff', 0.11), accent, 0.06);
      const on = fg ?? mix('#f2f2f4', accent, 0.06);
      const muted = mutedFg ?? readableOn(mix(on, surface, 0.38), surface, false);
      return sw(tint, surface, variant, on, muted, readableOn(accent, surface, false), tint,
        mix(variant, accent, 0.28), on, alert, mix(variant, on, 0.25));
    }
    const surface = mix('#ffffff', accent, 0.025);
    const bg = mix('#ffffff', accent, 0.07);
    const variant = mix('#ffffff', accent, 0.14);
    let on = mix(tint, '#000000', 0.2);
    if (contrast(on, surface) < 7) on = '#15171c';
    return sw(bg, surface, variant, on, readableOn(mix(on, surface, 0.4), surface, true), readableOn(accent, surface, true),
      '#ffffff', mix('#ffffff', accent, 0.24), on, readableOn(alert, surface, true), mix(variant, on, 0.3));
  }

  const fixed = (d, l) => (dark) => (dark ? d : l);
  const glass = (accent, alert, tint, fg, muted) => (dark) => quickshell(hex(accent), hex(alert), hex(tint), dark, fg && hex(fg), muted && hex(muted));

  const PALETTES = {
    aoede: { label: 'Aoede', swatch: null },
    liquid_amber: { label: 'Liquid amber', glass: true, swatch: glass(0xfbbf24, 0xfb7185, 0x17120a) },
    liquid_glass: { label: 'Liquid glass', glass: true, swatch: glass(0x00f0e0, 0xff3d8a, 0x0a0f1a) },
    liquid_ice: { label: 'Liquid ice', glass: true, swatch: glass(0x7dd3fc, 0xa5b4fc, 0x0a121f) },
    ink: { label: 'Ink', glass: true, swatch: glass(0xe4c58a, 0xd4a0a0, 0x0d0b0a) },
    solid_dark: {
      label: 'Solid dark',
      swatch: (dark) => {
        const s = quickshell('#00c4f5', '#e85d6f', '#000000', dark, dark ? '#ececee' : null, dark ? '#b0b0b2' : null);
        return dark ? { ...s, surface: '#121214', variant: '#1e1e21' } : s;
      },
    },
    deep_ocean: { label: 'Deep ocean', glass: true, swatch: glass(0x3db8c9, 0xe06c75, 0x0b1219, 0xe6f0fa, 0x8fa3b8) },
    tokyo_night: {
      label: 'Tokyo Night',
      swatch: fixed(
        sw('#1a1b26', '#1f2335', '#2f334d', '#c0caf5', '#9aa5ce', '#7aa2f7', '#1a1b26', '#3d59a1', '#dde4ff', '#f7768e', '#565f89'),
        sw('#e1e2e7', '#f2f3f7', '#d5d6db', '#343b58', '#4e5579', '#2e7de9', '#ffffff', '#c8d7f5', '#1f3a73', '#c64343', '#8990b3')),
    },
    catppuccin: {
      label: 'Catppuccin',
      swatch: fixed(
        sw('#1e1e2e', '#24243a', '#313244', '#cdd6f4', '#a6adc8', '#cba6f7', '#1e1e2e', '#45475a', '#f5e0dc', '#f38ba8', '#6c7086'),
        sw('#eff1f5', '#ffffff', '#dce0e8', '#4c4f69', '#5c5f77', '#8839ef', '#ffffff', '#e6d8fb', '#3b1470', '#d20f39', '#9ca0b0')),
    },
    nord: {
      label: 'Nord',
      swatch: fixed(
        sw('#2e3440', '#3b4252', '#434c5e', '#eceff4', '#d8dee9', '#88c0d0', '#2e3440', '#5e81ac', '#eceff4', '#bf616a', '#4c566a'),
        sw('#e5e9f0', '#eceff4', '#d8dee9', '#2e3440', '#4c566a', '#5e81ac', '#ffffff', '#cad7e8', '#2e3440', '#a5424b', '#9aa4b6')),
    },
    gruvbox: {
      label: 'Gruvbox',
      swatch: fixed(
        sw('#282828', '#32302f', '#3c3836', '#ebdbb2', '#bdae93', '#fabd2f', '#282828', '#504945', '#fbf1c7', '#fb4934', '#665c54'),
        sw('#f2e5bc', '#fbf1c7', '#ebdbb2', '#3c3836', '#665c54', '#af3a03', '#fbf1c7', '#f4d7a8', '#3c1e05', '#9d0006', '#a89984')),
    },
    rose_pine: {
      label: 'Rosé Pine',
      swatch: fixed(
        sw('#191724', '#1f1d2e', '#26233a', '#e0def4', '#908caa', '#ebbcba', '#191724', '#403d52', '#e0def4', '#eb6f92', '#6e6a86'),
        sw('#faf4ed', '#fffaf3', '#f2e9e1', '#575279', '#6e6a86', '#b4637a', '#fffaf3', '#f0d9dd', '#4a2030', '#b4637a', '#9893a5')),
    },
    solarized: {
      label: 'Solarized',
      swatch: fixed(
        sw('#002b36', '#073642', '#0e4452', '#eee8d5', '#93a1a1', '#268bd2', '#fdf6e3', '#0b4f6c', '#eee8d5', '#dc322f', '#586e75'),
        sw('#eee8d5', '#fdf6e3', '#e4ddc8', '#073642', '#586e75', '#1a6fa8', '#fdf6e3', '#d3e4ee', '#073642', '#c0262a', '#93a1a1')),
    },
  };

  // Aoede's own plum and pink, as in app.css.
  const AOEDE = {
    light: { bg: '#fbf7fa', panel: '#ffffff', side: '#f4edf2', fg: '#2a1324', muted: '#7a6474', line: '#eadde6', accent: '#be185d', 'on-accent': '#ffffff', select: '#fbe3ef', 'select-fg': '#2a1324', warn: '#b45309' },
    dark: { bg: '#1c0a17', panel: '#22101d', side: '#1a0914', fg: '#f6e9f1', muted: '#b39aab', line: '#3d1c33', accent: '#f9a8d4', 'on-accent': '#3b0d2c', select: '#5b1a43', 'select-fg': '#ffffff', warn: '#fbbf24' },
  };

  /// The page's color variables for a palette.
  function colors(id, dark) {
    const p = PALETTES[id] ?? PALETTES.aoede;
    if (!p.swatch) return AOEDE[dark ? 'dark' : 'light'];
    const s = p.swatch(dark);
    return {
      bg: s.bg, panel: s.surface, side: mix(s.bg, s.variant, 0.5), fg: s.on, muted: s.muted,
      line: mix(s.variant, s.outline, 0.25), accent: s.primary, 'on-accent': s.onPrimary,
      select: s.container, 'select-fg': s.onContainer, warn: s.error,
    };
  }

  const darkQuery = matchMedia('(prefers-color-scheme: dark)');
  const read = () => ({ mode: 'system', palette: 'aoede', bar: 'bottom', ...JSON.parse(localStorage.getItem(KEY) || '{}') });

  function apply() {
    const look = read();
    const dark = look.mode === 'dark' || (look.mode === 'system' && darkQuery.matches);
    const root = document.documentElement;
    const c = colors(look.palette, dark);
    for (const [k, v] of Object.entries(c)) root.style.setProperty(`--${k}`, v);
    const isGlass = !!PALETTES[look.palette]?.glass;
    root.classList.toggle('glass', isGlass);
    if (isGlass) {
      // See-through panels over an accent glow.
      root.style.setProperty('--panel', `${c.panel}${dark ? 'b8' : 'cc'}`);
      root.style.setProperty('--side', `${c.side}${dark ? '99' : 'b3'}`);
      root.style.setProperty('--glow', `${c.accent}${dark ? '47' : '33'}`);
      root.style.setProperty('--glow2', `${c.warn}${dark ? '2e' : '1f'}`);
    }
    root.style.colorScheme = dark ? 'dark' : 'light';
    root.classList.toggle('bar-top', look.bar === 'top');
    dispatchEvent(new Event('aoede-look'));
  }

  function set(changes) {
    localStorage.setItem(KEY, JSON.stringify({ ...read(), ...changes }));
    apply();
  }

  darkQuery.addEventListener('change', apply);
  window.AoedeLook = { PALETTES, colors, read, set, apply };
  apply();
})();
