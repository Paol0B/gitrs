<template>
  <div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="!pipeline && !error" size="md" class="gl-my-5" />
    <template v-if="pipeline">
      <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-pb-3">
        <status-badge :status="pipeline.status" />
        <h1 class="gl-m-0 gl-text-size-h1">Pipeline #{{ pipeline.id }}</h1>
        <span class="gl-text-subtle">
          created <time-ago :date="pipeline.created_at" />
          <template v-if="pipeline.user"> by <user-link :user="pipeline.user" :size="16" /></template>
        </span>
        <div class="gl-grow"></div>
        <template v-if="level >= 30">
          <gl-button v-if="isActive(pipeline.status)" :loading="busy" @click="act('cancel')">Cancel pipeline</gl-button>
          <gl-button v-if="['failed', 'canceled'].includes(pipeline.status)" :loading="busy" @click="act('retry')">Retry</gl-button>
        </template>
        <gl-button v-if="level >= 50 && !isActive(pipeline.status)" variant="danger" category="secondary" @click="remove">Delete</gl-button>
      </div>
      <p class="gl-flex gl-flex-wrap gl-items-center gl-gap-2">
        <gl-icon :name="pipeline.tag ? 'tag' : 'branch'" />
        <router-link :to="treeUrl" class="gl-font-monospace">{{ pipeline.ref }}</router-link>
        <gl-icon name="commit" />
        <router-link :to="url(`/-/commit/${pipeline.sha}`)" class="gl-font-monospace">{{ pipeline.sha.slice(0, 8) }}</router-link>
        <gl-badge v-if="pipeline.source" variant="neutral">{{ pipelineSource(pipeline.source) }}</gl-badge>
        <span v-if="pipeline.duration" class="gl-text-subtle">· took {{ formatDuration(pipeline.duration) }}</span>
        <span v-if="pipeline.queued_duration" class="gl-text-subtle">· queued {{ formatDuration(pipeline.queued_duration) }}</span>
        <span v-if="pipeline.coverage" class="gl-text-subtle">· coverage {{ pipeline.coverage }}%</span>
      </p>
      <gl-alert v-if="pipeline.yaml_errors" variant="danger" :dismissible="false" title="Invalid CI configuration" class="gl-mb-4">
        {{ pipeline.yaml_errors }}
      </gl-alert>

      <nav-tabs v-if="hasTests || tab" :items="tabs" />
      <test-report v-if="tab === 'test_report'" :key="summary ? summary.total.count : -1" :report-url="`${base}/test_report`" :summary="summary || emptySummary" />
      <template v-else>
        <p v-if="!stages.length && !pipeline.yaml_errors" class="gl-text-subtle">This pipeline has no jobs.</p>
        <div class="pipeline-stages">
          <div v-for="stage in stages" :key="stage.name" class="pipeline-stage">
            <div class="gl-mb-3 gl-font-bold gl-capitalize">{{ stage.name }}</div>
            <div
              v-for="job in stage.jobs"
              :key="job.id"
              class="gl-mb-2 gl-flex gl-items-center gl-gap-2 gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-bg-default gl-px-3 gl-py-2"
            >
              <gl-icon :name="ciStatus(job.status).icon" :aria-label="job.status" />
              <gl-icon v-if="job.bridge" name="trigger-source" :size="12" class="gl-shrink-0" variant="subtle" aria-label="Trigger job" />
              <router-link :to="url(`/-/jobs/${job.id}`)" class="gl-min-w-0 gl-grow gl-truncate gl-text-default" :title="`${job.name} - ${job.status}`">
                {{ job.name }}
              </router-link>
              <router-link
                v-if="links[job.id]"
                :to="links[job.id].to"
                class="gl-flex gl-shrink-0 gl-items-center gl-gap-1 gl-text-sm"
                :title="`Downstream pipeline #${job.downstream_pipeline.id} - ${job.downstream_pipeline.status}`"
              >
                <gl-icon :name="ciStatus(job.downstream_pipeline.status).icon" :size="12" />#{{ job.downstream_pipeline.id }}
              </router-link>
              <gl-badge v-if="job.allow_failure && job.status === 'failed'" variant="warning">allowed to fail</gl-badge>
              <job-actions :project="project" :job="job" @done="load" @error="error = $event" />
            </div>
          </div>
        </div>
        <template v-if="bridges.length">
          <h2 class="gl-mt-5 gl-heading-3">Downstream</h2>
          <ul class="gl-list-none gl-pl-0">
            <li v-for="b in bridges" :key="b.id" class="gl-mb-2 gl-flex gl-flex-wrap gl-items-center gl-gap-2">
              <template v-if="links[b.id]">
                <status-badge :status="b.downstream_pipeline.status" :to="links[b.id].to" />
                <router-link :to="links[b.id].to">#{{ b.downstream_pipeline.id }}</router-link>
                <span v-if="links[b.id].project" class="gl-font-monospace">{{ links[b.id].project }}</span>
                <gl-badge variant="neutral">{{ pipelineSource(b.downstream_pipeline.source) }}</gl-badge>
              </template>
              <template v-else>
                <status-badge :status="b.status" />
                <span class="gl-text-subtle">No downstream pipeline</span>
              </template>
              <span class="gl-text-subtle">· triggered by <router-link :to="url(`/-/jobs/${b.id}`)">{{ b.name }}</router-link></span>
            </li>
          </ul>
        </template>
      </template>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import { downstreamLink, pipelineStages } from '../../ci';
import { confirmAction } from '../../confirm';
import JobActions from '../../components/JobActions.vue';
import NavTabs from '../../components/NavTabs.vue';
import StatusBadge from '../../components/StatusBadge.vue';
import TestReport from '../../components/TestReport.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { accessLevel, ciStatus, formatDuration, isActive, pipelineSource, projectApi, projectUrl, refUrl } from '../../utils';

const POLL = 5000;

export default {
  name: 'ProjectPipeline',
  components: { GlAlert, GlBadge, GlButton, GlIcon, GlLoadingIcon, JobActions, NavTabs, StatusBadge, TestReport, TimeAgo, UserLink },
  props: { project: { type: Object, required: true } },
  data: () => ({
    pipeline: null, jobs: [], bridges: [], summary: null, busy: false, error: '', timer: null,
    emptySummary: { total: { count: 0 }, test_suites: [] },
  }),
  computed: {
    base() {
      return projectApi(this.project, `/pipelines/${this.$route.params.id}`);
    },
    level() {
      return accessLevel(this.project);
    },
    treeUrl() {
      return refUrl(this.project, 'tree', this.pipeline.ref);
    },
    // Trigger jobs are not in /jobs: the graph merges /bridges.
    stages() {
      return pipelineStages(this.jobs, this.bridges);
    },
    // Downstream pipeline links by bridge id (none while it is not created, or private).
    links() {
      return Object.fromEntries(this.bridges.filter((b) => b.downstream_pipeline).map((b) => [b.id, downstreamLink(b.downstream_pipeline, this.project.id)]));
    },
    tab() {
      return this.$route.params.tab || '';
    },
    hasTests() {
      return Boolean(this.summary && (this.summary.total.count || this.summary.test_suites.length));
    },
    tabs() {
      const base = this.url(`/-/pipelines/${this.pipeline.id}`);
      return [
        { text: 'Pipeline', to: base, active: !this.tab },
        { text: 'Tests', to: `${base}/test_report`, count: this.summary ? this.summary.total.count : undefined, active: this.tab === 'test_report' },
      ];
    },
  },
  watch: {
    '$route.params.id': {
      immediate: true,
      handler() {
        this.pipeline = null;
        this.summary = null;
        this.load();
      },
    },
  },
  beforeDestroy() {
    clearTimeout(this.timer);
  },
  methods: {
    ciStatus,
    formatDuration,
    isActive,
    pipelineSource,
    url(s) {
      return projectUrl(this.project, s);
    },
    async load() {
      clearTimeout(this.timer);
      try {
        const [pipeline, jobs, bridges, summary] = await Promise.all([
          api.get(this.base),
          api.all(`${this.base}/jobs`),
          api.all(`${this.base}/bridges`),
          api.get(`${this.base}/test_report_summary`).catch(() => null),
        ]);
        this.pipeline = pipeline;
        this.jobs = jobs;
        this.bridges = bridges;
        this.summary = summary;
        if (isActive(pipeline.status) || [...jobs, ...bridges].some((j) => isActive(j.status))) this.timer = setTimeout(this.load, POLL);
      } catch (e) {
        this.error = e.status === 404 ? 'Pipeline not found.' : e.message;
      }
    },
    async act(action) {
      this.busy = true;
      try {
        await api.post(`${this.base}/${action}`);
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.busy = false;
      }
    },
    async remove() {
      if (!(await confirmAction({ title: 'Delete pipeline', body: 'Delete this pipeline with its jobs, logs and artifacts? This cannot be undone.', ok: 'Delete pipeline' }))) return;
      try {
        await api.del(this.base);
        this.$router.push(this.url('/-/pipelines')).catch(() => {});
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
