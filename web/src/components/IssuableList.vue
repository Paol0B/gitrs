<template>
  <div>
    <page-header
      :title="isMr ? 'Merge requests' : 'Issues'"
      :description="isMr ? 'Proposed changes to this project, with review, discussion and pipelines.' : 'Ideas, bugs and tasks for this project.'"
    >
      <template v-if="canCreate" #actions>
        <gl-button variant="confirm" :to="url(`/-/${kind}/new`)">{{ isMr ? 'New merge request' : 'New issue' }}</gl-button>
      </template>
    </page-header>
    <nav-tabs :items="tabs" />
    <filter-bar
      :value="$route.query.search || ''"
      placeholder="Search by title or description"
      :storage-key="`${kind}-${project.id}`"
      :sort-options="sortOptions"
      :sort="sort"
      :direction="direction"
      @search="setQuery({ search: $event })"
      @sort="setQuery({ order_by: $event.sort, sort: $event.direction })"
    >
      <label-select :value="labelFilter" :project="project" placeholder="Any label" @input="setQuery({ labels: $event.join(',') })" />
      <milestone-select :value="milestoneFilter" :project="project" placeholder="Any milestone" @input="setQuery({ milestone: $event ? $event.title : '' })" />
      <user-select
        :value="assigneeFilter"
        :project="project"
        :multiple="false"
        header-text="Assignee"
        placeholder="Any assignee"
        @input="setQuery({ assignee_username: $event[0] ? $event[0].username : '' })"
      />
    </filter-bar>
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="loading" size="md" class="gl-my-5" />
    <empty-state
      v-else-if="!items.length"
      :illustration="filtered ? 'search' : isMr ? 'mergeRequests' : 'issues'"
      :title="emptyTitle"
      :description="filtered ? 'Change the search or the filters and try again.' : isMr ? 'Merge requests are a place to propose changes and discuss them with your team.' : 'Use issues to collaborate on ideas, solve problems, and plan work.'"
    >
      <gl-button v-if="canCreate && !filtered" variant="confirm" :to="url(`/-/${kind}/new`)">{{ isMr ? 'New merge request' : 'New issue' }}</gl-button>
    </empty-state>
    <ul v-else class="app-list">
      <li v-for="it in items" :key="it.id" class="list-row gl-items-start">
        <div class="list-row-main">
          <div class="list-row-title">
            <gl-badge v-if="it.draft" variant="warning">Draft</gl-badge>
            <router-link :to="url(`/-/${kind}/${it.iid}`)">{{ it.title }}</router-link>
          </div>
          <div class="list-row-meta gl-mt-1 gl-flex gl-flex-wrap gl-items-center gl-gap-x-2 gl-gap-y-1">
            <span>{{ isMr ? '!' : '#' }}{{ it.iid }} · created <time-ago :date="it.created_at" /> by {{ it.author ? it.author.name : '' }}</span>
            <span v-if="isMr" class="list-stat"><gl-icon name="branch" :size="12" />{{ it.source_branch }} → {{ it.target_branch }}</span>
            <span v-if="it.milestone" class="list-stat"><gl-icon name="milestone" :size="12" />{{ it.milestone.title }}</span>
            <span v-if="it.due_date" class="list-stat"><gl-icon name="calendar" :size="12" />{{ it.due_date }}</span>
            <label-badge v-for="l in it.labels" :key="l" :name="l" :labels="labels" :to="{ query: { ...$route.query, labels: l, page: undefined } }" />
          </div>
        </div>
        <div class="list-row-side">
          <div class="list-row-stats">
            <gl-badge v-if="it.state !== 'opened'" :variant="it.state === 'merged' ? 'info' : 'neutral'">{{ it.state === 'merged' ? 'Merged' : 'Closed' }}</gl-badge>
            <span v-for="a in it.assignees || []" :key="a.id" :title="`Assigned to ${a.name}`"><user-link :user="a" :show-name="false" :size="16" /></span>
            <span v-if="it.user_notes_count" class="list-stat" :title="`${it.user_notes_count} comments`"><gl-icon name="comments" :size="14" />{{ it.user_notes_count }}</span>
          </div>
          <span>Updated <time-ago :date="it.updated_at" /></span>
        </div>
      </li>
    </ul>
    <pager :info="pageInfo" />
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../api';
import { accessLevel, ACCESS, canParticipate, compact, projectApi, projectUrl } from '../utils';
import EmptyState from './EmptyState.vue';
import FilterBar from './FilterBar.vue';
import LabelBadge from './LabelBadge.vue';
import LabelSelect from './LabelSelect.vue';
import MilestoneSelect from './MilestoneSelect.vue';
import NavTabs from './NavTabs.vue';
import PageHeader from './PageHeader.vue';
import Pager from './Pager.vue';
import TimeAgo from './TimeAgo.vue';
import UserLink from './UserLink.vue';
import UserSelect from './UserSelect.vue';

// Issue or merge request list with state tabs and filters kept in the query string.
export default {
  name: 'IssuableList',
  components: { EmptyState, FilterBar, PageHeader, GlAlert, GlBadge, GlButton, GlIcon, GlLoadingIcon, LabelBadge, LabelSelect, MilestoneSelect, NavTabs, Pager, TimeAgo, UserLink, UserSelect },
  props: {
    project: { type: Object, required: true },
    kind: { type: String, required: true }, // issues | merge_requests
  },
  data() {
    return { items: [], labels: [], counts: {}, pageInfo: null, loading: true, error: '' };
  },
  computed: {
    isMr() {
      return this.kind === 'merge_requests';
    },
    states() {
      return this.isMr ? ['opened', 'merged', 'closed', 'all'] : ['opened', 'closed', 'all'];
    },
    state() {
      return this.$route.query.state || 'opened';
    },
    canCreate() {
      return this.isMr ? accessLevel(this.project) >= ACCESS.DEVELOPER : canParticipate(this.project);
    },
    filters() {
      const q = this.$route.query;
      return compact({ search: q.search, labels: q.labels, milestone: q.milestone, assignee_username: q.assignee_username });
    },
    tabs() {
      const names = { opened: 'Open', merged: 'Merged', closed: 'Closed', all: 'All' };
      return this.states.map((s) => ({
        text: names[s],
        count: this.counts[s],
        to: { query: { ...this.$route.query, state: s, page: undefined } },
        active: this.state === s,
      }));
    },
    sortOptions() {
      const o = [
        { value: 'created_at', text: 'Created date' },
        { value: 'updated_at', text: 'Updated date' },
        { value: 'title', text: 'Title' },
      ];
      if (this.isMr) o.push({ value: 'merged_at', text: 'Merged date' });
      else o.push({ value: 'due_date', text: 'Due date' });
      return o;
    },
    sort() {
      return this.$route.query.order_by || 'created_at';
    },
    direction() {
      return this.$route.query.sort || (this.sort === 'title' ? 'asc' : 'desc');
    },
    filtered() {
      return Object.keys(this.filters).length > 0;
    },
    emptyTitle() {
      if (this.filtered) return 'No results found';
      const what = this.isMr ? 'merge requests' : 'issues';
      return this.state === 'all' ? `There are no ${what}` : `There are no ${this.state === 'opened' ? 'open' : this.state} ${what}`;
    },
    labelFilter() {
      return this.$route.query.labels ? this.$route.query.labels.split(',') : [];
    },
    milestoneFilter() {
      const t = this.$route.query.milestone;
      return t ? { id: -1, title: t } : null;
    },
    assigneeFilter() {
      const u = this.$route.query.assignee_username;
      return u ? [{ id: -1, username: u, name: u }] : [];
    },
  },
  watch: {
    '$route.query': { handler: 'load', immediate: true },
  },
  async mounted() {
    try {
      this.labels = await api.all(projectApi(this.project, '/labels'));
    } catch {
      // labels only add colors
    }
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    setQuery(patch) {
      const query = { ...this.$route.query, ...patch, page: undefined };
      Object.keys(query).forEach((k) => query[k] === '' && delete query[k]);
      this.$router.push({ query }).catch(() => {});
    },
    async load() {
      this.loading = true;
      this.error = '';
      const path = projectApi(this.project, `/${this.kind}`);
      try {
        const r = await api.page(path, { ...this.filters, state: this.state, order_by: this.sort, sort: this.direction, page: this.$route.query.page || 1, per_page: 20 });
        this.items = r.items;
        this.pageInfo = r;
        // Tab counters: one request per state, only the X-Total header is used.
        const totals = await Promise.all(this.states.map((s) => api.page(path, { ...this.filters, state: s, per_page: 1 }).then((x) => x.total)));
        this.counts = Object.fromEntries(this.states.map((s, i) => [s, totals[i]]));
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
  },
};
</script>
