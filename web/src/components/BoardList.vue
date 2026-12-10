<template>
  <section class="board-list" :aria-label="`${column.title} list`">
    <header class="board-list-header">
      <label-badge v-if="column.list_type === 'label'" :name="column.label.name" :labels="[column.label]" />
      <user-link v-else-if="column.list_type === 'assignee'" :user="column.assignee" :size="16" />
      <span v-else class="gl-flex gl-items-center gl-gap-2 gl-font-bold">
        <gl-icon v-if="column.list_type === 'milestone'" name="milestone" :size="14" />{{ column.title }}
      </span>
      <gl-badge variant="neutral" class="gl-ml-auto" :title="`${total} issues`">{{ total === null ? '…' : total }}</gl-badge>
      <gl-button v-if="canCreate" size="small" category="tertiary" icon="plus" :aria-label="`New issue in ${column.title}`" title="New issue" @click="startNew" />
      <gl-disclosure-dropdown v-if="listActions.length" :items="listActions" icon="ellipsis_v" size="small" category="tertiary" no-caret text-sr-only :toggle-text="`${column.title} list actions`" placement="bottom-end" />
    </header>
    <form v-if="creating" class="board-new-issue" @submit.prevent="create">
      <gl-form-input ref="title" v-model="newTitle" size="sm" placeholder="Issue title" aria-label="Issue title" @keydown.esc="creating = false" />
      <p v-if="createError" class="gl-my-2 gl-text-sm gl-text-danger">{{ createError }}</p>
      <div class="gl-mt-2 gl-flex gl-gap-2">
        <gl-button type="submit" size="small" variant="confirm" :loading="saving" :disabled="!newTitle.trim()">Create issue</gl-button>
        <gl-button size="small" @click="creating = false">Cancel</gl-button>
      </div>
    </form>
    <ul
      ref="body"
      class="board-list-body"
      :class="{ 'board-drop-end': dropIndex !== null && !dropBefore }"
      @dragover="dragOver"
      @dragleave="dragLeave"
      @drop.prevent="drop"
    >
      <li
        v-for="issue in items"
        :key="issue.id"
        :ref="`card-${issue.id}`"
        class="board-card"
        :class="{ 'board-card-dragging': dragging && dragging.issue.id === issue.id, 'board-card-drop-before': dropBefore === issue.id }"
        :draggable="String(canEdit)"
        @dragstart="dragStart($event, issue)"
        @dragend="$emit('drag-end')"
      >
        <div class="gl-flex gl-items-start gl-gap-2">
          <router-link :to="url(`/-/issues/${issue.iid}`)" class="board-card-title gl-grow gl-wrap-anywhere">{{ issue.title }}</router-link>
          <gl-disclosure-dropdown v-if="canEdit" :items="moveItems(issue)" icon="ellipsis_v" size="small" category="tertiary" no-caret text-sr-only :toggle-text="`Move ${issue.title} to…`" placement="bottom-end" />
        </div>
        <div v-if="issue.labels.length" class="gl-mt-2 gl-flex gl-flex-wrap gl-gap-2">
          <label-badge v-for="l in issue.labels" :key="l" :name="l" :labels="labels" />
        </div>
        <div class="list-row-meta gl-mt-2 gl-flex gl-flex-wrap gl-items-center gl-gap-x-3 gl-gap-y-1">
          <span>#{{ issue.iid }}</span>
          <gl-badge v-if="blocked.includes(issue.iid) && issue.state === 'opened'" variant="danger" icon="entity-blocked">Blocked</gl-badge>
          <span v-if="issue.milestone" class="list-stat" :title="`Milestone: ${issue.milestone.title}`"><gl-icon name="milestone" :size="12" />{{ issue.milestone.title }}</span>
          <span v-if="issue.due_date" class="list-stat" :title="`Due date: ${issue.due_date}`"><gl-icon name="calendar" :size="12" />{{ issue.due_date }}</span>
          <span v-if="tasks(issue)" class="list-stat" :title="issue.task_status"><gl-icon name="list-task" :size="12" />{{ tasks(issue) }}</span>
          <span class="gl-ml-auto gl-flex gl-gap-1">
            <span v-for="a in issue.assignees" :key="a.id" :title="`Assigned to ${a.name}`"><user-link :user="a" :show-name="false" :size="16" /></span>
          </span>
        </div>
      </li>
      <li v-if="!loading && !items.length" class="board-list-empty">No issues</li>
    </ul>
    <gl-loading-icon v-if="loading" size="sm" class="gl-my-3" />
    <gl-button v-else-if="items.length < total" size="small" category="tertiary" class="gl-m-2" @click="load(page + 1)">Load more ({{ total - items.length }})</gl-button>
  </section>
</template>

<script>
import { GlBadge, GlButton, GlDisclosureDropdown, GlFormInput, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../api';
import { listQuery, newIssueBody } from '../board';
import { projectApi, projectUrl } from '../utils';
import LabelBadge from './LabelBadge.vue';
import UserLink from './UserLink.vue';

// One column of an issue board: its issues 20 at a time, drag targets and the card menus.
// Moves are run by the board (events "drag-start", "drag-end", "drop", "move", "list-action").
export default {
  name: 'BoardList',
  components: { GlBadge, GlButton, GlDisclosureDropdown, GlFormInput, GlIcon, GlLoadingIcon, LabelBadge, UserLink },
  props: {
    column: { type: Object, required: true },
    columns: { type: Array, required: true },
    board: { type: Object, required: true },
    project: { type: Object, required: true },
    filters: { type: Object, default: () => ({}) },
    labels: { type: Array, default: () => [] },
    blocked: { type: Array, default: () => [] },
    canEdit: { type: Boolean, default: false },
    dragging: { type: Object, default: null }, // {issue, from} while a card is dragged
  },
  data: () => ({ items: [], total: null, page: 1, loading: false, error: '', seq: 0, dropIndex: null, dropBefore: null, creating: false, newTitle: '', saving: false, createError: '' }),
  computed: {
    query() {
      return listQuery(this.column, this.board, this.filters);
    },
    queryKey() {
      return JSON.stringify(this.query);
    },
    canCreate() {
      return this.canEdit && this.column.list_type !== 'closed';
    },
    // Stored lists only: Open and Closed are hidden from the board settings.
    listActions() {
      if (!this.canEdit || typeof this.column.id !== 'number') return [];
      const stored = this.columns.filter((c) => typeof c.id === 'number');
      const i = stored.findIndex((c) => c.id === this.column.id);
      const act = (action, text) => ({ text, action: () => this.$emit('list-action', { action, column: this.column, index: i }) });
      return [i > 0 && act('left', 'Move list left'), i < stored.length - 1 && act('right', 'Move list right'), act('remove', 'Remove list')].filter(Boolean);
    },
  },
  watch: {
    queryKey: { handler: 'reload', immediate: true },
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    tasks(issue) {
      const t = issue.task_completion_status;
      return t && t.count ? `${t.completed_count}/${t.count}` : '';
    },
    reload() {
      return this.load(1);
    },
    async load(page) {
      const seq = ++this.seq;
      if (!this.query) {
        this.items = [];
        this.total = 0;
        return;
      }
      this.loading = true;
      try {
        const r = await api.page(projectApi(this.project, '/issues'), { ...this.query, page, per_page: 20 });
        if (seq !== this.seq) return;
        this.items = page === 1 ? r.items : [...this.items, ...r.items.filter((i) => !this.items.some((x) => x.id === i.id))];
        this.total = r.total;
        this.page = page;
      } catch (e) {
        if (seq === this.seq) this.$emit('error', e.message);
      } finally {
        if (seq === this.seq) this.loading = false;
      }
    },
    // Used by the board while moving cards.
    remove(issue) {
      const before = this.items.length;
      this.items = this.items.filter((i) => i.id !== issue.id);
      if (this.items.length < before && this.total) this.total -= 1;
    },
    insert(issue, index) {
      const list = this.items.filter((i) => i.id !== issue.id);
      if (list.length === this.items.length) this.total += 1;
      list.splice(index, 0, issue);
      this.items = list;
    },
    replace(issue) {
      this.items = this.items.map((i) => (i.id === issue.id ? issue : i));
    },
    moveItems(issue) {
      const go = (to, position) => () => this.$emit('move', { issue, from: this.column, to, position });
      return [
        { name: 'Move to the top of', items: this.columns.map((c) => ({ text: c.title, action: go(c, 'top') })) },
        { name: 'Move to the bottom of', items: this.columns.map((c) => ({ text: c.title, action: go(c, 'bottom') })) },
      ];
    },
    dragStart(e, issue) {
      e.dataTransfer.effectAllowed = 'move';
      e.dataTransfer.setData('text/plain', `#${issue.iid}`); // Firefox starts a drag only with data set
      this.$emit('drag-start', { issue, from: this.column });
    },
    // Drop position: before the first card (other than the dragged one) whose middle is below the pointer.
    dragOver(e) {
      if (!this.dragging || !this.query) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = 'move';
      const others = this.items.filter((i) => i.id !== this.dragging.issue.id);
      const index = others.findIndex((i) => {
        const el = (this.$refs[`card-${i.id}`] || [])[0];
        if (!el) return false;
        const r = el.getBoundingClientRect();
        return e.clientY < r.top + r.height / 2;
      });
      this.dropIndex = index === -1 ? others.length : index;
      this.dropBefore = index === -1 ? null : others[index].id;
    },
    dragLeave(e) {
      if (!this.$refs.body.contains(e.relatedTarget)) this.clearDrop();
    },
    drop() {
      if (this.dragging && this.dropIndex !== null) this.$emit('drop', { to: this.column, index: this.dropIndex });
      this.clearDrop();
    },
    clearDrop() {
      this.dropIndex = null;
      this.dropBefore = null;
    },
    startNew() {
      this.creating = true;
      this.createError = '';
      this.$nextTick(() => this.$refs.title.$el.focus());
    },
    async create() {
      if (this.saving || !this.newTitle.trim()) return;
      this.saving = true;
      this.createError = '';
      try {
        const issue = await api.post(projectApi(this.project, '/issues'), newIssueBody(this.column, this.newTitle.trim()));
        this.newTitle = '';
        this.creating = false;
        this.$emit('created', { issue, column: this.column });
      } catch (e) {
        this.createError = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
