<template>
  <div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <empty-state v-if="!total.count && !summary.test_suites.length" title="There are no tests to show" description="Jobs report tests with artifacts:reports:junit." />
    <template v-else>
      <div class="gl-mb-4 gl-flex gl-flex-wrap gl-gap-6 gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-px-4 gl-py-3">
        <div v-for="s in stats" :key="s.label">
          <div class="gl-text-size-h2 gl-font-bold" :class="s.cls">{{ s.value }}</div>
          <div class="gl-text-sm gl-text-subtle">{{ s.label }}</div>
        </div>
      </div>
      <gl-loading-icon v-if="!report && !error" size="md" class="gl-my-5" />
      <template v-else-if="report && suite">
        <div class="gl-mb-3 gl-flex gl-flex-wrap gl-items-center gl-gap-3">
          <gl-button icon="arrow-left" category="tertiary" @click="openSuite(null)">All suites</gl-button>
          <h2 class="gl-m-0 gl-heading-3">{{ suite.name }}</h2>
        </div>
        <gl-alert v-if="suite.suite_error" variant="danger" :dismissible="false" class="gl-mb-3">{{ suite.suite_error }}</gl-alert>
        <gl-table key="cases" :items="cases.slice(0, limit)" :fields="caseFields" show-empty empty-text="This suite has no test cases." stacked="md">
          <template #cell(status)="{ item }">
            <span class="gl-inline-flex gl-items-center gl-gap-2">
              <gl-icon :name="ciStatus(item.status === 'error' ? 'failed' : item.status).icon" />{{ item.status }}
            </span>
          </template>
          <template #cell(name)="{ item, index }">
            <div class="gl-break-all">{{ item.name }}</div>
            <gl-button v-if="item.system_output" size="small" category="tertiary" class="gl-mt-1" :aria-expanded="String(Boolean(shown[index]))" @click="shown = { ...shown, [index]: !shown[index] }">
              {{ shown[index] ? 'Hide output' : 'View output' }}
            </gl-button>
            <pre v-if="shown[index]" class="gl-mb-0 gl-mt-2 gl-max-h-31 gl-overflow-auto gl-whitespace-pre-wrap gl-break-all">{{ item.system_output }}</pre>
          </template>
          <template #cell(classname)="{ item }"><span class="gl-break-all">{{ item.classname }}</span></template>
          <template #cell(file)="{ item }"><code v-if="item.file" class="gl-break-all">{{ item.file }}</code></template>
          <template #cell(execution_time)="{ item }">{{ testTime(item.execution_time) }}</template>
        </gl-table>
        <div v-if="cases.length > limit" class="gl-mt-3 gl-text-center">
          <gl-button @click="limit += PAGE">Show more ({{ cases.length - limit }} left)</gl-button>
        </div>
      </template>
      <gl-table v-else-if="report" key="suites" :items="report.test_suites" :fields="suiteFields" show-empty empty-text="No test suites." stacked="md">
        <template #cell(name)="{ item, index }">
          <gl-button variant="link" class="gl-break-all gl-text-left" @click="openSuite(index)">{{ item.name }}</gl-button>
          <div v-if="item.suite_error" class="gl-text-sm gl-text-danger">{{ item.suite_error }}</div>
        </template>
        <template #cell(total_time)="{ item }">{{ testTime(item.total_time) }}</template>
      </gl-table>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlIcon, GlLoadingIcon, GlTable } from '@gitlab/ui';
import { api } from '../api';
import { sortCases, successRate, testTime } from '../ci';
import { ciStatus } from '../utils';
import EmptyState from './EmptyState.vue';

const PAGE = 500;

// Tests tab of a pipeline: the summary counts (passed in), then the full report, fetched once
// because it can be large; suites list their cases, failed first.
export default {
  name: 'TestReport',
  components: { EmptyState, GlAlert, GlButton, GlIcon, GlLoadingIcon, GlTable },
  props: {
    reportUrl: { type: String, required: true },
    summary: { type: Object, required: true },
  },
  data: () => ({
    PAGE, report: null, suiteIndex: null, limit: PAGE, shown: {}, error: '',
    suiteFields: [
      { key: 'name', label: 'Suite' },
      { key: 'total_time', label: 'Duration' },
      { key: 'failed_count', label: 'Failed' },
      { key: 'error_count', label: 'Errors' },
      { key: 'skipped_count', label: 'Skipped' },
      { key: 'success_count', label: 'Passed' },
      { key: 'total_count', label: 'Tests' },
    ],
    caseFields: [
      { key: 'status', label: 'Status' },
      { key: 'name', label: 'Name' },
      { key: 'classname', label: 'Class' },
      { key: 'file', label: 'File' },
      { key: 'execution_time', label: 'Duration' },
    ],
  }),
  computed: {
    total() {
      return this.summary.total;
    },
    stats() {
      const t = this.total;
      return [
        { label: 'tests', value: t.count },
        { label: 'failures', value: t.failed, cls: t.failed ? 'gl-text-danger' : '' },
        { label: 'errors', value: t.error, cls: t.error ? 'gl-text-danger' : '' },
        { label: 'skipped', value: t.skipped },
        { label: 'success rate', value: `${successRate(t.count, t.success, t.skipped)}%` },
        { label: 'duration', value: testTime(t.time) },
      ];
    },
    suite() {
      return this.suiteIndex === null ? null : this.report.test_suites[this.suiteIndex];
    },
    cases() {
      return this.suite ? sortCases(this.suite.test_cases || []) : [];
    },
  },
  created() {
    if (this.total.count || this.summary.test_suites.length) this.load();
  },
  methods: {
    ciStatus,
    testTime,
    async load() {
      try {
        this.report = Object.freeze(await api.get(this.reportUrl));
      } catch (e) {
        this.error = e.message;
      }
    },
    openSuite(i) {
      this.suiteIndex = i;
      this.limit = PAGE;
      this.shown = {};
    },
  },
};
</script>
