<template>
  <div class="code-editor hljs" :style="{ height }">
    <div ref="gutter" class="code-editor-gutter" aria-hidden="true">
      <div v-for="n in lineCount" :key="n">{{ n }}</div>
    </div>
    <div class="code-editor-main">
      <!-- Highlighted copy of the text behind a transparent textarea (text nodes only, no v-html). -->
      <pre ref="overlay" class="code-editor-overlay" aria-hidden="true"><div v-for="(line, i) in overlay" :key="i" class="code-editor-line"><span v-for="(seg, j) in line" :key="j" :class="seg.c">{{ seg.t }}</span>&#8203;</div></pre>
      <textarea
        ref="ta"
        :value="value"
        class="code-editor-input"
        :class="{ plain: !overlay }"
        spellcheck="false"
        autocapitalize="off"
        autocomplete="off"
        wrap="off"
        :aria-label="label"
        @input="onInput"
        @keydown="onKey"
        @scroll="sync"
      ></textarea>
    </div>
  </div>
</template>

<script>
import { highlightLines } from '../highlight';
import { uiPref } from '../theme';

// Above this size the editor stays a plain textarea (re-rendering every keystroke gets slow).
const MAX_HIGHLIGHT = 150 * 1024;
const plain = (text) => Object.freeze(text.split('\n').map((t) => (t ? [{ t, c: '' }] : [])));

// Plain textarea code editor: line numbers, syntax-highlighted overlay, Tab / Shift+Tab indent.
// v-model is the text; `path` picks the highlighting language.
export default {
  name: 'CodeEditor',
  props: {
    value: { type: String, default: '' },
    path: { type: String, default: '' },
    label: { type: String, default: 'File contents' },
    height: { type: String, default: '32rem' },
  },
  data: () => ({ overlay: null, timer: null }),
  computed: {
    lineCount() {
      return this.value.split('\n').length;
    },
    // Indent with a tab when the file already does, else with tab_width spaces.
    indent() {
      return /^\t/m.test(this.value) ? '\t' : ' '.repeat(uiPref('tab_width'));
    },
  },
  watch: {
    // Show the new text at once (uncolored), then re-highlight shortly after typing stops.
    value(v) {
      this.overlay = v.length > MAX_HIGHLIGHT ? null : plain(v);
      this.schedule();
    },
    path: 'schedule',
  },
  mounted() {
    this.overlay = this.value.length > MAX_HIGHLIGHT ? null : plain(this.value);
    this.schedule();
  },
  beforeDestroy() {
    clearTimeout(this.timer);
  },
  methods: {
    focus() {
      // Start at the top: a programmatic value leaves the caret (and the scroll) at the end.
      const ta = this.$refs.ta;
      ta.setSelectionRange(0, 0);
      ta.focus({ preventScroll: true });
      ta.scrollTop = 0;
    },
    schedule() {
      clearTimeout(this.timer);
      this.timer = setTimeout(this.highlight, 120);
    },
    async highlight() {
      if (this.value.length > MAX_HIGHLIGHT) {
        this.overlay = null;
        return;
      }
      const text = this.value;
      const lines = await highlightLines(text, this.path);
      if (text !== this.value) return; // edited meanwhile; a newer run is scheduled
      this.overlay = lines ? Object.freeze(lines) : plain(text);
      this.$nextTick(this.sync);
    },
    onInput(e) {
      this.$emit('input', e.target.value);
    },
    sync() {
      const ta = this.$refs.ta;
      if (!ta) return;
      if (this.$refs.overlay) {
        this.$refs.overlay.scrollTop = ta.scrollTop;
        this.$refs.overlay.scrollLeft = ta.scrollLeft;
      }
      this.$refs.gutter.scrollTop = ta.scrollTop;
    },
    // Replaces [start, end) and keeps the native undo stack when the browser allows it.
    replace(ta, start, end, text, selStart, selEnd) {
      ta.setSelectionRange(start, end);
      const ok = document.execCommand && document.execCommand('insertText', false, text);
      if (!ok) {
        ta.setRangeText(text, start, end, 'end');
        this.$emit('input', ta.value);
      }
      ta.setSelectionRange(selStart, selEnd);
    },
    onKey(e) {
      if (e.key !== 'Tab' || e.ctrlKey || e.metaKey || e.altKey) return;
      e.preventDefault();
      const ta = e.target;
      const { selectionStart: s, selectionEnd: end, value } = ta;
      const multiline = value.slice(s, end).includes('\n');
      if (!e.shiftKey && !multiline) {
        this.replace(ta, s, end, this.indent, s + this.indent.length, s + this.indent.length);
        return;
      }
      // Indent / outdent every selected line.
      const lineStart = value.lastIndexOf('\n', s - 1) + 1;
      const block = value.slice(lineStart, end);
      const width = uiPref('tab_width');
      const outdent = (l) => l.replace(new RegExp(`^(\\t| {1,${width}})`), '');
      const next = block.split('\n').map((l) => (e.shiftKey ? outdent(l) : this.indent + l)).join('\n');
      this.replace(ta, lineStart, end, next, lineStart, lineStart + next.length);
    },
  },
};
</script>
