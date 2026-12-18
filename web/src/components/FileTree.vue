<template>
  <aside class="file-tree" :class="{ closed: !open }" aria-label="Repository files">
    <div class="ft-head">
      <button type="button" class="ft-toggle" :aria-expanded="String(open)" :title="open ? 'Hide file tree' : 'Show file tree'" :aria-label="open ? 'Hide file tree' : 'Show file tree'" @click="setOpen(!open)">
        <gl-icon name="file-tree" />
      </button>
      <span class="ft-title">Files</span>
    </div>
    <div class="ft-body">
      <gl-form-input ref="filter" v-model="query" type="search" size="sm" placeholder="Filter files (f)" aria-label="Filter files" autocomplete="off" @keydown.enter.prevent="openFirst" @keydown.esc="query = ''" />
      <gl-loading-icon v-if="!files && !error" size="sm" class="gl-my-4" />
      <p v-else-if="error" class="ft-note gl-text-danger">{{ error }}</p>
      <ul v-else class="ft-list">
        <li v-for="r in rows" :key="r.path" class="ft-row" :class="{ active: r.path === path }">
          <span v-for="d in r.depth" :key="d" class="ft-indent"></span>
          <button v-if="r.dir" type="button" class="ft-chevron" :class="{ open: r.open }" :aria-expanded="String(r.open)" :aria-label="`${r.open ? 'Collapse' : 'Expand'} ${r.name}`" @click="toggleDir(r.path)">
            <gl-icon name="chevron-right" :size="12" />
          </button>
          <span v-else class="ft-chevron"></span>
          <router-link :to="url(r)" class="ft-link" :title="r.path">
            <file-icon :name="r.name" :folder="r.dir" :open="r.open" />
            <span class="gl-truncate">{{ r.name }}<span v-if="r.hint" class="gl-ml-2 gl-font-normal gl-text-subtle">{{ r.hint }}</span></span>
          </router-link>
        </li>
        <li v-if="!rows.length" class="ft-note">No files match.</li>
        <li v-if="truncated" class="ft-note">Only the first {{ max }} entries are listed.</li>
      </ul>
    </div>
  </aside>
</template>

<script>
import { GlFormInput, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import FileIcon from './FileIcon.vue';
import { fileTree, fuzzyFind, treeRows } from '../code';
import { splitRefPath } from '../refs';
import { MAX_FILES, repoFiles } from '../repo';
import { readLocal, refUrl, typing, writeLocal } from '../utils';

const OPEN_KEY = 'gitrs:filetree:open';

// The repository as a collapsible tree next to the tree, blob and blame pages: the folders above
// the current path are open, the filter (also on "f") fuzzy-matches the whole repository. It is
// mounted by the project layout, so it keeps its state while the page beside it changes.
export default {
  name: 'FileTree',
  components: { FileIcon, GlFormInput, GlIcon, GlLoadingIcon },
  props: { project: { type: Object, required: true } },
  data: () => ({
    open: readLocal(OPEN_KEY, true), refName: '', path: '', files: null, truncated: false, error: '', query: '', expanded: {}, max: MAX_FILES,
  }),
  computed: {
    tree() {
      return fileTree(this.files || []);
    },
    rows() {
      if (!this.query.trim()) return treeRows(this.tree, this.expanded);
      return fuzzyFind(this.files, this.query, 100).map((path) => {
        const cut = path.lastIndexOf('/');
        return { depth: 0, name: path.slice(cut + 1), hint: path.slice(0, Math.max(cut, 0)), path, dir: false };
      });
    },
  },
  watch: {
    '$route.params.refpath': { handler: 'sync', immediate: true },
  },
  mounted() {
    document.addEventListener('keydown', this.shortcut);
    window.addEventListener('scroll', this.onScroll, { passive: true });
    this.onScroll();
  },
  beforeDestroy() {
    document.removeEventListener('keydown', this.shortcut);
    window.removeEventListener('scroll', this.onScroll);
  },
  methods: {
    url(row) {
      return refUrl(this.project, row.dir ? 'tree' : 'blob', this.refName, row.path);
    },
    setOpen(v) {
      this.open = v;
      writeLocal(OPEN_KEY, v);
      if (v) this.load();
    },
    // The tree ends at the bottom of the window: it grows by what has scrolled away above it.
    onScroll() {
      const y = Math.min(window.scrollY, 64);
      if (y === this.scrolled) return;
      this.scrolled = y;
      this.$el.style.setProperty('--ft-scroll', `${y}px`);
    },
    toggleDir(path) {
      this.expanded = { ...this.expanded, [path]: !this.expanded[path] };
    },
    shortcut(e) {
      if (e.key !== 'f' || e.ctrlKey || e.metaKey || e.altKey || typing(e.target) || document.querySelector('.modal.show')) return;
      e.preventDefault();
      this.setOpen(true);
      this.$nextTick(() => this.$refs.filter.$el.focus());
    },
    openFirst() {
      if (this.query.trim() && this.rows.length) this.$router.push(this.url(this.rows[0])).catch(() => {});
    },
    async sync(refpath) {
      const { ref, path } = await splitRefPath(this.project, refpath);
      if (refpath !== this.$route.params.refpath) return; // a newer navigation won
      if (ref !== this.refName) {
        this.files = null;
        this.expanded = {};
      }
      this.refName = ref;
      this.path = path;
      // Open the folders above the current path, and the path itself when it is a folder.
      const parts = path ? path.split('/') : [];
      this.expanded = { ...this.expanded, ...Object.fromEntries(parts.map((_, i) => [parts.slice(0, i + 1).join('/'), true])) };
      await this.load();
      const row = this.$el.querySelector('.ft-row.active');
      if (row) row.scrollIntoView({ block: 'nearest' });
    },
    async load() {
      if (!this.open || !this.refName) return;
      const ref = this.refName;
      try {
        const r = await repoFiles(this.project, ref);
        if (ref !== this.refName) return;
        this.files = r.files;
        this.truncated = r.truncated;
        this.error = '';
      } catch (e) {
        if (ref === this.refName) this.error = e.message;
      }
      await this.$nextTick();
    },
  },
};
</script>
