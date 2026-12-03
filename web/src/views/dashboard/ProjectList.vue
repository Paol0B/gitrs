<template>
  <div class="page">
    <page-header
      :title="mode === 'dashboard' ? 'Projects' : 'Explore projects'"
      :description="mode === 'dashboard' ? 'Projects you are a member of or own.' : 'Projects you can see on this instance: public ones, internal ones once signed in, and yours.'"
    >
      <template v-if="session.user" #actions>
        <gl-button variant="confirm" to="/projects/new">New project</gl-button>
      </template>
    </page-header>
    <nav-tabs v-if="mode === 'dashboard'" :items="tabs" />
    <filter-bar
      :value="$route.query.search || ''"
      placeholder="Filter by name"
      :storage-key="`projects-${mode}`"
      :sort-options="sortOptions"
      :sort="sort"
      :direction="direction"
      @search="setQuery({ search: $event })"
      @sort="setQuery({ order_by: $event.sort, sort: $event.direction })"
    />
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="loading" size="md" class="gl-my-5" />
    <project-rows v-else :projects="projects" :empty="emptyText" />
    <pager :info="pageInfo" />
  </div>
</template>

<script>
import { GlAlert, GlButton, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import FilterBar from '../../components/FilterBar.vue';
import NavTabs from '../../components/NavTabs.vue';
import PageHeader from '../../components/PageHeader.vue';
import Pager from '../../components/Pager.vue';
import ProjectRows from '../../components/ProjectRows.vue';
import { session } from '../../session';

export default {
  name: 'ProjectList',
  components: { FilterBar, GlAlert, GlButton, GlLoadingIcon, NavTabs, PageHeader, Pager, ProjectRows },
  props: { mode: { type: String, required: true } }, // dashboard | explore
  data() {
    return {
      session, projects: [], pageInfo: null, loading: true, error: '',
      sortOptions: [
        { value: 'last_activity_at', text: 'Updated date' },
        { value: 'created_at', text: 'Created date' },
        { value: 'name', text: 'Name' },
      ],
    };
  },
  computed: {
    owned() {
      return this.$route.query.owned === 'true';
    },
    sort() {
      return this.$route.query.order_by || 'last_activity_at';
    },
    direction() {
      return this.$route.query.sort || (this.sort === 'name' ? 'asc' : 'desc');
    },
    tabs() {
      const q = { ...this.$route.query, page: undefined };
      return [
        { text: 'Yours', to: { query: { ...q, owned: undefined } }, active: !this.owned },
        { text: 'Owned', to: { query: { ...q, owned: 'true' } }, active: this.owned },
      ];
    },
    emptyText() {
      if (this.$route.query.search) return 'No projects match your search';
      return this.mode === 'dashboard' ? "You don't have any projects yet" : 'There are no projects to explore yet';
    },
  },
  watch: {
    $route: { handler: 'load', immediate: true },
  },
  methods: {
    setQuery(patch) {
      const query = { ...this.$route.query, ...patch, page: undefined };
      Object.keys(query).forEach((k) => (query[k] === '' || query[k] === undefined) && delete query[k]);
      this.$router.push({ query }).catch(() => {});
    },
    async load() {
      document.title = `${this.mode === 'dashboard' ? 'Projects' : 'Explore projects'} · gitrs`;
      this.loading = true;
      this.error = '';
      const q = { search: this.$route.query.search, order_by: this.sort, sort: this.direction, page: this.$route.query.page || 1, per_page: 20 };
      if (this.mode === 'dashboard') {
        if (this.owned) q.owned = true;
        else q.membership = true;
      }
      try {
        const r = await api.page('/projects', q);
        this.projects = r.items;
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
