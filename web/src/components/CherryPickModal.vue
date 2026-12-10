<template>
  <gl-modal
    :visible="value"
    :modal-id="`commit-${mode}`"
    :title="`${verb} this ${what}`"
    :action-primary="{ text: verb, attributes: { variant: 'confirm', loading: saving, disabled: !branch } }"
    :action-cancel="{ text: 'Cancel' }"
    @change="$emit('input', $event)"
    @primary.prevent="submit"
  >
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <p>
      {{ mode === 'revert' ? 'Creates a commit that undoes' : 'Applies the changes of' }} <code>{{ sha.slice(0, 8) }}</code>
      {{ mode === 'revert' ? 'on' : 'to' }} the chosen branch.
    </p>
    <gl-form-group :label="mode === 'revert' ? 'Revert in branch' : 'Pick into branch'">
      <ref-selector v-model="branch" :project="project" :tags="false" header-text="Switch branch" block />
    </gl-form-group>
    <gl-form-checkbox v-model="newMr">Start a new merge request with these changes</gl-form-checkbox>
  </gl-modal>
</template>

<script>
import { GlAlert, GlFormCheckbox, GlFormGroup, GlModal } from '@gitlab/ui';
import { api } from '../api';
import { invalidateRefs, refNames } from '../refs';
import { uniqueBranch } from '../review';
import { projectApi, projectUrl } from '../utils';
import RefSelector from './RefSelector.vue';

// Cherry-pick (mode "cherry_pick") or revert ("revert") a commit onto a branch, directly or through a
// new branch and merge request (E3.3).
export default {
  name: 'CherryPickModal',
  components: { GlAlert, GlFormCheckbox, GlFormGroup, GlModal, RefSelector },
  props: {
    value: { type: Boolean, default: false },
    project: { type: Object, required: true },
    sha: { type: String, required: true },
    mode: { type: String, required: true },
    what: { type: String, default: 'commit' },
  },
  data() {
    return { branch: this.project.default_branch || '', newMr: true, saving: false, error: '' };
  },
  computed: {
    verb() {
      return this.mode === 'revert' ? 'Revert' : 'Cherry-pick';
    },
  },
  methods: {
    message(e) {
      const code = e.body && e.body.error_code;
      if (code === 'conflict') return `${this.verb} failed: it conflicts with ${this.branch}. Do it locally and resolve the conflicts.`;
      if (code === 'empty') return `Nothing to do: ${this.branch} already has these changes.`;
      return e.message;
    },
    async submit() {
      if (!this.branch || this.saving) return;
      this.saving = true;
      this.error = '';
      const url = projectApi(this.project, `/repository/commits/${this.sha}/${this.mode}`);
      try {
        if (!this.newMr) {
          const commit = await api.post(url, { branch: this.branch });
          this.$emit('input', false);
          this.$router.push(projectUrl(this.project, `/-/commit/${commit.id}`)).catch(() => {});
          return;
        }
        // No dry run on the target first: it needs push rights there, which the new-branch path does not.
        invalidateRefs(this.project);
        const name = uniqueBranch(`${this.mode === 'revert' ? 'revert' : 'cherry-pick'}-${this.sha.slice(0, 8)}`, (await refNames(this.project)).branches);
        await api.post(projectApi(this.project, '/repository/branches'), { branch: name, ref: this.branch });
        invalidateRefs(this.project);
        try {
          await api.post(url, { branch: name });
        } catch (e) {
          await api.del(projectApi(this.project, `/repository/branches/${encodeURIComponent(name)}`)).catch(() => {});
          throw e;
        }
        this.$emit('input', false);
        this.$router.push({
          path: projectUrl(this.project, '/-/merge_requests/new'),
          query: { 'merge_request[source_branch]': name, 'merge_request[target_branch]': this.branch },
        }).catch(() => {});
      } catch (e) {
        this.error = this.message(e);
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
