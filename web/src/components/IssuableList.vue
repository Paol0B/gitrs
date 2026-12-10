<template>
  <div>
    <page-header :title="isMr ? 'Merge requests' : 'Issues'" :description="description">
      <template v-if="canCreate" #actions>
        <gl-button variant="confirm" :to="url(`/-/${kind}/new`)">{{ isMr ? 'New merge request' : 'New issue' }}</gl-button>
      </template>
    </page-header>
    <gl-segmented-control v-if="!project && !group && isMr" class="gl-mb-4" :options="$options.MR_SCOPES" :value="mrScope" @input="setMrScope" />
    <nav-tabs :items="tabs" />
    <filter-bar
      :value="filterTokens"
      :tokens="tokenConfigs"
      :storage-key="`${kind}-${project ? project.id : group ? `g${group.id}` : 'dashboard'}`"
      :sort-options="sortOptions"
      :sort="sort"
      :direction="direction"
      @filter="onFilter"
      @sort="setQuery({ order_by: $event.sort, sort: $event.sort === sort ? $event.direction : undefined })"
    />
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
            <router-link :to="itemUrl(it)" class="gl-wrap-anywhere">{{ it.title }}</router-link>
          </div>
          <div class="list-row-meta gl-mt-1 gl-flex gl-flex-wrap gl-items-center gl-gap-x-2 gl-gap-y-1">
            <span>{{ project ? `${isMr ? '!' : '#'}${it.iid}` : it.references && it.references.full }} · created <time-ago :date="it.created_at" /><template v-if="it.author"> by <user-link :user="it.author" :size="16" /></template></span>
            <span v-if="isMr" class="list-stat"><gl-icon name="branch" :size="12" />{{ it.source_branch }} → {{ it.target_branch }}</span>
            <span v-if="it.milestone" class="list-stat"><gl-icon name="milestone" :size="12" />{{ it.milestone.title }}</span>
            <span v-if="it.due_date" class="list-stat"><gl-icon name="calendar" :size="12" />{{ it.due_date }}</span>
            <span v-if="taskStatus(it)" class="list-stat"><gl-icon name="list-task" :size="12" />{{ taskStatus(it) }}</span>
            <label-badge v-for="l in it.labels" :key="l" :name="l" :labels="labels[it.project_id]" :to="{ query: { ...$route.query, labels: l, page: undefined } }" />
          </div>
        </div>
        <div class="list-row-side">
          <div class="list-row-stats">
            <gl-badge v-if="isBlocked(it)" variant="danger" icon="entity-blocked">Blocked</gl-badge>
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
import { GlAlert, GlBadge, GlButton, GlIcon, GlLoadingIcon, GlSegmentedControl } from '@gitlab/ui';
import { api } from '../api';
import { FILTER_KEYS, filterQuery, queryToTokens, sameFilters, sortDirection, tokensToQuery } from '../filters';
import { session } from '../session';
import { issuableTokens } from '../tokens';
import { accessLevel, ACCESS, canParticipate, groupApi, localPath, projectApi, projectUrl } from '../utils';
import EmptyState from './EmptyState.vue';
import FilterBar from './FilterBar.vue';
import LabelBadge from './LabelBadge.vue';
import NavTabs from './NavTabs.vue';
import PageHeader from './PageHeader.vue';
import Pager from './Pager.vue';
import TimeAgo from './TimeAgo.vue';
import UserLink from './UserLink.vue';

// Issue or merge request list with state tabs, a token filter bar and sorting, all kept in the
// query string. With `group`, the list of the projects under it (GET /groups/:id/issues); with neither,
// the dashboard list across projects (GET /issues, /merge_requests).
export default {
  name: 'IssuableList',
  components: { EmptyState, FilterBar, PageHeader, GlAlert, GlBadge, GlButton, GlIcon, GlLoadingIcon, GlSegmentedControl, LabelBadge, NavTabs, Pager, TimeAgo, UserLink },
  // Dashboard merge requests: the two lists GitLab offers, as their user filter.
  MR_SCOPES: [
    { value: 'assignee_username', text: 'Assigned to you' },
    { value: 'reviewer_username', text: 'Review requests' },
  ],
  props: {
    project: { type: Object, default: null },
    group: { type: Object, default: null },
    kind: { type: String, required: true }, // issues | merge_requests
  },
  data() {
    return { items: [], labels: {}, blocked: {}, counts: {}, pageInfo: null, loading: true, error: '', seq: 0, lastTokens: null };
  },
  computed: {
    isMr() {
      return this.kind === 'merge_requests';
    },
    description() {
      if (this.group) return this.isMr ? 'Merge requests of the projects in this group and its subgroups.' : 'Issues of the projects in this group and its subgroups.';
      if (!this.project) return this.isMr ? 'Merge requests across your projects.' : 'Issues across your projects.';
      return this.isMr ? 'Proposed changes to this project, with review, discussion and pipelines.' : 'Ideas, bugs and tasks for this project.';
    },
    states() {
      return this.isMr ? ['opened', 'merged', 'closed', 'all'] : ['opened', 'closed', 'all'];
    },
    state() {
      return this.$route.query.state || 'opened';
    },
    canCreate() {
      if (!this.project) return false;
      return this.isMr ? accessLevel(this.project) >= ACCESS.DEVELOPER : canParticipate(this.project);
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
    // The bar's own last tokens while they still describe the URL, so a URL update made from
    // them does not reset what the user is typing.
    filterTokens() {
      const q = this.$route.query;
      return this.lastTokens && sameFilters(tokensToQuery(this.lastTokens), q) ? this.lastTokens : queryToTokens(q);
    },
    tokenConfigs() {
      return issuableTokens({ project: this.project, isMr: this.isMr, labels: () => (this.project && this.labels[this.project.id]) || [] });
    },
    sortOptions() {
      return [
        { value: 'created_at', text: 'Created date' },
        { value: 'updated_at', text: 'Updated date' },
        { value: 'priority', text: 'Priority' },
        { value: 'label_priority', text: 'Label priority' },
        { value: 'milestone_due', text: 'Milestone due date' },
        { value: 'popularity', text: 'Popularity' },
        ...(this.isMr ? [{ value: 'merged_at', text: 'Merged date' }] : [{ value: 'due_date', text: 'Due date' }, { value: 'relative_position', text: 'Manual' }]),
        { value: 'title', text: 'Title' },
      ];
    },
    sort() {
      return this.$route.query.order_by || 'created_at';
    },
    direction() {
      return sortDirection(this.sort, this.$route.query.sort);
    },
    mrScope() {
      return this.$options.MR_SCOPES.map((o) => o.value).find((k) => this.$route.query[k] === session.user.username) || '';
    },
    filtered() {
      return Object.keys(filterQuery(this.$route.query)).length > 0;
    },
    emptyTitle() {
      if (this.filtered) return 'No results found';
      const what = this.isMr ? 'merge requests' : 'issues';
      return this.state === 'all' ? `There are no ${what}` : `There are no ${this.state === 'opened' ? 'open' : this.state} ${what}`;
    },
  },
  watch: {
    '$route.query': 'load',
  },
  created() {
    // The dashboard starts on "assigned to me", like GitLab.
    if (!this.project && !this.group && !this.filtered) {
      this.$router.replace({ query: { ...this.$route.query, assignee_username: session.user.username } }).catch(() => {});
    } else {
      this.load();
    }
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    itemUrl(it) {
      return this.project ? this.url(`/-/${this.kind}/${it.iid}`) : localPath(it.web_url);
    },
    taskStatus(it) {
      const t = it.task_completion_status;
      return t && t.count ? `${t.completed_count} of ${t.count} checklist items completed` : '';
    },
    isBlocked(it) {
      return it.state === 'opened' && (this.blocked[it.project_id] || []).includes(it.iid);
    },
    setQuery(patch) {
      const query = { ...this.$route.query, ...patch, page: undefined };
      Object.keys(query).forEach((k) => query[k] === '' && delete query[k]);
      this.$router.push({ query }).catch(() => {});
    },
    setMrScope(key) {
      const query = { ...this.$route.query, [key]: session.user.username };
      delete query[key === 'assignee_username' ? 'reviewer_username' : 'assignee_username'];
      delete query.page;
      this.$router.push({ query }).catch(() => {});
    },
    onFilter(tokens, typing) {
      this.lastTokens = tokens;
      const query = { ...this.$route.query };
      [...FILTER_KEYS, 'page'].forEach((k) => delete query[k]);
      this.$router[typing ? 'replace' : 'push']({ query: { ...query, ...tokensToQuery(tokens) } }).catch(() => {});
    },
    async load() {
      const seq = ++this.seq;
      this.loading = true;
      this.error = '';
      const base = this.project ? projectApi(this.project) : this.group ? groupApi(this.group) : '';
      // The global lists default to "created by me"; the tokens say what to show instead.
      const filters = { ...(this.project ? {} : { scope: 'all' }), ...filterQuery(this.$route.query) };
      try {
        const [r, counts] = await Promise.all([
          api.page(`${base}/${this.kind}`, { ...filters, state: this.state, order_by: this.sort, sort: this.direction, page: this.$route.query.page || 1, per_page: 20 }),
          this.loadCounts(base, filters),
        ]);
        if (seq !== this.seq) return; // a newer query is running
        this.items = r.items;
        this.pageInfo = r;
        this.counts = counts;
        this.loadExtras(r.items, seq);
      } catch (e) {
        if (seq === this.seq) this.error = e.message;
      } finally {
        if (seq === this.seq) this.loading = false;
      }
    },
    async loadCounts(base, filters) {
      if (!this.isMr) {
        return api
          .get(`${base}/issues_statistics`, filters)
          .then((s) => s.statistics.counts)
          .catch(() => ({}));
      }
      // Merge requests have no statistics endpoint: one X-Total per state.
      const totals = await Promise.all(this.states.map((s) => api.page(`${base}/${this.kind}`, { ...filters, state: s, per_page: 1 }).then((x) => x.total, () => undefined)));
      return Object.fromEntries(this.states.map((s, i) => [s, totals[i]]));
    },
    // "Blocked" badges and label colors (labels also feed the Label token): one call each per project.
    async loadExtras(items, seq) {
      const ids = this.project ? [this.project.id] : [...new Set(items.map((i) => i.project_id))];
      const missing = ids.filter((id) => !this.labels[id]);
      const [blocked, labels] = await Promise.all([
        this.isMr ? [] : Promise.all(ids.map((id) => api.get(`/-/projects/${id}/blocked_issues`).then((b) => [id, b.iids], () => [id, []]))),
        Promise.all(missing.map((id) => api.all(`/projects/${id}/labels`).then((l) => [id, l], () => [id, []]))),
      ]);
      if (seq !== this.seq) return;
      this.blocked = Object.fromEntries(blocked);
      if (labels.length) this.labels = { ...this.labels, ...Object.fromEntries(labels) };
    },
  },
};
</script>
