<template>
  <div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="!job && !error" size="md" class="gl-my-5" />
    <template v-if="job">
      <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-pb-3">
        <status-badge :status="job.status" />
        <h1 class="gl-m-0 gl-text-size-h1">{{ job.name }}</h1>
        <span class="gl-text-subtle">
          Job #{{ job.id }}
          <template v-if="job.pipeline">
            · pipeline <router-link :to="url(`/-/pipelines/${job.pipeline.id}`)">#{{ job.pipeline.id }}</router-link>
          </template>
          · stage {{ job.stage }}
        </span>
        <div class="gl-grow"></div>
        <gl-button v-if="hasArtifacts" icon="download" :href="artifactsUrl">Download artifacts</gl-button>
        <gl-button v-if="hasArtifacts" icon="folder-open" :to="url(`/-/jobs/${job.id}/artifacts/browse`)">Browse</gl-button>
        <gl-button :href="rawUrl" target="_blank" rel="noopener">Raw log</gl-button>
        <job-actions :project="project" :job="job" size="medium" @done="onAction" @error="error = $event" />
      </div>

      <gl-alert v-if="job.status === 'failed' && job.failure_reason" variant="danger" :dismissible="false" class="gl-mb-4">
        Failure reason: {{ job.failure_reason }}
      </gl-alert>

      <div class="gl-flex gl-flex-wrap gl-gap-6">
        <div class="gl-min-w-0 gl-flex-1">
          <div class="gl-mb-2 gl-flex gl-gap-2">
            <gl-button size="small" icon="chevron-up" aria-label="Scroll to top" title="Scroll to top" @click="scroll(0)" />
            <gl-button size="small" icon="chevron-down" aria-label="Scroll to bottom" title="Scroll to bottom" @click="scroll(1)" />
          </div>
          <job-log :text="trace" :placeholder="isActive(job.status) ? 'Waiting for the job to start…' : 'This job has no log.'" />
          <gl-loading-icon v-if="isActive(job.status)" size="sm" class="gl-mt-3" />
        </div>
        <aside class="gl-w-full gl-text-sm md:gl-w-28">
          <dl class="gl-grid gl-grid-cols-2 gl-gap-2">
            <dt class="gl-font-bold">Ref</dt>
            <dd class="gl-m-0 gl-break-all"><router-link :to="treeUrl">{{ job.ref }}</router-link></dd>
            <template v-if="job.user">
              <dt class="gl-font-bold">Triggered by</dt>
              <dd class="gl-m-0"><user-link :user="job.user" :size="16" /></dd>
            </template>
            <template v-if="job.commit">
              <dt class="gl-font-bold">Commit</dt>
              <dd class="gl-m-0"><router-link :to="url(`/-/commit/${job.commit.id}`)" class="gl-font-monospace">{{ job.commit.short_id }}</router-link></dd>
            </template>
            <template v-if="job.duration">
              <dt class="gl-font-bold">Duration</dt>
              <dd class="gl-m-0">{{ formatDuration(job.duration) }}</dd>
            </template>
            <template v-if="job.queued_duration">
              <dt class="gl-font-bold">Queued</dt>
              <dd class="gl-m-0">{{ formatDuration(job.queued_duration) }}</dd>
            </template>
            <template v-if="job.started_at">
              <dt class="gl-font-bold">Started</dt>
              <dd class="gl-m-0"><time-ago :date="job.started_at" /></dd>
            </template>
            <template v-if="job.finished_at">
              <dt class="gl-font-bold">Finished</dt>
              <dd class="gl-m-0"><time-ago :date="job.finished_at" /></dd>
            </template>
            <template v-if="job.coverage !== null && job.coverage !== undefined">
              <dt class="gl-font-bold">Coverage</dt>
              <dd class="gl-m-0">{{ job.coverage }}%</dd>
            </template>
            <template v-if="job.downstream_pipeline">
              <dt class="gl-font-bold">Downstream</dt>
              <dd class="gl-m-0"><router-link :to="downstreamLink(job.downstream_pipeline, project.id).to">#{{ job.downstream_pipeline.id }}</router-link> {{ job.downstream_pipeline.status }}</dd>
            </template>
            <template v-if="job.runner">
              <dt class="gl-font-bold">Runner</dt>
              <dd class="gl-m-0">#{{ job.runner.id }} {{ job.runner.description }}</dd>
            </template>
            <template v-if="job.tag_list && job.tag_list.length">
              <dt class="gl-font-bold">Tags</dt>
              <dd class="gl-m-0 gl-flex gl-flex-wrap gl-gap-1"><gl-badge v-for="t in job.tag_list" :key="t" variant="info">{{ t }}</gl-badge></dd>
            </template>
            <template v-if="hasArtifacts">
              <dt class="gl-font-bold">Artifacts</dt>
              <dd class="gl-m-0">
                {{ job.artifacts_file ? formatSize(job.artifacts_file.size) : '' }}
                <template v-if="job.artifacts_expire_at"><br />expire <time-ago :date="job.artifacts_expire_at" /></template>
              </dd>
            </template>
          </dl>
        </aside>
      </div>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlLoadingIcon } from '@gitlab/ui';
import { api, apiUrl } from '../../api';
import { downstreamLink } from '../../ci';
import JobActions from '../../components/JobActions.vue';
import JobLog from '../../components/JobLog.vue';
import StatusBadge from '../../components/StatusBadge.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { formatDuration, formatSize, isActive, projectApi, projectUrl, refUrl } from '../../utils';

const POLL = 3000;

export default {
  name: 'ProjectJob',
  components: { GlAlert, GlBadge, GlButton, GlLoadingIcon, JobActions, JobLog, StatusBadge, TimeAgo, UserLink },
  props: { project: { type: Object, required: true } },
  data: () => ({ job: null, trace: '', error: '', timer: null }),
  computed: {
    base() {
      return projectApi(this.project, `/jobs/${this.$route.params.id}`);
    },
    rawUrl() {
      return apiUrl(`${this.base}/trace`);
    },
    artifactsUrl() {
      return apiUrl(`${this.base}/artifacts`);
    },
    hasArtifacts() {
      return Boolean(this.job.artifacts_file || (this.job.artifacts || []).some((a) => a.file_type === 'archive'));
    },
    treeUrl() {
      return refUrl(this.project, 'tree', this.job.ref);
    },
  },
  watch: {
    '$route.params.id': {
      immediate: true,
      handler() {
        this.job = null;
        this.trace = '';
        this.load();
      },
    },
  },
  beforeDestroy() {
    clearTimeout(this.timer);
  },
  methods: {
    downstreamLink,
    formatDuration,
    formatSize,
    isActive,
    url(s) {
      return projectUrl(this.project, s);
    },
    atBottom() {
      return window.innerHeight + window.scrollY >= document.body.scrollHeight - 80;
    },
    scroll(bottom) {
      window.scrollTo({ top: bottom ? document.body.scrollHeight : 0 });
    },
    // Polls job and trace every 3 s until the job finishes; follows the log when scrolled to the end.
    async load() {
      clearTimeout(this.timer);
      try {
        const [job, trace] = await Promise.all([api.get(this.base), api.text(`${this.base}/trace`)]);
        const follow = this.job && isActive(this.job.status) && this.atBottom();
        this.job = job;
        if (trace !== this.trace) {
          this.trace = trace;
          if (follow) this.$nextTick(() => this.scroll(1));
        }
        if (isActive(job.status)) this.timer = setTimeout(this.load, POLL);
      } catch (e) {
        this.error = e.status === 404 ? 'Job not found.' : e.message;
      }
    },
    onAction(job) {
      // retry creates a new job; play/cancel act on this one
      if (job && job.id && String(job.id) !== String(this.$route.params.id)) this.$router.push(this.url(`/-/jobs/${job.id}`)).catch(() => {});
      else this.load();
    },
  },
};
</script>
