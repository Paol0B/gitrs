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
          <gl-button variant="danger" category="secondary" @click="remove">Delete</gl-button>
        </template>
      </div>
      <h1 class="gl-mt-0 gl-text-size-h1">{{ milestone.title }}</h1>
      <markdown-view v-if="milestone.description" :text="milestone.description" :project-path="project && project.path_with_namespace" class="gl-mb-4" />
      <div v-if="stats" class="gl-mb-5">
        <div class="gl-mb-2 gl-text-sm gl-text-subtle">{{ stats.closed }} of {{ stats.all }} issues closed · {{ percent }}% complete</div>
        <gl-progress-bar :value="percent" variant="success" aria-label="Milestone progress" />
      </div>
      <nav-tabs :items="tabs" />
      <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
      <p v-else-if="!items.length" class="gl-text-subtle">No {{ isMr ? 'merge requests' : 'issues' }} in this milestone.</p>
      <ul v-else class="app-list">
        <li v-for="it in items" :key="it.id" class="list-row">
          <div class="list-row-main">
            <div class="list-row-title">
              <router-link :to="group ? localPath(it.web_url) : url(`/-/${tab}/${it.iid}`)" class="gl-wrap-anywhere">{{ it.title }}</router-link>
            </div>
            <div class="list-row-meta">{{ group ? it.references.full : `${isMr ? '!' : '#'}${it.iid}` }} · created <time-ago :date="it.created_at" /><template v-if="it.author"> by <user-link :user="it.author" :size="16" /></template></div>
          </div>
          <div class="list-row-stats">
            <gl-badge :variant="it.state === 'opened' ? 'success' : it.state === 'merged' ? 'info' : 'neutral'">{{ stateText[it.state] || it.state }}</gl-badge>
            <span v-for="a in it.assignees || []" :key="a.id" :title="`Assigned to ${a.name}`"><user-link :user="a" :show-name="false" :size="16" /></span>
          </div>
        </li>
      </ul>
      <pager :info="pageInfo" />
      <milestone-modal v-model="showForm" :project="project" :group="group" :milestone="milestone" @saved="milestone = $event" />
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlLoadingIcon, GlProgressBar } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import MarkdownView from '../../components/MarkdownView.vue';
import MilestoneModal from '../../components/MilestoneModal.vue';
import NavTabs from '../../components/NavTabs.vue';
import Pager from '../../components/Pager.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { ACCESS, localPath, scopeOf } from '../../utils';

// Also the group page (/groups/<path>/-/milestones/:iid): groups have no milestone item endpoints, so
// their lists come from the group's issues and merge requests filtered by milestone.
export default {
  name: 'ProjectMilestone',
  components: { GlAlert, GlBadge, GlButton, GlLoadingIcon, GlProgressBar, MarkdownView, MilestoneModal, NavTabs, Pager, TimeAgo, UserLink },
  props: { project: { type: Object, default: null }, group: { type: Object, default: null } },
  data: () => ({ milestone: null, stats: null, mrTotal: undefined, items: [], pageInfo: null, loading: false, error: '', showForm: false, seq: 0 }),
  computed: {
    scope() {
      return scopeOf(this);
    },
    canManage() {
      return this.scope.level >= ACCESS.REPORTER;
    },
    issuesOn() {
      return !this.project || this.project.issues_enabled !== false;
    },
    mrsOn() {
      return !this.project || this.project.merge_requests_enabled !== false;
    },
    tab() {
      return (this.$route.query.tab === 'merge_requests' && this.mrsOn) || !this.issuesOn ? 'merge_requests' : 'issues';
    },
    isMr() {
      return this.tab === 'merge_requests';
    },
    tabs() {
      return [
        this.issuesOn && { text: 'Issues', count: this.stats ? this.stats.all : undefined, to: { query: { tab: 'issues' } }, active: !this.isMr },
        this.mrsOn && { text: 'Merge requests', count: this.mrTotal, to: { query: { tab: 'merge_requests' } }, active: this.isMr },
      ].filter(Boolean);
    },
    percent() {
      return this.stats && this.stats.all ? Math.round((this.stats.closed / this.stats.all) * 100) : 0;
    },
    stateText: () => ({ opened: 'Open', closed: 'Closed', merged: 'Merged', locked: 'Locked' }),
  },
  watch: {
    '$route.params.iid': { handler: 'load', immediate: true },
    '$route.query': 'loadItems',
  },
  methods: {
    localPath,
    url(s) {
      return this.scope.url(s);
    },
    // A group's items of this milestone: its issue or MR list filtered by the title.
    groupItems(kind, query) {
      return api.page(this.scope.api(`/${kind}`), { milestone: this.milestone.title, scope: 'all', state: 'all', ...query });
    },
    async load() {
      this.milestone = null;
      this.error = '';
      try {
        // URLs carry the iid; the API addresses milestones by id.
        const [m] = await api.get(this.scope.api('/milestones'), { 'iids[]': this.$route.params.iid });
        if (!m) {
          this.error = 'Milestone not found.';
          return;
        }
        this.milestone = m;
        // Progress and counts from the server, over every item of the milestone.
        const [stats, mrs] = await Promise.all([
          api.get(this.scope.api('/issues_statistics'), { milestone: m.title }).then((s) => s.statistics.counts, () => null),
          (this.group ? this.groupItems('merge_requests', { per_page: 1 }) : api.page(this.scope.api(`/milestones/${m.id}/merge_requests`), { per_page: 1 }))
            .then((r) => r.total, () => undefined),
        ]);
        this.stats = stats;
        this.mrTotal = mrs;
        this.loadItems();
      } catch (e) {
        this.error = e.status === 404 ? 'Milestone not found.' : e.message;
      }
    },
    async loadItems() {
      if (!this.milestone) return;
      const seq = ++this.seq;
      this.loading = true;
      try {
        const q = { page: this.$route.query.page || 1, per_page: 20 };
        const r = await (this.group ? this.groupItems(this.tab, q) : api.page(this.scope.api(`/milestones/${this.milestone.id}/${this.tab}`), q));
        if (seq !== this.seq) return;
        this.items = r.items;
        this.pageInfo = r;
      } catch (e) {
        if (seq === this.seq) this.error = e.message;
      } finally {
        if (seq === this.seq) this.loading = false;
      }
    },
    async toggle() {
      try {
        this.milestone = await api.put(this.scope.api(`/milestones/${this.milestone.id}`), { state_event: this.milestone.state === 'active' ? 'close' : 'activate' });
      } catch (e) {
        this.error = e.message;
      }
    },
    async remove() {
      const m = this.milestone;
      if (!(await confirmAction({ title: 'Delete milestone', body: `Delete milestone "${m.title}"? Issues and merge requests keep existing but lose the milestone.`, ok: 'Delete milestone' }))) return;
      try {
        await api.del(this.scope.api(`/milestones/${m.id}`));
        this.$router.push(this.url('/-/milestones')).catch(() => {});
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
