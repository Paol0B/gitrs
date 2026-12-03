<template>
  <div>
    <page-header title="Milestones" description="Track issues and merge requests over a fixed period of time.">
      <template v-if="canManage" #actions>
        <gl-button variant="confirm" @click="showForm = true">New milestone</gl-button>
      </template>
    </page-header>
    <nav-tabs :items="tabs" />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <empty-state v-else-if="!milestones.length" illustration="milestone" :title="state === 'closed' ? 'There are no closed milestones' : 'There are no milestones'" description="Use milestones to track issues and merge requests over a fixed period of time.">
      <gl-button v-if="canManage" variant="confirm" @click="showForm = true">New milestone</gl-button>
    </empty-state>
    <ul v-else class="app-list">
      <li v-for="m in milestones" :key="m.id" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3 last:gl-border-b-0">
        <div class="gl-min-w-0 gl-grow">
          <router-link :to="url(`/-/milestones/${m.id}`)" class="gl-font-bold">{{ m.title }}</router-link>
          <gl-badge v-if="m.state === 'closed'" variant="neutral" class="gl-ml-2">closed</gl-badge>
          <gl-badge v-else-if="m.expired" variant="warning" class="gl-ml-2">expired</gl-badge>
          <div class="gl-text-sm gl-text-subtle">
            <template v-if="m.start_date">{{ m.start_date }} – </template>{{ m.due_date ? `due ${m.due_date}` : 'no due date' }}
          </div>
        </div>
        <template v-if="canManage">
          <gl-button size="small" @click="toggle(m)">{{ m.state === 'active' ? 'Close' : 'Reopen' }}</gl-button>
          <gl-button size="small" icon="remove" variant="danger" category="secondary" :aria-label="`Delete ${m.title}`" title="Delete" @click="remove(m)" />
        </template>
      </li>
    </ul>
    <pager :info="pageInfo" />
    <milestone-modal v-model="showForm" :project="project" @saved="load" />
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import { confirmAction } from '../../confirm';
import MilestoneModal from '../../components/MilestoneModal.vue';
import EmptyState from '../../components/EmptyState.vue';
import NavTabs from '../../components/NavTabs.vue';
import Pager from '../../components/Pager.vue';
import { accessLevel, ACCESS, projectApi, projectUrl } from '../../utils';

export default {
  name: 'ProjectMilestones',
  components: { PageHeader, EmptyState, GlAlert, GlBadge, GlButton, GlLoadingIcon, MilestoneModal, NavTabs, Pager },
  props: { project: { type: Object, required: true } },
  data: () => ({ milestones: [], pageInfo: null, loading: true, error: '', showForm: false, counts: {} }),
  computed: {
    canManage() {
      return accessLevel(this.project) >= ACCESS.REPORTER;
    },
    state() {
      return this.$route.query.state || 'active';
    },
    tabs() {
      return [['active', 'Open'], ['closed', 'Closed'], ['all', 'All']].map(([s, text]) => ({ text, count: this.counts[s], to: { query: { state: s } }, active: this.state === s }));
    },
  },
  watch: {
    '$route.query': { handler: 'load', immediate: true },
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    async load() {
      this.loading = true;
      try {
        const r = await api.page(projectApi(this.project, '/milestones'), {
          state: this.state === 'all' ? undefined : this.state,
          page: this.$route.query.page || 1,
          per_page: 20,
        });
        this.milestones = r.items;
        this.pageInfo = r;
        // Tab counters from X-Total, like GitLab.
        const total = (state) => api.page(projectApi(this.project, '/milestones'), { state, per_page: 1 }).then((x) => x.total).catch(() => undefined);
        const [active, closed, all] = await Promise.all([total('active'), total('closed'), total(undefined)]);
        this.counts = { active, closed, all };
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async toggle(m) {
      try {
        await api.put(projectApi(this.project, `/milestones/${m.id}`), { state_event: m.state === 'active' ? 'close' : 'activate' });
        this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
    async remove(m) {
      if (!(await confirmAction({ title: 'Delete milestone', body: `Delete milestone "${m.title}"? Issues and merge requests keep existing but lose the milestone.`, ok: 'Delete milestone' }))) return;
      try {
        await api.del(projectApi(this.project, `/milestones/${m.id}`));
        this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
