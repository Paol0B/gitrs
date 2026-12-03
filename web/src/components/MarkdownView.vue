<template>
  <div>
    <gl-loading-icon v-if="loading" size="sm" class="gl-my-3" />
    <p v-else-if="error" class="gl-text-danger">{{ error }}</p>
    <safe-html v-else class="gl-markdown md" :html="rendered" />
  </div>
</template>

<script>
import { GlLoadingIcon } from '@gitlab/ui';
import { api } from '../api';
import SafeHtml from './SafeHtml.vue';

const cache = new Map();
const MAX_CACHE = 300;

export default {
  name: 'MarkdownView',
  components: { GlLoadingIcon, SafeHtml },
  props: {
    text: { type: String, default: '' },
    // Server-rendered HTML when the API already returns it (e.g. description_html).
    html: { type: String, default: null },
    projectPath: { type: String, default: null },
  },
  data: () => ({ rendered: '', loading: false, error: '' }),
  watch: {
    text: { handler: 'render', immediate: true },
    html: 'render',
  },
  methods: {
    async render() {
      this.error = '';
      if (this.html !== null) {
        this.rendered = this.html;
        return;
      }
      if (!this.text) {
        this.rendered = '';
        return;
      }
      const key = `${this.projectPath}\u0000${this.text}`;
      if (cache.has(key)) {
        this.rendered = cache.get(key);
        return;
      }
      this.loading = true;
      try {
        const body = { text: this.text, gfm: true };
        if (this.projectPath) body.project = this.projectPath;
        const { html } = await api.post('/markdown', body);
        if (cache.size >= MAX_CACHE) cache.delete(cache.keys().next().value);
        cache.set(key, html);
        this.rendered = html;
      } catch (e) {
        this.error = `Could not render markdown: ${e.message}`;
      } finally {
        this.loading = false;
      }
    },
  },
};
</script>
