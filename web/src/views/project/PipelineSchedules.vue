<template>
  <div>
    <page-header title="Pipeline schedules" description="Schedules run a pipeline on a branch or tag at regular intervals, as their owner.">
      <template #actions>
        <gl-button variant="confirm" :to="url('/-/pipeline_schedules/new')">New schedule</gl-button>
      </template>
    </page-header>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="played" variant="success" class="gl-mb-4" @dismiss="played = false">
      The pipeline is queued to run. Follow it on the <router-link :to="url('/-/pipelines')">Pipelines</router-link> page.
    </gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <empty-state v-else-if="!schedules.length" illustration="pipeline" title="There are no pipeline schedules yet" description="A schedule runs a pipeline at the times of a cron pattern, for example every night.">
      <gl-button variant="confirm" :to="url('/-/pipeline_schedules/new')">New schedule</gl-button>
    </empty-state>
    <gl-table v-else :items="schedules" :fields="fields" stacked="md">
      <template #cell(description)="{ item }">
        <span class="gl-break-words">{{ item.description || '(no description)' }}</span>
        <gl-badge v-if="!item.active" variant="neutral" class="gl-ml-2">Inactive</gl-badge>
        <div class="gl-font-monospace gl-text-sm gl-text-subtle">{{ item.cron }} · {{ item.cron_timezone }}</div>
      </template>
      <template #cell(target)="{ item }">
        <span class="gl-inline-flex gl-items-center gl-gap-1">
          <gl-icon name="branch" :size="12" />
          <router-link :to="refUrl(project, 'tree', item.ref)" class="gl-font-monospace">{{ item.ref }}</router-link>
        </span>
      </template>
      <template #cell(last_pipeline)="{ item }">
        <status-badge v-if="item.last_pipeline" :status="item.last_pipeline.status" :to="url(`/-/pipelines/${item.last_pipeline.id}`)" />
        <span v-else class="gl-text-subtle">None</span>
      </template>
      <template #cell(next_run)="{ item }">
        <time-ago v-if="item.active && item.next_run_at" :date="item.next_run_at" />
        <span v-else class="gl-text-subtle">Inactive</span>
      </template>
      <template #cell(owner)="{ item }">
        <user-link v-if="item.owner" :user="item.owner" :show-name="false" />
      </template>
      <template #cell(actions)="{ item }">
        <span class="gl-inline-flex gl-gap-1">
          <gl-button size="small" icon="play" :aria-label="`Run ${item.description || 'schedule'} now`" title="Run pipeline schedule" @click="play(item)" />
          <gl-button v-if="level >= 40 && !isOwner(item)" size="small" @click="takeOwnership(item)">Take ownership</gl-button>
          <template v-if="canDelete(item)">
            <gl-button v-if="isOwner(item)" size="small" icon="pencil" :aria-label="`Edit ${item.description || 'schedule'}`" title="Edit" :to="url(`/-/pipeline_schedules/${item.id}/edit`)" />
            <gl-button size="small" icon="remove" variant="danger" category="secondary" :aria-label="`Delete ${item.description || 'schedule'}`" title="Delete" @click="remove(item)" />
          </template>
        </span>
      </template>
    </gl-table>
    <pager :info="pageInfo" />
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlIcon, GlLoadingIcon, GlTable } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import EmptyState from '../../components/EmptyState.vue';
import PageHeader from '../../components/PageHeader.vue';
import Pager from '../../components/Pager.vue';
import StatusBadge from '../../components/StatusBadge.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { session } from '../../session';
import { accessLevel, ACCESS, projectApi, projectUrl, refUrl } from '../../utils';

// Pipeline schedules (Developer+). Only the owner edits a schedule; a Maintainer may delete it or
// take it over.
export default {
  name: 'ProjectPipelineSchedules',
  components: { EmptyState, GlAlert, GlBadge, GlButton, GlIcon, GlLoadingIcon, GlTable, PageHeader, Pager, StatusBadge, TimeAgo, UserLink },
  props: { project: { type: Object, required: true } },
  data: () => ({
    schedules: [], pageInfo: null, loading: true, error: '', played: false,
    fields: [
      { key: 'description', label: 'Description' },
      { key: 'target', label: 'Target' },
      { key: 'last_pipeline', label: 'Last pipeline' },
      { key: 'next_run', label: 'Next run' },
      { key: 'owner', label: 'Owner' },
      { key: 'actions', label: '', tdClass: 'gl-text-right gl-whitespace-nowrap' },
    ],
  }),
  computed: {
    level() {
      return accessLevel(this.project);
    },
  },
  watch: {
    '$route.query': { handler: 'load', immediate: true },
  },
  methods: {
    refUrl,
    url(s) {
      return projectUrl(this.project, s);
    },
    base(s = '') {
      return projectApi(this.project, `/pipeline_schedules${s}`);
    },
    isOwner(s) {
      return Boolean(session.user && s.owner && s.owner.id === session.user.id);
    },
    canDelete(s) {
      return this.level >= ACCESS.MAINTAINER || this.isOwner(s);
    },
    async load() {
      try {
        const r = await api.page(this.base(), { page: this.$route.query.page || 1, per_page: 20 });
        this.schedules = r.items;
        this.pageInfo = r;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async run(fn) {
      this.error = '';
      try {
        await fn();
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
    play(s) {
      return this.run(async () => {
        await api.post(this.base(`/${s.id}/play`));
        this.played = true;
      });
    },
    async takeOwnership(s) {
      const body = `Only the owner of a schedule can change it, and its pipelines run as the owner. Take ownership of "${s.description}"?`;
      if (!(await confirmAction({ title: 'Take ownership', body, ok: 'Take ownership', danger: false }))) return;
      await this.run(() => api.post(this.base(`/${s.id}/take_ownership`)));
    },
    async remove(s) {
      if (!(await confirmAction({ title: 'Delete pipeline schedule', body: `Delete the schedule "${s.description}"? Its past pipelines are kept.`, ok: 'Delete schedule' }))) return;
      await this.run(() => api.del(this.base(`/${s.id}`)));
    },
  },
};
</script>
