<template>
  <div class="page">
    <page-header title="Preferences">
      <template #description>
        Changes apply immediately and are saved to your account.
        <span aria-live="polite"><span v-if="saving">Saving…</span><span v-else-if="saved">Saved.</span></span>
      </template>
    </page-header>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>

    <section class="pref-section">
      <h2 class="pref-title">Color mode</h2>
      <p class="pref-description">Choose between light and dark, or follow your system setting.</p>
      <div class="choice-grid" role="radiogroup" aria-label="Color mode">
        <label v-for="m in COLOR_MODES" :key="m.id" class="choice-card" :class="{ selected: appearance.color_mode_id === m.id }">
          <span class="choice-preview gl-flex gl-gap-1 gl-p-1" aria-hidden="true">
            <theme-mini v-for="mode in modePreview(m.id)" :key="mode" :tokens="tokensFor(appearance.theme_id, mode)" />
          </span>
          <span class="choice-label">
            <input type="radio" name="color-mode" :value="m.id" :checked="appearance.color_mode_id === m.id" @change="choose('color_mode_id', m.id)" />
            {{ m.name }}
          </span>
          <span v-if="m.help" class="choice-help">{{ m.help }}</span>
        </label>
      </div>
    </section>

    <section class="pref-section">
      <h2 class="pref-title">Navigation theme</h2>
      <p class="pref-description">Changes the sidebar, top bar and accent colors. Previews use the current color mode.</p>
      <template v-for="group in themeGroups">
        <h3 :key="`h-${group.title}`" class="pref-group">{{ group.title }}</h3>
        <div :key="`g-${group.title}`" class="choice-grid" role="radiogroup" :aria-label="group.title">
          <label v-for="t in group.themes" :key="t.id" class="choice-card" :class="{ selected: appearance.theme_id === t.id }">
            <span class="choice-preview gl-p-1" aria-hidden="true">
              <theme-mini :tokens="tokensFor(t.id, appearance.dark ? 'dark' : 'light')" />
            </span>
            <span class="choice-label">
              <input type="radio" name="nav-theme" :value="t.id" :checked="appearance.theme_id === t.id" @change="choose('theme_id', t.id)" />
              {{ t.name }}
            </span>
          </label>
        </div>
      </template>

      <div v-if="appearance.theme_id === 100" class="app-card gl-mt-5 gl-p-4">
        <h3 class="gl-heading-4">Custom colors</h3>
        <p class="gl-text-subtle">Leave a color on <em>Auto</em> to derive it from the others; text colors are picked for readability.</p>
        <div class="custom-grid">
          <div v-for="field in CUSTOM_FIELDS" :key="field.key" class="gl-flex gl-items-center gl-gap-2">
            <input
              :id="`custom-${field.key}`"
              type="color"
              class="color-input"
              :value="custom[field.key] || effective[field.key]"
              @input="setCustom(field.key, $event.target.value)"
            />
            <label :for="`custom-${field.key}`" class="gl-m-0 gl-min-w-0 gl-grow">
              <span class="gl-block gl-font-bold">{{ field.label }}</span>
              <span class="gl-font-monospace gl-text-sm gl-text-subtle">{{ custom[field.key] || `Auto (${effective[field.key]})` }}</span>
            </label>
            <gl-button v-if="custom[field.key]" size="small" category="tertiary" @click="setCustom(field.key, null)">Auto</gl-button>
          </div>
        </div>
        <h4 class="gl-heading-5 gl-mt-5">Contrast ({{ appearance.dark ? 'dark' : 'light' }} mode)</h4>
        <table class="app-table">
          <thead>
            <tr><th scope="col">Pair</th><th scope="col">Sample</th><th scope="col">Ratio</th><th scope="col">WCAG</th></tr>
          </thead>
          <tbody>
            <tr v-for="row in contrastRows" :key="row.name">
              <td>{{ row.name }}</td>
              <td><span class="contrast-sample" :style="{ color: row.fg, background: row.bg }">Aa</span></td>
              <td class="gl-font-monospace">{{ row.ratio.toFixed(2) }}:1</td>
              <td>
                <gl-badge :variant="row.ok ? 'success' : 'danger'" :icon="row.ok ? 'check-circle' : 'warning'">
                  {{ row.ok ? 'Pass' : `Below ${row.min}:1` }}
                </gl-badge>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </section>

    <section class="pref-section">
      <h2 class="pref-title">Syntax highlighting theme</h2>
      <p class="pref-description">Used for files, blame, diffs and the file editor.</p>
      <div class="choice-grid" role="radiogroup" aria-label="Syntax highlighting theme">
        <label v-for="t in SYNTAX_THEMES" :key="t.id" class="choice-card" :class="{ selected: appearance.color_scheme_id === t.id }">
          <span class="choice-preview choice-code" aria-hidden="true" :style="t.preview ? { background: t.preview.bg, color: t.preview.fg } : null">
            <span class="gl-block"><span :style="color(t, 'kw')">fn</span> <span :style="color(t, 'fn')">main</span>() {</span>
            <span class="gl-block">&nbsp;&nbsp;print(<span :style="color(t, 'str')">"hi"</span>); <span :style="color(t, 'com')">// ok</span></span>
            <span class="gl-block">}</span>
          </span>
          <span class="choice-label">
            <input type="radio" name="syntax-theme" :value="t.id" :checked="appearance.color_scheme_id === t.id" @change="choose('color_scheme_id', t.id)" />
            {{ t.name }}
          </span>
        </label>
      </div>
    </section>

    <section class="pref-section">
      <h2 class="pref-title">Layout and text</h2>
      <div class="gl-flex gl-flex-wrap gl-gap-7">
        <gl-form-group label="Layout width">
          <gl-form-radio-group :checked="uiPref('layout')" :options="layouts" @input="setUi('layout', $event)" />
        </gl-form-group>
        <gl-form-group label="Density">
          <gl-form-radio-group :checked="uiPref('density')" :options="densities" @input="setUi('density', $event)" />
        </gl-form-group>
        <gl-form-group label="Tab width" label-for="tab-width" description="Spaces per tab in code views and the editor (1–12).">
          <gl-form-input id="tab-width" type="number" min="1" max="12" :value="uiPref('tab_width')" class="gl-w-15" @change="setUi('tab_width', clampInt($event, 1, 12))" />
        </gl-form-group>
        <gl-form-group label="Font size" label-for="font-size" description="Base size of the interface text.">
          <gl-form-select id="font-size" :value="uiPref('font_size')" :options="fontSizes" class="gl-w-20" @change="setUi('font_size', Number($event))" />
        </gl-form-group>
      </div>
    </section>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlFormRadioGroup, GlFormSelect } from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import ThemeMini from '../../components/ThemeMini.vue';
import { contrast, derive, textPairs } from '../../palette';
import { session } from '../../session';
import { appearance, COLOR_MODES, currentTokens, NAV_THEMES, setAppearance, SYNTAX_THEMES, uiPref } from '../../theme';

const CUSTOM_FIELDS = [
  { key: 'sidebar', label: 'Sidebar', token: 'sidebar' },
  { key: 'sidebar_text', label: 'Sidebar text', token: 'sidebarText' },
  { key: 'topbar', label: 'Top bar', token: 'topbar' },
  { key: 'topbar_text', label: 'Top bar text', token: 'topbarText' },
  { key: 'accent', label: 'Accent', token: 'accent' },
  { key: 'link', label: 'Links', token: 'link' },
  { key: 'background', label: 'Background', token: 'background' },
  { key: 'surface', label: 'Surface', token: 'surface' },
  { key: 'border', label: 'Borders', token: 'border' },
];

// GitLab-style appearance preferences, saved with PUT /-/profile.
export default {
  name: 'Preferences',
  components: { GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlFormRadioGroup, GlFormSelect, PageHeader, ThemeMini },
  data: () => ({
    appearance, COLOR_MODES, SYNTAX_THEMES, CUSTOM_FIELDS,
    saving: false, saved: false, error: '', queue: Promise.resolve(), timer: null,
    layouts: [{ value: 'fixed', text: 'Fixed' }, { value: 'fluid', text: 'Fluid' }],
    densities: [{ value: 'comfortable', text: 'Comfortable' }, { value: 'compact', text: 'Compact' }],
    fontSizes: [12, 13, 14, 15, 16, 17, 18].map((v) => ({ value: v, text: `${v}px${v === 14 ? ' (default)' : ''}` })),
  }),
  computed: {
    themeGroups() {
      return [
        { title: 'Standard themes', themes: NAV_THEMES.filter((t) => t.group === 'gitlab') },
        { title: 'More themes', themes: NAV_THEMES.filter((t) => !t.group) },
        { title: 'Your own', themes: NAV_THEMES.filter((t) => t.group === 'custom') },
      ];
    },
    custom() {
      return appearance.ui_prefs.custom || {};
    },
    tokens() {
      return currentTokens();
    },
    effective() {
      return Object.fromEntries(CUSTOM_FIELDS.map((f) => [f.key, this.tokens[f.token]]));
    },
    contrastRows() {
      return textPairs(this.tokens).map(([name, fg, bg, min]) => {
        const ratio = contrast(fg, bg);
        return { name, fg, bg, min, ratio, ok: ratio >= min };
      });
    },
  },
  created() {
    document.title = 'Preferences · gitrs';
  },
  beforeDestroy() {
    clearTimeout(this.timer);
  },
  methods: {
    uiPref,
    modePreview: (id) => ({ 1: ['light'], 2: ['dark'], 3: ['light', 'dark'] }[id]),
    color: (t, key) => (t.preview ? { color: t.preview[key] } : null),
    tokensFor(id, mode) {
      return derive(NAV_THEMES.find((t) => t.id === id), mode, appearance.ui_prefs.custom);
    },
    clampInt(v, min, max) {
      const n = Math.round(Number(v));
      return Number.isFinite(n) ? Math.min(max, Math.max(min, n)) : undefined;
    },
    // Saves are serialized so the last choice wins.
    save(body) {
      this.saved = false;
      this.queue = this.queue.then(async () => {
        this.saving = true;
        this.error = '';
        try {
          const u = await api.put('/-/profile', body);
          Object.assign(session.user, body, u && u.ui_prefs ? { ui_prefs: u.ui_prefs } : {});
          this.saved = true;
        } catch (e) {
          this.error = `Could not save the preference: ${e.message}`;
        } finally {
          this.saving = false;
        }
      });
    },
    choose(key, id) {
      setAppearance({ [key]: id });
      this.save({ [key]: id });
    },
    // ui_prefs applies at once; the whole object is saved shortly after the last change.
    setUiPrefs(next) {
      setAppearance({ ui_prefs: next });
      clearTimeout(this.timer);
      this.timer = setTimeout(() => this.save({ ui_prefs: appearance.ui_prefs }), 500);
    },
    setUi(key, value) {
      if (value === undefined) return;
      this.setUiPrefs({ ...appearance.ui_prefs, [key]: value });
    },
    setCustom(key, value) {
      const custom = { ...this.custom };
      if (value) custom[key] = value;
      else delete custom[key];
      this.setUiPrefs({ ...appearance.ui_prefs, custom });
    },
  },
};
</script>
