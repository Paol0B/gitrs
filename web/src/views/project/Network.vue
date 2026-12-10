<template>
  <div>
    <page-header title="Repository graph" description="Commits of all branches and tags, newest first.">
      <template #actions>
        <ref-selector :value="ref" :project="project" toggle-class="gl-font-monospace" @input="switchRef" />
      </template>
    </page-header>
    <gl-alert v-if="error" variant="danger" :dismissible="false" class="gl-mb-4">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <p v-else-if="!commits.length && !error" class="gl-text-subtle">No commits.</p>
    <div v-else-if="commits.length" class="app-card graph">
      <svg aria-hidden="true" :width="gutter" :height="commits.length * ROW" class="graph-lanes">
        <path v-for="(e, i) in layout.edges" :key="`e${i}`" :d="edgePath(e, x, y)" :stroke="color(e.lane)" fill="none" stroke-width="2" />
        <circle v-for="(c, i) in commits" :key="c.id" :cx="x(layout.cols[i])" :cy="y(i)" r="4" :fill="color(layout.cols[i])" />
      </svg>
      <ol class="gl-m-0 gl-list-none gl-p-0" :style="{ paddingLeft: `${gutter}px` }">
        <li v-for="c in commits" :key="c.id" class="graph-row">
          <gl-badge v-for="r in c.refs" :key="r" :variant="r === ref ? 'info' : 'neutral'" class="gl-font-monospace">{{ r }}</gl-badge>
          <router-link :to="commitUrl(c)" class="gl-min-w-0 gl-truncate gl-text-default">{{ c.title }}</router-link>
          <span class="gl-shrink-0 gl-text-sm gl-text-subtle">{{ c.author_name }} · <time-ago :date="c.authored_date" /></span>
          <code class="gl-shrink-0 gl-text-sm">{{ c.short_id }}</code>
        </li>
      </ol>
    </div>
    <div v-if="nextPage && !loading" class="gl-mt-4 gl-text-center">
      <gl-button :loading="loadingMore" @click="loadMore">Load more</gl-button>
    </div>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import { edgePath, graphLayout } from '../../code';
import PageHeader from '../../components/PageHeader.vue';
import RefSelector from '../../components/RefSelector.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { projectUrl, refUrl } from '../../utils';

const ROW = 32;
const COL = 16;
const COLORS = ['blue', 'green', 'orange', 'purple', 'red'].map((c) => `var(--gl-color-${c}-500)`);

// /-/network/<ref>: the commits of all branches and tags (300 per page) with lanes computed here;
// <ref> only marks its label.
export default {
  name: 'ProjectNetwork',
  components: { GlAlert, GlBadge, GlButton, GlLoadingIcon, PageHeader, RefSelector, TimeAgo },
  props: { project: { type: Object, required: true } },
  data: () => ({ ROW, commits: [], nextPage: null, loading: true, loadingMore: false, error: '' }),
  computed: {
    ref() {
      return this.$route.params.ref || this.project.default_branch || '';
    },
    layout() {
      return graphLayout(this.commits);
    },
    gutter() {
      return this.layout.width * COL + COL;
    },
  },
  created() {
    this.load();
  },
  methods: {
    edgePath,
    x: (col) => col * COL + COL,
    y: (row) => row * ROW + ROW / 2,
    color: (lane) => COLORS[lane % COLORS.length],
    commitUrl(c) {
      return projectUrl(this.project, `/-/commit/${c.id}`);
    },
    switchRef(ref) {
      this.$router.push(refUrl(this.project, 'network', ref)).catch(() => {});
    },
    async fetch(page) {
      const r = await api.get(`/-/projects/${this.project.id}/network`, { page });
      this.commits = Object.freeze([...this.commits, ...r.commits]);
      this.nextPage = r.next_page;
    },
    async load() {
      try {
        await this.fetch(1);
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async loadMore() {
      this.loadingMore = true;
      try {
        await this.fetch(this.nextPage);
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loadingMore = false;
      }
    },
  },
};
</script>
