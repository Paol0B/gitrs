<template>
  <aside class="gl-w-full gl-shrink-0 lg:gl-w-30" aria-label="Wiki pages">
    <div class="app-card gl-mb-4 gl-p-4">
      <markdown-view v-if="sidebarHtml !== null" :html="sidebarHtml" :uploads-base="rawBase" />
      <template v-else>
        <h2 class="gl-mb-3 gl-mt-0 gl-text-base gl-font-bold">Pages</h2>
        <ul class="gl-m-0 gl-list-none gl-p-0">
          <li v-for="r in tree" :key="`${r.depth}:${r.slug || r.title}`" :style="{ paddingLeft: `${r.depth}rem` }" class="gl-py-1">
            <router-link v-if="r.slug" :to="pageUrl(r.slug)" :class="{ 'gl-font-bold': r.slug === current }">{{ r.title }}</router-link>
            <span v-else class="gl-text-subtle"><gl-icon name="folder-o" :size="12" /> {{ r.title }}</span>
          </li>
        </ul>
      </template>
      <router-link :to="pageUrl('-/pages')" class="gl-mt-3 gl-block gl-text-sm">View all pages</router-link>
    </div>
    <div class="app-card gl-p-4">
      <label for="wiki-clone" class="gl-mb-2 gl-block gl-font-bold">Clone repository</label>
      <gl-form-input-group id="wiki-clone" :value="clone" readonly select-on-click>
        <template #append><gl-clipboard-button :text="clone" title="Copy URL" /></template>
      </gl-form-input-group>
    </div>
  </aside>
</template>

<script>
import { GlClipboardButton, GlFormInputGroup, GlIcon } from '@gitlab/ui';
import { api } from '../api';
import { cloneUrl } from '../utils';
import { wikiApi, wikiRaw, wikiTree, wikiUrl } from '../wiki';
import MarkdownView from './MarkdownView.vue';

// The wiki sidebar: the rendered `_sidebar` page when there is one, else the page tree; and the
// wiki's clone URL.
export default {
  name: 'WikiSidebar',
  components: { GlClipboardButton, GlFormInputGroup, GlIcon, MarkdownView },
  props: {
    project: { type: Object, required: true },
    pages: { type: Array, required: true }, // slugs
    current: { type: String, default: '' },
  },
  data: () => ({ sidebarHtml: null }),
  computed: {
    tree() {
      return wikiTree(this.pages.filter((s) => s !== '_sidebar'));
    },
    rawBase() {
      return wikiRaw(this.project);
    },
    clone() {
      return cloneUrl(this.project).replace(/\.git$/, '.wiki.git');
    },
  },
  watch: {
    pages: { handler: 'load', immediate: true },
  },
  methods: {
    pageUrl(slug) {
      return wikiUrl(this.project, slug);
    },
    async load() {
      if (!this.pages.includes('_sidebar')) {
        this.sidebarHtml = null;
        return;
      }
      try {
        this.sidebarHtml = (await api.get(wikiApi(this.project, '_sidebar'), { render_html: 1 })).content;
      } catch {
        this.sidebarHtml = null;
      }
    },
  },
};
</script>
