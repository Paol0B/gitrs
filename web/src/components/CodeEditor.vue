<template>
  <div class="code-editor hljs" :style="{ height }">
    <!-- A plain textarea until CodeMirror has loaded, and for good when its chunk cannot load. -->
    <textarea
      v-if="!ready"
      ref="ta"
      :value="value"
      class="code-editor-input"
      spellcheck="false"
      autocapitalize="off"
      autocomplete="off"
      wrap="off"
      :aria-label="label"
      @input="$emit('input', $event.target.value)"
    ></textarea>
    <gl-button v-if="ready" class="code-editor-help" size="small" icon="question-o" aria-label="Editor help" title="What the editor can do (F1)" @click="help = true" />
    <code-editor-help v-if="help !== null" v-model="help" />
  </div>
</template>

<script>
import { GlButton } from '@gitlab/ui';
import { languageFor } from '../highlight';
import { uiPref } from '../theme';

// Above this size the text is edited without a grammar (no highlighting, folding or auto-indent).
const MAX_HIGHLIGHT = 150 * 1024;

// Code editor on CodeMirror 6 (../codemirror.js, a lazy chunk): multiple cursors, column selection,
// search and replace, folding. v-model is the text; `path` picks the language.
export default {
  name: 'CodeEditor',
  components: { CodeEditorHelp: () => import('./CodeEditorHelp.vue'), GlButton },
  props: {
    value: { type: String, default: '' },
    path: { type: String, default: '' },
    label: { type: String, default: 'File contents' },
    height: { type: String, default: '32rem' },
  },
  // help: null until the help is first opened (its chunk loads then).
  data: () => ({ ready: false, help: null }),
  watch: {
    value(v) {
      if (!this.view) return;
      // `text` is what the editor last reported: anything else was set from outside.
      if (v !== this.text) {
        this.text = v;
        this.cm.setDoc(this.view, v);
      }
      this.schedule();
    },
    path: 'schedule',
    label(v) {
      if (this.view) this.cm.setLabel(this.view, v);
    },
  },
  async mounted() {
    try {
      this.cm = await import('../codemirror');
    } catch {
      return; // offline or a replaced deploy: the textarea keeps working
    }
    if (this._isDestroyed) return;
    const ta = this.$refs.ta;
    const focused = document.activeElement === ta;
    this.text = this.value;
    this.view = this.cm.createEditor({
      parent: this.$el,
      doc: this.value,
      selection: focused ? { anchor: ta.selectionStart, head: ta.selectionEnd } : undefined,
      label: this.label,
      tabWidth: uiPref('tab_width'),
      onChange: (text) => {
        this.text = text;
        this.$emit('input', text);
      },
      onHelp: () => {
        this.help = true;
      },
    });
    this.ready = true;
    if (focused) this.view.focus();
    this.setLanguage();
  },
  beforeDestroy() {
    clearTimeout(this.timer);
    if (this.view) this.view.destroy();
    this.view = null;
  },
  methods: {
    focus() {
      // Start at the top: a programmatic value leaves the caret (and the scroll) at the end.
      if (this.view) {
        this.view.dispatch({ selection: { anchor: 0 }, scrollIntoView: true });
        this.view.focus();
        return;
      }
      const ta = this.$refs.ta;
      ta.setSelectionRange(0, 0);
      ta.focus({ preventScroll: true });
      ta.scrollTop = 0;
    },
    // The language follows the path and, for names that say nothing, the text: check again
    // shortly after typing stops.
    schedule() {
      clearTimeout(this.timer);
      this.timer = setTimeout(this.setLanguage, 120);
    },
    async setLanguage() {
      if (!this.view) return;
      const name = this.value.length > MAX_HIGHLIGHT ? null : languageFor(this.path, this.value);
      const key = `${name}:${this.path}`;
      if (key === this.lang) return;
      this.lang = key;
      const lang = await this.cm.loadLanguage(name, this.path).catch(() => []);
      if (key === this.lang && this.view) this.cm.setLanguage(this.view, lang);
    },
  },
};
</script>
