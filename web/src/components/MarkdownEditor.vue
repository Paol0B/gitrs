<template>
  <div class="gl-rounded-base gl-border-1 gl-border-solid gl-border-default">
    <div class="gl-flex gl-items-center gl-gap-2 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-2 gl-py-1">
      <gl-button category="tertiary" size="small" :selected="!preview" @click="preview = false">Write</gl-button>
      <gl-button category="tertiary" size="small" :selected="preview" @click="preview = true">Preview</gl-button>
      <div class="gl-grow"></div>
      <template v-if="project">
        <gl-button icon="paperclip" category="tertiary" size="small" :loading="uploading" @click="$refs.file.click()">
          Attach a file
        </gl-button>
        <input ref="file" type="file" class="gl-hidden" @change="upload" />
      </template>
    </div>
    <textarea
      v-show="!preview"
      ref="ta"
      :value="value"
      :placeholder="placeholder"
      :rows="rows"
      class="form-control gl-form-input !gl-border-0 !gl-shadow-none md-textarea"
      @input="$emit('input', $event.target.value)"
      @keydown.ctrl.enter="$emit('submit')"
      @keydown.meta.enter="$emit('submit')"
    ></textarea>
    <div v-if="preview" class="gl-min-h-11 gl-p-3">
      <markdown-view v-if="value" :text="value" :project-path="project && project.path_with_namespace" />
      <p v-else class="gl-text-subtle">Nothing to preview.</p>
    </div>
    <gl-alert v-if="error" variant="danger" class="gl-m-2" @dismiss="error = ''">{{ error }}</gl-alert>
  </div>
</template>

<script>
import { GlAlert, GlButton } from '@gitlab/ui';
import { api } from '../api';
import { projectApi } from '../utils';
import MarkdownView from './MarkdownView.vue';

export default {
  name: 'MarkdownEditor',
  components: { GlAlert, GlButton, MarkdownView },
  props: {
    value: { type: String, default: '' },
    // When set, enables "Attach a file" (project uploads) and references in preview.
    project: { type: Object, default: null },
    placeholder: { type: String, default: 'Write a comment or drag your files here…' },
    rows: { type: Number, default: 6 },
  },
  data: () => ({ preview: false, uploading: false, error: '' }),
  methods: {
    insert(text) {
      const ta = this.$refs.ta;
      const v = this.value || '';
      const start = ta ? ta.selectionStart : v.length;
      const end = ta ? ta.selectionEnd : v.length;
      this.$emit('input', `${v.slice(0, start)}${text}${v.slice(end)}`);
    },
    async upload(e) {
      const file = e.target.files[0];
      e.target.value = '';
      if (!file) return;
      this.uploading = true;
      this.error = '';
      try {
        const form = new FormData();
        form.append('file', file);
        const res = await api.post(projectApi(this.project, '/uploads'), form);
        this.insert(res.markdown);
      } catch (err) {
        this.error = `Upload failed: ${err.message}`;
      } finally {
        this.uploading = false;
      }
    },
    focus() {
      this.$refs.ta?.focus();
    },
  },
};
</script>
