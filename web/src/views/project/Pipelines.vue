<template>
  <div>
    <page-header title="Pipelines" description="Pipelines run the jobs defined in .gitlab-ci.yml for each push, tag or manual run.">
      <template v-if="level >= 30" #actions>
        <gl-button variant="confirm" :to="url('/-/pipelines/new')">Run pipeline</gl-button>
      </template>
    </page-header>
    <nav-tabs :items="tabs" />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <empty-state
      v-else-if="!pipelines.length"
      illustration="pipeline"
      :title="scope ? 'No pipelines found' : 'There are no pipelines yet'"
      description="Pipelines run automatically when you push a commit with a .gitlab-ci.yml file, or manually."
    >
      <gl-button v-if="level >= 30" variant="confirm" :to="url('/-/pipelines/new')">Run pipeline</gl-button>
    </empty-state>
    <gl-table v-else :items="pipelines" :fields="fields" stacked="md">
      <template #cell(status)="{ item }">
        <status-badge :status="item.status" :to="url(`/-/pipelines/${item.id}`)" />
      </template>
      <template #cell(pipeline)="{ item }">
        <router-link :to="url(`/-/pipelines/${item.id}`)">#{{ item.id }}</router-link>
        <gl-badge v-if="item.source" variant="neutral" class="gl-ml-2">{{ pipelineSource(item.source) }}</gl-badge>
      </template>
      <template #cell(ref)="{ item }">
        <div class="gl-flex gl-flex-col">
          <router-link :to="treeUrl(item.ref)" class="gl-font-monospace">{{ item.ref }}</router-link>
          <router-link :to="url(`/-/commit/${item.sha}`)" class="gl-font-monospace gl-text-sm gl-text-subtle">{{ item.sha.slice(0, 8) }}</router-link>
        </div>
      </template>
      <template #cell(user)="{ item }"><user-link v-if="item.user" :user="item.user" /></template>
      <template #cell(created)="{ item }"><time-ago :date="item.created_at" /></template>
      <template #cell(actions)="{ item }">
        <template v-if="level >= 30">
          <gl-button v-if="isActive(item.status)" size="small" icon="cancel" title="Cancel" aria-label="Cancel pipeline" @click="act(item, 'cancel')" />
          <gl-button v-else-if="['failed', 'canceled'].includes(item.status)" size="small" icon="retry" title="Retry" aria-label="Retry pipeline" @click="act(item, 'retry')" />
        </template>
      </template>
    </gl-table>
    <pager :info="pageInfo" />
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlLoadingIcon, GlTable } from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import EmptyState from '../../components/EmptyState.vue';
import NavTabs from '../../components/NavTabs.vue';
import Pager from '../../components/Pager.vue';
import StatusBadge from '../../components/StatusBadge.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { accessLevel, isActive, pipelineSource, projectApi, projectUrl, refUrl } from '../../utils';

const POLL = 5000;

export default {
  name: 'ProjectPipelines',
  components: { PageHeader, EmptyState, GlAlert, GlBadge, GlButton, GlLoadingIcon, GlTable, NavTabs, Pager, StatusBadge, TimeAgo, UserLink },
  props: { project: { type: Object, required: true } },
  data: () => ({
    pipelines: [], pageInfo: null, loading: true, error: '', timer: null,
    fields: [
      { key: 'status', label: 'Status' },
      { key: 'pipeline', label: 'Pipeline' },
      { key: 'ref', label: 'Ref / commit' },
      { key: 'user', label: 'Triggerer' },
      { key: 'created', label: 'Created' },
      { key: 'actions', label: '', tdClass: 'gl-text-right' },
    ],
  }),
  computed: {
    level() {
      return accessLevel(this.project);
    },
    scope() {
      return this.$route.query.scope || '';
    },
    tabs() {
      return [['', 'All'], ['running', 'Running'], ['finished', 'Finished'], ['branches', 'Branches'], ['tags', 'Tags']].map(([s, text]) => ({
        text, to: { query: { scope: s || undefined } }, active: this.scope === s,
      }));
    },
  },
  watch: {
    '$route.query': {
      immediate: true,
      handler() {
        this.loading = true;
        this.load();
      },
    },
  },
  beforeDestroy() {
    clearTimeout(this.timer);
  },
  methods: {
    isActive,
    pipelineSource,
    url(s) {
      return projectUrl(this.project, s);
    },
    treeUrl(ref) {
      return refUrl(this.project, 'tree', ref);
    },
    async load() {
      clearTimeout(this.timer);
      try {
        const r = await api.page(projectApi(this.project, '/pipelines'), { scope: this.scope, page: this.$route.query.page || 1, per_page: 20 });
        this.pipelines = r.items;
        this.pageInfo = r;
        if (r.items.some((p) => isActive(p.status))) this.timer = setTimeout(this.load, POLL);
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async act(p, action) {
      try {
        await api.post(projectApi(this.project, `/pipelines/${p.id}/${action}`));
        this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
