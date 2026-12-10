<template>
  <div>
    <gl-button-group>
      <gl-button variant="confirm" category="secondary" :loading="busy && !open" @click="create('mr')">Create merge request</gl-button>
      <gl-button
        variant="confirm"
        category="secondary"
        :icon="open ? 'chevron-up' : 'chevron-down'"
        aria-label="Merge request and branch options"
        :aria-expanded="String(open)"
        @click="open = !open"
      />
    </gl-button-group>
    <div v-if="open" class="gl-mt-3 gl-max-w-limited gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-p-4">
      <gl-form-radio-group v-model="mode" :options="$options.MODES" class="gl-mb-3" />
      <gl-form-group label="Branch name" :label-for="`mr-branch-${_uid}`">
        <gl-form-input :id="`mr-branch-${_uid}`" v-model="branch" />
      </gl-form-group>
      <gl-form-group label="Source branch">
        <ref-selector v-model="source" :project="project" :tags="false" header-text="Source branch" />
      </gl-form-group>
      <gl-button variant="confirm" :loading="busy" :disabled="!branch.trim() || !source" @click="create(mode)">
        {{ mode === 'mr' ? 'Create merge request' : 'Create branch' }}
      </gl-button>
    </div>
    <p v-if="created" class="gl-mb-0 gl-mt-2">
      Branch <router-link :to="branchUrl" class="gl-font-monospace">{{ created }}</router-link> created.
    </p>
    <p v-if="error" class="gl-mb-0 gl-mt-2 gl-text-danger">{{ error }}</p>
  </div>
</template>

<script>
import { GlButton, GlButtonGroup, GlFormGroup, GlFormInput, GlFormRadioGroup } from '@gitlab/ui';
import { api } from '../api';
import { branchName } from '../issuable';
import { invalidateRefs } from '../refs';
import { projectApi, projectUrl, refUrl } from '../utils';
import RefSelector from './RefSelector.vue';

// "Create merge request" split button of an issue (Developer+): creates branch `<iid>-<title-slug>` from the
// chosen branch (default branch by default) and opens a draft MR that closes the issue; or only the branch.
export default {
  name: 'CreateMergeRequest',
  components: { GlButton, GlButtonGroup, GlFormGroup, GlFormInput, GlFormRadioGroup, RefSelector },
  MODES: [
    { value: 'mr', text: 'Create merge request and branch' },
    { value: 'branch', text: 'Create branch' },
  ],
  props: {
    project: { type: Object, required: true },
    issue: { type: Object, required: true },
  },
  data() {
    return { open: false, mode: 'mr', branch: branchName(this.issue.iid, this.issue.title), source: this.project.default_branch, busy: false, error: '', created: '' };
  },
  computed: {
    branchUrl() {
      return refUrl(this.project, 'tree', this.created);
    },
  },
  methods: {
    async create(mode) {
      if (this.busy) return;
      this.busy = true;
      this.error = '';
      this.created = '';
      const branch = this.branch.trim();
      try {
        await api.post(projectApi(this.project, '/repository/branches'), { branch, ref: this.source });
        invalidateRefs(this.project);
        if (mode === 'branch') {
          this.created = branch;
          this.open = false;
          return;
        }
        const mr = await api.post(projectApi(this.project, '/merge_requests'), {
          source_branch: branch,
          target_branch: this.source,
          title: `Draft: Resolve "${this.issue.title}"`,
          description: `Closes #${this.issue.iid}`,
        });
        this.$router.push(projectUrl(this.project, `/-/merge_requests/${mr.iid}`)).catch(() => {});
      } catch (e) {
        this.error = e.message;
      } finally {
        this.busy = false;
      }
    },
  },
};
</script>
