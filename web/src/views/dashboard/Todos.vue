<template>
  <div class="page">
    <page-header title="To-Do List" description="Things that need your attention: assignments, mentions and review requests.">
      <template v-if="tab === 'pending' && todos.length" #actions>
        <gl-button :loading="markingAll" @click="markAll">Mark all as done</gl-button>
      </template>
    </page-header>
    <nav-tabs :items="tabs" />
    <div class="filter-bar" role="search" aria-label="Filter to-do items">
      <gl-collapsible-listbox
        :items="projectItems"
        :selected="q.project_id || null"
        :toggle-text="project ? project.name_with_namespace : 'Any project'"
        header-text="Project"
        :searching="searchingProjects"
        :reset-button-label="q.project_id ? 'Any project' : ''"
        searchable
        @shown="searchProjects('')"
        @search="searchProjects"
        @select="setQuery({ project_id: $event })"
        @reset="setQuery({ project_id: '' })"
      />
      <user-select :value="author ? [author] : []" :multiple="false" header-text="Author" placeholder="Any author" reset-label="Any author" @input="setQuery({ author_id: $event[0] ? $event[0].id : '' })" />
      <gl-collapsible-listbox :items="$options.TYPES" :selected="q.type || ''" :toggle-text="label($options.TYPES, q.type)" header-text="Type" @select="setQuery({ type: $event })" />
      <gl-collapsible-listbox :items="actionItems" :selected="q.action || ''" :toggle-text="label(actionItems, q.action)" header-text="Action" @select="setQuery({ action: $event })" />
      <div class="filter-bar-sort gl-ml-auto">
        <span class="gl-text-subtle">Created date</span>
        <gl-button
          :icon="sort === 'asc' ? 'sort-lowest' : 'sort-highest'"
          :aria-label="sort === 'asc' ? 'Sorting ascending, oldest first' : 'Sorting descending, newest first'"
          :title="sort === 'asc' ? 'Oldest first' : 'Newest first'"
          @click="setQuery({ sort: sort === 'asc' ? 'desc' : 'asc' })"
        />
      </div>
    </div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="undo" variant="info" class="gl-mb-4" primary-button-text="Undo" @primary-action="restore(undo, true)" @dismiss="undo = null">
      Marked "{{ undo.target ? undo.target.title : 'to-do item' }}" as done.
    </gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <empty-state v-else-if="!todos.length" illustration="todos" :title="emptyTitle" :description="emptyText" />
    <ul v-else class="app-list">
      <li v-for="t in todos" :key="t.id" class="gl-flex gl-items-start gl-gap-3 gl-px-4 gl-py-3">
        <user-link v-if="t.author" :user="t.author" :show-name="false" :size="32" />
        <div class="gl-min-w-0 gl-grow">
          <div class="gl-flex gl-flex-wrap gl-items-baseline gl-gap-x-2">
            <router-link :to="localPath(t.target_url)" class="gl-font-bold gl-wrap-anywhere">{{ t.target ? t.target.title : targetRef(t) }}</router-link>
            <span class="gl-text-sm gl-text-subtle">{{ t.project ? t.project.path_with_namespace : '' }}{{ targetRef(t) }}</span>
          </div>
          <div class="gl-text-sm">
            <strong v-if="action(t).author">{{ action(t).author }}</strong>{{ action(t).author ? ' ' : '' }}{{ action(t).text }}.
            <span class="gl-text-subtle">· <time-ago :date="t.created_at" /><template v-if="t.snoozed_until"> · snoozed until {{ formatDate(t.snoozed_until) }}</template></span>
          </div>
          <div v-if="t.body && ['mentioned', 'directly_addressed'].includes(t.action_name)" class="gl-mt-1 gl-truncate gl-text-sm gl-text-subtle">{{ t.body }}</div>
        </div>
        <div class="gl-flex gl-shrink-0 gl-gap-2">
          <template v-if="tab === 'done'">
            <gl-button size="small" icon="redo" :loading="busy === t.id" :aria-label="`Restore ${t.target ? t.target.title : 'to-do item'}`" @click="restore(t)">Restore</gl-button>
          </template>
          <template v-else>
            <gl-button v-if="tab === 'snoozed'" size="small" icon="clock" :loading="busy === t.id" @click="act(t, 'unsnooze')">Unsnooze</gl-button>
            <gl-disclosure-dropdown v-else :items="snoozeItems(t)" icon="clock" size="small" :toggle-text="`Snooze ${t.target ? t.target.title : 'to-do item'}`" text-sr-only placement="bottom-end" />
            <gl-button size="small" icon="check" :loading="busy === t.id" :aria-label="`Mark ${t.target ? t.target.title : 'to-do item'} as done`" title="Mark as done" @click="done(t)" />
          </template>
        </div>
      </li>
    </ul>
    <pager :info="pageInfo" />
  </div>
</template>

<script>
import { GlAlert, GlButton, GlCollapsibleListbox, GlDisclosureDropdown, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import NavTabs from '../../components/NavTabs.vue';
import Pager from '../../components/Pager.vue';
import EmptyState from '../../components/EmptyState.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import UserSelect from '../../components/UserSelect.vue';
import { refreshTodoCount, session } from '../../session';
import { snoozeUntil, todoAction, TODO_ACTION_FILTERS } from '../../todos';
import { compact, formatDate, localPath } from '../../utils';

// Tab → list endpoint and state.
const TABS = {
  pending: { text: 'To Do', path: '/todos', state: 'pending' },
  snoozed: { text: 'Snoozed', path: '/-/todos/snoozed' },
  done: { text: 'Done', path: '/todos', state: 'done' },
};
const time = (d) => d.toLocaleString('en', { weekday: 'short', hour: 'numeric', minute: '2-digit' });

export default {
  name: 'Todos',
  components: { PageHeader, EmptyState, GlAlert, GlButton, GlCollapsibleListbox, GlDisclosureDropdown, GlLoadingIcon, NavTabs, Pager, TimeAgo, UserLink, UserSelect },
  TYPES: [
    { value: '', text: 'Any type' },
    { value: 'Issue', text: 'Issue' },
    { value: 'MergeRequest', text: 'Merge request' },
  ],
  data: () => ({ todos: [], counts: {}, pageInfo: null, loading: true, busy: null, markingAll: false, error: '', undo: null, project: null, author: null, projects: [], searchingProjects: false, seq: 0 }),
  computed: {
    q() {
      return this.$route.query;
    },
    tab() {
      return TABS[this.q.tab] ? this.q.tab : 'pending';
    },
    sort() {
      return this.q.sort === 'asc' ? 'asc' : 'desc';
    },
    // List filters shared by the three tabs and "Mark all as done".
    filters() {
      return compact({ project_id: this.q.project_id, author_id: this.q.author_id, type: this.q.type, action: this.q.action });
    },
    tabs() {
      return Object.entries(TABS).map(([id, t]) => ({ text: t.text, count: this.counts[id], to: { query: { ...this.q, tab: id === 'pending' ? undefined : id, page: undefined } }, active: this.tab === id }));
    },
    actionItems() {
      return [{ value: '', text: 'Any action' }, ...TODO_ACTION_FILTERS];
    },
    projectItems() {
      const list = this.project && !this.projects.some((p) => p.id === this.project.id) ? [this.project, ...this.projects] : this.projects;
      return list.map((p) => ({ value: String(p.id), text: p.name_with_namespace }));
    },
    emptyTitle() {
      if (Object.keys(this.filters).length) return 'Sorry, your filter produced no results';
      return { pending: "Good job! Looks like you don't have anything left on your To-Do List", snoozed: 'Nothing is snoozed', done: 'There are no done to-do items yet' }[this.tab];
    },
    emptyText() {
      return this.tab === 'pending' ? 'To-do items appear when you are assigned, mentioned, or asked to review.' : '';
    },
  },
  watch: {
    '$route.query': { handler: 'load', immediate: true },
    'q.project_id': { handler: 'resolveProject', immediate: true },
    'q.author_id': { handler: 'resolveAuthor', immediate: true },
  },
  methods: {
    localPath,
    formatDate,
    action(t) {
      return todoAction(t, session.user && session.user.id);
    },
    label(items, value) {
      return (items.find((i) => i.value === (value || '')) || items[0]).text;
    },
    targetRef(t) {
      if (!t.target || t.target.iid === undefined) return '';
      return `${t.target_type === 'MergeRequest' ? '!' : '#'}${t.target.iid}`;
    },
    setQuery(patch) {
      const query = { ...this.q, ...patch, page: undefined };
      Object.keys(query).forEach((k) => (query[k] === '' || query[k] === undefined) && delete query[k]);
      this.$router.push({ query }).catch(() => {});
    },
    snoozeItems(t) {
      const at = (preset) => snoozeUntil(preset);
      return [
        { text: 'For one hour', action: () => this.snooze(t, 'hour') },
        { text: `Until later today (${time(at('today'))})`, action: () => this.snooze(t, 'today') },
        { text: `Until tomorrow (${time(at('tomorrow'))})`, action: () => this.snooze(t, 'tomorrow') },
      ];
    },
    async load() {
      document.title = 'To-Do List · gitrs';
      const seq = ++this.seq;
      this.loading = true;
      const t = TABS[this.tab];
      try {
        const r = await api.page(t.path, { ...this.filters, state: t.state, sort: this.sort, page: this.q.page || 1, per_page: 20 });
        if (seq !== this.seq) return;
        this.todos = r.items;
        this.pageInfo = r;
        this.loadCounts();
      } catch (e) {
        if (seq === this.seq) this.error = e.message;
      } finally {
        if (seq === this.seq) this.loading = false;
      }
    },
    async loadCounts() {
      const ids = Object.keys(TABS);
      const totals = await Promise.all(ids.map((id) => api.page(TABS[id].path, { ...this.filters, state: TABS[id].state, per_page: 1 }).then((r) => r.total, () => undefined)));
      this.counts = Object.fromEntries(ids.map((id, i) => [id, totals[i]]));
    },
    // Runs a row action, drops the row and refreshes the counters (the header's too).
    async act(t, action, body) {
      this.busy = t.id;
      try {
        await api.post(action === 'mark_as_done' ? `/todos/${t.id}/mark_as_done` : `/-/todos/${t.id}/${action}`, body);
        this.todos = this.todos.filter((x) => x.id !== t.id);
        this.loadCounts();
        refreshTodoCount(true);
        return true;
      } catch (e) {
        this.error = e.message;
        return false;
      } finally {
        this.busy = null;
      }
    },
    async done(t) {
      if (await this.act(t, 'mark_as_done')) this.undo = t;
    },
    snooze(t, preset) {
      this.act(t, 'snooze', { until: snoozeUntil(preset).toISOString() });
    },
    // From the Done tab, or "Undo" after Mark as done (the row comes back).
    async restore(t, isUndo = false) {
      if (isUndo) this.undo = null;
      if ((await this.act(t, 'restore')) && isUndo) this.load();
    },
    async markAll() {
      this.markingAll = true;
      try {
        await api.post('/todos/mark_as_done', this.filters);
        refreshTodoCount(true);
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.markingAll = false;
      }
    },
    async searchProjects(term) {
      this.searchingProjects = true;
      try {
        this.projects = await api.get('/projects', { membership: true, search: term, per_page: 20, order_by: 'last_activity_at' });
      } catch {
        this.projects = [];
      } finally {
        this.searchingProjects = false;
      }
    },
    async resolveProject(id) {
      this.project = id ? await api.get(`/projects/${id}`).catch(() => ({ id: Number(id), name_with_namespace: `Project ${id}` })) : null;
    },
    async resolveAuthor(id) {
      this.author = id ? await api.get(`/users/${id}`).catch(() => ({ id: Number(id), name: `User ${id}`, username: '' })) : null;
    },
  },
};
</script>
