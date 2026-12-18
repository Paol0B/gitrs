<template>
  <gl-modal
    :visible="value"
    modal-id="find-file"
    title="Find file"
    size="md"
    :action-cancel="{ text: 'Close' }"
    @change="$emit('input', $event)"
    @shown="open"
  >
    <gl-form-input ref="input" v-model="query" placeholder="Search for a file by path" aria-label="File path" autocomplete="off" @keydown="onKey" />
    <p class="gl-mb-0 gl-mt-2 gl-text-sm gl-text-subtle">
      In <code>{{ refName }}</code><template v-if="files"> · {{ files.length }} files<template v-if="truncated"> (first {{ max }} only)</template></template>
    </p>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-4" />
    <p v-else-if="error" class="gl-mt-3 gl-text-danger">{{ error }}</p>
    <ul v-else class="gl-m-0 gl-mt-3 gl-max-h-31 gl-list-none gl-overflow-y-auto gl-p-0" role="listbox" aria-label="Matching files">
      <li v-for="(f, i) in results" :key="f" @mouseenter="active = i">
        <router-link
          :to="blobUrl(f)"
          role="option"
          :aria-selected="String(i === active)"
          class="app-search-option gl-font-monospace"
          :class="{ active: i === active }"
        >
          <file-icon :name="f" class="gl-shrink-0" />
          <span class="gl-min-w-0 gl-truncate">{{ f }}</span>
        </router-link>
      </li>
      <li v-if="files && !results.length" class="gl-p-3 gl-text-subtle">No files match.</li>
    </ul>
  </gl-modal>
</template>

<script>
import { GlFormInput, GlLoadingIcon, GlModal } from '@gitlab/ui';
import FileIcon from './FileIcon.vue';
import { fuzzyFind } from '../code';
import { MAX_FILES, repoFiles } from '../repo';
import { refUrl } from '../utils';

export default {
  name: 'FindFile',
  components: { FileIcon, GlFormInput, GlLoadingIcon, GlModal },
  props: {
    value: { type: Boolean, default: false },
    project: { type: Object, required: true },
    refName: { type: String, required: true },
  },
  data: () => ({ files: null, truncated: false, query: '', active: 0, loading: false, error: '', max: MAX_FILES }),
  computed: {
    results() {
      return this.files ? fuzzyFind(this.files, this.query) : [];
    },
  },
  watch: {
    query() {
      this.active = 0;
    },
    $route() {
      if (this.value) this.$emit('input', false);
    },
  },
  methods: {
    blobUrl(path) {
      return refUrl(this.project, 'blob', this.refName, path);
    },
    async open() {
      this.$refs.input.$el.focus();
      this.loading = true;
      this.error = '';
      try {
        const r = await repoFiles(this.project, this.refName);
        this.files = r.files;
        this.truncated = r.truncated;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    onKey(e) {
      const n = this.results.length;
      if (e.key === 'ArrowDown' && n) {
        e.preventDefault();
        this.active = (this.active + 1) % n;
      } else if (e.key === 'ArrowUp' && n) {
        e.preventDefault();
        this.active = (this.active - 1 + n) % n;
      } else if (e.key === 'Enter' && n) {
        e.preventDefault();
        this.$router.push(this.blobUrl(this.results[this.active])).catch(() => {});
        this.$emit('input', false);
      }
    },
  },
};
</script>
