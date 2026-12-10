<template>
  <aside class="gl-flex gl-flex-col gl-gap-4">
    <div v-if="signedIn">
      <gl-button block :icon="todos.length ? 'todo-done' : 'todo-add'" :loading="todoBusy" @click="toggleTodo">
        {{ todos.length ? 'Mark as done' : 'Add a to-do' }}
      </gl-button>
      <p v-if="errorAt === 'todo'" class="gl-mb-0 gl-mt-2 gl-text-danger">{{ error }}</p>
    </div>
    <div>
      <h2 class="gl-mb-2 gl-mt-0 gl-text-base gl-font-bold">Assignees</h2>
      <user-select v-if="canEdit" :value="selected('assignees')" :project="project" header-text="Assign to" reset-label="Unassign" block @input="pick('assignees', $event)" @hidden="flush('assignees')" />
      <user-list v-else :users="item.assignees" />
      <p v-if="errorAt === 'assignees'" class="gl-mb-0 gl-mt-2 gl-text-danger">{{ error }}</p>
    </div>
    <div v-if="kind === 'merge_requests'">
      <h2 class="gl-mb-2 gl-mt-0 gl-text-base gl-font-bold">Reviewers</h2>
      <user-select v-if="canEdit" :value="selected('reviewers')" :project="project" header-text="Request review from" block @input="pick('reviewers', $event)" @hidden="flush('reviewers')" />
      <ul v-if="reviewers.length" class="gl-mb-0 gl-list-none gl-pl-0" :class="{ 'gl-mt-3': canEdit }">
        <li v-for="r in reviewers" :key="r.user.id" class="gl-mb-2 gl-flex gl-items-center gl-gap-2">
          <user-link :user="r.user" class="gl-min-w-0" />
          <gl-icon :name="reviewState(r.state).icon" :variant="reviewState(r.state).variant" :title="reviewState(r.state).label" :aria-label="reviewState(r.state).label" class="gl-shrink-0" />
          <div class="gl-grow"></div>
          <gl-button
            v-if="canRerequest && r.state !== 'unreviewed'"
            icon="redo"
            size="small"
            category="tertiary"
            :title="`Re-request review from ${r.user.name}`"
            :aria-label="`Re-request review from ${r.user.name}`"
            @click="rerequest(r.user)"
          />
        </li>
      </ul>
      <span v-else-if="!canEdit" class="gl-text-subtle">None</span>
      <p v-if="errorAt === 'reviewers'" class="gl-mb-0 gl-mt-2 gl-text-danger">{{ error }}</p>
    </div>
    <div>
      <h2 class="gl-mb-2 gl-mt-0 gl-text-base gl-font-bold">Labels</h2>
      <label-select v-if="canEdit" :value="selected('labels')" :project="project" creatable block @input="pick('labels', $event)" @hidden="flush('labels')" @created="newLabels.push($event)" />
      <div class="gl-mt-2 gl-flex gl-flex-wrap gl-gap-2">
        <label-badge v-for="l in item.labels" :key="l" :name="l" :labels="allLabels" />
        <span v-if="!item.labels || !item.labels.length" class="gl-text-subtle">None</span>
      </div>
      <p v-if="errorAt === 'labels'" class="gl-mb-0 gl-mt-2 gl-text-danger">{{ error }}</p>
    </div>
    <div>
      <h2 class="gl-mb-2 gl-mt-0 gl-text-base gl-font-bold">Milestone</h2>
      <milestone-select v-if="canEdit" :value="item.milestone" :project="project" block @input="save({ milestone_id: $event ? $event.id : 0 }, 'milestone')" />
      <router-link v-else-if="item.milestone" :to="milestoneUrl">{{ item.milestone.title }}</router-link>
      <span v-else class="gl-text-subtle">None</span>
      <p v-if="errorAt === 'milestone'" class="gl-mb-0 gl-mt-2 gl-text-danger">{{ error }}</p>
    </div>
    <div v-if="kind === 'issues'">
      <h2 class="gl-mb-2 gl-mt-0 gl-text-base gl-font-bold">Due date</h2>
      <div v-if="canEdit" class="gl-flex gl-gap-2">
        <gl-form-input type="date" :value="item.due_date || ''" aria-label="Due date" @change="save({ due_date: $event || null }, 'due_date')" />
      </div>
      <span v-else>{{ item.due_date || 'None' }}</span>
      <p v-if="errorAt === 'due_date'" class="gl-mb-0 gl-mt-2 gl-text-danger">{{ error }}</p>
    </div>
    <div v-if="canLock || item.discussion_locked">
      <h2 class="gl-mb-2 gl-mt-0 gl-text-base gl-font-bold">Discussion</h2>
      <gl-button v-if="canLock" block :icon="item.discussion_locked ? 'lock-open' : 'lock'" @click="save({ discussion_locked: !item.discussion_locked }, 'lock')">
        {{ item.discussion_locked ? 'Unlock discussion' : 'Lock discussion' }}
      </gl-button>
      <span v-else class="gl-flex gl-items-center gl-gap-2"><gl-icon name="lock" />Locked</span>
      <p v-if="errorAt === 'lock'" class="gl-mb-0 gl-mt-2 gl-text-danger">{{ error }}</p>
    </div>
  </aside>
</template>

<script>
import { GlButton, GlFormInput, GlIcon } from '@gitlab/ui';
import { api } from '../api';
import { reviewState } from '../review';
import { refreshTodoCount, session } from '../session';
import { accessLevel, ACCESS, projectApi, projectUrl } from '../utils';
import LabelBadge from './LabelBadge.vue';
import LabelSelect from './LabelSelect.vue';
import MilestoneSelect from './MilestoneSelect.vue';
import UserLink from './UserLink.vue';
import UserList from './UserList.vue';
import UserSelect from './UserSelect.vue';

// Assignees / reviewers (with their review state, MR only) / labels / milestone / due date / discussion
// lock of an issue or MR; saves each change with PUT (multi-selects once, when their dropdown closes) and
// emits "updated" with the response.
export default {
  name: 'IssuableSidebar',
  components: { GlButton, GlFormInput, GlIcon, LabelBadge, LabelSelect, MilestoneSelect, UserLink, UserList, UserSelect },
  props: {
    project: { type: Object, required: true },
    item: { type: Object, required: true },
    kind: { type: String, required: true }, // issues | merge_requests
    canEdit: { type: Boolean, default: false },
    labels: { type: Array, default: () => [] },
  },
  data: () => ({ error: '', errorAt: '', pending: {}, newLabels: [], queue: Promise.resolve(), todos: [], todoBusy: false, reviewers: [] }),
  computed: {
    signedIn() {
      return Boolean(session.user);
    },
    milestoneUrl() {
      return projectUrl(this.project, `/-/milestones/${this.item.milestone.iid}`);
    },
    canLock() {
      return accessLevel(this.project) >= (this.kind === 'issues' ? ACCESS.REPORTER : ACCESS.DEVELOPER);
    },
    allLabels() {
      return [...this.labels, ...this.newLabels];
    },
    canRerequest() {
      return accessLevel(this.project) >= ACCESS.DEVELOPER || Boolean(session.user && this.item.author && session.user.id === this.item.author.id);
    },
  },
  watch: {
    // Commenting, closing etc. resolve pending todos on the server: recheck after every change.
    'item.updated_at': {
      handler() {
        this.loadTodos();
        this.loadReviewers();
      },
      immediate: true,
    },
  },
  methods: {
    reviewState,
    async loadReviewers() {
      if (this.kind !== 'merge_requests') return;
      try {
        this.reviewers = await api.get(projectApi(this.project, `/merge_requests/${this.item.iid}/reviewers`));
      } catch {
        this.reviewers = (this.item.reviewers || []).map((user) => ({ user, state: 'unreviewed' }));
      }
    },
    async rerequest(user) {
      this.error = '';
      this.errorAt = '';
      try {
        await api.post(`/-/projects/${this.project.id}/merge_requests/${this.item.iid}/reviewers/${user.id}/rerequest`);
        await this.loadReviewers();
      } catch (e) {
        this.error = e.message;
        this.errorAt = 'reviewers';
      }
    },
    ids: (users) => users.map((u) => u.id),
    // The current user's pending todos on this issue / MR.
    async loadTodos() {
      if (!session.user) return;
      try {
        const type = this.kind === 'issues' ? 'Issue' : 'MergeRequest';
        const all = await api.all('/todos', { state: 'pending', type, project_id: this.project.id });
        this.todos = all.filter((t) => t.target && t.target.iid === this.item.iid);
      } catch {
        // the button falls back to "Add a to-do"
      }
    },
    async toggleTodo() {
      this.todoBusy = true;
      this.error = '';
      this.errorAt = '';
      try {
        if (this.todos.length) await Promise.all(this.todos.map((t) => api.post(`/todos/${t.id}/mark_as_done`)));
        else await api.post(projectApi(this.project, `/${this.kind}/${this.item.iid}/todo`)).catch((e) => {
          if (e.status !== 304) throw e; // 304: already pending
        });
        await this.loadTodos();
        refreshTodoCount(true);
      } catch (e) {
        this.error = e.message;
        this.errorAt = 'todo';
      } finally {
        this.todoBusy = false;
      }
    },
    selected(field) {
      return this.pending[field] || this.item[field] || [];
    },
    pick(field, value) {
      this.$set(this.pending, field, value);
    },
    async flush(field) {
      const value = this.pending[field];
      if (!value) return;
      const key = (list) => JSON.stringify(list.map((x) => (field === 'labels' ? x : x.id)).sort());
      if (key(value) !== key(this.item[field] || [])) {
        const ids = { assignees: 'assignee_ids', reviewers: 'reviewer_ids' };
        await this.save(field === 'labels' ? { labels: value.join(',') } : { [ids[field]]: this.ids(value) }, field);
      }
      // A newer selection made while saving stays pending.
      if (this.pending[field] === value) this.$delete(this.pending, field);
    },
    // Changes are serialized so the last selection wins.
    save(patch, at) {
      this.queue = this.queue.then(async () => {
        this.error = '';
        this.errorAt = '';
        try {
          const updated = await api.put(projectApi(this.project, `/${this.kind}/${this.item.iid}`), patch);
          this.$emit('updated', updated);
        } catch (e) {
          this.error = e.message;
          this.errorAt = at;
        }
      });
      return this.queue;
    },
  },
};
</script>
