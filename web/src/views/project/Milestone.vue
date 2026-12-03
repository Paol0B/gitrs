<template>
  <div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="!milestone && !error" size="md" class="gl-my-5" />
    <template v-if="milestone">
      <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-pb-3">
        <gl-badge :variant="milestone.state === 'active' ? 'success' : 'neutral'">{{ milestone.state === 'active' ? 'Open' : 'Closed' }}</gl-badge>
        <span class="gl-text-subtle">
          <template v-if="milestone.start_date">{{ milestone.start_date }} – </template>{{ milestone.due_date ? `due ${milestone.due_date}` : 'no due date' }}
        </span>
        <div class="gl-grow"></div>
        <template v-if="canManage">
          <gl-button @click="showForm = true">Edit</gl-button>
          <gl-button @click="toggle">{{ milestone.state === 'active' ? 'Close milestone' : 'Reopen milestone' }}</gl-button>
        </template>
      </div>
      <h1 class="gl-mt-0 gl-text-size-h1">{{ milestone.title }}</h1>
      <markdown-view v-if="milestone.description" :text="milestone.description" :project-path="project.path_with_namespace" class="gl-mb-4" />
      <div class="gl-mb-5">
        <div class="gl-mb-2 gl-text-sm gl-text-subtle">{{ closedIssues.length }} of {{ issues.length }} issues closed · {{ percent }}% complete</div>
        <gl-progress-bar :value="percent" variant="success" aria-label="Milestone progress" />
      </div>
      <div class="gl-grid gl-gap-4 md:gl-grid-cols-3">
        <div v-for="col in columns" :key="col.title" class="gl-rounded-base gl-border-1 gl-border-solid gl-border-default">
          <div class="gl-border-b-1 gl-border-b-solid gl-border-default gl-bg-subtle gl-px-4 gl-py-2 gl-font-bold">{{ col.title }} ({{ col.items.length }})</div>
          <ul class="gl-m-0 gl-list-none gl-p-0">
            <li v-for="it in col.items" :key="it.id" class="gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-2 last:gl-border-b-0">
              <router-link :to="url(`/-/${it.mr ? 'merge_requests' : 'issues'}/${it.iid}`)">{{ it.title }}</router-link>
              <span class="gl-text-sm gl-text-subtle">{{ it.mr ? '!' : '#' }}{{ it.iid }}</span>
            </li>
          </ul>
        </div>
      </div>
      <milestone-modal v-model="showForm" :project="project" :milestone="milestone" @saved="milestone = $event" />
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlLoadingIcon, GlProgressBar } from '@gitlab/ui';
import { api } from '../../api';
import MarkdownView from '../../components/MarkdownView.vue';
import MilestoneModal from '../../components/MilestoneModal.vue';
import { accessLevel, ACCESS, projectApi, projectUrl } from '../../utils';

export default {
  name: 'ProjectMilestone',
  components: { GlAlert, GlBadge, GlButton, GlLoadingIcon, GlProgressBar, MarkdownView, MilestoneModal },
  props: { project: { type: Object, required: true } },
  data: () => ({ milestone: null, issues: [], mrs: [], error: '', showForm: false }),
  computed: {
    canManage() {
      return accessLevel(this.project) >= ACCESS.REPORTER;
    },
    closedIssues() {
      return this.issues.filter((i) => i.state === 'closed');
    },
    percent() {
      return this.issues.length ? Math.round((this.closedIssues.length / this.issues.length) * 100) : 0;
    },
    columns() {
      return [
        { title: 'Open issues', items: this.issues.filter((i) => i.state === 'opened') },
        { title: 'Closed issues', items: this.closedIssues },
        { title: 'Merge requests', items: this.mrs.map((m) => ({ ...m, mr: true })) },
      ];
    },
  },
  watch: {
    '$route.params.id': { handler: 'load', immediate: true },
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    async load() {
      this.milestone = null;
      this.error = '';
      try {
        const m = await api.get(projectApi(this.project, `/milestones/${this.$route.params.id}`));
        const q = { milestone: m.title, state: 'all' };
        const [issues, mrs] = await Promise.all([
          this.project.issues_enabled === false ? [] : api.all(projectApi(this.project, '/issues'), q, 500),
          this.project.merge_requests_enabled === false ? [] : api.all(projectApi(this.project, '/merge_requests'), q, 500),
        ]);
        this.issues = issues;
        this.mrs = mrs;
        this.milestone = m;
      } catch (e) {
        this.error = e.status === 404 ? 'Milestone not found.' : e.message;
      }
    },
    async toggle() {
      try {
        this.milestone = await api.put(projectApi(this.project, `/milestones/${this.milestone.id}`), { state_event: this.milestone.state === 'active' ? 'close' : 'activate' });
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
