<template>
  <div class="page">
    <h1 class="gl-mt-0 gl-text-size-h1">Search</h1>
    <gl-form class="gl-mb-4 gl-flex gl-gap-3" @submit.prevent="submit">
      <gl-form-input v-model="term" type="search" placeholder="Search for projects, issues or merge requests" aria-label="Search" class="gl-grow" />
      <gl-button type="submit" variant="confirm">Search</gl-button>
    </gl-form>
    <template v-if="query">
      <nav-tabs :items="tabs" />
      <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
      <gl-loading-icon v-else-if="loading" size="md" class="gl-my-5" />
      <project-rows v-else-if="scope === 'projects'" :projects="results" empty="No projects match your search." />
      <empty-state v-else-if="!results.length" illustration="search" :title="`We couldn't find any ${scope === 'issues' ? 'issues' : 'merge requests'} matching ${query}`" description="Try a different search term." />
    <ul v-else class="app-list">
        <li v-for="r in results" :key="r.id" class="gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3 last:gl-border-b-0">
          <router-link :to="localPath(r.web_url)" class="gl-font-bold">{{ r.title }}</router-link>
          <gl-badge v-if="r.state !== 'opened'" variant="neutral" class="gl-ml-2">{{ r.state }}</gl-badge>
          <div class="gl-text-sm gl-text-subtle">
            {{ r.references ? r.references.full : `${scope === 'issues' ? '#' : '!'}${r.iid}` }} · opened <time-ago :date="r.created_at" />
            <template v-if="r.author"> by {{ r.author.name }}</template>
          </div>
        </li>
      </ul>
      <pager :info="pageInfo" />
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlForm, GlFormInput, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import NavTabs from '../../components/NavTabs.vue';
import EmptyState from '../../components/EmptyState.vue';
import Pager from '../../components/Pager.vue';
import ProjectRows from '../../components/ProjectRows.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { localPath } from '../../utils';

const SCOPES = [['projects', 'Projects'], ['issues', 'Issues'], ['merge_requests', 'Merge requests']];

export default {
  name: 'Search',
  components: { EmptyState, GlAlert, GlBadge, GlButton, GlForm, GlFormInput, GlLoadingIcon, NavTabs, Pager, ProjectRows, TimeAgo },
  data() {
    return { term: this.$route.query.search || '', results: [], pageInfo: null, loading: false, error: '' };
  },
  computed: {
    query() {
      return this.$route.query.search || '';
    },
    scope() {
      return SCOPES.some(([s]) => s === this.$route.query.scope) ? this.$route.query.scope : 'projects';
    },
    tabs() {
      return SCOPES.map(([s, text]) => ({ text, to: { query: { search: this.query, scope: s } }, active: this.scope === s }));
    },
  },
  watch: {
    '$route.query': { handler: 'load', immediate: true },
  },
  methods: {
    localPath,
    submit() {
      if (this.term.trim()) this.$router.push({ query: { search: this.term.trim(), scope: this.scope } }).catch(() => {});
    },
    async load() {
      document.title = 'Search · gitrs';
      this.term = this.query;
      if (!this.query) return;
      this.loading = true;
      this.error = '';
      try {
        const r = await api.page('/search', { scope: this.scope, search: this.query, page: this.$route.query.page || 1, per_page: 20 });
        this.results = r.items;
        this.pageInfo = r;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
  },
};
</script>
