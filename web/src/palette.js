// Color math and theme palettes. Pure module (no DOM), shared by theme.js and the contrast test.
//
// The default theme follows @gitlab/ui 143.1.0: the `ui-neutral` neutral scale (dist/index.css) and
// the design tokens in dist/tokens/build/js/tokens{,.dark}.js. scripts/contrast.mjs checks that
// NEUTRAL below still matches the installed package.

export const NEUTRAL = {
  0: '#ffffff', 10: '#fbfafd', 50: '#ececef', 100: '#dcdcde', 200: '#bfbfc3', 300: '#a4a3a8', 400: '#89888d',
  500: '#737278', 600: '#626168', 700: '#4c4b51', 800: '#3a383f', 900: '#28272d', 950: '#18171d', 1000: '#050506',
};

// ---------- color math ----------
const clamp = (v) => Math.min(255, Math.max(0, Math.round(v)));
export function parseHex(hex) {
  const h = hex.replace('#', '');
  const full = h.length === 3 ? h.split('').map((c) => c + c).join('') : h;
  return [0, 2, 4].map((i) => parseInt(full.slice(i, i + 2), 16));
}
export const toHex = (rgb) => `#${rgb.map((v) => clamp(v).toString(16).padStart(2, '0')).join('')}`;
export const isHex = (s) => typeof s === 'string' && /^#[0-9a-fA-F]{6}$/.test(s);

// a weighted towards b: mix(a, b, 0) = a, mix(a, b, 1) = b
export function mix(a, b, t) {
  const x = parseHex(a);
  const y = parseHex(b);
  return toHex(x.map((v, i) => v + (y[i] - v) * t));
}

export function luminance(hex) {
  const [r, g, b] = parseHex(hex).map((v) => {
    const c = v / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

// WCAG 2.x contrast ratio, 1..21
export function contrast(a, b) {
  const [l1, l2] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (l1 + 0.05) / (l2 + 0.05);
}

export const isDark = (hex) => luminance(hex) < 0.18;

// Moves `fg` towards black or white (whichever is further from `bg`) until it reaches `ratio`.
export function ensureContrast(fg, bg, ratio = 4.5) {
  if (contrast(fg, bg) >= ratio) return fg;
  const target = isDark(bg) ? '#ffffff' : '#000000';
  for (let t = 0.05; t <= 1; t += 0.05) {
    const c = mix(fg, target, t);
    if (contrast(c, bg) >= ratio) return c;
  }
  return target;
}

// Readable neutral text for an arbitrary background.
export const textOn = (bg) => (isDark(bg) ? NEUTRAL[50] : NEUTRAL[800]);

// ---------- palettes ----------
// Per mode: sidebar (also the page and top bar background), accent (active indicator, focus ring,
// counters) and optionally link, background (content panel), surface, border.
// GitLab's themes (lib/gitlab/themes.rb) change only the sidebar and the accent.
const T = (id, name, light, dark, group) => ({ id, name, light, dark, group });
export const THEMES = [
  // Dark: GitLab 19's own look, a near-black frame around a neutral-950 panel.
  T(3, 'Default', { sidebar: '#F1F0F6', accent: '#c74816', link: '#27599f' },
    { sidebar: NEUTRAL[1000], accent: '#fb8017', link: '#9dc8f2', background: NEUTRAL[950], surface: NEUTRAL[900], border: NEUTRAL[700] }, 'gitlab'),
  T(1, 'Indigo', { sidebar: '#F4F0FF', accent: '#7862c8' }, { sidebar: '#25202F', accent: '#a997e1' }, 'gitlab'),
  T(4, 'Blue', { sidebar: '#E9F3FC', accent: '#1f73ca' }, { sidebar: '#1B202F', accent: '#64a7e9' }, 'gitlab'),
  T(5, 'Green', { sidebar: '#ECF4EE', accent: '#0d8070' }, { sidebar: '#1C2527', accent: '#2fb397' }, 'gitlab'),
  T(9, 'Red', { sidebar: '#FCF1EF', accent: '#de1d4b' }, { sidebar: '#2C1D1F', accent: '#f15168' }, 'gitlab'),
  T(2, 'Gray', { sidebar: '#ECECEF', accent: '#626168' }, { sidebar: '#232227', accent: '#a4a3a8' }, 'gitlab'),
  T(101, 'Teal', { sidebar: '#E3F4F2', accent: '#0e7c73' }, { sidebar: '#16282A', accent: '#3fb8ad' }),
  T(102, 'Orange', { sidebar: '#FDF0E4', accent: '#c2510a' }, { sidebar: '#2B1F17', accent: '#f08c3a' }),
  T(103, 'Purple', { sidebar: '#F5EDFC', accent: '#8b3fd1' }, { sidebar: '#25192F', accent: '#c29bf0' }),
  T(104, 'Pink', { sidebar: '#FCEDF4', accent: '#c2185b' }, { sidebar: '#2D1A24', accent: '#f48fb1' }),
  T(105, 'Nord',
    { sidebar: '#E5E9F0', accent: '#5e81ac', link: '#3b5f8a', background: '#FAFBFC', surface: '#ECEFF4', border: '#D8DEE9' },
    { sidebar: '#272C36', accent: '#88c0d0', link: '#88c0d0', background: '#2E3440', surface: '#3B4252', border: '#4C566A' }),
  T(106, 'Gruvbox',
    { sidebar: '#EBDBB2', accent: '#af3a03', link: '#076678', background: '#FBF1C7', surface: '#F2E5BC', border: '#D5C4A1' },
    { sidebar: '#1D2021', accent: '#fe8019', link: '#83a598', background: '#282828', surface: '#32302F', border: '#504945' }),
  T(107, 'Catppuccin',
    { sidebar: '#E6E9EF', accent: '#8839ef', link: '#1e66f5', background: '#EFF1F5', surface: '#E6E9EF', border: '#CCD0DA' },
    { sidebar: '#181825', accent: '#cba6f7', link: '#89b4fa', background: '#1E1E2E', surface: '#313244', border: '#45475A' }),
  T(108, 'Tokyo Night',
    { sidebar: '#D0D5E3', accent: '#2e7de9', link: '#2e5bba', background: '#E1E2E7', surface: '#D5D6DB', border: '#C4C8DA' },
    { sidebar: '#16161E', accent: '#7aa2f7', link: '#7aa2f7', background: '#1A1B26', surface: '#24283B', border: '#3B4261' }),
  T(109, 'Rosé Pine',
    { sidebar: '#F2E9E1', accent: '#b4637a', link: '#286983', background: '#FAF4ED', surface: '#FFFAF3', border: '#DFDAD9' },
    { sidebar: '#191724', accent: '#ebbcba', link: '#9ccfd8', background: '#1F1D2E', surface: '#26233A', border: '#403D52' }),
  T(110, 'Solarized',
    { sidebar: '#EEE8D5', accent: '#268bd2', link: '#1a6a9e', background: '#FDF6E3', surface: '#F5EFDC', border: '#E0D9C3' },
    { sidebar: '#00212B', accent: '#2aa198', link: '#58a6dc', background: '#002B36', surface: '#073642', border: '#0F4A57' }),
  T(111, 'Midnight',
    { sidebar: '#E8EAF2', accent: '#3949ab' },
    { sidebar: '#0B0D17', accent: '#8c9eff', link: '#8c9eff', background: '#10121C', surface: '#181B29', border: '#2A2E45' }),
  T(112, 'Forest',
    { sidebar: '#E8EFE6', accent: '#2e7d32' },
    { sidebar: '#141D16', accent: '#66bb6a', link: '#81c784', background: '#18211A', surface: '#1F2B21', border: '#33453A' }),
  T(100, 'Custom', {}, {}, 'custom'),
];

export const CUSTOM_KEYS = ['sidebar', 'sidebar_text', 'topbar', 'topbar_text', 'accent', 'link', 'background', 'surface', 'border'];

// gitlab-ui light/dark defaults for the content tokens.
const BASE = {
  light: { background: NEUTRAL[0], surface: NEUTRAL[10], border: NEUTRAL[100], text: NEUTRAL[800], heading: NEUTRAL[950], muted: NEUTRAL[600], link: '#27599f' },
  // Dark content panel: one step lighter than the default page/sidebar, as in GitLab's paneled view.
  dark: { background: NEUTRAL[900], surface: '#302f35', border: NEUTRAL[700], text: NEUTRAL[50], heading: NEUTRAL[0], muted: NEUTRAL[200], link: '#9dc8f2' },
};

// Every color the UI needs for a theme in a mode; text colors are forced to readable contrast.
export function derive(theme, mode, custom = {}) {
  const dark = mode === 'dark';
  const p = { ...(theme[mode] || {}) };
  if (theme.id === 100) {
    const def = THEMES[0][mode];
    Object.assign(p, { sidebar: def.sidebar, accent: def.accent });
    const c = custom || {};
    if (c.sidebar) p.sidebar = c.sidebar;
    if (c.accent) p.accent = c.accent;
    if (c.link) p.link = c.link;
    if (c.background) p.background = c.background;
    if (c.surface) p.surface = c.surface;
    if (c.border) p.border = c.border;
    if (c.sidebar_text) p.sidebarText = c.sidebar_text;
    if (c.topbar) p.topbar = c.topbar;
    if (c.topbar_text) p.topbarText = c.topbar_text;
  }
  const base = BASE[mode];
  const sidebar = p.sidebar;
  // Themes only tint the sidebar and accent; the content panel stays neutral unless a preset sets it.
  const background = p.background || base.background;
  const panelDark = isDark(background);
  const own = Boolean(p.background);
  const surface = p.surface || (!own ? base.surface : panelDark ? mix(background, '#ffffff', 0.045) : BASE.light.surface);
  const border = p.border || (!own ? base.border : panelDark ? mix(background, '#ffffff', 0.16) : BASE.light.border);
  const text = ensureContrast(panelDark === dark ? base.text : textOn(background), background, 7);
  const heading = ensureContrast(panelDark === dark ? base.heading : textOn(background), background, 7);
  // Muted text and links must also read on the surface color (card headers, table headers).
  const readable = (c) => ensureContrast(ensureContrast(c, background, 4.5), surface, 4.5);
  const muted = readable(panelDark === dark ? base.muted : mix(text, background, 0.3));
  const link = readable(p.link || mix(p.accent, panelDark ? '#ffffff' : '#000000', 0.2));

  const sidebarText = p.sidebarText ? p.sidebarText : ensureContrast(textOn(sidebar), sidebar, 7);
  const toward = isDark(sidebar) ? '#ffffff' : '#000000';
  // GitLab: neutral-100 / neutral-800 pills on the default theme; elsewhere tinted overlays.
  const sidebarActive = theme.id === 3 ? (dark ? NEUTRAL[800] : NEUTRAL[100]) : mix(sidebar, toward, isDark(sidebar) ? 0.12 : 0.08);
  const sidebarHover = mix(sidebar, toward, isDark(sidebar) ? 0.08 : 0.05);
  const sidebarStrong = ensureContrast(isDark(sidebar) ? '#ffffff' : NEUTRAL[950], sidebarActive, 4.5);
  const topbar = p.topbar || sidebar;
  const topbarText = p.topbarText ? p.topbarText : ensureContrast(textOn(topbar), topbar, 7);
  const accent = p.accent;
  // Filled accent elements (counters): white or black text, darkening the fill if neither reads.
  let accentFill = accent;
  let accentText = contrast('#ffffff', accent) >= contrast('#000000', accent) ? '#ffffff' : '#000000';
  if (contrast(accentText, accentFill) < 4.5) {
    accentText = '#ffffff';
    accentFill = ensureContrast(accent, '#ffffff', 4.5);
  }
  return {
    sidebar, sidebarText, sidebarStrong, sidebarMuted: ensureContrast(mix(sidebarText, sidebar, 0.25), sidebar, 4.5),
    sidebarHover, sidebarActive, topbar, topbarText, topbarHover: mix(topbar, toward, 0.08),
    accent, accentFill, accentText, indicator: ensureContrast(accent, sidebar, 3),
    background, surface, strong: mix(surface, text, 0.06), border, borderStrong: mix(border, text, 0.2),
    overlap: panelDark ? mix(background, '#ffffff', 0.06) : '#ffffff',
    text, heading, muted, link,
    // Default buttons: bordered and slightly raised over the panel (GitLab 19 look in both modes).
    buttonBg: panelDark ? mix(background, '#ffffff', 0.08) : mix(background, '#ffffff', 0.6),
    buttonBgHover: panelDark ? mix(background, '#ffffff', 0.15) : mix(background, '#000000', 0.06),
    buttonBorder: panelDark ? mix(background, '#ffffff', 0.3) : mix(background, '#000000', 0.25),
    buttonBorderHover: panelDark ? mix(background, '#ffffff', 0.45) : mix(background, '#000000', 0.45),
    buttonText: ensureContrast(text, panelDark ? mix(background, '#ffffff', 0.15) : mix(background, '#000000', 0.06), 7),
  };
}

// Text-carrying pairs checked by scripts/contrast.mjs and shown on the preferences page.
export function textPairs(t) {
  return [
    ['Text on background', t.text, t.background, 4.5],
    ['Muted text on background', t.muted, t.background, 4.5],
    ['Text on surface', t.text, t.surface, 4.5],
    ['Muted text on surface', t.muted, t.surface, 4.5],
    ['Link on surface', t.link, t.surface, 4.5],
    ['Link on background', t.link, t.background, 4.5],
    ['Button text on button', t.buttonText, t.buttonBg, 4.5],
    ['Button text on hovered button', t.buttonText, t.buttonBgHover, 4.5],
    ['Button border on background', t.buttonBorder, t.background, 1.6],
    ['Sidebar text on sidebar', t.sidebarText, t.sidebar, 4.5],
    ['Sidebar text on active item', t.sidebarStrong, t.sidebarActive, 4.5],
    ['Sidebar label on sidebar', t.sidebarMuted, t.sidebar, 4.5],
    ['Top bar text on top bar', t.topbarText, t.topbar, 4.5],
    ['Accent counter text on accent', t.accentText, t.accentFill, 4.5],
    ['Active indicator on sidebar', t.indicator, t.sidebar, 3],
  ];
}

// Stable non-negative integer for a string: GlAvatar's identicon colour (entity-id) for commit
// authors without an account.
export const hashId = (s) => [...(s || '').toLowerCase()].reduce((h, c) => (h * 31 + c.codePointAt(0)) >>> 0, 0);
