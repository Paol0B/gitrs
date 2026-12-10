<template>
  <div>
    <page-header title="Package registry" description="Packages published to this project: generic files, npm, NuGet and Cargo." />
    <nav-tabs :items="tabs" />
    <filter-bar
      :value="$route.query.search || ''"
      placeholder="Filter by name"
      :sort-options="$options.SORTS"
      :sort="sort"
      :direction="direction"
      @search="setQuery({ search: $event })"
      @sort="setQuery({ order_by: $event.sort, sort: $event.direction })"
    />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <template v-else-if="!packages.length">
      <empty-state
        :illustration="$route.query.search ? 'search' : 'packages'"
        :title="$route.query.search ? 'No results found' : `There are no ${type ? `${packageTypeName(type)} ` : ''}packages yet`"
        :description="$route.query.search ? 'Change the search and try again.' : 'Publish packages with the commands below, authenticating with a personal access token with the api scope (or $CI_JOB_TOKEN in CI/CD jobs).'"
      />
      <template v-if="!$route.query.search">
        <section v-for="t in shownTypes" :key="t.value" class="gl-mx-auto gl-max-w-limited">
          <h2 class="gl-heading-4">{{ t.text }}</h2>
          <command-blocks :blocks="instructions(t.value)" />
        </section>
      </template>
    </template>
    <ul v-else class="app-list">
      <li v-for="p in packages" :key="p.id" class="list-row">
        <gl-icon name="package" variant="subtle" />
        <div class="list-row-main">
          <div class="list-row-title">
            <router-link :to="url(`/-/packages/${p.id}`)" class="gl-break-all">{{ p.name }}</router-link>
            <gl-badge variant="neutral">{{ packageTypeName(p.package_type) }}</gl-badge>
            <gl-badge v-for="t in p.tags || []" :key="t.name" variant="info" icon="tag">{{ t.name }}</gl-badge>
          </div>
          <div class="list-row-meta">{{ p.version }} · published <time-ago :date="p.created_at" /></div>
        </div>
        <gl-button
          v-if="canDelete"
          size="small"
          icon="remove"
          variant="danger"
          category="secondary"
          :aria-label="`Delete ${p.name} ${p.version}`"
          title="Delete package"
          @click="remove(p)"
        />
      </li>
    </ul>
    <pager :info="pageInfo" />
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import CommandBlocks from '../../components/CommandBlocks.vue';
import EmptyState from '../../components/EmptyState.vue';
import FilterBar from '../../components/FilterBar.vue';
import NavTabs from '../../components/NavTabs.vue';
import PageHeader from '../../components/PageHeader.vue';
import Pager from '../../components/Pager.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { confirmAction } from '../../confirm';
import { PACKAGE_TYPES, packageInstructions, packageTypeName } from '../../packages';
import { session } from '../../session';
import { accessLevel, ACCESS, projectApi, projectUrl } from '../../utils';

// /-/packages: the project's packages, by type (?type=), name search and sort, all in the query.
export default {
  name: 'ProjectPackages',
  components: { CommandBlocks, EmptyState, FilterBar, GlAlert, GlBadge, GlButton, GlIcon, GlLoadingIcon, NavTabs, PageHeader, Pager, TimeAgo },
  SORTS: [
    { value: 'created_at', text: 'Published' },
    { value: 'name', text: 'Name' },
    { value: 'version', text: 'Version' },
    { value: 'type', text: 'Type' },
  ],
  props: { project: { type: Object, required: true } },
  data: () => ({ packages: [], pageInfo: null, loading: true, error: '' }),
  computed: {
    type() {
      return PACKAGE_TYPES.some((t) => t.value === this.$route.query.type) ? this.$route.query.type : '';
    },
    shownTypes() {
      return PACKAGE_TYPES.filter((t) => !this.type || t.value === this.type);
    },
    sort() {
      return this.$route.query.order_by || 'created_at';
    },
    direction() {
      return this.$route.query.sort || (this.sort === 'created_at' ? 'desc' : 'asc');
    },
    tabs() {
      return [{ value: '', text: 'All' }, ...PACKAGE_TYPES].map((t) => ({
        text: t.text,
        to: { query: { ...this.$route.query, type: t.value || undefined, page: undefined } },
        active: this.type === t.value,
      }));
    },
    canDelete() {
      return accessLevel(this.project) >= ACCESS.MAINTAINER;
    },
  },
  watch: {
    '$route.query': { handler: 'load', immediate: true },
  },
  methods: {
    packageTypeName,
    url(s) {
      return projectUrl(this.project, s);
    },
    instructions(type) {
      const at = { origin: window.location.origin, projectId: this.project.id, rootNamespace: this.project.path_with_namespace.split('/')[0], username: session.user && session.user.username };
      return packageInstructions(type, at);
    },
    setQuery(patch) {
      const query = { ...this.$route.query, ...patch, page: undefined };
      Object.keys(query).forEach((k) => (query[k] === '' || query[k] === undefined) && delete query[k]);
      this.$router.push({ query }).catch(() => {});
    },
    async load() {
      document.title = `Package registry · ${this.project.name_with_namespace || this.project.path_with_namespace} · gitrs`;
      this.loading = true;
      this.error = '';
      const q = this.$route.query;
      try {
        const r = await api.page(projectApi(this.project, '/packages'), {
          package_type: this.type || undefined, package_name: q.search, order_by: this.sort, sort: this.direction, page: q.page || 1, per_page: 20,
        });
        this.packages = r.items;
        this.pageInfo = r;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async remove(p) {
      if (!(await confirmAction({ title: 'Delete package', body: `Delete ${p.name} ${p.version} and all its files? This cannot be undone.`, ok: 'Delete package' }))) return;
      try {
        await api.del(projectApi(this.project, `/packages/${p.id}`));
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
