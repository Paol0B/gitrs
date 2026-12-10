<template>
  <div v-if="(tests && tests.head_pipeline_id) || deployed.length">
    <div v-if="tests && tests.head_pipeline_id" class="gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3">
      <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-3">
        <gl-icon :name="icon.name" :variant="icon.variant" />
        <span>Test summary: {{ summaryText }}</span>
        <div class="gl-grow"></div>
        <gl-button v-if="groups.length" size="small" category="tertiary" :aria-expanded="String(expanded)" @click="expanded = !expanded">
          {{ expanded ? 'Hide details' : 'Show details' }}
        </gl-button>
        <gl-button size="small" :to="url(`/-/pipelines/${tests.head_pipeline_id}/test_report`)">Full report</gl-button>
      </div>
      <div v-if="expanded" class="gl-mt-3">
        <div v-for="g in groups" :key="g.title" class="gl-mb-3">
          <h3 class="gl-mb-2 gl-mt-0 gl-heading-5">{{ g.title }}</h3>
          <ul class="gl-mb-0 gl-list-none gl-pl-0 gl-text-sm">
            <li v-for="(t, i) in g.items" :key="i" class="gl-break-all gl-py-1">
              <span class="gl-text-subtle">{{ t.suite }} · {{ t.classname }} ·</span> {{ t.name }}
            </li>
          </ul>
        </div>
      </div>
    </div>
    <div v-for="d in deployed" :key="d.id" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3">
      <gl-icon name="deployments" variant="success" />
      <span>
        Deployed to <router-link :to="url(`/-/environments/${d.environment.id}`)" class="gl-font-bold">{{ d.environment.name }}</router-link> <time-ago :date="d.updated_at" />
      </span>
      <div class="gl-grow"></div>
      <gl-button v-if="safeHttpUrl(d.environment.external_url)" size="small" icon="external-link" :href="safeHttpUrl(d.environment.external_url)" target="_blank" rel="noopener noreferrer">
        View app
      </gl-button>
    </div>
  </div>
</template>

<script>
import { GlButton, GlIcon } from '@gitlab/ui';
import { api } from '../api';
import { safeHttpUrl, testSummaryText } from '../ci';
import { projectUrl } from '../utils';
import TimeAgo from './TimeAgo.vue';

// Test summary (failures new to the MR's head pipeline) and the environments its head commit is
// deployed to. Re-created by the widget when the head pipeline changes, so it loads once.
export default {
  name: 'MergeRequestCi',
  components: { GlButton, GlIcon, TimeAgo },
  props: {
    project: { type: Object, required: true },
    mr: { type: Object, required: true },
  },
  data: () => ({ tests: null, deployments: [], expanded: false }),
  computed: {
    deployed() {
      return this.deployments.filter((d) => d.status === 'success' && d.environment);
    },
    summaryText() {
      return testSummaryText(this.tests);
    },
    groups() {
      const t = this.tests;
      return [
        { title: 'New failures', items: t.new_failures },
        { title: 'Existing failures', items: t.existing_failures },
        { title: 'Fixed', items: t.resolved_failures },
      ].filter((g) => g.items.length);
    },
    icon() {
      if (this.tests.new_failures.length) return { name: 'status_failed', variant: 'danger' };
      if (this.tests.existing_failures.length) return { name: 'status_warning', variant: 'warning' };
      return { name: 'status_success', variant: 'success' };
    },
  },
  created() {
    const base = `/-/projects/${this.project.id}/merge_requests/${this.mr.iid}`;
    api.get(`${base}/test_reports`).then((t) => { this.tests = t; }).catch(() => {});
    api.get(`${base}/deployments`).then((d) => { this.deployments = d; }).catch(() => {});
  },
  methods: {
    safeHttpUrl,
    url(s) {
      return projectUrl(this.project, s);
    },
  },
};
</script>
