<template>
  <div
    class="gl-relative gl-rounded-base gl-border-1 gl-border-solid gl-border-default"
    :class="{ 'md-editor-dragging': dragging }"
    @dragover="dragOver"
    @dragleave="dragging = false"
    @drop="drop"
  >
    <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-1 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-2 gl-py-1">
      <gl-button category="tertiary" size="small" :selected="!preview" @click="preview = false">Write</gl-button>
      <gl-button category="tertiary" size="small" :selected="preview" @click="preview = true">Preview</gl-button>
      <div class="gl-grow"></div>
      <template v-if="!preview">
        <gl-button
          v-for="t in $options.TOOLS"
          :key="t.action"
          :icon="t.icon"
          category="tertiary"
          size="small"
          :title="t.label"
          :aria-label="t.label"
          @click="format(t.action)"
        />
        <gl-button v-if="suggestion !== null" icon="doc-code" category="tertiary" size="small" title="Insert suggestion" aria-label="Insert suggestion" @click="insertSuggestion" />
      </template>
      <template v-if="project">
        <gl-button icon="paperclip" category="tertiary" size="small" :loading="uploading" title="Attach a file or image" aria-label="Attach a file or image" @click="$refs.file.click()" />
        <input ref="file" type="file" multiple class="gl-hidden" @change="pick" />
      </template>
    </div>
    <label :for="`md-editor-${_uid}`" class="gl-sr-only">{{ label }}</label>
    <textarea
      v-show="!preview"
      :id="`md-editor-${_uid}`"
      ref="ta"
      :value="value"
      :placeholder="placeholder"
      :rows="rows"
      class="form-control gl-form-input !gl-border-0 !gl-shadow-none md-textarea"
      aria-autocomplete="list"
      :aria-controls="suggestions.length ? `md-suggest-${_uid}` : null"
      :aria-activedescendant="suggestions.length ? `md-suggest-${_uid}-${active}` : null"
      @input="onInput"
      @keydown="keydown"
      @keyup="caretMoved"
      @click="scheduleTrigger"
      @blur="close"
      @paste="paste"
    ></textarea>
    <ul v-if="suggestions.length" :id="`md-suggest-${_uid}`" role="listbox" :aria-label="`${label} suggestions`" class="md-suggest" :style="{ top: `${popupTop}px` }">
      <li
        v-for="(s, i) in suggestions"
        :id="`md-suggest-${_uid}-${i}`"
        :key="s.text"
        role="option"
        :aria-selected="String(i === active)"
        @mousedown.prevent="choose(i)"
      >
        <span v-if="s.emoji">{{ s.emoji }}</span>
        <gl-avatar v-else-if="s.user" :size="16" :src="avatarSrc(s.user.avatar_url)" :entity-name="s.label" :entity-id="s.user.id" class="gl-self-center" />
        <span v-else-if="s.color" class="label-dot gl-self-center" :style="{ backgroundColor: s.color }"></span>
        <span class="gl-font-bold">{{ s.label }}</span>
        <span v-if="s.hint" class="gl-truncate gl-text-subtle">{{ s.hint }}</span>
      </li>
    </ul>
    <div v-if="preview" class="gl-min-h-11 gl-p-3">
      <markdown-view v-if="value" :text="value" :project-path="project && project.path_with_namespace" :uploads-base="uploadsBase" />
      <p v-else class="gl-text-subtle">Nothing to preview.</p>
    </div>
    <div v-if="uploading" class="gl-flex gl-items-center gl-gap-3 gl-px-3 gl-pb-2 gl-text-sm gl-text-subtle">
      <span class="gl-shrink-0">Uploading…</span>
      <gl-progress-bar :value="progress" class="gl-grow" aria-label="Upload progress" />
    </div>
    <gl-alert v-if="error" variant="danger" class="gl-m-2" @dismiss="error = ''">{{ error }}</gl-alert>
  </div>
</template>

<script>
import { GlAlert, GlAvatar, GlButton, GlProgressBar } from '@gitlab/ui';
import { api } from '../api';
import { applyCompletion, findTrigger, formatText, quickActions, refText, searchEmojis } from '../editor';
import { emojis } from '../emojis';
import { suggestionInsert } from '../review';
import { DRAFTS, privateKey } from '../session';
import { avatarSrc, projectApi } from '../utils';
import MarkdownView from './MarkdownView.vue';


// Markdown textarea with preview, toolbar, attachments (button, drag & drop, paste) and autocomplete
// (@ # ! ~ % : and, with `kind`, / quick actions). With `draftKey` the text is kept in localStorage until
// the parent calls clearDraft() (after a successful submit or a cancel).
export default {
  name: 'MarkdownEditor',
  components: { GlAlert, GlAvatar, GlButton, GlProgressBar, MarkdownView },
  TOOLS: [
    { action: 'bold', icon: 'bold', label: 'Add bold text' },
    { action: 'italic', icon: 'italic', label: 'Add italic text' },
    { action: 'code', icon: 'code', label: 'Insert code' },
    { action: 'link', icon: 'link', label: 'Add a link' },
    { action: 'list', icon: 'list-bulleted', label: 'Add a bullet list' },
    { action: 'task', icon: 'list-task', label: 'Add a checklist' },
    { action: 'quote', icon: 'quote', label: 'Insert a quote' },
    { action: 'table', icon: 'table', label: 'Add a table' },
  ],
  props: {
    value: { type: String, default: '' },
    // When set, enables attachments (project uploads), reference autocomplete and references in preview.
    project: { type: Object, default: null },
    placeholder: { type: String, default: 'Write a comment…' },
    label: { type: String, default: 'Comment' },
    rows: { type: Number, default: 6 },
    // localStorage key of the draft, e.g. "<project id>:issues:12:comment".
    draftKey: { type: String, default: null },
    // issues | merge_requests: offers the quick actions of that kind after "/".
    kind: { type: String, default: null },
    // The commented diff line: shows "Insert suggestion", which adds a suggestion block replacing it.
    suggestion: { type: String, default: null },
    // Attachments endpoint under the project API, and the wiki's base for relative uploads in the preview.
    uploadPath: { type: String, default: '/uploads' },
    uploadsBase: { type: String, default: null },
  },
  data: () => ({
    preview: false, uploading: false, progress: 0, error: '', dragging: false,
    trigger: null, suggestions: [], active: 0, popupTop: 0, seq: 0, timer: null, unsaved: false,
  }),
  created() {
    const saved = this.readDraft();
    if (saved !== null && saved !== this.value) {
      this.unsaved = true;
      this.$emit('input', saved);
    }
  },
  mounted() {
    if (this.draftKey) window.addEventListener('beforeunload', this.warnUnsaved);
  },
  beforeDestroy() {
    window.removeEventListener('beforeunload', this.warnUnsaved);
    clearTimeout(this.timer);
  },
  methods: {
    avatarSrc,
    focus() {
      this.$refs.ta?.focus();
    },
    // Programmatic edit: the DOM is updated at once (the prop lags until the parent re-renders), then
    // the selection is restored.
    setText(text, start, end) {
      const ta = this.$refs.ta;
      ta.value = text;
      this.$emit('input', text);
      this.saveDraft(text);
      ta.focus();
      ta.setSelectionRange(start, end);
    },
    insert(text) {
      const ta = this.$refs.ta;
      const v = ta.value;
      const at = ta.selectionStart + text.length;
      this.setText(v.slice(0, ta.selectionStart) + text + v.slice(ta.selectionEnd), at, at);
    },
    insertSuggestion() {
      const ta = this.$refs.ta;
      this.insert(suggestionInsert(ta.value.slice(0, ta.selectionStart), this.suggestion));
    },
    format(action) {
      const ta = this.$refs.ta;
      const r = formatText(ta.value, ta.selectionStart, ta.selectionEnd, action);
      this.setText(r.text, r.start, r.end);
    },
    onInput(e) {
      this.$emit('input', e.target.value);
      this.saveDraft(e.target.value);
      this.scheduleTrigger();
    },
    keydown(e) {
      if (this.suggestions.length && !e.isComposing) {
        const n = this.suggestions.length;
        if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
          e.preventDefault();
          this.active = (this.active + (e.key === 'ArrowDown' ? 1 : n - 1)) % n;
          return;
        }
        if ((e.key === 'Enter' && !e.ctrlKey && !e.metaKey) || e.key === 'Tab') {
          e.preventDefault();
          this.choose(this.active);
          return;
        }
        if (e.key === 'Escape') {
          e.preventDefault();
          e.stopPropagation();
          this.close();
          return;
        }
      }
      if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) this.$emit('submit');
    },
    caretMoved(e) {
      if (['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) this.scheduleTrigger();
    },

    // ---- Autocomplete ----
    scheduleTrigger() {
      clearTimeout(this.timer);
      this.timer = setTimeout(this.updateTrigger, 120);
    },
    close() {
      this.seq += 1;
      clearTimeout(this.timer);
      this.trigger = null;
      this.suggestions = [];
    },
    async updateTrigger() {
      const ta = this.$refs.ta;
      const t = ta && ta.selectionStart === ta.selectionEnd ? findTrigger(ta.value, ta.selectionStart) : null;
      if (!t || (t.char === '/' && !this.kind) || (t.char !== ':' && !this.project)) {
        this.close();
        return;
      }
      const seq = ++this.seq;
      let items = [];
      try {
        items = await this.fetchSuggestions(t);
      } catch {
        // no suggestions
      }
      if (seq !== this.seq) return; // a newer keystroke won
      this.trigger = t;
      this.suggestions = items.slice(0, 10);
      this.active = 0;
      // shortcut: counts newlines only (not soft-wrapped lines) to place the popup under the caret line.
      const style = getComputedStyle(ta);
      const line = parseFloat(style.lineHeight) || 20;
      const lines = ta.value.slice(0, t.start).split('\n').length;
      const y = parseFloat(style.paddingTop) + lines * line - ta.scrollTop;
      this.popupTop = ta.offsetTop + Math.min(Math.max(y, line), ta.clientHeight);
    },
    async fetchSuggestions(t) {
      const q = t.query;
      const p = (s) => projectApi(this.project, s);
      switch (t.char) {
        case '@':
          return (await api.get(p('/members/all'), { query: q, per_page: 10 })).map((u) => ({ text: `@${u.username}`, label: u.username, hint: u.name, user: u }));
        case '#':
          return (await api.get(p('/issues'), /^\d+$/.test(q) ? { 'iids[]': q } : { search: q, per_page: 10 }))
            .map((i) => ({ text: `#${i.iid}`, label: `#${i.iid}`, hint: i.title }));
        case '!':
          return (await api.get(p('/merge_requests'), { search: q, per_page: 10 })).map((m) => ({ text: `!${m.iid}`, label: `!${m.iid}`, hint: m.title }));
        case '~':
          return (await api.get(p('/labels'), { search: q, per_page: 10 })).map((l) => ({ text: refText('~', l.name), label: l.name, color: l.color }));
        case '%':
          return (await api.get(p('/milestones'), { search: q, state: 'active', include_ancestors: true, per_page: 10 })).map((m) => ({ text: refText('%', m.title), label: m.title }));
        case ':':
          return searchEmojis(await emojis(), q, 10).map((e) => ({ text: `:${e.name}:`, label: `:${e.name}:`, emoji: e.emoji }));
        default:
          return quickActions(this.kind, q).map((a) => ({ text: `/${a.name}`, label: `/${a.name}`, hint: a.hint }));
      }
    },
    choose(i) {
      const ta = this.$refs.ta;
      const { text, caret } = applyCompletion(ta.value, this.trigger, ta.selectionStart, this.suggestions[i].text);
      this.close();
      this.setText(text, caret, caret);
    },

    // ---- Attachments ----
    pick(e) {
      const files = [...e.target.files];
      e.target.value = '';
      this.uploadFiles(files);
    },
    dragOver(e) {
      if (!e.dataTransfer?.types.includes('Files')) return;
      e.preventDefault(); // also keeps the browser from opening the file
      e.dataTransfer.dropEffect = this.project ? 'copy' : 'none';
      this.dragging = Boolean(this.project);
    },
    drop(e) {
      if (!e.dataTransfer?.types.includes('Files')) return;
      e.preventDefault();
      this.dragging = false;
      if (this.project) this.uploadFiles([...e.dataTransfer.files]);
    },
    paste(e) {
      const files = [...(e.clipboardData?.files || [])];
      if (!this.project || !files.length) return;
      e.preventDefault();
      this.uploadFiles(files);
    },
    // One file at a time, each inserted at the caret as soon as it is uploaded; the server's size limit applies.
    async uploadFiles(files) {
      if (!files.length) return;
      if (this.uploading) {
        this.error = 'Wait for the current upload to finish.';
        return;
      }
      this.uploading = true;
      this.progress = 0;
      this.error = '';
      const total = files.reduce((n, f) => n + f.size, 0) || 1;
      let done = 0;
      const failed = [];
      for (const [i, file] of files.entries()) {
        try {
          const form = new FormData();
          form.append('file', file, file.name);
          const res = await api.upload(projectApi(this.project, this.uploadPath), form, (loaded) => {
            this.progress = Math.round(((done + Math.min(loaded, file.size)) / total) * 100);
          });
          // Project uploads answer {markdown}, wiki attachments {link: {markdown}}.
          this.insert(`${i ? '\n' : ''}${res.markdown || res.link.markdown}`);
        } catch (err) {
          failed.push(`${file.name}: ${err.message}`);
        }
        done += file.size;
      }
      this.uploading = false;
      if (failed.length) this.error = `Upload failed. ${failed.join('; ')}`;
    },

    // ---- Draft ----
    readDraft() {
      if (!this.draftKey) return null;
      try {
        return localStorage.getItem(privateKey(DRAFTS, this.draftKey));
      } catch {
        return null; // storage disabled
      }
    },
    saveDraft(text) {
      if (!this.draftKey) return;
      if (!text.trim()) {
        this.clearDraft(); // nothing worth keeping or warning about
        return;
      }
      this.unsaved = true;
      try {
        localStorage.setItem(privateKey(DRAFTS, this.draftKey), text);
      } catch {
        // storage full or disabled: the draft is only lost on reload
      }
    },
    clearDraft() {
      this.unsaved = false;
      if (!this.draftKey) return;
      try {
        localStorage.removeItem(privateKey(DRAFTS, this.draftKey));
      } catch {
        // storage disabled
      }
    },
    warnUnsaved(e) {
      if (!this.unsaved) return;
      e.preventDefault();
      e.returnValue = '';
    },
  },
};
</script>
