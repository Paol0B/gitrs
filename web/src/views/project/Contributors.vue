<template>
  <div>
    <page-header title="Contributors">
      <template #description>Commits, additions and deletions per author on <code>{{ ref }}</code>.</template>
      <template #actions>
        <ref-selector :value="ref" :project="project" toggle-class="gl-font-monospace" @input="switchRef" />
      </template>
    </page-header>
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="loading" size="md" class="gl-my-5" />
    <p v-else-if="!rows.length" class="gl-text-subtle">No commits.</p>
    <div v-else class="gl-overflow-x-auto">
      <table class="app-table">
        <thead>
          <tr>
            <th scope="col">Author</th>
            <th v-for="m in METRICS" :key="m.key" scope="col">{{ m.label }}</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="r in rows" :key="r.author_email + r.author_name">
            <td>
              <commit-author :commit="r" :size="24" />
              <div class="gl-text-sm gl-text-subtle">{{ r.author_email }}</div>
            </td>
            <td v-for="m in METRICS" :key="m.key" class="gl-whitespace-nowrap">
              <span class="contrib-bar" aria-hidden="true"><span :style="{ width: `${(100 * r[m.key]) / (max[m.key] || 1)}%`, background: m.color }"></span></span>
              {{ r[m.key] }}
            </td>
          </tr>
        </tbody>
      </table>
    </div>
  </div>
</template>

<script>
import { GlAlert, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import CommitAuthor from '../../components/CommitAuthor.vue';
import PageHeader from '../../components/PageHeader.vue';
import RefSelector from '../../components/RefSelector.vue';
import { refUrl } from '../../utils';

const METRICS = [
  { key: 'commits', label: 'Commits', color: 'var(--gl-color-blue-500)' },
  { key: 'additions', label: 'Additions', color: 'var(--gl-color-green-500)' },
  { key: 'deletions', label: 'Deletions', color: 'var(--gl-color-red-500)' },
];

// /-/graphs/<ref>: per-author totals from one git log --numstat pass on the server.
export default {
  name: 'ProjectContributors',
  components: { CommitAuthor, GlAlert, GlLoadingIcon, PageHeader, RefSelector },
  props: { project: { type: Object, required: true } },
  data: () => ({ METRICS, rows: [], loading: true, error: '' }),
  computed: {
    ref() {
      return this.$route.params.ref || this.project.default_branch || '';
    },
    max() {
      return Object.fromEntries(METRICS.map((m) => [m.key, Math.max(0, ...this.rows.map((r) => r[m.key]))]));
    },
  },
  watch: {
    ref: { handler: 'load', immediate: true },
  },
  methods: {
    switchRef(ref) {
      this.$router.push(refUrl(this.project, 'graphs', ref)).catch(() => {});
    },
    async load() {
      this.loading = true;
      this.error = '';
      const ref = this.ref;
      try {
        const list = await api.get(`/-/projects/${this.project.id}/contributors`, { ref });
        if (ref !== this.ref) return; // a newer ref won
        // In the shape CommitAuthor reads.
        this.rows = Object.freeze(list.map((c) => ({ ...c, author: c.user, author_name: c.name, author_email: c.email })));
      } catch (e) {
        this.error = e.status === 503 ? 'Counting the contributions took too long for this repository.' : e.message;
      } finally {
        this.loading = false;
      }
    },
  },
};
</script>
