<template>
  <div>
    <page-header title="Milestones" description="Track issues and merge requests over a fixed period of time.">
      <template v-if="canManage" #actions>
        <gl-button variant="confirm" @click="showForm = true">New milestone</gl-button>
      </template>
    </page-header>
    <nav-tabs :items="tabs" />
    <filter-bar
      :value="$route.query.search || ''"
      placeholder="Filter by milestone name"
      :sort-options="$options.SORTS"
      :sort="sort"
      :direction="direction"
      @search="setQuery({ search: $event })"
      @sort="setQuery({ sort: $event.sort, direction: $event.sort === sort ? $event.direction : undefined })"
    />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <empty-state
      v-else-if="!milestones.length"
      :illustration="$route.query.search ? 'search' : 'milestone'"
      :title="$route.query.search ? 'No results found' : state === 'closed' ? 'There are no closed milestones' : 'There are no milestones'"
      description="Use milestones to track issues and merge requests over a fixed period of time."
    >
      <gl-button v-if="canManage && !$route.query.search" variant="confirm" @click="showForm = true">New milestone</gl-button>
    </empty-state>
    <ul v-else class="app-list">
      <li v-for="m in shown" :key="m.id" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-px-4 gl-py-3">
        <div class="gl-min-w-0 gl-grow">
          <router-link :to="milestoneUrl(m)" class="gl-font-bold">{{ m.title }}</router-link>
          <gl-badge v-if="inherited(m)" variant="neutral" class="gl-ml-2" title="Defined in a group above this project: manage it there">Group milestone</gl-badge>
          <gl-badge v-if="m.state === 'closed'" variant="neutral" class="gl-ml-2">closed</gl-badge>
          <gl-badge v-else-if="m.expired" variant="warning" class="gl-ml-2">expired</gl-badge>
          <div class="gl-text-sm gl-text-subtle">
            <template v-if="m.start_date">{{ m.start_date }} – </template>{{ m.due_date ? `due ${m.due_date}` : 'no due date' }}
          </div>
        </div>
        <div class="gl-w-full gl-text-sm sm:gl-w-30">
          <template v-if="stats[m.id]">
            <gl-progress-bar :value="percent(m)" variant="success" :aria-label="`${m.title} progress`" />
            <div class="gl-mt-1 gl-flex gl-justify-between gl-text-subtle">
              <span>{{ stats[m.id].opened }} open · {{ stats[m.id].closed }} closed issues</span>
              <span>{{ percent(m) }}%</span>
            </div>
          </template>
        </div>
        <template v-if="canManage && !inherited(m)">
          <gl-button size="small" @click="toggle(m)">{{ m.state === 'active' ? 'Close' : 'Reopen' }}</gl-button>
          <gl-button size="small" icon="remove" variant="danger" category="secondary" :aria-label="`Delete ${m.title}`" title="Delete" @click="remove(m)" />
        </template>
      </li>
    </ul>
    <pager :info="pageInfo" />
    <milestone-modal v-model="showForm" :project="project" :group="group" @saved="load" />
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlLoadingIcon, GlProgressBar } from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import { confirmAction } from '../../confirm';
import MilestoneModal from '../../components/MilestoneModal.vue';
import EmptyState from '../../components/EmptyState.vue';
import FilterBar from '../../components/FilterBar.vue';
import NavTabs from '../../components/NavTabs.vue';
import Pager from '../../components/Pager.vue';
import { ACCESS, localPath, scopeOf } from '../../utils';

const PER_PAGE = 20;
const SORT_KEYS = { due_date: (m) => m.due_date || '9999', title: (m) => m.title.toLowerCase(), created_at: (m) => m.created_at };

// Also the group page (/groups/<path>/-/milestones). A project lists the milestones of the groups
// above it too, managed on their group's page.
export default {
  name: 'ProjectMilestones',
  components: { PageHeader, EmptyState, FilterBar, GlAlert, GlBadge, GlButton, GlLoadingIcon, GlProgressBar, MilestoneModal, NavTabs, Pager },
  SORTS: [
    { value: 'due_date', text: 'Due date' },
    { value: 'title', text: 'Title' },
    { value: 'created_at', text: 'Created date' },
  ],
  props: { project: { type: Object, default: null }, group: { type: Object, default: null } },
  data: () => ({ milestones: [], stats: {}, loading: true, error: '', showForm: false, counts: {}, seq: 0 }),
  computed: {
    scope() {
      return scopeOf(this);
    },
    canManage() {
      return this.scope.level >= ACCESS.REPORTER;
    },
    state() {
      return this.$route.query.state || 'active';
    },
    sort() {
      return this.$route.query.sort || 'due_date';
    },
    direction() {
      return this.$route.query.direction || (this.sort === 'created_at' ? 'desc' : 'asc');
    },
    tabs() {
      return [['active', 'Open'], ['closed', 'Closed'], ['all', 'All']].map(([s, text]) => ({
        text,
        count: this.counts[s],
        to: { query: { ...this.$route.query, state: s, page: undefined } },
        active: this.state === s,
      }));
    },
    // The API has a fixed order (due date), so the whole state is sorted and paged here.
    sorted() {
      const k = SORT_KEYS[this.sort] || SORT_KEYS.due_date;
      const dir = this.direction === 'desc' ? -1 : 1;
      return [...this.milestones].sort((a, b) => (k(a) < k(b) ? -dir : k(a) > k(b) ? dir : b.id - a.id));
    },
    page() {
      return Math.max(1, Number(this.$route.query.page) || 1);
    },
    shown() {
      return this.sorted.slice((this.page - 1) * PER_PAGE, this.page * PER_PAGE);
    },
    pageInfo() {
      const total = this.milestones.length;
      const totalPages = Math.ceil(total / PER_PAGE);
      return { page: this.page, perPage: PER_PAGE, total, totalPages, nextPage: this.page < totalPages ? this.page + 1 : null, prevPage: this.page > 1 ? this.page - 1 : null };
    },
  },
  watch: {
    '$route.query': { handler: 'load', immediate: true },
    shown: 'loadStats',
  },
  methods: {
    inherited(m) {
      return Boolean(this.project && m.group_id);
    },
    milestoneUrl(m) {
      return this.inherited(m) ? localPath(m.web_url) : this.scope.url(`/-/milestones/${m.iid}`);
    },
    setQuery(patch) {
      const query = { ...this.$route.query, ...patch, page: undefined };
      Object.keys(query).forEach((k) => (query[k] === '' || query[k] === undefined) && delete query[k]);
      this.$router.push({ query }).catch(() => {});
    },
    percent(m) {
      const s = this.stats[m.id];
      return s && s.all ? Math.round((s.closed / s.all) * 100) : 0;
    },
    async load() {
      const seq = ++this.seq;
      this.loading = true;
      const path = this.scope.api('/milestones');
      const q = { search: this.$route.query.search || undefined, include_ancestors: this.project ? true : undefined };
      try {
        const [items, active, closed, all] = await Promise.all([
          api.all(path, { ...q, state: this.state === 'all' ? undefined : this.state }),
          // Tab counters from X-Total, like GitLab.
          ...['active', 'closed', undefined].map((state) => api.page(path, { ...q, state, per_page: 1 }).then((x) => x.total, () => undefined)),
        ]);
        if (seq !== this.seq) return;
        this.milestones = items;
        this.counts = { active, closed, all };
      } catch (e) {
        if (seq === this.seq) this.error = e.message;
      } finally {
        if (seq === this.seq) this.loading = false;
      }
    },
    // Issue counts per shown milestone (progress = closed / all), computed by the server.
    async loadStats(shown) {
      const todo = shown.filter((m) => !this.stats[m.id]);
      const res = await Promise.all(
        todo.map((m) =>
          api
            .get(this.scope.api('/issues_statistics'), { milestone: m.title })
            .then((s) => [m.id, s.statistics.counts])
            .catch(() => [m.id, null]),
        ),
      );
      this.stats = { ...this.stats, ...Object.fromEntries(res.filter(([, c]) => c)) };
    },
    async toggle(m) {
      try {
        await api.put(this.scope.api(`/milestones/${m.id}`), { state_event: m.state === 'active' ? 'close' : 'activate' });
        this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
    async remove(m) {
      if (!(await confirmAction({ title: 'Delete milestone', body: `Delete milestone "${m.title}"? Issues and merge requests keep existing but lose the milestone.`, ok: 'Delete milestone' }))) return;
      try {
        await api.del(this.scope.api(`/milestones/${m.id}`));
        this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
