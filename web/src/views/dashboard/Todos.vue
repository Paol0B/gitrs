<template>
  <div class="page">
    <page-header title="To-Do List" description="Things that need your attention: assignments, mentions and review requests.">
      <template v-if="todos.length" #actions>
        <gl-button :loading="markingAll" @click="markAll">Mark all as done</gl-button>
      </template>
    </page-header>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <empty-state v-else-if="!todos.length" illustration="todos" title="Good job! Looks like you don't have anything left on your To-Do List" description="To-do items appear when you are assigned, mentioned, or asked to review." />
    <ul v-else class="app-list">
      <li v-for="t in todos" :key="t.id" class="gl-flex gl-items-start gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3 last:gl-border-b-0">
        <user-link :user="t.author" :show-name="false" :size="32" />
        <div class="gl-min-w-0 gl-grow">
          <div>
            <strong>{{ t.author ? t.author.name : 'Someone' }}</strong> {{ action(t) }}
            <router-link :to="localPath(t.target_url)" class="gl-font-bold">{{ targetRef(t) }} {{ t.target ? t.target.title : '' }}</router-link>
          </div>
          <div class="gl-text-sm gl-text-subtle">
            <template v-if="t.project">{{ t.project.name_with_namespace || t.project.path_with_namespace }} · </template>
            <time-ago :date="t.created_at" />
          </div>
          <div v-if="t.body && t.action_name !== 'assigned'" class="gl-mt-1 gl-truncate gl-text-sm">{{ t.body }}</div>
        </div>
        <gl-button size="small" icon="check" :loading="busy === t.id" @click="done(t)">Done</gl-button>
      </li>
    </ul>
    <pager :info="pageInfo" />
  </div>
</template>

<script>
import { GlAlert, GlButton, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import Pager from '../../components/Pager.vue';
import EmptyState from '../../components/EmptyState.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { refreshTodoCount } from '../../session';
import { localPath } from '../../utils';

const ACTIONS = {
  assigned: 'assigned you',
  mentioned: 'mentioned you on',
  directly_addressed: 'mentioned you on',
  review_requested: 'requested your review on',
  approval_required: 'set you as an approver for',
  build_failed: 'pipeline failed for',
  unmergeable: 'could not merge',
  marked: 'added a to-do for',
};

export default {
  name: 'Todos',
  components: { PageHeader, EmptyState, GlAlert, GlButton, GlLoadingIcon, Pager, TimeAgo, UserLink },
  data: () => ({ todos: [], pageInfo: null, loading: true, busy: null, markingAll: false, error: '' }),
  watch: {
    '$route.query': { handler: 'load', immediate: true },
  },
  methods: {
    localPath,
    action(t) {
      return ACTIONS[t.action_name] || t.action_name;
    },
    targetRef(t) {
      if (!t.target || t.target.iid === undefined) return '';
      return `${t.target_type === 'MergeRequest' ? '!' : '#'}${t.target.iid}`;
    },
    async load() {
      document.title = 'To-Do List · gitrs';
      this.loading = true;
      try {
        const r = await api.page('/todos', { state: 'pending', page: this.$route.query.page || 1, per_page: 20 });
        this.todos = r.items;
        this.pageInfo = r;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async done(t) {
      this.busy = t.id;
      try {
        await api.post(`/todos/${t.id}/mark_as_done`);
        this.todos = this.todos.filter((x) => x.id !== t.id);
        refreshTodoCount(true);
      } catch (e) {
        this.error = e.message;
      } finally {
        this.busy = null;
      }
    },
    async markAll() {
      this.markingAll = true;
      try {
        await api.post('/todos/mark_as_done');
        refreshTodoCount(true);
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.markingAll = false;
      }
    },
  },
};
</script>
