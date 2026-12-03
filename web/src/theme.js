// Appearance: navigation theme, color mode, syntax highlighting theme (GitLab 19.6 ids plus gitrs
// presets) and the per-user `ui_prefs` (custom colors, layout, density, tab width, font size).
// Applied as CSS custom properties on <html> (see palette.js for the colors) and one <link> for
// the selected highlight.js style. This module runs first in the main bundle; the last choice is
// kept in localStorage so the page renders in the right colors before /-/session answers.
import { reactive } from 'vue';
import a11yDark from 'highlight.js/styles/a11y-dark.css?url';
import a11yLight from 'highlight.js/styles/a11y-light.css?url';
import oneDark from 'highlight.js/styles/atom-one-dark.css?url';
import oneLight from 'highlight.js/styles/atom-one-light.css?url';
import dracula from 'highlight.js/styles/base16/dracula.css?url';
import gruvboxDark from 'highlight.js/styles/base16/gruvbox-dark-medium.css?url';
import gruvboxLight from 'highlight.js/styles/base16/gruvbox-light-medium.css?url';
import solarizedDark from 'highlight.js/styles/base16/solarized-dark.css?url';
import solarizedLight from 'highlight.js/styles/base16/solarized-light.css?url';
import githubDark from 'highlight.js/styles/github-dark.css?url';
import github from 'highlight.js/styles/github.css?url';
import monokai from 'highlight.js/styles/monokai.css?url';
import nightOwl from 'highlight.js/styles/night-owl.css?url';
import nord from 'highlight.js/styles/nord.css?url';
import tokyoDark from 'highlight.js/styles/tokyo-night-dark.css?url';
import tokyoLight from 'highlight.js/styles/tokyo-night-light.css?url';
import intellijLight from 'highlight.js/styles/intellij-light.css?url';
import vsLight from 'highlight.js/styles/vs.css?url';
import vsDark from 'highlight.js/styles/vs2015.css?url';
import riderDark from './hljs/rider-dark.css?url';
import { CUSTOM_KEYS, derive, isHex, THEMES } from './palette';

export { THEMES as NAV_THEMES };

// lib/gitlab/color_modes.rb
export const COLOR_MODES = [
  { id: 1, name: 'Light' },
  { id: 2, name: 'Dark' },
  { id: 3, name: 'Auto', help: 'Follows your system setting' },
];

// lib/gitlab/color_schemes.rb (1-7) plus gitrs schemes (101-114): highlight.js' own styles and
// src/hljs/ (Rider Dark).
// `preview` colors drive the cards on the preferences page.
const S = (id, name, url, bg, fg, kw, str, fn, com) => ({ id, name, url, preview: bg && { bg, fg, kw, str, fn, com } });
export const SYNTAX_THEMES = [
  S(1, 'Light', github, '#ffffff', '#24292e', '#d73a49', '#032f62', '#6f42c1', '#6a737d'),
  S(2, 'Dark', githubDark, '#0d1117', '#c9d1d9', '#ff7b72', '#a5d6ff', '#d2a8ff', '#8b949e'),
  S(3, 'Solarized Light', solarizedLight, '#fdf6e3', '#586e75', '#6c71c4', '#859900', '#268bd2', '#93a1a1'),
  S(4, 'Solarized Dark', solarizedDark, '#002b36', '#93a1a1', '#6c71c4', '#859900', '#268bd2', '#586e75'),
  S(5, 'Monokai', monokai, '#272822', '#dddddd', '#f92672', '#e6db74', '#a6e22e', '#75715e'),
  S(7, 'Dracula', dracula, '#282936', '#e9e9f4', '#b45bcf', '#00f769', '#62d6e8', '#626483'),
  S(101, 'One Dark', oneDark, '#282c34', '#abb2bf', '#c678dd', '#98c379', '#61aeee', '#5c6370'),
  S(102, 'One Light', oneLight, '#fafafa', '#383a42', '#a626a4', '#50a14f', '#4078f2', '#a0a1a7'),
  S(103, 'Nord', nord, '#2e3440', '#d8dee9', '#81a1c1', '#a3be8c', '#88c0d0', '#616e88'),
  S(104, 'Night Owl', nightOwl, '#011627', '#d6deeb', '#c792ea', '#ecc48d', '#82aaff', '#637777'),
  S(105, 'Tokyo Night Dark', tokyoDark, '#1a1b26', '#9aa5ce', '#bb9af7', '#9ece6a', '#7aa2f7', '#565f89'),
  S(106, 'Tokyo Night Light', tokyoLight, '#d5d6db', '#565a6e', '#5a4a78', '#485e30', '#34548a', '#7c7f8c'),
  S(107, 'High Contrast Dark', a11yDark, '#2b2b2b', '#f8f8f2', '#dcc6e0', '#abe338', '#00e0e0', '#d4d0ab'),
  S(108, 'High Contrast Light', a11yLight, '#fefefe', '#545454', '#7928a1', '#008000', '#06287e', '#696969'),
  S(109, 'Gruvbox Dark', gruvboxDark, '#282828', '#d5c4a1', '#fb4934', '#b8bb26', '#fabd2f', '#928374'),
  S(110, 'Gruvbox Light', gruvboxLight, '#fbf1c7', '#504945', '#9d0006', '#79740e', '#b57614', '#7c6f64'),
  S(111, 'Visual Studio Dark', vsDark, '#1e1e1e', '#dcdcdc', '#569cd6', '#d69d85', '#dcdcdc', '#57a64a'),
  S(112, 'Visual Studio Light', vsLight, '#ffffff', '#000000', '#0000ff', '#a31515', '#a31515', '#008000'),
  S(113, 'Rider Dark', riderDark, '#262626', '#bdbdbd', '#6c95eb', '#c9a26d', '#39cc9b', '#85c46c'),
  S(114, 'IntelliJ Light', intellijLight, '#ffffff', '#080808', '#0033b3', '#067d17', '#7a7a43', '#8c8c8c'),
  S(6, 'None', null),
];

export const UI_DEFAULTS = { layout: 'fixed', density: 'comfortable', tab_width: 8, font_size: 14 };
const DEFAULTS = { theme_id: 3, color_mode_id: 3, color_scheme_id: 1 };
const STORAGE = 'gitrs:appearance';
const media = window.matchMedia('(prefers-color-scheme: dark)');

export const appearance = reactive({ ...DEFAULTS, ui_prefs: {}, dark: false });

const valid = (list, id) => list.some((x) => x.id === id);

// Keeps only what the server accepts (unknown keys are a 400 there).
export function cleanUiPrefs(p) {
  const out = {};
  if (!p || typeof p !== 'object') return out;
  if (p.custom && typeof p.custom === 'object') {
    const custom = {};
    CUSTOM_KEYS.forEach((k) => {
      if (isHex(p.custom[k])) custom[k] = p.custom[k].toLowerCase();
    });
    if (Object.keys(custom).length) out.custom = custom;
  }
  if (['fixed', 'fluid'].includes(p.layout)) out.layout = p.layout;
  if (['comfortable', 'compact'].includes(p.density)) out.density = p.density;
  if (Number.isInteger(p.tab_width) && p.tab_width >= 1 && p.tab_width <= 12) out.tab_width = p.tab_width;
  if (Number.isInteger(p.font_size) && p.font_size >= 12 && p.font_size <= 18) out.font_size = p.font_size;
  return out;
}

export const uiPref = (key) => (appearance.ui_prefs[key] !== undefined ? appearance.ui_prefs[key] : UI_DEFAULTS[key]);

// Colors of the current theme and mode (also used by the preferences page for its contrast table).
export function currentTokens(themeId = appearance.theme_id, dark = appearance.dark, custom = appearance.ui_prefs.custom) {
  return derive(THEMES.find((t) => t.id === themeId) || THEMES[0], dark ? 'dark' : 'light', custom);
}

function apply() {
  const root = document.documentElement;
  appearance.dark = appearance.color_mode_id === 2 || (appearance.color_mode_id === 3 && media.matches);
  // gitlab-ui's neutral scale for every theme; themes only change the sidebar and accent colors.
  root.classList.add('ui-neutral');
  root.classList.toggle('gl-dark', appearance.dark);
  root.style.colorScheme = appearance.dark ? 'dark' : 'light';
  const t = currentTokens();
  const vars = {
    '--app-sidebar-bg': t.sidebar,
    '--app-sidebar-text': t.sidebarText,
    '--app-sidebar-strong': t.sidebarStrong,
    '--app-sidebar-muted': t.sidebarMuted,
    '--app-sidebar-hover': t.sidebarHover,
    '--app-sidebar-active': t.sidebarActive,
    '--app-topbar-bg': t.topbar,
    '--app-topbar-text': t.topbarText,
    '--app-topbar-hover': t.topbarHover,
    '--app-accent': t.accent,
    '--app-accent-fill': t.accentFill,
    '--app-accent-text': t.accentText,
    '--app-indicator': t.indicator,
    '--gl-background-color-default': t.background,
    '--gl-background-color-section': t.background,
    '--gl-background-color-subtle': t.surface,
    '--gl-background-color-strong': t.strong,
    '--gl-background-color-overlap': t.overlap,
    '--gl-border-color-default': t.border,
    '--gl-border-color-section': t.border,
    '--gl-border-color-strong': t.borderStrong,
    '--gl-text-color-default': t.text,
    '--gl-text-color-heading': t.heading,
    '--gl-text-color-strong': t.heading,
    '--gl-text-color-subtle': t.muted,
    '--gl-text-color-link': t.link,
    '--gl-nav-item-selected-indicator-color': t.indicator,
    '--gl-button-default-primary-background-color-default': t.buttonBg,
    '--gl-button-default-primary-background-color-hover': t.buttonBgHover,
    '--gl-button-default-primary-background-color-focus': t.buttonBgHover,
    '--gl-button-default-primary-background-color-active': t.buttonBg,
    '--gl-button-default-primary-border-color-default': t.buttonBorder,
    '--gl-button-default-primary-border-color-hover': t.buttonBorderHover,
    '--gl-button-default-primary-border-color-focus': t.buttonBorderHover,
    '--gl-button-default-primary-border-color-active': t.buttonBorderHover,
    '--gl-button-default-primary-foreground-color-default': t.buttonText,
    '--gl-button-default-primary-foreground-color-hover': t.buttonText,
    '--gl-button-default-primary-foreground-color-focus': t.buttonText,
    '--gl-button-default-primary-foreground-color-active': t.buttonText,
    '--gl-dropdown-background-color': t.overlap,
    '--app-tab-size': String(uiPref('tab_width')),
    '--app-font-scale': String(uiPref('font_size') / 14),
  };
  // GitLab's default theme keeps its blue focus ring; other themes use their accent.
  if (appearance.theme_id !== 3) vars['--gl-focus-ring-outer-color'] = t.accent;
  else root.style.removeProperty('--gl-focus-ring-outer-color');
  Object.entries(vars).forEach(([k, v]) => root.style.setProperty(k, v));
  root.classList.toggle('app-fluid', uiPref('layout') === 'fluid');
  root.classList.toggle('app-compact', uiPref('density') === 'compact');

  const syntax = SYNTAX_THEMES.find((s) => s.id === appearance.color_scheme_id);
  root.dataset.syntax = String(syntax.id);
  let link = document.getElementById('hljs-theme');
  if (!syntax.url) {
    if (link) link.remove();
    return;
  }
  if (!link) {
    link = document.createElement('link');
    link.id = 'hljs-theme';
    link.rel = 'stylesheet';
    document.head.appendChild(link);
  }
  if (link.getAttribute('href') !== syntax.url) link.setAttribute('href', syntax.url);
}

// Applies (and remembers in this browser) any valid subset of
// {theme_id, color_mode_id, color_scheme_id, ui_prefs}; ui_prefs replaces the whole object.
export function setAppearance(prefs) {
  if (valid(THEMES, prefs.theme_id)) appearance.theme_id = prefs.theme_id;
  if (valid(COLOR_MODES, prefs.color_mode_id)) appearance.color_mode_id = prefs.color_mode_id;
  if (valid(SYNTAX_THEMES, prefs.color_scheme_id)) appearance.color_scheme_id = prefs.color_scheme_id;
  if (prefs.ui_prefs !== undefined) appearance.ui_prefs = cleanUiPrefs(prefs.ui_prefs);
  apply();
  try {
    const { theme_id, color_mode_id, color_scheme_id, ui_prefs } = appearance;
    localStorage.setItem(STORAGE, JSON.stringify({ theme_id, color_mode_id, color_scheme_id, ui_prefs }));
  } catch {
    // storage unavailable: preferences still apply for this page view
  }
}

media.addEventListener('change', () => {
  if (appearance.color_mode_id === 3) apply();
});

let stored = {};
try {
  stored = JSON.parse(localStorage.getItem(STORAGE)) || {};
} catch {
  stored = {};
}
setAppearance({ ...DEFAULTS, ui_prefs: {}, ...stored });
