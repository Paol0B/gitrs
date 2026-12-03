<template>
  <div>
    <gl-form-group label="Commit message" :label-for="`${uid}-msg`">
      <gl-form-textarea :id="`${uid}-msg`" :value="value.message" rows="3" @input="update({ message: $event })" />
    </gl-form-group>
    <gl-form-group label="Target branch">
      <gl-loading-icon v-if="checking" size="sm" class="gl-mb-2" />
      <template v-else-if="canPush">
        <gl-form-radio :checked="value.newBranch" :value="false" :name="`${uid}-target`" @change="update({ newBranch: false, branch: refName })">
          Commit to <code>{{ refName }}</code>
        </gl-form-radio>
        <gl-form-radio :checked="value.newBranch" :value="true" :name="`${uid}-target`" @change="startNew">Create a new branch</gl-form-radio>
      </template>
      <gl-alert v-else variant="info" :dismissible="false" class="gl-mb-3">
        You can't push to <code>{{ refName }}</code>, so your changes go to a new branch.
      </gl-alert>
      <gl-form-input
        v-if="value.newBranch"
        :value="value.branch"
        class="gl-mt-2"
        aria-label="New branch name"
        @input="update({ branch: $event.trim() })"
      />
      <gl-form-checkbox v-if="value.newBranch && project.merge_requests_enabled !== false" :checked="value.mr" class="gl-mt-3" @input="update({ mr: $event })">
        Start a new merge request with these changes
      </gl-form-checkbox>
    </gl-form-group>
  </div>
</template>

<script>
import { GlAlert, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormRadio, GlFormTextarea, GlLoadingIcon } from '@gitlab/ui';
import { branchInfo, patchBranchName } from '../repo';

let seq = 0;

// Commit message + target branch for web edits. v-model: {message, branch, newBranch, mr}.
// Defaults to a new <user>-<branch>-patch-<n> branch when the user can't push to `refName`.
export default {
  name: 'CommitTarget',
  components: { GlAlert, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormRadio, GlFormTextarea, GlLoadingIcon },
  props: {
    value: { type: Object, required: true },
    project: { type: Object, required: true },
    refName: { type: String, required: true },
    // Empty repository: the branch does not exist yet and anything goes.
    empty: { type: Boolean, default: false },
  },
  data: () => ({ canPush: true, checking: true, uid: `ct${(seq += 1)}` }),
  async created() {
    if (!this.empty) {
      try {
        const b = await branchInfo(this.project, this.refName);
        this.canPush = !b || b.can_push !== false;
      } catch {
        this.canPush = true;
      }
    }
    this.checking = false;
    if (!this.canPush) await this.startNew();
    else if (!this.value.branch) this.update({ branch: this.refName });
  },
  methods: {
    update(patch) {
      this.$emit('input', { ...this.value, ...patch });
    },
    async startNew() {
      this.update({ newBranch: true, mr: this.value.mr !== false, branch: await patchBranchName(this.project, this.refName) });
    },
  },
};
</script>
