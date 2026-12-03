<template>
  <aside class="gl-flex gl-flex-col gl-gap-4">
    <div>
      <div class="gl-mb-2 gl-font-bold">Assignees</div>
      <user-select v-if="canEdit" :value="item.assignees || []" :project="project" header-text="Assign to" reset-label="Unassign" block @input="save({ assignee_ids: ids($event) })" />
      <user-list v-else :users="item.assignees" />
    </div>
    <div v-if="kind === 'merge_requests'">
      <div class="gl-mb-2 gl-font-bold">Reviewers</div>
      <user-select v-if="canEdit" :value="item.reviewers || []" :project="project" header-text="Request review from" block @input="save({ reviewer_ids: ids($event) })" />
      <user-list v-else :users="item.reviewers" />
    </div>
    <div>
      <div class="gl-mb-2 gl-font-bold">Labels</div>
      <label-select v-if="canEdit" :value="item.labels || []" :project="project" block @input="save({ labels: $event.join(',') })" />
      <div class="gl-mt-2 gl-flex gl-flex-wrap gl-gap-2">
        <label-badge v-for="l in item.labels" :key="l" :name="l" :labels="labels" />
        <span v-if="!item.labels || !item.labels.length" class="gl-text-subtle">None</span>
      </div>
    </div>
    <div>
      <div class="gl-mb-2 gl-font-bold">Milestone</div>
      <milestone-select v-if="canEdit" :value="item.milestone" :project="project" block @input="save({ milestone_id: $event ? $event.id : 0 })" />
      <router-link v-else-if="item.milestone" :to="milestoneUrl">{{ item.milestone.title }}</router-link>
      <span v-else class="gl-text-subtle">None</span>
    </div>
    <div v-if="kind === 'issues'">
      <div class="gl-mb-2 gl-font-bold">Due date</div>
      <div v-if="canEdit" class="gl-flex gl-gap-2">
        <gl-form-input type="date" :value="item.due_date || ''" aria-label="Due date" @change="save({ due_date: $event || null })" />
      </div>
      <span v-else>{{ item.due_date || 'None' }}</span>
    </div>
    <p v-if="error" class="gl-m-0 gl-text-danger">{{ error }}</p>
  </aside>
</template>

<script>
import { GlFormInput } from '@gitlab/ui';
import { api } from '../api';
import { projectApi, projectUrl } from '../utils';
import LabelBadge from './LabelBadge.vue';
import LabelSelect from './LabelSelect.vue';
import MilestoneSelect from './MilestoneSelect.vue';
import UserList from './UserList.vue';
import UserSelect from './UserSelect.vue';

// Assignees / reviewers / labels / milestone / due date of an issue or MR; saves each change
// with PUT and emits "updated" with the response.
export default {
  name: 'IssuableSidebar',
  components: { GlFormInput, LabelBadge, LabelSelect, MilestoneSelect, UserList, UserSelect },
  props: {
    project: { type: Object, required: true },
    item: { type: Object, required: true },
    kind: { type: String, required: true }, // issues | merge_requests
    canEdit: { type: Boolean, default: false },
    labels: { type: Array, default: () => [] },
  },
  data: () => ({ error: '', queue: Promise.resolve() }),
  computed: {
    milestoneUrl() {
      return projectUrl(this.project, `/-/milestones/${this.item.milestone.id}`);
    },
  },
  methods: {
    ids: (users) => users.map((u) => u.id),
    // Changes are serialized so the last selection wins.
    save(patch) {
      this.queue = this.queue.then(async () => {
        this.error = '';
        try {
          const updated = await api.put(projectApi(this.project, `/${this.kind}/${this.item.iid}`), patch);
          this.$emit('updated', updated);
        } catch (e) {
          this.error = e.message;
        }
      });
    },
  },
};
</script>
