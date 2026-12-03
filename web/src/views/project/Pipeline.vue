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
        <gl-badge v-if="pipeline.source" variant="neutral">{{ pipeline.source }}</gl-badge>
        <span v-if="pipeline.duration" class="gl-text-subtle">· took {{ formatDuration(pipeline.duration) }}</span>
        <span v-if="pipeline.queued_duration" class="gl-text-subtle">· queued {{ formatDuration(pipeline.queued_duration) }}</span>
      </p>
      <gl-alert v-if="pipeline.yaml_errors" variant="danger" :dismissible="false" title="Invalid CI configuration" class="gl-mb-4">
        {{ pipeline.yaml_errors }}
      </gl-alert>

      <p v-if="!jobs.length && !pipeline.yaml_errors" class="gl-text-subtle">This pipeline has no jobs.</p>
      <div class="pipeline-stages">
        <div v-for="stage in stages" :key="stage.name" class="pipeline-stage">
          <div class="gl-mb-3 gl-font-bold gl-capitalize">{{ stage.name }}</div>
          <div
            v-for="job in stage.jobs"
            :key="job.id"
            class="gl-mb-2 gl-flex gl-items-center gl-gap-2 gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-bg-default gl-px-3 gl-py-2"
          >
            <gl-icon :name="ciStatus(job.status).icon" :aria-label="job.status" />
            <router-link :to="url(`/-/jobs/${job.id}`)" class="gl-min-w-0 gl-grow gl-truncate gl-text-default" :title="`${job.name} - ${job.status}`">
              {{ job.name }}
            </router-link>
            <gl-badge v-if="job.allow_failure && job.status === 'failed'" variant="warning">allowed to fail</gl-badge>
            <job-actions :project="project" :job="job" @done="load" @error="error = $event" />
          </div>
        </div>
      </div>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import JobActions from '../../components/JobActions.vue';
import StatusBadge from '../../components/StatusBadge.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { accessLevel, ciStatus, formatDuration, isActive, projectApi, projectUrl, refUrl } from '../../utils';

const POLL = 5000;

export default {
  name: 'ProjectPipeline',
  components: { GlAlert, GlBadge, GlButton, GlIcon, GlLoadingIcon, JobActions, StatusBadge, TimeAgo, UserLink },
  props: { project: { type: Object, required: true } },
  data: () => ({ pipeline: null, jobs: [], busy: false, error: '', timer: null }),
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
    // Stage order follows job creation order (jobs are created stage by stage).
    stages() {
      const byStage = new Map();
      [...this.jobs].sort((a, b) => a.id - b.id).forEach((j) => {
        if (!byStage.has(j.stage)) byStage.set(j.stage, []);
        byStage.get(j.stage).push(j);
      });
      return [...byStage].map(([name, jobs]) => ({ name, jobs }));
    },
  },
  watch: {
    '$route.params.id': {
      immediate: true,
      handler() {
        this.pipeline = null;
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
    url(s) {
      return projectUrl(this.project, s);
    },
    async load() {
      clearTimeout(this.timer);
      try {
        const [pipeline, jobs] = await Promise.all([api.get(this.base), api.all(`${this.base}/jobs`)]);
        this.pipeline = pipeline;
        this.jobs = jobs;
        if (isActive(pipeline.status) || jobs.some((j) => isActive(j.status))) this.timer = setTimeout(this.load, POLL);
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
