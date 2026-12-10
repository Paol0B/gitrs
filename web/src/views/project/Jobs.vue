<template>
  <div>
    <page-header title="Jobs" description="Every job of this project's pipelines, newest first." />
    <nav-tabs :items="tabs" />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <empty-state v-else-if="!jobs.length" illustration="pipeline" :title="scope ? 'No jobs found' : 'There are no jobs yet'" description="Jobs are created by pipelines." />
    <gl-table v-else :items="jobs" :fields="fields" stacked="md">
      <template #cell(status)="{ item }">
        <status-badge :status="item.status" :to="url(`/-/jobs/${item.id}`)" />
      </template>
      <template #cell(job)="{ item }">
        <router-link :to="url(`/-/jobs/${item.id}`)" class="gl-font-bold">{{ item.name }}</router-link>
        <span class="gl-ml-1 gl-text-subtle">#{{ item.id }}</span>
        <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-2 gl-text-sm">
          <gl-icon :name="item.tag ? 'tag' : 'branch'" :size="12" />
          <router-link :to="refUrl(project, 'tree', item.ref)" class="gl-font-monospace">{{ item.ref }}</router-link>
          <router-link v-if="item.commit" :to="url(`/-/commit/${item.commit.id}`)" class="gl-font-monospace">{{ item.commit.short_id }}</router-link>
        </div>
      </template>
      <template #cell(pipeline)="{ item }">
        <router-link v-if="item.pipeline" :to="url(`/-/pipelines/${item.pipeline.id}`)">#{{ item.pipeline.id }}</router-link>
        <div v-if="item.user" class="gl-mt-1"><user-link :user="item.user" :size="16" /></div>
      </template>
      <template #cell(stage)="{ item }">{{ item.stage }}</template>
      <template #cell(time)="{ item }">
        <div v-if="item.duration" class="gl-flex gl-items-center gl-gap-1"><gl-icon name="timer" :size="12" /> {{ formatDuration(item.duration) }}</div>
        <div v-if="item.finished_at" class="gl-flex gl-items-center gl-gap-1 gl-text-subtle"><gl-icon name="calendar" :size="12" /> <time-ago :date="item.finished_at" /></div>
      </template>
      <template #cell(coverage)="{ item }">{{ item.coverage !== null && item.coverage !== undefined ? `${item.coverage}%` : '' }}</template>
      <template #cell(actions)="{ item }">
        <job-actions :project="project" :job="item" @done="load" @error="error = $event" />
      </template>
    </gl-table>
    <pager :info="pageInfo" />
  </div>
</template>

<script>
import { GlAlert, GlIcon, GlLoadingIcon, GlTable } from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import EmptyState from '../../components/EmptyState.vue';
import JobActions from '../../components/JobActions.vue';
import NavTabs from '../../components/NavTabs.vue';
import Pager from '../../components/Pager.vue';
import StatusBadge from '../../components/StatusBadge.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { formatDuration, isActive, projectApi, projectUrl, refUrl } from '../../utils';

const POLL = 5000;
const SCOPES = [['', 'All'], ['pending', 'Pending'], ['running', 'Running'], ['failed', 'Failed'], ['success', 'Passed'], ['manual', 'Manual']];

// GET /projects/:id/jobs with a status scope; polls while jobs are active.
export default {
  name: 'ProjectJobs',
  components: { PageHeader, EmptyState, GlAlert, GlIcon, GlLoadingIcon, GlTable, JobActions, NavTabs, Pager, StatusBadge, TimeAgo, UserLink },
  props: { project: { type: Object, required: true } },
  data: () => ({
    jobs: [], pageInfo: null, loading: true, error: '', timer: null,
    fields: [
      { key: 'status', label: 'Status' },
      { key: 'job', label: 'Job' },
      { key: 'pipeline', label: 'Pipeline' },
      { key: 'stage', label: 'Stage' },
      { key: 'time', label: 'Duration' },
      { key: 'coverage', label: 'Coverage' },
      { key: 'actions', label: '', tdClass: 'gl-text-right' },
    ],
  }),
  computed: {
    scope() {
      return this.$route.query.scope || '';
    },
    tabs() {
      return SCOPES.map(([s, text]) => ({ text, to: { query: { scope: s || undefined } }, active: this.scope === s }));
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
    formatDuration,
    refUrl,
    url(s) {
      return projectUrl(this.project, s);
    },
    async load() {
      clearTimeout(this.timer);
      try {
        const r = await api.page(projectApi(this.project, '/jobs'), { scope: this.scope, page: this.$route.query.page || 1, per_page: 20 });
        this.jobs = r.items;
        this.pageInfo = r;
        if (r.items.some((j) => isActive(j.status))) this.timer = setTimeout(this.load, POLL);
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
  },
};
</script>
