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
          <gl-icon name="document" variant="subtle" class="gl-shrink-0" />
          <span class="gl-min-w-0 gl-truncate">{{ f }}</span>
        </router-link>
      </li>
      <li v-if="files && !results.length" class="gl-p-3 gl-text-subtle">No files match.</li>
    </ul>
  </gl-modal>
</template>

<script>
import { GlFormInput, GlIcon, GlLoadingIcon, GlModal } from '@gitlab/ui';
import { api } from '../api';
import { projectApi, refUrl } from '../utils';

// shortcut: loads at most MAX paths of the recursive tree (paged API); enough for homelab repos.
const MAX = 10000;
const cache = new Map();

// Subsequence match; consecutive characters and matches after a separator score higher.
export function fuzzyScore(query, path) {
  const s = path.toLowerCase();
  let qi = 0;
  let score = 0;
  let last = -2;
  for (let i = 0; i < s.length && qi < query.length; i += 1) {
    if (s[i] === query[qi]) {
      score += (i === last + 1 ? 5 : 1) + (i === 0 || '/._-'.includes(s[i - 1]) ? 3 : 0);
      last = i;
      qi += 1;
    }
  }
  return qi === query.length ? score - s.length / 100 : -1;
}

export default {
  name: 'FindFile',
  components: { GlFormInput, GlIcon, GlLoadingIcon, GlModal },
  props: {
    value: { type: Boolean, default: false },
    project: { type: Object, required: true },
    refName: { type: String, required: true },
  },
  data: () => ({ files: null, truncated: false, query: '', active: 0, loading: false, error: '', max: MAX }),
  computed: {
    results() {
      if (!this.files) return [];
      const q = this.query.trim().toLowerCase().replace(/\s+/g, '');
      if (!q) return this.files.slice(0, 50);
      return this.files
        .map((f) => [f, fuzzyScore(q, f)])
        .filter(([, s]) => s >= 0)
        .sort((a, b) => b[1] - a[1])
        .slice(0, 50)
        .map(([f]) => f);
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
      const key = `${this.project.id}\u0000${this.refName}`;
      if (cache.has(key)) {
        [this.files, this.truncated] = cache.get(key);
        return;
      }
      this.loading = true;
      this.error = '';
      try {
        const tree = await api.all(projectApi(this.project, '/repository/tree'), { ref: this.refName, recursive: true }, MAX);
        this.files = Object.freeze(tree.filter((e) => e.type === 'blob').map((e) => e.path));
        this.truncated = tree.length >= MAX;
        cache.set(key, [this.files, this.truncated]);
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
